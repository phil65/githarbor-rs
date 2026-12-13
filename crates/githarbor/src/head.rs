//! Pinning a merge or a review to the head commit the caller has read.

use std::future::Future;

use crate::error::{Error, Result};

/// Shortest abbreviation of a commit SHA that is accepted.
const MIN_PREFIX: usize = 7;

/// `expected_head_sha` in lower case. Anything but a SHA or a prefix of one is an error, the empty
/// string included: it must never read as "no check".
pub(crate) fn parse_expected(expected: &str) -> Result<String> {
    let sha = expected.trim().to_ascii_lowercase();
    if (MIN_PREFIX..=64).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(sha);
    }
    Err(Error::Validation(format!(
        "expected_head_sha must be a commit SHA or at least {MIN_PREFIX} characters of one, not \
         '{expected}'"
    )))
}

/// Compare with the head the pull request has now and return that head in full.
pub(crate) fn confirm_head(expected: &str, head: Option<&str>, number: u64) -> Result<String> {
    let expected = parse_expected(expected)?;
    let Some(head) = head.map(str::trim).filter(|h| !h.is_empty()) else {
        return Err(Error::Validation(format!(
            "pull request #{number} reports no head commit to compare with expected_head_sha"
        )));
    };
    if head.to_ascii_lowercase().starts_with(&expected) {
        return Ok(head.to_string());
    }
    Err(Error::HeadMoved {
        expected,
        actual: Some(head.to_string()),
    })
}

/// [`confirm_head`] for an optional expectation: `head` is only read when there is one.
///
/// Also the first step where the forge compares the SHA itself, as it takes only a full one, and how
/// long that is depends on the repository (40 characters, or 64 with SHA-256).
pub(crate) async fn confirm_if_expected(
    expected: Option<&str>,
    number: u64,
    head: impl Future<Output = Result<Option<String>>>,
) -> Result<Option<String>> {
    let Some(expected) = expected else {
        return Ok(None);
    };
    parse_expected(expected)?;
    confirm_head(expected, head.await?.as_deref(), number).map(Some)
}

/// Turn a forge's refusal of a pinned write into [`Error::HeadMoved`] when that is the reason: the
/// head differs from `pinned`, or the answer has the forge's `wording` for it.
pub(crate) async fn explain_refusal<T>(
    result: Result<T>,
    pinned: Option<&str>,
    wording: Option<&str>,
    head: impl Future<Output = Result<Option<String>>>,
) -> Result<T> {
    let (Err(error), Some(pinned)) = (&result, pinned) else {
        return result;
    };
    let text = match error {
        Error::Validation(message) => message,
        // Refusals like "not mergeable".
        Error::Decode { context, message } if context.starts_with("HTTP 405") => message,
        _ => return result,
    };
    let text = text.to_ascii_lowercase();
    let says_so = wording.is_some_and(|w| text.contains(&w.to_ascii_lowercase()));
    let actual = head
        .await
        .ok()
        .flatten()
        .filter(|head| !head.trim().is_empty() && !head.eq_ignore_ascii_case(pinned));
    if actual.is_some() || says_so {
        return Err(Error::HeadMoved {
            expected: pinned.to_string(),
            actual,
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn expected_head_is_a_sha_or_a_long_enough_prefix() {
        assert_eq!(confirm_head("0123456", Some(HEAD), 1).unwrap(), HEAD);
        assert_eq!(
            confirm_head(" 0123456789ABCDEF ", Some(HEAD), 1).unwrap(),
            HEAD
        );
        assert_eq!(confirm_head(HEAD, Some(HEAD), 1).unwrap(), HEAD);
        for bad in [
            "",
            " ",
            "012345",
            "main",
            "0123456z",
            "HEAD~1234",
            &"a".repeat(65),
        ] {
            let err = confirm_head(bad, Some(HEAD), 1).unwrap_err();
            assert!(matches!(err, Error::Validation(_)), "{bad}: {err}");
        }
        let err = confirm_head("1234567", Some(HEAD), 1).unwrap_err();
        assert!(
            matches!(&err, Error::HeadMoved { expected, actual: Some(a) }
                if expected == "1234567" && a == HEAD),
            "{err}"
        );
        assert!(err.to_string().contains(HEAD));
        assert!(matches!(
            confirm_head(HEAD, None, 1),
            Err(Error::Validation(_))
        ));
    }

    /// 40 characters are a full SHA-1, but only a part of a SHA-256.
    #[test]
    fn a_part_of_a_sha256_is_completed() {
        let head = "0123456789abcdef".repeat(4);
        for length in [7, 39, 40, 41, 64] {
            assert_eq!(confirm_head(&head[..length], Some(&head), 1).unwrap(), head);
        }
    }

    #[tokio::test]
    async fn other_refusals_stay_what_they_are() {
        let same = || async { Ok(Some(HEAD.to_string())) };
        let refused = || Err::<(), _>(Error::Validation("checks are missing".into()));
        assert!(matches!(
            explain_refusal(refused(), Some(HEAD), Some("head moved"), same()).await,
            Err(Error::Validation(_))
        ));
        // An empty head is an unknown one, not another one.
        for unknown in [
            Ok(None),
            Ok(Some(String::new())),
            Err(Error::Auth("no".into())),
        ] {
            assert!(matches!(
                explain_refusal(refused(), Some(HEAD), None, async { unknown }).await,
                Err(Error::Validation(_))
            ));
        }
        // Not pinned: the head is nobody's business.
        assert!(matches!(
            explain_refusal(refused(), None, None, async { panic!("not read") }).await,
            Err(Error::Validation(_))
        ));
        // The forge says so, and the read behind it still shows the old head.
        let worded = Err::<(), _>(Error::Validation("Head moved on".into()));
        assert!(matches!(
            explain_refusal(worded, Some(HEAD), Some("head moved"), same()).await,
            Err(Error::HeadMoved { actual: None, .. })
        ));
    }
}
