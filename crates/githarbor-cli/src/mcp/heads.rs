//! The pull request heads this server has shown, so that an agent merges and approves only commits
//! it has seen.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use githarbor::{PullRequest, Repository};

use super::ToolError;

const MAX_HEADS: usize = 1024;

/// Forge, repository and pull request number. Not the argument text: one repository has several
/// spellings.
type Key = (String, String, u64);

/// Last head commit shown for each pull request.
#[derive(Debug, Clone, Default)]
pub(super) struct SeenHeads(Arc<Mutex<HashMap<Key, String>>>);

/// The head-related arguments of a merge or review.
pub(super) struct HeadCheck {
    pub expected: Option<String>,
    pub check: Option<bool>,
    /// Whether it needs a head to compare with. If not, it is only checked on request.
    pub required: bool,
}

fn key(repo: &Repository, number: u64) -> Key {
    (
        repo.web_base_url().to_ascii_lowercase(),
        format!("{}/{}", repo.owner(), repo.name()).to_lowercase(),
        number,
    )
}

impl SeenHeads {
    /// Remember `head`. An unknown head changes nothing: the last one is then at worst too old,
    /// which refuses more, not less.
    pub fn saw(&self, repo: &Repository, number: u64, head: Option<String>) {
        let Some(head) = head.filter(|h| !h.trim().is_empty()) else {
            return;
        };
        let key = key(repo, number);
        let mut heads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if heads.len() >= MAX_HEADS && !heads.contains_key(&key) {
            heads.clear();
        }
        heads.insert(key, head);
    }

    /// The details of a pull request name its head to the agent, so that counts also where they show
    /// none of its content.
    pub fn saw_pull(&self, repo: &Repository, pull: &PullRequest) {
        self.saw(repo, pull.number, pull.head_sha.clone());
    }

    /// The head to require for a write, `None` for no check.
    pub fn expected(
        &self,
        repo: &Repository,
        number: u64,
        args: HeadCheck,
    ) -> Result<Option<String>, ToolError> {
        match (args.expected, args.check) {
            (Some(_), Some(false)) => Err(ToolError::new(
                "check_head=false contradicts expected_head_sha; pass only one of them",
            )),
            (Some(sha), _) => Ok(Some(sha)),
            (None, Some(false)) => Ok(None),
            (None, None) if !args.required => Ok(None),
            (None, _) => {
                let heads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                heads
                    .get(&key(repo, number))
                    .cloned()
                    .map(Some)
                    .ok_or_else(|| {
                        ToolError::new(format!(
                            "the head commit of #{number} was not shown in this session, so it \
                             cannot be checked. Read the pull request first (get_pr_context, or \
                             get_pull_request for the head alone), pass \
                             expected_head_sha, or pass check_head=false to skip the check"
                        ))
                    })
            }
        }
    }
}
