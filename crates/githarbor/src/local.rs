use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::url::without_credentials;

/// Locate the `.git` directory (and common git dir for worktrees) starting from `path`.
fn find_git_config(start: &Path) -> Result<PathBuf> {
    let abs = if start.is_absolute() {
        start.to_path_buf()
    } else {
        fs::canonicalize(start).or_else(|_| std::env::current_dir().map(|cwd| cwd.join(start)))?
    };
    let canonical = if abs.is_file() {
        abs.parent().unwrap_or(&abs).to_path_buf()
    } else {
        abs
    };

    let mut current = canonical.as_path();
    loop {
        let dot_git = current.join(".git");
        if dot_git.is_dir() {
            let cfg = dot_git.join("config");
            if cfg.is_file() {
                return Ok(cfg);
            }
        } else if dot_git.is_file() {
            // Worktree or submodule: `.git` contains `gitdir: <path>`
            let content = fs::read_to_string(&dot_git)?;
            if let Some(gitdir_raw) = content
                .lines()
                .find_map(|l| l.trim().strip_prefix("gitdir:"))
            {
                let gitdir_path = PathBuf::from(gitdir_raw.trim());
                let resolved = if gitdir_path.is_absolute() {
                    gitdir_path
                } else {
                    current.join(gitdir_path)
                };

                // Worktrees point to `.git/worktrees/<name>`, whose `commondir` points to `../..`
                let commondir_file = resolved.join("commondir");
                if commondir_file.is_file() {
                    let rel = fs::read_to_string(&commondir_file)?;
                    let common = resolved.join(rel.trim());
                    let cfg = common.join("config");
                    if cfg.is_file() {
                        return Ok(cfg);
                    }
                }

                let cfg = resolved.join("config");
                if cfg.is_file() {
                    return Ok(cfg);
                }
            }
        } else if current.join("HEAD").is_file() && current.join("config").is_file() {
            // Bare repository
            return Ok(current.join("config"));
        }

        match current.parent() {
            Some(parent) => current = parent,
            None => {
                return Err(Error::LocalGit(format!(
                    "no git repository found at or above '{}'",
                    start.display()
                )));
            }
        }
    }
}

/// Strip an unquoted inline `#` or `;` comment from a git config line.
fn strip_git_comment(s: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            '#' | ';' if !in_quotes => return s[..idx].trim_end(),
            _ => {}
        }
    }
    s.trim_end()
}

/// Parse `[remote "<name>"]` URLs from a git config file's contents, without credentials in them.
fn parse_remotes(config_text: &str) -> BTreeMap<String, String> {
    let mut remotes = BTreeMap::new();
    let mut current_remote: Option<String> = None;

    for raw_line in config_text.lines() {
        let line = strip_git_comment(raw_line.trim());
        if line.is_empty() {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            let header = &line[1..line.len() - 1].trim();
            current_remote = parse_remote_header(header);
            continue;
        }

        if let Some(ref remote_name) = current_remote
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let cleaned = without_credentials(value.trim().trim_matches('"'));
            if !cleaned.is_empty() {
                remotes.entry(remote_name.clone()).or_insert(cleaned);
            }
        }
    }

    remotes
}

fn parse_remote_header(header: &str) -> Option<String> {
    if header.len() < 6 || !header[..6].eq_ignore_ascii_case("remote") {
        return None;
    }
    let rest = header[6..].trim();
    let inner = rest.strip_prefix('"')?.strip_suffix('"')?;
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

/// Resolve `(remote_name, remote_url)` from a local Git checkout.
///
/// If `remote` is `None`, prefers `"origin"` and falls back to the first configured remote.
/// Credentials in the URL are left out.
pub fn resolve_local_remote_with_name(
    path: impl AsRef<Path>,
    remote: Option<&str>,
) -> Result<(String, String)> {
    let cfg_path = find_git_config(path.as_ref())?;
    let text = fs::read_to_string(&cfg_path)?;
    let remotes = parse_remotes(&text);

    if let Some(name) = remote {
        return remotes
            .get(name)
            .cloned()
            .map(|url| (name.to_string(), url))
            .ok_or_else(|| {
                Error::LocalGit(format!(
                    "remote '{name}' not found in '{}'",
                    cfg_path.display()
                ))
            });
    }

    if let Some(origin) = remotes.get("origin") {
        return Ok(("origin".to_string(), origin.clone()));
    }

    remotes.into_iter().next().ok_or_else(|| {
        Error::LocalGit(format!(
            "no git remotes configured in '{}'",
            cfg_path.display()
        ))
    })
}

/// Resolve a remote URL from a local Git checkout (directory, nested subdirectory, worktree,
/// submodule, or bare repo).
///
/// If `remote` is `None`, prefers `"origin"` and falls back to the first configured remote.
/// Credentials in the URL are left out.
pub fn resolve_local_remote(path: impl AsRef<Path>, remote: Option<&str>) -> Result<String> {
    resolve_local_remote_with_name(path, remote).map(|(_, url)| url)
}

/// Heuristic: does `target` look like a local path rather than a remote URL?
pub fn looks_like_local_path(target: &str) -> bool {
    let t = target.trim();
    if t.contains("://") {
        return false;
    }
    // SCP-style SSH URL (`git@github.com:owner/repo.git`)
    if let Some((before, after)) = t.split_once(':')
        && before.contains('@')
        && !after.is_empty()
    {
        return false;
    }
    t == "."
        || t == ".."
        || t.starts_with("./")
        || t.starts_with("../")
        || t.starts_with('/')
        || Path::new(t).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn resolves_origin_and_named_remote_from_subdir() {
        let dir = tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        let sub_dir = dir.path().join("src/nested");
        fs::create_dir_all(&git_dir).unwrap();
        fs::create_dir_all(&sub_dir).unwrap();
        fs::write(
            git_dir.join("config"),
            r#"
[core]
    repositoryformatversion = 0
[remote "upstream"]
    url = https://github.com/upstream/repo.git
[remote "origin"]
    url = git@github.com:phil65/githarbor-rs.git
    fetch = +refs/heads/*:refs/remotes/origin/*
"#,
        )
        .unwrap();

        let default_url = resolve_local_remote(&sub_dir, None).unwrap();
        assert_eq!(default_url, "git@github.com:phil65/githarbor-rs.git");

        let upstream = resolve_local_remote(&sub_dir, Some("upstream")).unwrap();
        assert_eq!(upstream, "https://github.com/upstream/repo.git");

        assert!(resolve_local_remote(&sub_dir, Some("missing")).is_err());
    }

    #[test]
    fn resolves_worktree_gitfile_via_commondir() {
        let dir = tempdir().unwrap();
        let main_git = dir.path().join("main/.git");
        let wt_git = main_git.join("worktrees/feat");
        let wt_dir = dir.path().join("wt");
        fs::create_dir_all(&wt_git).unwrap();
        fs::create_dir_all(&wt_dir).unwrap();

        fs::write(
            main_git.join("config"),
            "[remote \"origin\"]\n\turl = https://gitlab.com/team/app.git\n",
        )
        .unwrap();
        fs::write(wt_git.join("commondir"), "../..").unwrap();
        fs::write(
            wt_dir.join(".git"),
            format!("gitdir: {}\n", wt_git.display()),
        )
        .unwrap();

        let url = resolve_local_remote(&wt_dir, None).unwrap();
        assert_eq!(url, "https://gitlab.com/team/app.git");
    }

    #[test]
    fn distinguishes_urls_from_paths() {
        assert!(looks_like_local_path("."));
        assert!(looks_like_local_path("./sub"));
        assert!(looks_like_local_path("/tmp"));
        assert!(!looks_like_local_path("https://github.com/a/b"));
        assert!(!looks_like_local_path("git@github.com:a/b.git"));
    }

    #[test]
    fn parses_case_insensitive_remote_and_inline_comments() {
        let cfg = r#"
[Remote "origin"] # primary remote
    url = https://github.com/org/repo.git ; inline comment
[remote "upstream"]
    url = "https://github.com/up/repo.git#keep-in-quotes"
"#;
        let remotes = parse_remotes(cfg);
        assert_eq!(
            remotes.get("origin").map(String::as_str),
            Some("https://github.com/org/repo.git")
        );
        assert_eq!(
            remotes.get("upstream").map(String::as_str),
            Some("https://github.com/up/repo.git#keep-in-quotes")
        );
    }

    #[test]
    fn leaves_out_credentials_in_remote_urls() {
        let remotes = parse_remotes(
            "[remote \"origin\"]\n\turl = https://me:s3cret@github.com/o/r.git\n\
             [remote \"ssh\"]\n\turl = git@github.com:o/r.git\n",
        );
        assert_eq!(remotes["origin"], "https://github.com/o/r.git");
        assert_eq!(remotes["ssh"], "git@github.com:o/r.git");
    }

    #[test]
    fn resolves_relative_subdir_path_upward() {
        // Cargo runs tests with CWD at crate root (`crates/githarbor`), whose `.git` lives two
        // levels up — resolving `"."` must walk parent directories cleanly.
        let url = resolve_local_remote(".", None).unwrap();
        assert!(!url.is_empty());
    }
}
