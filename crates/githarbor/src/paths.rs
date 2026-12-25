//! Checks for paths of files that come from outside, before they become part of a request.

use crate::error::{Error, Result};

/// Refuse what Git does not store as the path of a file: `..`, `.`, empty and `.git` names, the last
/// in any case, as some file systems do not tell them apart.
pub(crate) fn check_file(path: &str) -> Result<()> {
    let clean = path
        .split('/')
        .all(|name| !matches!(name, "" | "." | "..") && !name.eq_ignore_ascii_case(".git"));
    if !clean || path.contains('\0') || path.split('\\').any(|name| name == "..") {
        return Err(Error::Validation(format!(
            "'{}' is not a path of a file relative to the root of the repository",
            path.escape_debug()
        )));
    }
    Ok(())
}

/// `path` without empty and `.` names, which change nothing. `..` is refused: a forge would look
/// for it outside of the files of the repository.
pub(crate) fn inside(path: &str) -> Result<String> {
    if path.split(['/', '\\']).any(|name| name == "..") {
        return Err(Error::Validation(format!(
            "the path '{}' leads out of the repository",
            path.escape_debug()
        )));
    }
    let names = path.split('/').filter(|name| !matches!(*name, "" | "."));
    Ok(names.collect::<Vec<_>>().join("/"))
}

/// Refuse what cannot be the name of a repository but of what it is in.
pub(crate) fn check_repository(name: &str) -> Result<()> {
    if name
        .split(['/', '\\'])
        .any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(Error::Validation(format!(
            "'{}' is not a name of a repository",
            name.escape_debug()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_dots_are_kept() {
        let names = [
            "..foo",
            "a..b",
            "x..",
            "...",
            ".gitignore",
            "a/.github/b",
            "ü/日本.md",
        ];
        for name in names {
            check_file(name).unwrap();
            assert_eq!(inside(name).unwrap(), name);
        }
    }

    #[test]
    fn a_path_stays_in_the_repository() {
        for path in ["..", "../x", "a/../b", "a/..", "a\\..\\b"] {
            assert!(inside(path).is_err(), "{path}");
            assert!(check_file(path).is_err(), "{path}");
        }
        for path in [
            "",
            ".",
            "./a",
            "/a",
            "a//b",
            "a/",
            ".git/config",
            "a/.GIT/x",
            "a\0b",
        ] {
            assert!(check_file(path).is_err(), "{path}");
        }
        assert_eq!(inside(".").unwrap(), "");
        assert_eq!(inside("./a//b/").unwrap(), "a/b");
    }

    #[test]
    fn repository_names() {
        for name in ["", ".", "..", "a/..", "a/"] {
            assert!(check_repository(name).is_err(), "{name}");
        }
        for name in ["a", ".github", "sub/a", "a..b"] {
            check_repository(name).unwrap();
        }
    }
}
