//! Drafts on GitLab, Gitea and Forgejo, where a prefix of the title makes a pull request one.

/// The prefix of a draft's title and what follows it. `prefixes` are those that the forge knows, in
/// any case.
fn split<'a>(title: &'a str, prefixes: &[&str]) -> Option<(&'a str, &'a str)> {
    let title = title.trim_start();
    let known = prefixes.iter().find(|prefix| {
        let start = title.get(..prefix.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    });
    known.map(|prefix| title.split_at(prefix.len()))
}

/// The title of a new draft.
pub(crate) fn mark(title: &str, prefixes: &[&str]) -> String {
    match split(title, prefixes) {
        Some(_) => title.to_string(),
        None => format!("{} {title}", prefixes[0]),
    }
}

/// A new title for a draft that has the title `old`, with the prefix of the old one when it has none.
/// Only the old title without its prefix stays as it is: that is how a draft becomes ready.
pub(crate) fn keep(old: &str, new: &str, prefixes: &[&str]) -> String {
    // Gitea's prefixes are a setting of the server.
    let first = old.split_whitespace().next().unwrap_or_default();
    let looks_like_one = first.ends_with([':', ']', ')']);
    let mut prefixes = prefixes.to_vec();
    if looks_like_one {
        prefixes.push(first);
    }
    match split(old, &prefixes) {
        Some((prefix, rest)) if split(new, &prefixes).is_none() && new.trim() != rest.trim() => {
            format!("{prefix} {new}")
        }
        _ => new.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GITLAB: &[&str] = &["Draft:", "[Draft]", "(Draft)"];

    #[test]
    fn a_new_title_keeps_the_prefix() {
        let keep = |old, new| keep(old, new, GITLAB);
        assert_eq!(keep("Draft: a", "b"), "Draft: b");
        assert_eq!(keep("[draft] a", "b"), "[draft] b");
        assert_eq!(keep("Draft: a", "(draft) b"), "(draft) b");
        // One that is a setting of the server
        assert_eq!(keep("[later] a", "b"), "[later] b");
        assert_eq!(keep("[later] a", "[later] b"), "[later] b");
        // Ready
        assert_eq!(keep("Draft: a b", "a b"), "a b");
        assert_eq!(keep("\u{e4}\u{e4}\u{e4}\u{e4}", "b"), "b");
    }

    #[test]
    fn a_draft_is_marked_once() {
        assert_eq!(mark("a", GITLAB), "Draft: a");
        assert_eq!(mark("[Draft] a", GITLAB), "[Draft] a");
        assert_eq!(mark("draft: a", GITLAB), "draft: a");
    }
}
