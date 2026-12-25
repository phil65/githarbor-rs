//! Local Git workspace augmentation (backed by pure-Rust `gix` / gitoxide).
//!
//! Rather than pretending a local `.git` checkout is a half-implemented forge, [`Workspace`] pairs
//! local repository state (branch, HEAD SHA, working-tree status, pure-Rust unified diffs) with the
//! corresponding remote forge [`Repository`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gix::bstr::{BString, ByteSlice};
use gix::diff::blob::unified_diff::{ConsumeBinaryHunk, ContextSize};
use gix::diff::blob::{Algorithm, InternedInput, UnifiedDiff, diff_with_slider_heuristics};
use gix::status::index_worktree;

use crate::error::{Error, Result};
use crate::local::resolve_local_remote_with_name;
use crate::model::{
    ClientOptions, CommitStatus, CreatePrFromCurrentBranch, CreatePullRequest,
    ListPullRequestsOpts, PullRequest, PullRequestStateFilter, WorkspaceChange,
    WorkspaceChangeKind, WorkspaceStatus,
};
#[cfg(feature = "diff")]
use crate::model::{CreatePrFromLocalDiff, CreatePullRequestFromDiff};
use crate::repository::Repository;

/// A local Git checkout paired with its remote forge [`Repository`].
///
/// Cheap to clone and `Send + Sync`. Each local inspection opens the checkout fresh via `gix`
/// so external `git checkout` / `git commit` / index changes are observed immediately.
#[derive(Clone)]
pub struct Workspace {
    git_dir: PathBuf,
    root: PathBuf,
    remote_name: String,
    remote_url: String,
    remote: Repository,
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workspace")
            .field("root", &self.root)
            .field("remote_name", &self.remote_name)
            .field("remote", &self.remote)
            .finish()
    }
}

/// Open a local Git checkout and pair it with its remote forge [`Repository`].
pub fn open_workspace(
    path: impl AsRef<Path>,
    remote: Option<&str>,
    opts: ClientOptions,
) -> Result<Workspace> {
    Workspace::open(path, remote, opts)
}

/// Like [`open_workspace`], but probes unknown self-hosted forge hosts asynchronously.
pub async fn open_workspace_auto(
    path: impl AsRef<Path>,
    remote: Option<&str>,
    opts: ClientOptions,
) -> Result<Workspace> {
    Workspace::open_auto(path, remote, opts).await
}

fn discover_local(path: &Path) -> Result<(PathBuf, PathBuf)> {
    let local = gix::discover(path).map_err(|e| {
        Error::LocalGit(format!(
            "failed to open git repo at '{}': {e}",
            path.display()
        ))
    })?;
    let git_dir = local.git_dir().to_path_buf();
    let root = local
        .workdir()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| git_dir.clone());
    Ok((git_dir, root))
}

impl Workspace {
    /// Open a local Git checkout and connect to its remote forge repository.
    pub fn open(path: impl AsRef<Path>, remote: Option<&str>, opts: ClientOptions) -> Result<Self> {
        let (git_dir, root) = discover_local(path.as_ref())?;
        let (remote_name, remote_url) = resolve_local_remote_with_name(&root, remote)?;
        let remote_repo = crate::open_url(&remote_url, opts)?;
        Ok(Self {
            git_dir,
            root,
            remote_name,
            remote_url,
            remote: remote_repo,
        })
    }

    /// Open a local Git checkout and auto-detect unknown self-hosted forges asynchronously.
    pub async fn open_auto(
        path: impl AsRef<Path>,
        remote: Option<&str>,
        opts: ClientOptions,
    ) -> Result<Self> {
        let (git_dir, root) = discover_local(path.as_ref())?;
        let (remote_name, remote_url) = resolve_local_remote_with_name(&root, remote)?;
        let remote_repo = crate::open_auto(&remote_url, opts).await?;
        Ok(Self {
            git_dir,
            root,
            remote_name,
            remote_url,
            remote: remote_repo,
        })
    }

    fn open_gix(&self) -> Result<gix::Repository> {
        gix::open(&self.root)
            .or_else(|_| gix::open(&self.git_dir))
            .map_err(|e| {
                Error::LocalGit(format!(
                    "failed to open git repo at '{}': {e}",
                    self.root.display()
                ))
            })
    }

    /// Root working directory of the local checkout.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Name of the paired Git remote (e.g. `"origin"`).
    pub fn remote_name(&self) -> &str {
        &self.remote_name
    }

    /// URL of the paired Git remote, without credentials in it.
    pub fn remote_url(&self) -> &str {
        &self.remote_url
    }

    /// Access the paired remote forge [`Repository`].
    pub fn remote(&self) -> &Repository {
        &self.remote
    }

    /// Current checked-out local branch name, or `None` if `HEAD` is detached.
    pub fn current_branch(&self) -> Result<Option<String>> {
        let repo = self.open_gix()?;
        let name = repo
            .head_name()
            .map_err(|e| Error::LocalGit(format!("failed to read HEAD: {e}")))?;
        Ok(name.map(|n| n.shorten().to_str_lossy().into_owned()))
    }

    /// Current `HEAD` commit SHA, or `None` for an unborn repository with no commits.
    pub fn head_sha(&self) -> Result<Option<String>> {
        let repo = self.open_gix()?;
        match repo.head_id() {
            Ok(id) => Ok(Some(id.to_string())),
            Err(_) => Ok(None),
        }
    }

    /// List local branch names (`refs/heads/*`).
    pub fn local_branches(&self) -> Result<Vec<String>> {
        let repo = self.open_gix()?;
        let refs = repo
            .references()
            .map_err(|e| Error::LocalGit(format!("failed to read references: {e}")))?;
        let iter = refs
            .local_branches()
            .map_err(|e| Error::LocalGit(format!("failed to list local branches: {e}")))?;
        let mut out = Vec::new();
        for r in iter.flatten() {
            out.push(r.name().shorten().to_str_lossy().into_owned());
        }
        out.sort();
        Ok(out)
    }

    /// List local tag names (`refs/tags/*`).
    pub fn local_tags(&self) -> Result<Vec<String>> {
        let repo = self.open_gix()?;
        let refs = repo
            .references()
            .map_err(|e| Error::LocalGit(format!("failed to read references: {e}")))?;
        let iter = refs
            .tags()
            .map_err(|e| Error::LocalGit(format!("failed to list local tags: {e}")))?;
        let mut out = Vec::new();
        for r in iter.flatten() {
            out.push(r.name().shorten().to_str_lossy().into_owned());
        }
        out.sort();
        Ok(out)
    }

    /// Return whether the working tree or index has uncommitted changes.
    pub fn is_dirty(&self) -> Result<bool> {
        Ok(!self.collect_changes()?.is_empty())
    }

    /// Inspect local working-tree status combined with paired remote metadata.
    pub fn status(&self) -> Result<WorkspaceStatus> {
        let branch = self.current_branch()?;
        let head_sha = self.head_sha()?;
        let changes = self.collect_changes()?;
        let dirty = !changes.is_empty();
        Ok(WorkspaceStatus {
            root: self.root.display().to_string(),
            branch,
            head_sha,
            dirty,
            changes,
            remote_name: self.remote_name.clone(),
            remote_url: self.remote_url.clone(),
            forge: self.remote.forge(),
            owner: self.remote.owner().to_string(),
            name: self.remote.name().to_string(),
        })
    }

    fn collect_changes(&self) -> Result<Vec<WorkspaceChange>> {
        self.collect_changes_with_sources()
            .map(|(changes, _)| changes)
    }

    fn collect_changes_with_sources(&self) -> Result<(Vec<WorkspaceChange>, BTreeSet<String>)> {
        let repo = self.open_gix()?;
        let iter = repo
            .status(gix::progress::Discard)
            .map_err(|e| Error::LocalGit(format!("failed to initialize status: {e}")))?
            .untracked_files(gix::status::UntrackedFiles::Files)
            .into_iter(Vec::<BString>::new())
            .map_err(|e| Error::LocalGit(format!("failed to compute git status: {e}")))?;

        let mut changes = Vec::new();
        let mut rename_sources = BTreeSet::new();
        for item in iter {
            let item =
                item.map_err(|e| Error::LocalGit(format!("status iteration failed: {e}")))?;
            match item {
                gix::status::Item::TreeIndex(change) => {
                    let (path, kind) = match change {
                        gix::diff::index::Change::Addition { location, .. } => (
                            location.to_str_lossy().into_owned(),
                            WorkspaceChangeKind::Added,
                        ),
                        gix::diff::index::Change::Deletion { location, .. } => (
                            location.to_str_lossy().into_owned(),
                            WorkspaceChangeKind::Deleted,
                        ),
                        gix::diff::index::Change::Modification { location, .. } => (
                            location.to_str_lossy().into_owned(),
                            WorkspaceChangeKind::Modified,
                        ),
                        gix::diff::index::Change::Rewrite {
                            source_location,
                            location,
                            ..
                        } => {
                            rename_sources.insert(source_location.to_str_lossy().into_owned());
                            (
                                location.to_str_lossy().into_owned(),
                                WorkspaceChangeKind::Renamed,
                            )
                        }
                    };
                    changes.push(WorkspaceChange {
                        path,
                        kind,
                        staged: true,
                    });
                }
                gix::status::Item::IndexWorktree(iw) => match iw {
                    index_worktree::Item::Modification {
                        rela_path, status, ..
                    } => {
                        let kind = match status {
                            gix::status::plumbing::index_as_worktree::EntryStatus::Change(
                                gix::status::plumbing::index_as_worktree::Change::Removed,
                            ) => WorkspaceChangeKind::Deleted,
                            _ => WorkspaceChangeKind::Modified,
                        };
                        changes.push(WorkspaceChange {
                            path: rela_path.to_str_lossy().into_owned(),
                            kind,
                            staged: false,
                        });
                    }
                    index_worktree::Item::DirectoryContents { entry, .. } => {
                        if entry.status == gix::dir::entry::Status::Untracked {
                            changes.push(WorkspaceChange {
                                path: entry.rela_path.to_str_lossy().into_owned(),
                                kind: WorkspaceChangeKind::Untracked,
                                staged: false,
                            });
                        }
                    }
                    index_worktree::Item::Rewrite {
                        source,
                        dirwalk_entry,
                        ..
                    } => {
                        rename_sources.insert(source.rela_path().to_str_lossy().into_owned());
                        changes.push(WorkspaceChange {
                            path: dirwalk_entry.rela_path.to_str_lossy().into_owned(),
                            kind: WorkspaceChangeKind::Renamed,
                            staged: false,
                        });
                    }
                },
            }
        }

        changes.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| b.staged.cmp(&a.staged)));
        Ok((changes, rename_sources))
    }

    /// Compute a unified diff in pure Rust using `gix` / `imara-diff`.
    ///
    /// - When `base_ref` is `None`, diffs `HEAD` against the current working tree (covering staged
    ///   and unstaged changes, plus untracked files if `include_untracked` is `true`).
    /// - When `base_ref` is `Some(spec)` (e.g. `"main"` or a commit SHA), diffs `base_ref` against
    ///   `HEAD`.
    pub fn local_diff(&self, base_ref: Option<&str>, include_untracked: bool) -> Result<String> {
        let repo = self.open_gix()?;
        let head_tree = repo.head_tree().ok();

        if let Some(spec) = base_ref {
            let base_id = repo
                .rev_parse_single(spec)
                .map_err(|e| Error::LocalGit(format!("failed to resolve ref '{spec}': {e}")))?;
            let base_tree = base_id
                .object()
                .map_err(|e| Error::LocalGit(format!("failed to load '{spec}': {e}")))?
                .peel_to_tree()
                .map_err(|e| Error::LocalGit(format!("'{spec}' is not a commit/tree: {e}")))?;

            let mut out = String::new();
            diff_trees_by_oid(
                &repo,
                "",
                Some(base_tree.id),
                head_tree.as_ref().map(|t| t.id),
                &mut out,
            )?;
            return Ok(out);
        }

        // HEAD vs working tree
        let (changes, rename_sources) = self.collect_changes_with_sources()?;
        let mut paths = rename_sources;
        for ch in changes {
            if ch.kind == WorkspaceChangeKind::Untracked && !include_untracked {
                continue;
            }
            paths.insert(ch.path);
        }

        let (executable_bit, symlinks) = repo
            .filesystem_options()
            .map(|fs| (fs.executable_bit, fs.symlink))
            .unwrap_or((cfg!(unix), cfg!(unix)));
        let mut out = String::new();
        let mut conversion = None;
        for path in paths {
            let old_file = match head_tree {
                Some(ref tree) => read_file_at_path(tree, &path)?,
                None => None,
            };
            let mut new_file = read_worktree_file(&self.root.join(&path))?;
            if let Some(new) = new_file.as_mut().filter(|f| f.mode != FileMode::Symlink) {
                let conversion = conversion.get_or_insert_with(|| Conversion::of(&repo));
                new.bytes = conversion.of_commit(&path, std::mem::take(&mut new.bytes));
            }
            // What the file system cannot store is as in `HEAD` (`core.fileMode`, `core.symlinks`).
            if let Some(new) = new_file.as_mut().filter(|f| f.mode != FileMode::Symlink) {
                match old_file.as_ref().map_or(FileMode::Regular, |f| f.mode) {
                    FileMode::Symlink if !symlinks => new.mode = FileMode::Symlink,
                    FileMode::Executable if !executable_bit => new.mode = FileMode::Executable,
                    _ if !executable_bit => new.mode = FileMode::Regular,
                    _ => {}
                }
            }
            if old_file == new_file {
                continue;
            }
            append_file_diff(&mut out, &path, old_file.as_ref(), new_file.as_ref())?;
        }
        Ok(out)
    }

    /// Find the open pull / merge request on the remote forge matching the current local branch.
    pub async fn current_pr(&self) -> Result<Option<PullRequest>> {
        let branch = self
            .current_branch()?
            .ok_or_else(|| Error::LocalGit("HEAD is detached; cannot match a branch PR".into()))?;
        let prs = self
            .remote
            .list_pull_requests(&ListPullRequestsOpts {
                state: PullRequestStateFilter::Open,
                head_branch: Some(branch.clone()),
                limit: None,
            })
            .await?;
        // GitLab and Gitea also list pull requests from forks whose branch has the same name. One of
        // those is ours only if its head is checked out here, which then also beats our own branch.
        let head_sha = self.head_sha()?;
        let checked_out = |pr: &PullRequest| pr.head_sha.is_some() && pr.head_sha == head_sha;
        Ok(prs
            .into_iter()
            .filter(|pr| pr.source_branch == branch)
            .filter(|pr| pr.from_fork != Some(true) || checked_out(pr))
            .min_by_key(|pr| (!checked_out(pr), pr.from_fork == Some(true))))
    }

    /// Fetch the remote CI / commit status checks for the local `HEAD` commit.
    pub async fn current_status(&self) -> Result<CommitStatus> {
        let sha = self
            .head_sha()?
            .ok_or_else(|| Error::LocalGit("repository has no commits yet".into()))?;
        self.remote.get_commit_status(&sha).await
    }

    /// Open a pull / merge request on the remote forge from the current local branch.
    ///
    /// If `req.base_branch` is `None`, defaults to the remote repository's `default_branch`.
    pub async fn create_pr_from_current_branch(
        &self,
        req: &CreatePrFromCurrentBranch,
    ) -> Result<PullRequest> {
        let head_branch = self.current_branch()?.ok_or_else(|| {
            Error::LocalGit("HEAD is detached; cannot create PR from current branch".into())
        })?;
        let base_branch = match req.base_branch {
            Some(ref b) => b.clone(),
            None => self.remote.get_info().await?.default_branch,
        };
        if head_branch == base_branch {
            return Err(Error::Validation(format!(
                "current branch '{head_branch}' is the same as base branch '{base_branch}'"
            )));
        }
        self.remote
            .create_pull_request(&CreatePullRequest {
                title: req.title.clone(),
                body: req.body.clone(),
                head_branch,
                base_branch,
                draft: req.draft,
            })
            .await
    }

    /// Compute the local working-tree unified diff and open a remote pull / merge request from it
    /// (without requiring a local commit or push).
    #[cfg(feature = "diff")]
    pub async fn create_pr_from_local_diff(
        &self,
        req: &CreatePrFromLocalDiff,
    ) -> Result<PullRequest> {
        let diff = self.local_diff(None, req.include_untracked)?;
        if diff.trim().is_empty() {
            return Err(Error::Diff(
                "no local changes found to create a pull request from".into(),
            ));
        }
        let base_branch = match req.base_branch {
            Some(ref b) => b.clone(),
            None => self.remote.get_info().await?.default_branch,
        };
        self.remote
            .create_pull_request_from_diff(&CreatePullRequestFromDiff {
                title: req.title.clone(),
                body: req.body.clone(),
                base_branch,
                diff,
                head_branch: req.head_branch.clone(),
                draft: req.draft,
            })
            .await
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileMode {
    Regular,
    Executable,
    Symlink,
}

impl FileMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Regular => "100644",
            Self::Executable => "100755",
            Self::Symlink => "120000",
        }
    }

    fn from_entry_kind(kind: gix::objs::tree::EntryKind) -> Option<Self> {
        use gix::objs::tree::EntryKind;
        match kind {
            EntryKind::Blob => Some(Self::Regular),
            EntryKind::BlobExecutable => Some(Self::Executable),
            EntryKind::Link => Some(Self::Symlink),
            EntryKind::Tree | EntryKind::Commit => None,
        }
    }
}

/// Git's rules for files in the working tree: line endings, encodings and `ident` (`core.autocrlf`,
/// `.gitattributes`).
struct Conversion<'repo> {
    repo: &'repo gix::Repository,
    /// `None` when the rules cannot be read.
    rules: Option<ConversionRules>,
}

struct ConversionRules {
    pipeline: gix::filter::plumbing::Pipeline,
    attributes: gix::worktree::Stack,
    index: gix::worktree::IndexPersistedOrInMemory,
}

impl<'repo> Conversion<'repo> {
    fn of(repo: &'repo gix::Repository) -> Self {
        let rules = || -> gix::Result<ConversionRules> {
            let mut options = gix::filter::Pipeline::options(repo)?;
            // Only what Git does itself. A driver is another program, and may store the content
            // elsewhere (LFS).
            options.drivers.clear();
            options.crlf_roundtrip_check =
                gix::filter::plumbing::pipeline::CrlfRoundTripCheck::Skip;
            let (pipeline, index) = repo.filter_pipeline(None)?;
            let (_, attributes) = pipeline.into_parts();
            let context = Default::default();
            Ok(ConversionRules {
                pipeline: gix::filter::plumbing::Pipeline::new(
                    context,
                    repo.object_hash(),
                    options,
                ),
                attributes,
                index,
            })
        };
        Self {
            repo,
            rules: rules().ok(),
        }
    }

    /// The content that Git would commit for the file with these `bytes`.
    fn of_commit(&mut self, path: &str, bytes: Vec<u8>) -> Vec<u8> {
        use gix::filter::plumbing::pipeline::convert::ToGitOutcome;
        use gix::objs::Find as _;

        let (repo, Some(rules)) = (self.repo, &mut self.rules) else {
            return bytes;
        };
        let Ok(attributes) = rules
            .attributes
            .at_path(Path::new(path), None, &repo.objects)
        else {
            return bytes;
        };
        let index = &rules.index;
        let converted = rules.pipeline.convert_to_git(
            bytes.as_slice(),
            Path::new(path),
            &mut |_, found| {
                attributes.matching_attributes(found);
            },
            &mut |blob| {
                let Some(entry) = index.entry_by_path(path.into()) else {
                    return Ok(None);
                };
                let found = repo.objects.try_find(&entry.id, blob)?;
                Ok(found.map(|_| ()))
            },
        );
        match converted {
            Ok(ToGitOutcome::Buffer(converted)) => converted.to_vec(),
            _ => bytes,
        }
    }
}

#[derive(PartialEq, Eq)]
struct FileBlob {
    mode: FileMode,
    bytes: Vec<u8>,
}

fn read_file_at_path(tree: &gix::Tree<'_>, path: &str) -> Result<Option<FileBlob>> {
    let Some(entry) = tree
        .lookup_entry_by_path(path)
        .map_err(|e| Error::LocalGit(format!("tree lookup failed for '{path}': {e}")))?
    else {
        return Ok(None);
    };
    let Some(mode) = FileMode::from_entry_kind(entry.mode().kind()) else {
        return Ok(None);
    };
    let obj = entry
        .object()
        .map_err(|e| Error::LocalGit(format!("failed to read blob for '{path}': {e}")))?;
    Ok(Some(FileBlob {
        mode,
        bytes: obj.data.to_vec(),
    }))
}

fn read_worktree_file(path: &Path) -> Result<Option<FileBlob>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        // `NotADirectory`: a file has replaced the directory.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = std::fs::read_link(path)?;
        #[cfg(unix)]
        let bytes = {
            use std::os::unix::ffi::OsStrExt;
            target.as_os_str().as_bytes().to_vec()
        };
        #[cfg(not(unix))]
        let bytes = target.to_string_lossy().into_owned().into_bytes();
        return Ok(Some(FileBlob {
            mode: FileMode::Symlink,
            bytes,
        }));
    }
    if ft.is_file() {
        let bytes = std::fs::read(path)?;
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o100 != 0 {
                FileMode::Executable
            } else {
                FileMode::Regular
            }
        };
        #[cfg(not(unix))]
        let mode = FileMode::Regular;
        return Ok(Some(FileBlob { mode, bytes }));
    }
    Ok(None)
}

fn read_blob_by_oid(repo: &gix::Repository, oid: gix::ObjectId, path: &str) -> Result<Vec<u8>> {
    let blob = repo
        .find_blob(oid)
        .map_err(|e| Error::LocalGit(format!("failed to read blob '{path}': {e}")))?;
    Ok(blob.data.to_vec())
}

/// Compare two Git trees in lockstep by `ObjectId`, skipping identical subtrees and blobs without
/// ever loading unchanged file contents into memory.
fn diff_trees_by_oid(
    repo: &gix::Repository,
    prefix: &str,
    old_tree_id: Option<gix::ObjectId>,
    new_tree_id: Option<gix::ObjectId>,
    out: &mut String,
) -> Result<()> {
    use gix::objs::tree::EntryKind;

    if old_tree_id == new_tree_id {
        return Ok(());
    }

    let read_entries =
        |tree_id: Option<gix::ObjectId>| -> Result<BTreeMap<String, (EntryKind, gix::ObjectId)>> {
            let mut map = BTreeMap::new();
            let Some(id) = tree_id else {
                return Ok(map);
            };
            let tree = repo
                .find_tree(id)
                .map_err(|e| Error::LocalGit(format!("failed to read tree {id}: {e}")))?;
            for entry_res in tree.iter() {
                let entry = entry_res
                    .map_err(|e| Error::LocalGit(format!("tree iteration failed: {e}")))?;
                let name = entry.filename().to_str_lossy().into_owned();
                map.insert(name, (entry.mode().kind(), entry.oid().to_owned()));
            }
            Ok(map)
        };

    let old_entries = read_entries(old_tree_id)?;
    let new_entries = read_entries(new_tree_id)?;
    let all_names: BTreeSet<&str> = old_entries
        .keys()
        .chain(new_entries.keys())
        .map(String::as_str)
        .collect();

    for name in all_names {
        let old_e = old_entries.get(name).copied();
        let new_e = new_entries.get(name).copied();
        if old_e == new_e {
            continue;
        }

        let full_path = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };

        let old_subtree = old_e.and_then(|(k, id)| (k == EntryKind::Tree).then_some(id));
        let new_subtree = new_e.and_then(|(k, id)| (k == EntryKind::Tree).then_some(id));
        let old_file = old_e.and_then(|(k, id)| FileMode::from_entry_kind(k).map(|m| (m, id)));
        let new_file = new_e.and_then(|(k, id)| FileMode::from_entry_kind(k).map(|m| (m, id)));

        if old_subtree.is_some() || new_subtree.is_some() {
            if let Some((mode, oid)) = old_file {
                let bytes = read_blob_by_oid(repo, oid, &full_path)?;
                append_file_diff(out, &full_path, Some(&FileBlob { mode, bytes }), None)?;
            }
            if let Some((mode, oid)) = new_file {
                let bytes = read_blob_by_oid(repo, oid, &full_path)?;
                append_file_diff(out, &full_path, None, Some(&FileBlob { mode, bytes }))?;
            }
            diff_trees_by_oid(repo, &full_path, old_subtree, new_subtree, out)?;
        } else if old_file != new_file {
            let old_blob = match old_file {
                Some((mode, oid)) => Some(FileBlob {
                    mode,
                    bytes: read_blob_by_oid(repo, oid, &full_path)?,
                }),
                None => None,
            };
            let new_blob = match new_file {
                Some((mode, oid)) => Some(FileBlob {
                    mode,
                    bytes: read_blob_by_oid(repo, oid, &full_path)?,
                }),
                None => None,
            };
            append_file_diff(out, &full_path, old_blob.as_ref(), new_blob.as_ref())?;
        }
    }
    Ok(())
}

fn write_diff_header(
    out: &mut String,
    path: &str,
    old_file: Option<&FileBlob>,
    new_file: Option<&FileBlob>,
) {
    out.push_str(&format!("diff --git a/{path} b/{path}\n"));
    match (old_file, new_file) {
        (None, Some(new)) => out.push_str(&format!("new file mode {}\n", new.mode.as_str())),
        (Some(old), None) => out.push_str(&format!("deleted file mode {}\n", old.mode.as_str())),
        (Some(old), Some(new)) if old.mode != new.mode => {
            out.push_str(&format!("old mode {}\n", old.mode.as_str()));
            out.push_str(&format!("new mode {}\n", new.mode.as_str()));
        }
        _ => {}
    }
}

fn append_file_diff(
    out: &mut String,
    path: &str,
    old_file: Option<&FileBlob>,
    new_file: Option<&FileBlob>,
) -> Result<()> {
    if old_file == new_file {
        return Ok(());
    }

    // Typechange between symlink and regular/executable file: Git emits delete + create.
    if let (Some(old), Some(new)) = (old_file, new_file)
        && (old.mode == FileMode::Symlink) != (new.mode == FileMode::Symlink)
    {
        append_file_diff(out, path, Some(old), None)?;
        append_file_diff(out, path, None, Some(new))?;
        return Ok(());
    }

    let old_bytes = old_file.map(|f| f.bytes.as_slice());
    let new_bytes = new_file.map(|f| f.bytes.as_slice());
    let old_header = if old_file.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".to_string()
    };
    let new_header = if new_file.is_some() {
        format!("b/{path}")
    } else {
        "/dev/null".to_string()
    };

    // Binary files: emit a Git binary summary line rather than silently dropping them.
    if old_bytes.is_some_and(|b| b.contains(&0)) || new_bytes.is_some_and(|b| b.contains(&0)) {
        write_diff_header(out, path, old_file, new_file);
        out.push_str(&format!(
            "Binary files {old_header} and {new_header} differ\n"
        ));
        return Ok(());
    }

    // Mode-only change without content changes.
    if let (Some(old), Some(new)) = (old_file, new_file)
        && old.bytes == new.bytes
    {
        write_diff_header(out, path, old_file, new_file);
        return Ok(());
    }

    // Empty added or deleted files have no `---`/`+++` or hunks, only the mode header.
    if (old_file.is_none() && new_bytes == Some(b"".as_slice()))
        || (new_file.is_none() && old_bytes == Some(b"".as_slice()))
    {
        write_diff_header(out, path, old_file, new_file);
        return Ok(());
    }

    let old_text = match old_bytes {
        Some(b) => std::str::from_utf8(b)
            .map_err(|e| Error::Diff(format!("non-UTF-8 file '{path}': {e}")))?,
        None => "",
    };
    let new_text = match new_bytes {
        Some(b) => std::str::from_utf8(b)
            .map_err(|e| Error::Diff(format!("non-UTF-8 file '{path}': {e}")))?,
        None => "",
    };

    let input = InternedInput::new(old_text, new_text);
    let diff = diff_with_slider_heuristics(Algorithm::Histogram, &input);
    let printer = UnifiedDiff::new(
        &diff,
        &input,
        ConsumeBinaryHunk::new(String::new(), "\n"),
        ContextSize::default(),
    );
    let mut hunks = printer
        .consume()
        .map_err(|e| Error::Diff(format!("diff rendering failed for '{path}': {e}")))?;
    if hunks.is_empty() {
        return Ok(());
    }
    // The range of an empty side starts at 0, as in Git's diffs, where the printer writes 1. There is
    // only one hunk then, so its header is the first match.
    if old_text.is_empty() {
        hunks = hunks.replacen("@@ -1,0 ", "@@ -0,0 ", 1);
    }
    if new_text.is_empty() {
        hunks = hunks.replacen(" +1,0 @@", " +0,0 @@", 1);
    }
    let hunks = mark_missing_newlines(&hunks, old_text, new_text);

    write_diff_header(out, path, old_file, new_file);
    if let (Some(old), Some(new)) = (old_file, new_file)
        && new.mode == FileMode::Symlink
    {
        // The only line that says that this is a link.
        let id = |bytes| {
            gix::objs::compute_hash(gix::hash::Kind::Sha1, gix::objs::Kind::Blob, bytes)
                .map_err(|e| Error::LocalGit(format!("failed to hash '{path}': {e}")))
        };
        out.push_str(&format!(
            "index {}..{} 120000\n",
            id(&old.bytes)?,
            id(&new.bytes)?
        ));
    }
    out.push_str(&format!("--- {old_header}\n"));
    out.push_str(&format!("+++ {new_header}\n"));
    out.push_str(&hunks);
    if !hunks.ends_with('\n') {
        out.push('\n');
    }
    Ok(())
}

/// Mark the last lines of both texts, where they have no newline and are in the `hunks`, like Git.
fn mark_missing_newlines(hunks: &str, old: &str, new: &str) -> String {
    const MARK: &str = "\\ No newline at end of file\n";
    // Number of the last line, when it has no newline.
    let unfinished = |text: &str| {
        let lines = text.split_inclusive('\n').count();
        (!text.is_empty() && !text.ends_with('\n')).then_some(lines)
    };
    let (old_last, new_last) = (unfinished(old), unfinished(new));
    if old_last.is_none() && new_last.is_none() {
        return hunks.to_string();
    }
    let start = |range: &str| range[1..].split(',').next().and_then(|n| n.parse().ok());
    let mut marked = String::with_capacity(hunks.len() + 2 * MARK.len());
    // Number of the next line of each side.
    let (mut old_line, mut new_line) = (0, 0);
    for line in hunks.split_inclusive('\n') {
        marked.push_str(line);
        if line.starts_with("@@ ") {
            let mut ranges = line
                .split(' ')
                .skip(1)
                .map(|range| start(range).unwrap_or(0));
            old_line = ranges.next().unwrap_or(0);
            new_line = ranges.next().unwrap_or(0);
            continue;
        }
        let (in_old, in_new) = (!line.starts_with('+'), !line.starts_with('-'));
        if (in_old && old_last == Some(old_line)) || (in_new && new_last == Some(new_line)) {
            marked.push_str(MARK);
        }
        old_line += usize::from(in_old);
        new_line += usize::from(in_new);
    }
    marked
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .output()
            .expect("git command failed to spawn");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_sample_repo(dir: &Path) {
        git(dir, &["init", "-b", "main"]);
        git(
            dir,
            &["remote", "add", "origin", "https://github.com/o/r.git"],
        );
        std::fs::write(dir.join("hello.txt"), "line1\nline2\nline3\n").unwrap();
        git(dir, &["add", "hello.txt"]);
        git(dir, &["commit", "-m", "initial"]);
    }

    #[cfg(feature = "github")]
    #[test]
    fn status_has_no_credentials_of_the_remote_url() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        let url = "https://me:s3cret@github.com/o/r.git";
        git(dir.path(), &["remote", "set-url", "origin", url]);
        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        assert_eq!(ws.remote_url(), "https://github.com/o/r.git");
        let status = serde_json::to_string(&ws.status().unwrap()).unwrap();
        assert!(!status.contains("s3cret"), "{status}");
        assert!(status.contains("https://github.com/o/r.git"), "{status}");
    }

    #[cfg(feature = "github")]
    #[test]
    fn inspects_branch_status_and_generates_applicable_unified_diff() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());

        // Modify tracked file and create an untracked file
        std::fs::write(dir.path().join("hello.txt"), "line1\nline2-edited\nline3\n").unwrap();
        std::fs::write(dir.path().join("extra.txt"), "new-file\n").unwrap();

        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        assert_eq!(ws.current_branch().unwrap().as_deref(), Some("main"));
        assert!(ws.head_sha().unwrap().is_some());
        assert!(ws.is_dirty().unwrap());
        assert_eq!(ws.local_branches().unwrap(), vec!["main"]);

        let status = ws.status().unwrap();
        assert_eq!(status.remote_name, "origin");
        assert!(status.dirty);
        assert!(
            status
                .changes
                .iter()
                .any(|c| c.path == "hello.txt" && c.kind == WorkspaceChangeKind::Modified)
        );
        assert!(
            status
                .changes
                .iter()
                .any(|c| c.path == "extra.txt" && c.kind == WorkspaceChangeKind::Untracked)
        );

        // Diff without untracked files
        let diff = ws.local_diff(None, false).unwrap();
        assert!(diff.contains("--- a/hello.txt"));
        assert!(diff.contains("-line2"));
        assert!(diff.contains("+line2-edited"));
        assert!(!diff.contains("extra.txt"));

        // Verify our own diff parser & applier round-trips the generated diff cleanly!
        #[cfg(feature = "diff")]
        {
            let patches = crate::diff::parse_unified_diff(&diff).unwrap();
            assert_eq!(patches.len(), 1);
            let applied =
                crate::diff::apply_hunks("line1\nline2\nline3\n", &patches[0].hunks).unwrap();
            assert_eq!(applied, "line1\nline2-edited\nline3\n");
        }

        // Diff including untracked files
        let diff_with_untracked = ws.local_diff(None, true).unwrap();
        assert!(diff_with_untracked.contains("+++ b/extra.txt"));
        assert!(diff_with_untracked.contains("+new-file"));
    }

    #[cfg(all(feature = "github", feature = "diff"))]
    #[test]
    fn local_diff_of_added_renamed_and_emptied_files_can_be_applied() {
        use crate::diff::{FileChangeKind, apply_hunks, parse_unified_diff};

        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        let before = BTreeMap::from([
            ("blank.txt", ""),
            ("moved-from.txt", "m1\nm2\nm3\n"),
            ("wiped.txt", "w1\nw2\n"),
        ]);
        for (name, text) in &before {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-m", "more files"]);

        git(dir.path(), &["mv", "moved-from.txt", "moved-to.txt"]);
        std::fs::write(dir.path().join("staged.txt"), "s1\ns2\n").unwrap();
        git(dir.path(), &["add", "staged.txt"]);
        std::fs::write(dir.path().join("untracked.txt"), "u1\n").unwrap();
        std::fs::write(dir.path().join("blank.txt"), "b1\nb2\n").unwrap();
        std::fs::write(dir.path().join("wiped.txt"), "").unwrap();

        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        let diff = ws.local_diff(None, true).unwrap();
        let headers: Vec<&str> = diff.lines().filter(|l| l.starts_with("@@")).collect();
        assert_eq!(
            headers,
            [
                "@@ -0,0 +1,2 @@", // blank.txt
                "@@ -1,3 +0,0 @@", // moved-from.txt
                "@@ -0,0 +1,3 @@", // moved-to.txt
                "@@ -0,0 +1,2 @@", // staged.txt
                "@@ -0,0 +1,1 @@", // untracked.txt
                "@@ -1,2 +0,0 @@", // wiped.txt
            ]
        );

        let applied: Vec<(String, FileChangeKind, String)> = parse_unified_diff(&diff)
            .unwrap()
            .into_iter()
            .map(|patch| {
                let old = before.get(patch.path.as_str()).copied().unwrap_or_default();
                let new = apply_hunks(old, &patch.hunks).unwrap();
                (patch.path, patch.kind, new)
            })
            .collect();
        let expected = [
            ("blank.txt", FileChangeKind::Modified, "b1\nb2\n"),
            ("moved-from.txt", FileChangeKind::Deleted, ""),
            ("moved-to.txt", FileChangeKind::Added, "m1\nm2\nm3\n"),
            ("staged.txt", FileChangeKind::Added, "s1\ns2\n"),
            ("untracked.txt", FileChangeKind::Added, "u1\n"),
            ("wiped.txt", FileChangeKind::Modified, ""),
        ]
        .map(|(path, kind, text)| (path.to_string(), kind, text.to_string()));
        assert_eq!(applied, expected);
    }

    #[cfg(feature = "gitea")]
    #[tokio::test]
    async fn current_pr_skips_forks_with_the_same_branch_name() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        let pr = |number: u64, sha: &str, repo: &str| {
            serde_json::json!({
                "number": number,
                "title": "PR",
                "state": "open",
                "head": {"ref": "main", "sha": sha, "repo": {"full_name": repo}},
                "base": {"ref": "dev", "repo": {"full_name": "o/r"}}
            })
        };
        let head = {
            let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
            ws.head_sha().unwrap().unwrap()
        };
        for (listed, expected) in [
            (vec![pr(1, "other", "fork/r")], None),
            (vec![pr(1, "other", "fork/r"), pr(2, "any", "o/r")], Some(2)),
            // The fork's branch itself is checked out here.
            (vec![pr(1, &head, "fork/r")], Some(1)),
            (vec![pr(2, "any", "o/r"), pr(1, &head, "fork/r")], Some(1)),
            (vec![pr(1, &head, "fork/r"), pr(2, &head, "o/r")], Some(2)),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/repos/o/r/pulls"))
                .respond_with(ResponseTemplate::new(200).set_body_json(listed))
                .mount(&server)
                .await;
            let ws = open_workspace(
                dir.path(),
                None,
                ClientOptions::default()
                    .with_forge(crate::ForgeKind::Gitea)
                    .with_base_url(server.uri())
                    .with_token("tok"),
            )
            .unwrap();
            let found = ws.current_pr().await.unwrap().map(|pr| pr.number);
            assert_eq!(found, expected);
        }
    }

    #[cfg(all(feature = "github", feature = "diff"))]
    #[tokio::test]
    async fn current_pr_and_create_pr_from_local_diff_against_mock() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        git(dir.path(), &["checkout", "-b", "feat/ws"]);
        std::fs::write(dir.path().join("hello.txt"), "line1\nline2-ws\nline3\n").unwrap();

        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {
                    "number": 11,
                    "title": "Existing feature PR",
                    "state": "open",
                    "head": {"ref": "feat/ws"},
                    "base": {"ref": "main"}
                }
            ])))
            .mount(&server)
            .await;

        let ws = open_workspace(
            dir.path(),
            None,
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("tok"),
        )
        .unwrap();

        let pr = ws.current_pr().await.unwrap().unwrap();
        assert_eq!(pr.number, 11);
        assert_eq!(pr.source_branch, "feat/ws");

        // Now test create_pr_from_local_diff end-to-end
        Mock::given(method("GET"))
            .and(path("/repos/o/r"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "r",
                "full_name": "o/r",
                "owner": {"login": "o"},
                "default_branch": "main",
                "html_url": "https://github.com/o/r"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/branches/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "main",
                "commit": {"sha": "ba5eba5eba5eba5eba5eba5eba5eba5eba5eba5e", "commit": {"message": "init"}}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/repos/o/r/git/refs"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {"sha": "ba5eba5eba5eba5eba5eba5eba5eba5eba5eba5e"}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/contents/hello.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "path": "hello.txt",
                "sha": "fsha1",
                "size": 18,
                "content": "bGluZTEKbGluZTIKbGluZTMK"
            })))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/repos/o/r/contents/hello.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "commit": {"sha": "c2"}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "number": 12,
                "title": "From local diff",
                "state": "open",
                "head": {"ref": "feat/from-diff"},
                "base": {"ref": "main"}
            })))
            .mount(&server)
            .await;

        let created = ws
            .create_pr_from_local_diff(&CreatePrFromLocalDiff {
                title: "From local diff".into(),
                body: "Generated directly from working tree".into(),
                base_branch: None,
                head_branch: Some("feat/from-diff".into()),
                draft: false,
                include_untracked: false,
            })
            .await
            .unwrap();
        assert_eq!(created.number, 12);
        assert_eq!(created.source_branch, "feat/from-diff");
    }

    #[cfg(feature = "github")]
    #[test]
    fn local_diff_against_base_ref_handles_nested_subtrees() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        std::fs::create_dir_all(dir.path().join("unchanged/deep")).unwrap();
        std::fs::create_dir_all(dir.path().join("changed/sub")).unwrap();
        std::fs::write(dir.path().join("unchanged/deep/stay.txt"), "same\n").unwrap();
        std::fs::write(dir.path().join("changed/sub/edit.txt"), "before\n").unwrap();
        std::fs::write(dir.path().join("changed/remove.txt"), "bye\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-m", "add nested files"]);

        git(dir.path(), &["checkout", "-b", "feat/tree"]);
        std::fs::write(dir.path().join("changed/sub/edit.txt"), "after\n").unwrap();
        std::fs::remove_file(dir.path().join("changed/remove.txt")).unwrap();
        std::fs::write(dir.path().join("changed/new.txt"), "added\n").unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-m", "nested tree edits"]);

        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        let diff = ws.local_diff(Some("main"), false).unwrap();

        assert!(!diff.contains("unchanged/deep/stay.txt"));
        assert!(diff.contains("diff --git a/changed/sub/edit.txt b/changed/sub/edit.txt"));
        assert!(diff.contains("-before"));
        assert!(diff.contains("+after"));
        assert!(diff.contains("diff --git a/changed/remove.txt b/changed/remove.txt"));
        assert!(diff.contains("+++ /dev/null"));
        assert!(diff.contains("diff --git a/changed/new.txt b/changed/new.txt"));
        assert!(diff.contains("--- /dev/null"));
    }

    #[cfg(feature = "github")]
    #[test]
    fn local_diff_writes_file_modes_empty_files_symlinks_and_passes_git_apply() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        std::fs::write(dir.path().join("del.txt"), "bye\n").unwrap();
        std::fs::write(dir.path().join("del_empty.txt"), "").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("hello.txt", dir.path().join("old_link")).unwrap();
        }
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-m", "setup"]);

        // Make working tree changes: add regular file, add executable file, add empty file,
        // delete non-empty and empty files, update symlink target, add new symlink.
        std::fs::write(dir.path().join("new.txt"), "x\n").unwrap();
        std::fs::write(dir.path().join("new_empty.txt"), "").unwrap();
        std::fs::remove_file(dir.path().join("del.txt")).unwrap();
        std::fs::remove_file(dir.path().join("del_empty.txt")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let script = dir.path().join("run.sh");
            std::fs::write(&script, "#!/bin/sh\necho hi\n").unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

            std::fs::remove_file(dir.path().join("old_link")).unwrap();
            std::os::unix::fs::symlink("new.txt", dir.path().join("old_link")).unwrap();
            std::os::unix::fs::symlink("hello.txt", dir.path().join("new_link")).unwrap();
        }

        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        let diff = ws.local_diff(None, true).unwrap();

        assert!(
            diff.contains("diff --git a/new.txt b/new.txt\nnew file mode 100644\n"),
            "{diff}"
        );
        assert!(
            diff.contains("diff --git a/del.txt b/del.txt\ndeleted file mode 100644\n"),
            "{diff}"
        );
        assert!(
            diff.contains("diff --git a/new_empty.txt b/new_empty.txt\nnew file mode 100644\n"),
            "{diff}"
        );
        assert!(
            diff.contains("diff --git a/del_empty.txt b/del_empty.txt\ndeleted file mode 100644\n"),
            "{diff}"
        );
        #[cfg(unix)]
        {
            assert!(
                diff.contains("diff --git a/run.sh b/run.sh\nnew file mode 100755\n"),
                "{diff}"
            );
            assert!(
                diff.contains("diff --git a/new_link b/new_link\nnew file mode 120000\n"),
                "{diff}"
            );
            // Symlink diff must contain target path, not target file contents ("line1").
            assert!(diff.contains("-hello.txt\n"), "{diff}");
            assert!(diff.contains("+new.txt\n"), "{diff}");
            assert!(!diff.contains("+line1\n"), "{diff}");
        }

        // Apply the generated diff onto a clean checkout of HEAD using real `git apply`.
        let apply_dir = tempdir().unwrap();
        git(
            apply_dir.path(),
            &["clone", dir.path().to_str().unwrap(), "."],
        );
        let mut child = Command::new("git")
            .current_dir(apply_dir.path())
            .args(["apply", "--check"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(diff.as_bytes())
                .unwrap();
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "git apply --check failed: {}\n--- diff ---\n{diff}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(all(feature = "github", feature = "diff"))]
    #[tokio::test]
    async fn create_pr_from_local_diff_rejects_binary_file() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        std::fs::write(dir.path().join("hello.txt"), "line1\nline2-edited\nline3\n").unwrap();
        std::fs::write(dir.path().join("bin.dat"), b"\x00\x01\x02\xff").unwrap();

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": "r",
                "full_name": "o/r",
                "owner": {"login": "o"},
                "default_branch": "main",
                "html_url": "https://github.com/o/r"
            })))
            .mount(&server)
            .await;

        let ws = open_workspace(
            dir.path(),
            None,
            ClientOptions::default()
                .with_base_url(server.uri())
                .with_token("tok"),
        )
        .unwrap();

        let err = ws
            .create_pr_from_local_diff(&CreatePrFromLocalDiff {
                title: "With binary".into(),
                body: String::new(),
                base_branch: Some("main".into()),
                head_branch: Some("feat/bin".into()),
                draft: false,
                include_untracked: true,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::Diff(ref m) if m.contains("bin.dat")),
            "{err:?}"
        );
    }

    #[cfg(feature = "github")]
    #[test]
    fn local_diff_of_a_directory_that_became_a_file() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        std::fs::create_dir(dir.path().join("a")).unwrap();
        std::fs::write(dir.path().join("a/b"), "x\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-m", "setup"]);
        std::fs::remove_dir_all(dir.path().join("a")).unwrap();
        std::fs::write(dir.path().join("a"), "y\n").unwrap();

        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        let diff = ws.local_diff(None, true).unwrap();
        assert!(
            diff.contains("diff --git a/a/b b/a/b\ndeleted file mode 100644\n"),
            "{diff}"
        );
        assert!(
            diff.contains("diff --git a/a b/a\nnew file mode 100644\n"),
            "{diff}"
        );
    }

    #[cfg(all(feature = "github", unix))]
    #[test]
    fn local_diff_follows_core_file_mode_and_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        let set_mode = |name: &str, mode| {
            let permissions = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(dir.path().join(name), permissions).unwrap();
        };
        std::fs::write(dir.path().join("run.sh"), "x\n").unwrap();
        set_mode("run.sh", 0o755);
        std::os::unix::fs::symlink("hello.txt", dir.path().join("link")).unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-m", "setup"]);

        // As on a file system without executable bits and links.
        git(dir.path(), &["config", "core.fileMode", "false"]);
        git(dir.path(), &["config", "core.symlinks", "false"]);
        std::fs::write(dir.path().join("run.sh"), "y\n").unwrap();
        set_mode("run.sh", 0o644);
        std::fs::write(dir.path().join("hello.txt"), "z\n").unwrap();
        set_mode("hello.txt", 0o755);
        std::fs::write(dir.path().join("new.txt"), "n\n").unwrap();
        set_mode("new.txt", 0o755);
        std::fs::remove_file(dir.path().join("link")).unwrap();
        std::fs::write(dir.path().join("link"), "run.sh").unwrap();

        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        let diff = ws.local_diff(None, true).unwrap();
        assert!(!diff.contains("old mode"), "{diff}");
        assert!(diff.contains("new.txt\nnew file mode 100644\n"), "{diff}");
        assert!(diff.contains(" 120000\n--- a/link\n"), "{diff}");
    }

    #[cfg(all(feature = "github", feature = "diff", unix))]
    #[test]
    fn links_of_a_local_diff_are_refused_for_a_pull_request() {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        let link = dir.path().join("link");
        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        let refused = || {
            let diff = ws.local_diff(None, true).unwrap();
            let err = crate::diff::parse_unified_diff(&diff).unwrap_err();
            assert!(err.to_string().contains("'link'"), "{err}");
        };
        std::os::unix::fs::symlink("hello.txt", &link).unwrap();
        refused();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-m", "setup"]);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("other.txt", &link).unwrap();
        refused();
        std::fs::remove_file(&link).unwrap();
        let diff = ws.local_diff(None, true).unwrap();
        assert_eq!(crate::diff::parse_unified_diff(&diff).unwrap().len(), 1);
    }

    /// Commit `before`, write `after` and return the diff, after checking that Git makes the same
    /// files of it.
    #[cfg(all(feature = "github", feature = "diff"))]
    fn diff_that_git_applies(config: &[&str], files: &[(&str, &str, &str, &str)]) -> String {
        let dir = tempdir().unwrap();
        init_sample_repo(dir.path());
        // Not the settings of the machine.
        let defaults = ["core.autocrlf=false", "core.eol=lf"];
        for setting in defaults.iter().chain(config) {
            let (key, value) = setting.split_once('=').unwrap();
            git(dir.path(), &["config", key, value]);
        }
        for (name, before, ..) in files {
            std::fs::write(dir.path().join(name), before).unwrap();
        }
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-m", "before"]);
        for (name, _, after, _) in files {
            std::fs::write(dir.path().join(name), after).unwrap();
        }
        let ws = open_workspace(dir.path(), None, ClientOptions::default()).unwrap();
        let diff = ws.local_diff(None, false).unwrap();
        if !diff.is_empty() {
            git(dir.path(), &["reset", "--hard"]);
            let patch = dir.path().join(".git/x.patch");
            std::fs::write(&patch, &diff).unwrap();
            git(dir.path(), &["apply", "--cached", patch.to_str().unwrap()]);
        }
        for (name, _, _, committed) in files {
            let staged = Command::new("git")
                .current_dir(dir.path())
                .args(["show", &format!(":{name}")])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(staged.stdout).unwrap(), *committed);
        }
        diff
    }

    #[cfg(all(feature = "github", feature = "diff"))]
    #[test]
    fn local_diff_has_the_encoding_that_git_commits() {
        // Without a CR, too. The commits have UTF-8.
        let attributes = "*.txt text working-tree-encoding=UTF-16LE\n*.rs ident\n";
        let wide = |text: &str| text.chars().flat_map(|c| [c, '\0']).collect::<String>();
        let id = "$Id: 0123456789012345678901234567890123456789 $";
        let diff = diff_that_git_applies(
            &[],
            &[
                (".gitattributes", attributes, attributes, attributes),
                ("a.txt", &wide("a\n"), &wide("a\nb\n"), "a\nb\n"),
                (
                    "a.rs",
                    "// $Id$\na\n",
                    &format!("// {id}\nb\n"),
                    "// $Id$\nb\n",
                ),
            ],
        );
        assert!(!diff.contains(id), "{diff}");
    }

    #[cfg(all(feature = "github", feature = "diff"))]
    #[test]
    fn local_diff_marks_missing_final_newlines() {
        let long = "1\n2\n3\n4\n5\n6\n7\n8";
        let diff = diff_that_git_applies(
            &[],
            &[
                ("added", "a\nb", "a\nb\n", "a\nb\n"),
                ("removed", "a\nb\n", "a\nb", "a\nb"),
                ("context", "a\nb", "x\nb", "x\nb"),
                (
                    "far",
                    long,
                    &long.replace('1', "x"),
                    &long.replace('1', "x"),
                ),
                ("both", "a", "b", "b"),
                ("crlf", "a\r\nb\n", "a\r\nx\r\n", "a\r\nx\r\n"),
            ],
        );
        assert_eq!(diff.matches("\\ No newline at end of file\n").count(), 5);
    }

    #[cfg(all(feature = "github", feature = "diff"))]
    #[test]
    fn local_diff_has_the_line_endings_that_git_commits() {
        // The working tree has CRLF, the commits have LF.
        let diff = diff_that_git_applies(
            &["core.autocrlf=true", "core.safecrlf=false"],
            &[
                ("same", "a\nb\n", "a\r\nb\r\n", "a\nb\n"),
                ("edited", "a\nb\n", "a\r\nx\r\n", "a\nx\n"),
            ],
        );
        assert!(!diff.contains('\r'), "{diff}");
        assert!(!diff.contains("same"), "{diff}");

        let attributes = "*.txt text eol=lf\n*.bat -text\n";
        let diff = diff_that_git_applies(
            &[],
            &[
                (".gitattributes", attributes, attributes, attributes),
                ("a.txt", "a\n", "a\r\nb\r\n", "a\nb\n"),
                ("a.bat", "a\r\n", "a\r\nb\r\n", "a\r\nb\r\n"),
            ],
        );
        assert_eq!(diff.matches('\r').count(), 2, "{diff}");
    }
}
