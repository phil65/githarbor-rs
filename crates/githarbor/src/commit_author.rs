//! Commit author for forges whose file-commit API wants an explicit name and email.

use crate::error::{Error, Result};

/// Resolve the commit author as Git does: `GIT_AUTHOR_NAME` / `GIT_AUTHOR_EMAIL` first, then git
/// config `user.name` / `user.email`. Blank values count as unset.
pub(crate) fn resolve_commit_author(
    env: impl Fn(&str) -> Option<String>,
    git_config: impl Fn(&str) -> Option<String>,
) -> Result<(String, String)> {
    let pick = |var: &str, key: &str| {
        env(var)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| {
                git_config(key)
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            })
    };
    match (
        pick("GIT_AUTHOR_NAME", "user.name"),
        pick("GIT_AUTHOR_EMAIL", "user.email"),
    ) {
        (Some(name), Some(email)) => Ok((name, email)),
        _ => Err(Error::Validation(
            "file commits on this forge need an author: set GIT_AUTHOR_NAME and \
             GIT_AUTHOR_EMAIL, or git config user.name and user.email"
                .to_string(),
        )),
    }
}

/// `git config --get <key>`, falling back to `--global` if CWD has a broken repo or safe.directory
/// error; `None` if git is missing or the key is unset.
pub(crate) fn git_config_value(key: &str) -> Option<String> {
    let read = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .filter(|s| !s.trim().is_empty())
    };
    read(&["config", "--get", key]).or_else(|| read(&["config", "--global", "--get", key]))
}
