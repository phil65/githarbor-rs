//! Work items as issues. Work items belong to the project, not to the repository: every repository
//! of a project shows the same issues, labels (tags) and milestones (iterations).

use std::collections::{BTreeMap, HashMap};

use chrono::Utc;
use serde_json::{Value, json};

use super::AzureDevOpsRepository;
use super::client::{not_supported, paginate_skip};
use super::types::*;
use crate::error::{Error, Result};
use crate::http::encode_segment;
use crate::model::{
    Comment, CreateIssue, CreateMilestone, Issue, IssueState, IssueStateFilter, Milestone,
    Reaction, UpdateIssue,
};

/// Types a new issue is filed as, by preference: the stock processes have "Issue" (Basic, Agile,
/// CMMI) or at least "Bug" (Scrum); a custom process without any of them uses its first type.
/// Same order as t3code (MIT).
const CREATE_TYPES: [&str; 5] = ["Issue", "Bug", "Task", "User Story", "Product Backlog Item"];

const FIELDS: [&str; 14] = [
    "System.Id",
    "System.TeamProject",
    "System.WorkItemType",
    "System.Title",
    "System.State",
    "System.Tags",
    "System.CreatedBy",
    "System.CreatedDate",
    "System.ChangedDate",
    "System.AssignedTo",
    "System.IterationPath",
    "System.CommentCount",
    DESCRIPTION,
    CLOSED_DATE,
];

const CLOSED_DATE: &str = "Microsoft.VSTS.Common.ClosedDate";

/// Maximum ids per `workitemsbatch` request.
const BATCH: usize = 200;

const JSON_PATCH: &str = "application/json-patch+json";
const COMMENTS_VERSION: &str = "7.1-preview.4";
const REACTIONS_VERSION: &str = "7.1-preview.1";

fn has_repro_steps(types: &[AzWorkItemType]) -> bool {
    types
        .iter()
        .flat_map(|t| &t.fields)
        .any(|f| f.reference_name == REPRO_STEPS)
}

fn wiql_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn wiql_list(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| wiql_quote(n)).collect();
    format!("({})", quoted.join(", "))
}

/// Condition selecting the open or closed items, or `None` when no type has a matching state.
///
/// Types with the same closed states share a clause; a state name can mean different things in
/// different types, so the clauses always name the types.
pub(super) fn wiql_state_clause(types: &[AzWorkItemType], state: IssueState) -> Option<String> {
    let mut groups: BTreeMap<Vec<String>, Vec<String>> = BTreeMap::new();
    for t in types {
        groups
            .entry(t.closed_states())
            .or_default()
            .push(t.name.clone());
    }
    let clauses: Vec<String> = groups
        .into_iter()
        .filter_map(|(closed, names)| {
            let types = format!("[System.WorkItemType] IN {}", wiql_list(&names));
            match (state, closed.is_empty()) {
                (IssueState::Closed, true) => None,
                (IssueState::Open, true) => Some(format!("({types})")),
                (IssueState::Closed, false) => Some(format!(
                    "({types} AND [System.State] IN {})",
                    wiql_list(&closed)
                )),
                (IssueState::Open, false) => Some(format!(
                    "({types} AND [System.State] NOT IN {})",
                    wiql_list(&closed)
                )),
            }
        })
        .collect();
    (!clauses.is_empty()).then(|| format!("({})", clauses.join(" OR ")))
}

fn field_op(field: &str, value: impl Into<Value>) -> Value {
    json!({ "op": "add", "path": format!("/fields/{field}"), "value": value.into() })
}

/// Write a Markdown text and mark the field as Markdown (large text fields default to HTML).
fn body_ops(field: &str, body: &str) -> [Value; 2] {
    [
        field_op(field, body),
        json!({ "op": "add", "path": format!("/multilineFieldsFormat/{field}"), "value": "Markdown" }),
    ]
}

fn tags_value(labels: &[String]) -> Result<String> {
    if let Some(bad) = labels.iter().find(|l| l.contains(';')) {
        return Err(Error::Validation(format!(
            "an Azure DevOps tag cannot contain ';': '{bad}'"
        )));
    }
    Ok(labels.join("; "))
}

fn assignee_value(assignees: &[String]) -> Result<String> {
    match assignees {
        [] => Ok(String::new()),
        [one] => Ok(one.trim_start_matches('@').to_string()),
        _ => Err(Error::Validation(
            "an Azure DevOps work item has at most one assignee".into(),
        )),
    }
}

/// An iteration has no state of its own: it counts as closed once its last day is over.
fn milestone(node: &AzIterationNode, title: String) -> Milestone {
    let due_on = node.attributes.as_ref().and_then(|a| a.finish_date);
    let ended = due_on.is_some_and(|d| d + chrono::TimeDelta::days(1) <= Utc::now());
    Milestone {
        number: node.id,
        title,
        description: String::new(),
        state: if ended { "closed" } else { "open" }.to_string(),
        open_issues: None,
        closed_issues: None,
        due_on,
        url: None,
    }
}

fn patch_bytes(ops: &[Value]) -> Vec<u8> {
    Value::from(ops.to_vec()).to_string().into_bytes()
}

impl AzureDevOpsRepository {
    fn work_item_url(&self, id: u64) -> String {
        format!("{}/_workitems/edit/{id}", self.project_url())
    }

    async fn work_item_types(&self) -> Result<Vec<AzWorkItemType>> {
        let list: AzList<AzWorkItemType> = self
            .http
            .get_json(&self.api("wit/workitemtypes"), &[])
            .await?;
        Ok(list.value)
    }

    /// Work items are addressed by an organization-wide id: one of another project is not found.
    fn check_project(&self, item: AzWorkItem) -> Result<AzWorkItem> {
        match item.text("System.TeamProject") {
            Some(project) if !project.eq_ignore_ascii_case(&self.project) => {
                Err(Error::NotFound(format!(
                    "work item {} belongs to project '{project}', not '{}'",
                    item.id, self.project
                )))
            }
            _ => Ok(item),
        }
    }

    async fn work_item(&self, number: u64) -> Result<AzWorkItem> {
        let item = self
            .http
            .get_json(&self.api(&format!("wit/workitems/{number}")), &[])
            .await?;
        self.check_project(item)
    }

    fn issue_model(&self, item: &AzWorkItem, types: &[AzWorkItemType]) -> Issue {
        let state_name = item.text("System.State").unwrap_or_default();
        let kind = item.text("System.WorkItemType").unwrap_or_default();
        let state = match types.iter().find(|t| t.name.eq_ignore_ascii_case(kind)) {
            Some(t) => t.state_of(state_name),
            None => IssueState::Open,
        };
        Issue {
            number: item.id,
            title: item.text("System.Title").unwrap_or_default().to_string(),
            body: item.text(item.body_field()).unwrap_or_default().to_string(),
            state,
            author: item.user("System.CreatedBy"),
            assignees: item.user("System.AssignedTo").into_iter().collect(),
            labels: item.tags().into_iter().map(tag_label).collect(),
            // Every work item has an iteration; the root one only means "none assigned".
            milestone: item
                .text("System.IterationPath")
                .and_then(|p| p.split_once('\\'))
                .map(|(_, path)| path.to_string()),
            comments_count: item
                .fields
                .get("System.CommentCount")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            created_at: item.date("System.CreatedDate"),
            updated_at: item.date("System.ChangedDate"),
            closed_at: item
                .date(CLOSED_DATE)
                .filter(|_| state == IssueState::Closed),
            url: Some(self.work_item_url(item.id)),
            // Area permissions can hide a work item, but the API does not report them.
            visibility: None,
        }
    }

    pub(super) async fn issue(&self, number: u64) -> Result<Issue> {
        let (item, types) = tokio::try_join!(self.work_item(number), self.work_item_types())?;
        Ok(self.issue_model(&item, &types))
    }

    /// Issues matching `state`, all `labels` and the optional title / description `text`, newest
    /// first. Pages by id, so it is not bound by the 20,000 rows a single query may return.
    pub(super) async fn query_issues(
        &self,
        state: IssueStateFilter,
        labels: &[String],
        text: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<Issue>> {
        if limit == Some(0) {
            return Ok(Vec::new());
        }
        let types = self.work_item_types().await?;
        let mut conditions = vec!["[System.TeamProject] = @project".to_string()];
        let wanted = match state {
            IssueStateFilter::Open => Some(IssueState::Open),
            IssueStateFilter::Closed => Some(IssueState::Closed),
            IssueStateFilter::All => None,
        };
        if let Some(state) = wanted {
            match wiql_state_clause(&types, state) {
                Some(clause) => conditions.push(clause),
                None => return Ok(Vec::new()),
            }
        }
        for label in labels {
            conditions.push(format!("[System.Tags] CONTAINS {}", wiql_quote(label)));
        }
        if let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) {
            let text = wiql_quote(text);
            let mut clause =
                format!("[System.Title] CONTAINS {text} OR [{DESCRIPTION}] CONTAINS WORDS {text}");
            // The text of a bug. Naming a field the project does not have fails the query.
            if has_repro_steps(&types) {
                clause.push_str(&format!(" OR [{REPRO_STEPS}] CONTAINS WORDS {text}"));
            }
            conditions.push(format!("({clause})"));
        }
        let query = format!(
            "SELECT [System.Id] FROM WorkItems WHERE {}",
            conditions.join(" AND ")
        );

        let wiql_path = self.api(&format!("wit/wiql?$top={BATCH}"));
        let mut issues = Vec::new();
        let mut before: Option<u64> = None;
        loop {
            let page = match before {
                Some(id) => format!("{query} AND [System.Id] < {id} ORDER BY [System.Id] DESC"),
                None => format!("{query} ORDER BY [System.Id] DESC"),
            };
            let found: AzWiqlResult = self
                .http
                .post_json(&wiql_path, &json!({ "query": page }))
                .await?;
            let ids: Vec<u64> = found.work_items.iter().map(|w| w.id).collect();
            let Some(last) = ids.iter().min().copied() else {
                return Ok(issues);
            };
            if before.is_some_and(|b| last >= b) {
                return Err(Error::Validation(
                    "Azure DevOps returned a repeated page of work items".into(),
                ));
            }
            let mut items = self.work_items(&ids, has_repro_steps(&types)).await?;
            for id in &ids {
                // Left out: deleted since the query, or not readable for this user.
                let Some(item) = items.remove(id) else {
                    continue;
                };
                let tags = item.tags();
                if !labels
                    .iter()
                    .all(|l| tags.iter().any(|t| t.eq_ignore_ascii_case(l)))
                {
                    continue;
                }
                issues.push(self.issue_model(&item, &types));
                if limit.is_some_and(|max| issues.len() >= max) {
                    return Ok(issues);
                }
            }
            if ids.len() < BATCH {
                return Ok(issues);
            }
            before = Some(last);
        }
    }

    async fn work_items(&self, ids: &[u64], repro_steps: bool) -> Result<HashMap<u64, AzWorkItem>> {
        let mut fields = FIELDS.to_vec();
        if repro_steps {
            fields.push(REPRO_STEPS);
        }
        // `omit` turns an unreadable item into `null` instead of failing the batch.
        let body = json!({ "ids": ids, "fields": fields, "errorPolicy": "omit" });
        let list: AzList<Option<AzWorkItem>> = self
            .http
            .post_json(&self.api("wit/workitemsbatch"), &body)
            .await?;
        Ok(list
            .value
            .into_iter()
            .flatten()
            .map(|w| (w.id, w))
            .collect())
    }

    pub(super) async fn create_work_item(&self, req: &CreateIssue) -> Result<Issue> {
        let types = self.work_item_types().await?;
        let enabled = || types.iter().filter(|t| !t.is_disabled);
        let kind = CREATE_TYPES
            .iter()
            .find_map(|name| enabled().find(|t| t.name == *name))
            .or_else(|| enabled().next())
            .ok_or_else(|| {
                Error::Validation(format!(
                    "project '{}' has no work item type to create",
                    self.project
                ))
            })?;
        let mut ops = vec![field_op("System.Title", req.title.as_str())];
        if !req.body.trim().is_empty() {
            let field = if kind.name == "Bug" {
                REPRO_STEPS
            } else {
                DESCRIPTION
            };
            ops.extend(body_ops(field, &req.body));
        }
        if !req.labels.is_empty() {
            ops.push(field_op("System.Tags", tags_value(&req.labels)?));
        }
        if !req.assignees.is_empty() {
            ops.push(field_op(
                "System.AssignedTo",
                assignee_value(&req.assignees)?,
            ));
        }
        let path = self.api(&format!("wit/workitems/${}", encode_segment(&kind.name)));
        let item: AzWorkItem = self
            .http
            .post_bytes(&path, &[], JSON_PATCH, patch_bytes(&ops))
            .await?;
        Ok(self.issue_model(&item, &types))
    }

    pub(super) async fn update_work_item(&self, number: u64, req: &UpdateIssue) -> Result<Issue> {
        let (item, types) = tokio::try_join!(self.work_item(number), self.work_item_types())?;
        let current = self.issue_model(&item, &types);
        let mut ops = Vec::new();
        if let Some(ref title) = req.title {
            ops.push(field_op("System.Title", title.as_str()));
        }
        if let Some(ref body) = req.body {
            ops.extend(body_ops(item.body_field(), body));
        }
        if let Some(ref labels) = req.labels {
            ops.push(field_op("System.Tags", tags_value(labels)?));
        }
        if let Some(ref assignees) = req.assignees {
            ops.push(field_op("System.AssignedTo", assignee_value(assignees)?));
        }
        if let Some(state) = req.state.filter(|s| *s != current.state) {
            let kind = item.text("System.WorkItemType").unwrap_or_default();
            let target = types
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(kind))
                .and_then(|t| t.target_state(state))
                .ok_or_else(|| {
                    Error::Validation(format!(
                        "work item type '{kind}' has no state to move #{number} to"
                    ))
                })?;
            ops.push(field_op("System.State", target));
        }
        if ops.is_empty() {
            return Ok(current);
        }
        let item: AzWorkItem = self
            .http
            .patch_bytes(
                &self.api(&format!("wit/workitems/{number}")),
                &[],
                JSON_PATCH,
                patch_bytes(&ops),
            )
            .await?;
        Ok(self.issue_model(&item, &types))
    }

    fn comments_path(&self, number: u64, suffix: &str) -> String {
        self.api_version(
            &format!("wit/workItems/{number}/comments{suffix}"),
            COMMENTS_VERSION,
        )
    }

    fn work_item_comment(&self, number: u64, raw: AzWorkItemComment) -> Comment {
        let id = raw.id().unwrap_or_default();
        let created_at = raw.created_date.unwrap_or_default();
        Comment {
            id: id.to_string(),
            body: raw.text.unwrap_or_default(),
            author: raw.created_by.unwrap_or_default().into_user(),
            created_at,
            updated_at: raw.modified_date.filter(|d| *d != created_at),
            reply_to: None,
            url: Some(format!("{}#{id}", self.work_item_url(number))),
        }
    }

    pub(super) async fn work_item_comments(&self, number: u64) -> Result<Vec<Comment>> {
        let path = self.comments_path(number, "");
        let mut comments = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut query = vec![("$top", "200".to_string()), ("order", "asc".to_string())];
            if let Some(ref t) = token {
                query.push(("continuationToken", t.clone()));
            }
            let page: AzWorkItemComments = self.http.get_json(&path, &query).await?;
            comments.extend(
                page.comments
                    .into_iter()
                    .filter(|c| !c.is_deleted)
                    .map(|c| self.work_item_comment(number, c)),
            );
            match page.continuation_token.filter(|t| !t.is_empty()) {
                Some(next) if token.as_ref() == Some(&next) => {
                    return Err(Error::Validation(format!(
                        "Azure DevOps returned a repeated continuation token for '{path}'"
                    )));
                }
                Some(next) => token = Some(next),
                None => return Ok(comments),
            }
        }
    }

    pub(super) async fn add_work_item_comment(&self, number: u64, body: &str) -> Result<Comment> {
        let raw: AzWorkItemComment = self
            .http
            .post_json(
                &self.comments_path(number, "?format=markdown"),
                &json!({ "text": body }),
            )
            .await?;
        Ok(self.work_item_comment(number, raw))
    }

    pub(super) async fn edit_work_item_comment(
        &self,
        number: u64,
        comment_id: &str,
        body: &str,
    ) -> Result<Comment> {
        let suffix = format!("/{}?format=markdown", encode_segment(comment_id));
        let raw: AzWorkItemComment = self
            .http
            .patch_json(
                &self.comments_path(number, &suffix),
                &json!({ "text": body }),
            )
            .await?;
        Ok(self.work_item_comment(number, raw))
    }

    pub(super) async fn remove_work_item_comment(
        &self,
        number: u64,
        comment_id: &str,
    ) -> Result<()> {
        let suffix = format!("/{}", encode_segment(comment_id));
        self.http.delete(&self.comments_path(number, &suffix)).await
    }

    fn reactions_path(&self, number: u64, comment_id: &str, suffix: &str) -> String {
        self.api_version(
            &format!(
                "wit/workItems/{number}/comments/{}/reactions{suffix}",
                encode_segment(comment_id)
            ),
            REACTIONS_VERSION,
        )
    }

    pub(super) async fn work_item_comment_reactions(
        &self,
        number: u64,
        comment_id: &str,
    ) -> Result<Vec<Reaction>> {
        let counts: AzList<AzReactionCount> = self
            .http
            .get_json(&self.reactions_path(number, comment_id, ""), &[])
            .await?;
        let mut reactions = Vec::new();
        for group in counts.value.into_iter().filter(|g| g.count > 0) {
            let path = self.reactions_path(
                number,
                comment_id,
                &format!("/{}/users", encode_segment(&group.kind)),
            );
            let users: Vec<AzIdentity> =
                paginate_skip(&self.http, &path, &[], ("$skip", "$top"), None, |_| true).await?;
            reactions.extend(users.into_iter().map(|u| Reaction {
                id: None,
                content: reaction_from_azure(&group.kind),
                user: Some(u.into_user()),
                created_at: None,
            }));
        }
        Ok(reactions)
    }

    /// Path of one reaction type of a comment; only six reactions exist.
    pub(super) fn reaction_path(
        &self,
        number: u64,
        comment_id: &str,
        content: &str,
    ) -> Result<String> {
        let kind = reaction_to_azure(content).ok_or_else(|| {
            Error::Validation(format!(
                "Azure DevOps has no '{content}' reaction (only +1, -1, laugh, hooray, confused \
                 and heart)"
            ))
        })?;
        Ok(self.reactions_path(number, comment_id, &format!("/{kind}")))
    }

    pub(super) async fn tags(&self) -> Result<Vec<String>> {
        #[derive(serde::Deserialize)]
        struct Tag {
            name: String,
        }
        let tags: AzList<Tag> = self.http.get_json(&self.api("wit/tags"), &[]).await?;
        let mut names: Vec<String> = Vec::with_capacity(tags.value.len());
        for tag in tags.value {
            if !names.contains(&tag.name) {
                names.push(tag.name);
            }
        }
        Ok(names)
    }

    pub(super) async fn iterations(&self, state: IssueStateFilter) -> Result<Vec<Milestone>> {
        fn flatten(node: AzIterationNode, prefix: &str, out: &mut Vec<Milestone>) {
            for child in node.children {
                let title = format!("{prefix}{}", child.name);
                out.push(milestone(&child, title.clone()));
                flatten(child, &format!("{title}\\"), out);
            }
        }
        let root: AzIterationNode = self
            .http
            .get_json(
                &self.api("wit/classificationnodes/Iterations"),
                &[("$depth", "100".to_string())],
            )
            .await?;
        let mut all = Vec::new();
        flatten(root, "", &mut all);
        all.retain(|m| match state {
            IssueStateFilter::All => true,
            IssueStateFilter::Open => m.state == "open",
            IssueStateFilter::Closed => m.state == "closed",
        });
        Ok(all)
    }

    pub(super) async fn create_iteration(&self, req: &CreateMilestone) -> Result<Milestone> {
        if req
            .description
            .as_deref()
            .is_some_and(|d| !d.trim().is_empty())
        {
            return Err(not_supported(
                "milestone description (iterations have none)",
            ));
        }
        let mut body = json!({ "name": req.title });
        if let Some(due) = req.due_on {
            body["attributes"] = json!({ "finishDate": due.to_rfc3339() });
        }
        let raw: AzIterationNode = self
            .http
            .post_json(&self.api("wit/classificationnodes/Iterations"), &body)
            .await?;
        let title = raw.name.clone();
        Ok(milestone(&raw, title))
    }
}
