//! Reviews with line comments: positions in a diff and draft notes.

use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use super::types::{GlDiff, GlMergeRequest};
use super::{GitLabRepository, SHA_MISMATCH, review_record, review_text};
use crate::error::{Error, Result};
use crate::head::{confirm_head, confirm_if_expected, explain_refusal, sha_to_send};
use crate::model::{Comment, DiffSide, ReviewEvent, ReviewLineComment, SubmitReview};
use crate::review::Written;
use crate::traits::ForgeRepository;

/// `ids` of `bulk_publish` came with 19.7. Before, it publishes every draft of the user.
const PUBLISH_IDS_SINCE: (u32, u32) = (19, 7);

/// A line of a diff as GitLab names it.
#[derive(Debug, PartialEq, Eq)]
struct DiffLine {
    /// Line in the old file, `None` for an added one.
    old: Option<u64>,
    /// Line in the new file, `None` for a removed one.
    new: Option<u64>,
    /// Both counters at this line, for its line code.
    at: (u64, u64),
}

/// `start` or `start,count` of a hunk header, as the number of the first line that follows.
fn hunk_start(range: &str) -> Option<u64> {
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    let start: u64 = start.parse().ok()?;
    // Without lines, it names the line before.
    Some(if count == "0" { start + 1 } else { start })
}

/// Find a line in the hunks of one file. A line outside of them is unchanged, so its other number
/// follows from the hunks around it.
fn find_line(diff: &str, side: DiffSide, line: u64) -> Option<DiffLine> {
    let unchanged = |old, new| DiffLine {
        old: Some(old),
        new: Some(new),
        at: (old, new),
    };
    let outside = |(old, new): (u64, u64)| match side {
        DiffSide::New => unchanged((line + old).checked_sub(new)?, line).into(),
        DiffSide::Old => Some(unchanged(line, (line + new).checked_sub(old)?)),
    };
    let reached = |(old, new): (u64, u64)| match side {
        DiffSide::New => new > line,
        DiffSide::Old => old > line,
    };
    // Next line of the old and of the new file.
    let mut next = (1, 1);
    for text in diff.lines() {
        if let Some(header) = text.strip_prefix("@@ -") {
            let mut ranges = header.split(' ');
            let old = hunk_start(ranges.next()?)?;
            let new = hunk_start(ranges.next()?.strip_prefix('+')?)?;
            if reached((old, new)) {
                return outside(next);
            }
            next = (old, new);
            continue;
        }
        let (old, new) = next;
        match text.as_bytes().first() {
            Some(b'+') => {
                if side == DiffSide::New && new == line {
                    return Some(DiffLine {
                        old: None,
                        new: Some(new),
                        at: next,
                    });
                }
                next = (old, new + 1);
            }
            Some(b'-') => {
                if side == DiffSide::Old && old == line {
                    return Some(DiffLine {
                        old: Some(old),
                        new: None,
                        at: next,
                    });
                }
                next = (old + 1, new);
            }
            // "\ No newline at end of file"
            Some(b'\\') => {}
            _ => {
                next = (old + 1, new + 1);
                if reached(next) {
                    return Some(unchanged(old, new));
                }
            }
        }
    }
    outside(next)
}

fn sha1_hex(text: &str) -> String {
    let mut out = String::new();
    for byte in Sha1::digest(text.as_bytes()) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// One end of a range (`position[line_range]`).
fn range_end(path: &str, line: &DiffLine) -> Value {
    let (old, new) = line.at;
    let mut end = json!({ "line_code": format!("{}_{old}_{new}", sha1_hex(path)) });
    // Left out for an unchanged line.
    match (line.old, line.new) {
        (None, _) => end["type"] = json!("new"),
        (_, None) => end["type"] = json!("old"),
        _ => {}
    }
    set_lines(&mut end, line);
    end
}

fn set_lines(target: &mut Value, line: &DiffLine) {
    if let Some(old) = line.old {
        target["old_line"] = json!(old);
    }
    if let Some(new) = line.new {
        target["new_line"] = json!(new);
    }
}

impl GitLabRepository {
    pub(super) async fn raw_merge_request(&self, number: u64) -> Result<GlMergeRequest> {
        let path = self.project_path(&format!("/merge_requests/{number}"));
        self.http.get_json(&path, &[]).await
    }

    /// The `position` of each comment in the diff of `commit`, or of the head when it is empty.
    ///
    /// GitLab wants both numbers of an unchanged line, one of a changed line, and line codes for
    /// the ends of a range, so this reads the diff.
    pub(super) async fn positions(
        &self,
        mr: &GlMergeRequest,
        commit: &str,
        comments: &[ReviewLineComment],
    ) -> Result<Vec<Value>> {
        let refs = mr.diff_refs.as_ref();
        let current = refs
            .and_then(|r| r.head_sha.as_deref())
            .or(mr.sha.as_deref());
        let commit = commit.trim();
        let head = if commit.is_empty() {
            current.unwrap_or_default()
        } else {
            commit
        };
        // Only the diff of the head can be read.
        let readable = current.is_some_and(|c| c.eq_ignore_ascii_case(head));
        let diffs: Vec<GlDiff> = if readable {
            let path = self.project_path(&format!("/merge_requests/{}/diffs", mr.iid));
            self.http.paginate_next_page(&path, &[], None).await?
        } else {
            Vec::new()
        };
        comments
            .iter()
            .map(|comment| {
                let mut position = json!({
                    "position_type": "text",
                    "base_sha": refs.and_then(|r| r.base_sha.as_deref()).unwrap_or(head),
                    "start_sha": refs.and_then(|r| r.start_sha.as_deref()).unwrap_or(head),
                    "head_sha": head,
                });
                let place = if readable {
                    self.place(mr.iid, &diffs, comment)?
                } else {
                    None
                };
                let Some((file, line, start)) = place else {
                    // GitLab refuses this when the line is not an added one.
                    if comment.is_old_side() || comment.range_start().is_some() {
                        return Err(Error::Validation(format!(
                            "cannot place the comment on {}: GitLab does not show the diff of \
                             this file at {head}",
                            comment.place()
                        )));
                    }
                    position["old_path"] = json!(comment.path);
                    position["new_path"] = json!(comment.path);
                    position["new_line"] = json!(comment.line);
                    return Ok(position);
                };
                position["old_path"] = json!(file.old_path.as_deref().unwrap_or(&file.new_path));
                position["new_path"] = json!(file.new_path);
                set_lines(&mut position, &line);
                if let Some(start) = start {
                    position["line_range"] = json!({
                        "start": range_end(&file.new_path, &start),
                        "end": range_end(&file.new_path, &line),
                    });
                }
                Ok(position)
            })
            .collect()
    }

    /// File, line and first line of a comment. `None` when GitLab leaves the diff out.
    #[allow(clippy::type_complexity)]
    fn place<'a>(
        &self,
        number: u64,
        diffs: &'a [GlDiff],
        comment: &ReviewLineComment,
    ) -> Result<Option<(&'a GlDiff, DiffLine, Option<DiffLine>)>> {
        let path = comment.path.as_str();
        let file = diffs
            .iter()
            .find(|d| d.new_path == path)
            .or_else(|| {
                let old = |d: &&GlDiff| d.old_path.as_deref() == Some(path);
                diffs.iter().find(old).filter(|_| comment.is_old_side())
            })
            .ok_or_else(|| {
                Error::Validation(format!("merge request !{number} does not change '{path}'"))
            })?;
        let diff = file.diff.as_deref().unwrap_or_default();
        let left_out = file.collapsed == Some(true) || file.too_large == Some(true);
        // Before 18.4 nothing but the missing diff says so.
        if left_out || (diff.is_empty() && file.renamed_file != Some(true)) {
            return Ok(None);
        }
        let find = |line: u64| {
            find_line(diff, comment.side, line)
                // An added or deleted file has no other lines than the ones in its diff.
                .filter(|l| match comment.side {
                    DiffSide::New if file.new_file == Some(true) => l.old.is_none(),
                    DiffSide::Old if file.deleted_file == Some(true) => l.new.is_none(),
                    DiffSide::New => file.deleted_file != Some(true),
                    DiffSide::Old => file.new_file != Some(true),
                })
                .ok_or_else(|| {
                    Error::Validation(format!("there is no line for the comment on {}", {
                        comment.place()
                    }))
                })
        };
        let start = comment.range_start().map(find).transpose()?;
        Ok(Some((file, find(comment.line)?, start)))
    }

    /// Approve, only with the expected head when there is one.
    pub(super) async fn approve(&self, number: u64, expected: Option<&str>) -> Result<()> {
        let sha = sha_to_send(expected, number, self.get_pr_head_sha(number)).await?;
        let body = sha.as_ref().map(|sha| json!({ "sha": sha }));
        let path = self.project_path(&format!("/merge_requests/{number}/approve"));
        explain_refusal(
            self.http.post_empty(&path, body.as_ref()).await,
            sha.as_deref(),
            Some(SHA_MISMATCH),
            self.get_pr_head_sha(number),
        )
        .await
    }

    fn drafts_path(&self, number: u64, suffix: &str) -> String {
        self.project_path(&format!("/merge_requests/{number}/draft_notes{suffix}"))
    }

    /// Ids of the user's drafts on this merge request.
    async fn draft_ids(&self, number: u64) -> Result<Vec<u64>> {
        #[derive(Deserialize)]
        struct Draft {
            id: u64,
        }
        let drafts: Vec<Draft> = self
            .http
            .get_json(&self.drafts_path(number, ""), &[])
            .await?;
        Ok(drafts.into_iter().map(|d| d.id).collect())
    }

    /// Refuse when publishing would also publish what the user has not finished yet.
    async fn check_other_drafts(&self, number: u64) -> Result<()> {
        if self.draft_ids(number).await?.is_empty() {
            return Ok(());
        }
        #[derive(Deserialize)]
        struct Version {
            version: String,
        }
        let server: Result<Version> = self.http.get_json("/version", &[]).await;
        let version = server.ok().and_then(|v| {
            let mut parts = v.version.split('.').map(str::parse::<u32>);
            Some((parts.next()?.ok()?, parts.next()?.ok()?))
        });
        if version.is_some_and(|v| v >= PUBLISH_IDS_SINCE) {
            return Ok(());
        }
        Err(Error::Validation(format!(
            "you have unpublished draft comments on !{number}, and this GitLab (before 19.7) would \
             publish them with the review; publish or delete them first"
        )))
    }

    /// Delete drafts. Returns those that are still there or were published in the meantime, and
    /// whether any is still there.
    async fn discard(&self, number: u64, drafts: &[u64]) -> (Vec<String>, bool) {
        let mut kept = Vec::new();
        let mut unpublished = false;
        for id in drafts {
            match self
                .http
                .delete(&self.drafts_path(number, &format!("/{id}")))
                .await
            {
                Ok(()) => {}
                Err(e) => {
                    unpublished |= !matches!(e, Error::NotFound(_));
                    kept.push(id.to_string());
                }
            }
        }
        (kept, unpublished)
    }

    pub(super) async fn submit_drafts(&self, number: u64, req: &SubmitReview) -> Result<Comment> {
        #[derive(Deserialize)]
        struct Draft {
            id: u64,
        }
        let expected = req.expected_head_sha.as_deref();
        let approve = req.event == ReviewEvent::Approve;
        let mr = self.raw_merge_request(number).await?;
        if let Some(expected) = expected {
            confirm_head(expected, mr.sha.as_deref(), number)?;
        }
        // The lines of the diff must be those of the head.
        let diff_head = mr.diff_refs.as_ref().and_then(|r| r.head_sha.as_deref());
        if diff_head.is_none() || diff_head != mr.sha.as_deref() {
            return Err(Error::Validation(format!(
                "GitLab has not prepared the diff of !{number} for its head commit yet"
            )));
        }
        let positions = self.positions(&mr, "", &req.comments).await?;
        self.check_other_drafts(number).await?;

        // Only the user sees these.
        let mut drafts = Vec::new();
        let mut result = Ok(());
        for (comment, position) in req.comments.iter().zip(positions) {
            let body = json!({ "note": comment.body, "position": position });
            let draft: Result<Draft> = self
                .http
                .post_json(&self.drafts_path(number, ""), &body)
                .await;
            match draft {
                Ok(draft) => drafts.push(draft.id),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if result.is_ok() {
            result = if approve {
                self.approve(number, expected).await
            } else {
                confirm_if_expected(expected, number, self.get_pr_head_sha(number))
                    .await
                    .map(|_| ())
            };
        }
        let mut written = Written::of(&req.comments);
        if let Err(e) = result {
            (written.posted, written.unpublished) = self.discard(number, &drafts).await;
            return Err(written.fail(e));
        }

        written.verdict = approve;
        let mut body = json!({ "ids": drafts });
        let text = review_text(req);
        let has_text = !text.trim().is_empty();
        if has_text {
            body["note"] = json!(text);
        }
        // An approval has set its state already.
        match req.event {
            ReviewEvent::Approve => {}
            ReviewEvent::RequestChanges => body["reviewer_state"] = json!("requested_changes"),
            ReviewEvent::Comment => body["reviewer_state"] = json!("reviewed"),
        }
        let path = self.drafts_path(number, "/bulk_publish");
        if let Err(e) = self.http.post_empty(&path, Some(&body)).await {
            (written.posted, written.unpublished) = self.discard(number, &drafts).await;
            return Err(written.fail(e));
        }
        written.summary = has_text;
        written.verdict = req.event != ReviewEvent::Comment;

        // GitLab keeps a draft that it could not publish and still reports a success.
        let left = self.draft_ids(number).await.unwrap_or_default();
        let (failed, published): (Vec<u64>, Vec<u64>) =
            drafts.iter().partition(|id| left.contains(id));
        if !failed.is_empty() {
            let places: Vec<String> = drafts
                .iter()
                .zip(&req.comments)
                .filter(|(id, _)| failed.contains(id))
                .map(|(_, comment)| comment.place())
                .collect();
            self.discard(number, &failed).await;
            written.posted = published.iter().map(u64::to_string).collect();
            return Err(written.fail(Error::Validation(format!(
                "GitLab did not publish the comments on {}",
                places.join(", ")
            ))));
        }
        let (kind, fallback) = if approve {
            ("approve", "Approved")
        } else {
            ("review", "")
        };
        let text = if has_text { text.as_str() } else { fallback };
        Ok(review_record(format!("{kind}-{number}"), text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Old: a b c d e f g h i j; new: a X c d e f h i j K.
    const DIFF: &str = "@@ -1,3 +1,3 @@\n a\n-b\n+X\n c\n@@ -6,3 +6,2 @@ fn f() {\n f\n-g\n h\n\
                        @@ -10,1 +9,2 @@\n j\n+K\n\\ No newline at end of file\n";

    fn find(side: DiffSide, line: u64) -> (Option<u64>, Option<u64>, (u64, u64)) {
        let found = find_line(DIFF, side, line).unwrap();
        (found.old, found.new, found.at)
    }

    #[test]
    fn lines_have_both_numbers_unless_changed() {
        use DiffSide::{New, Old};
        assert_eq!(find(New, 1), (Some(1), Some(1), (1, 1)));
        // Behind the removed line, so the old counter is at 3 already.
        assert_eq!(find(New, 2), (None, Some(2), (3, 2)));
        assert_eq!(find(New, 3), (Some(3), Some(3), (3, 3)));
        // Between the hunks.
        assert_eq!(find(New, 5), (Some(5), Some(5), (5, 5)));
        assert_eq!(find(New, 7), (Some(8), Some(7), (8, 7)));
        assert_eq!(find(New, 8), (Some(9), Some(8), (9, 8)));
        assert_eq!(find(New, 10), (None, Some(10), (11, 10)));
        // Behind the last one.
        assert_eq!(find(New, 12), (Some(12), Some(12), (12, 12)));

        assert_eq!(find(Old, 2), (Some(2), None, (2, 2)));
        assert_eq!(find(Old, 7), (Some(7), None, (7, 7)));
        assert_eq!(find(Old, 9), (Some(9), Some(8), (9, 8)));
        assert_eq!(find(Old, 10), (Some(10), Some(9), (10, 9)));
        assert_eq!(find(Old, 11), (Some(11), Some(11), (11, 11)));
    }

    #[test]
    fn empty_ranges_name_the_line_before() {
        let added = "@@ -0,0 +1,2 @@\n+a\n+b\n";
        assert_eq!(
            find_line(added, DiffSide::New, 2).unwrap(),
            DiffLine {
                old: None,
                new: Some(2),
                at: (1, 2)
            }
        );
        // Two lines inserted behind line 4.
        let inserted = "@@ -4,0 +5,2 @@\n+x\n+y\n";
        let line = |n| find_line(inserted, DiffSide::New, n).unwrap().old;
        assert_eq!(
            [line(4), line(5), line(6), line(7)],
            [Some(4), None, None, Some(5)]
        );
    }

    /// The sample of the GitLab documentation ("Line code").
    #[test]
    fn range_ends_have_line_codes() {
        let end = range_end(
            "README.md",
            &DiffLine {
                old: None,
                new: Some(18),
                at: (17, 18),
            },
        );
        assert_eq!(
            end,
            json!({
                "line_code": "8ec9a00bfd09b3190ac6b22251dbb1aa95a0579d_17_18",
                "type": "new",
                "new_line": 18
            })
        );
    }
}
