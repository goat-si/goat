//! Optional detail reads and merge queue preconditions from the GitHub forge helper.

use crate::forge::ForgeError;
use serde_json::{Value, json};

/// Merge queue state tied to the head used by a detail read or write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergeQueueState {
    pub id: String,
    pub head_sha: String,
    pub queue_enabled: bool,
    pub auto_merge_allowed: bool,
    pub queued: bool,
    pub entry_state: Option<String>,
}

/// Decode GitHub's merge queue response; unknown or incomplete data is unavailable.
pub(crate) fn parse_merge_queue_response(value: &Value) -> Option<MergeQueueState> {
    let repo = value.get("repository")?.as_object()?;
    let auto_merge_allowed = repo.get("autoMergeAllowed")?.as_bool()?;
    let pr = repo.get("pullRequest")?.as_object()?;
    let id = pr.get("id")?.as_str().filter(|v| !v.is_empty())?.to_owned();
    let head_sha = pr.get("headRefOid")?.as_str()?.to_owned();
    let queue_enabled = pr.get("isMergeQueueEnabled")?.as_bool()?;
    let entry = pr.get("mergeQueueEntry")?;
    let entry_state = if entry.is_null() {
        None
    } else {
        Some(
            entry
                .get("state")?
                .as_str()
                .filter(|v| !v.is_empty())?
                .to_owned(),
        )
    };
    Some(MergeQueueState {
        id,
        head_sha,
        queue_enabled,
        auto_merge_allowed,
        queued: entry_state.is_some(),
        entry_state,
    })
}

/// Build a single enqueue/dequeue mutation after checking the current queue state and head.
pub(crate) fn queue_mutation_for(
    state: &MergeQueueState,
    action: &str,
    head: &str,
) -> Result<Value, ForgeError> {
    if state.id.is_empty()
        || head.len() != 40
        || !head
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || state.head_sha != head
        || !state.queue_enabled
    {
        return Err(ForgeError::WritePrecondition);
    }
    match action {
        "enqueue" if !state.queued && !state.auto_merge_allowed => {
            Ok(json!({"action":"enqueue", "pullRequestId":state.id, "expectedHeadOid":head}))
        }
        "dequeue" if state.queued => Ok(json!({"action":"dequeue", "pullRequestId":state.id})),
        _ => Err(ForgeError::WritePrecondition),
    }
}

/// GitHub must name an entry in the mutation payload to confirm success.
pub(crate) fn queue_mutation_succeeded(value: &Value, field: &str) -> bool {
    value
        .get(field)
        .and_then(|v| v.get("mergeQueueEntry"))
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty())
}

/// Remaining budget for an optional detail read (20 seconds overall, at most 5 seconds per read).
pub(crate) fn closing_issues_budget_ms(elapsed_ms: u64) -> u64 {
    let left = 20_000_u64.saturating_sub(elapsed_ms);
    if left < 250 { 0 } else { left.min(5_000) }
}

/// Validate and bound closing issue references before returning them in a detail response.
pub(crate) fn bounded_closing_issues(value: &Value, host: &str) -> Option<Value> {
    let total = value
        .get("totalCount")?
        .as_u64()
        .filter(|v| *v <= u32::MAX as u64)?;
    let rows = value
        .get("issues")?
        .as_array()
        .filter(|v| v.len() <= 10 && v.len() as u64 <= total)?;
    let expected = url::Url::parse(&format!("https://{host}")).ok()?;
    if !expected.username().is_empty()
        || expected.password().is_some()
        || expected.path() != "/"
        || expected.query().is_some()
        || expected.fragment().is_some()
    {
        return None;
    }
    let mut issues = Vec::new();
    for issue in rows {
        issue
            .get("number")?
            .as_u64()
            .filter(|n| *n > 0 && *n <= u32::MAX as u64)?;
        if !matches!(issue.get("state")?.as_str()?, "open" | "closed") {
            return None;
        }
        let raw_url = issue
            .get("url")?
            .as_str()
            .filter(|v| !v.is_empty() && v.trim() == *v && v.encode_utf16().count() <= 4096)?;
        let url = url::Url::parse(raw_url).ok()?;
        if url.scheme() != "https"
            || url.host_str()? != expected.host_str()?
            || url.port_or_known_default() != expected.port_or_known_default()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        let repository = issue.get("repository")?.as_str()?;
        let parts: Vec<_> = repository.split('/').collect();
        if parts.len() != 2
            || parts.iter().any(|part| {
                part.is_empty()
                    || part.len() > 100
                    || *part == "."
                    || *part == ".."
                    || !part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            })
        {
            return None;
        }
        let title = issue.get("title")?.as_str()?;
        let title = if title.chars().count() > 256 {
            format!("{}…", title.chars().take(255).collect::<String>())
        } else {
            title.to_owned()
        };
        let mut row = issue.clone();
        row["title"] = json!(title);
        issues.push(row);
    }
    Some(json!({"totalCount": total, "issues": issues}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closing_issues_are_bounded_and_budgeted() {
        assert_eq!(closing_issues_budget_ms(0), 5_000);
        assert_eq!(closing_issues_budget_ms(19_750), 250);
        assert_eq!(closing_issues_budget_ms(19_751), 0);
        let value = json!({"totalCount": 1, "issues": [{"number": 7, "state": "open", "title": "x".repeat(257), "url": "https://github.com/acme/web/issues/7", "repository": "acme/web"}]});
        let Some(result) = bounded_closing_issues(&value, "github.com") else {
            panic!("valid issue")
        };
        assert_eq!(
            result["issues"][0]["title"]
                .as_str()
                .map(|s| s.chars().count()),
            Some(256)
        );
        assert!(bounded_closing_issues(&value, "other.example").is_none());
    }
    #[test]
    fn queue_write_checks_head_and_state() {
        let head = "abcdef6789012345678901234567890123456789";
        let value = json!({"repository":{"autoMergeAllowed":false,"pullRequest":{"id":"PR_1","headRefOid":head,"isMergeQueueEnabled":true,"mergeQueueEntry":null}}});
        let Some(mut state) = parse_merge_queue_response(&value) else {
            panic!("valid state")
        };
        assert!(queue_mutation_for(&state, "enqueue", head).is_ok());
        assert_eq!(
            queue_mutation_for(&state, "dequeue", head),
            Err(ForgeError::WritePrecondition)
        );
        assert_eq!(
            queue_mutation_for(&state, "enqueue", &head.to_uppercase()),
            Err(ForgeError::WritePrecondition)
        );
        state.queued = true;
        assert!(queue_mutation_for(&state, "dequeue", head).is_ok());
        assert_eq!(
            queue_mutation_for(&state, "enqueue", head),
            Err(ForgeError::WritePrecondition)
        );
        assert!(!queue_mutation_succeeded(
            &json!({"enqueuePullRequest":{"mergeQueueEntry":null}}),
            "enqueuePullRequest"
        ));
        assert!(queue_mutation_succeeded(
            &json!({"enqueuePullRequest":{"mergeQueueEntry":{"id":"E"}}}),
            "enqueuePullRequest"
        ));
    }
}

#[path = "detail_policy.rs"]
mod policy;
pub(crate) use policy::required_policy;

use super::transport::{Ctx, GhError, Graphql};

/// Read queue state for this pull request through the authenticated GitHub transport.
pub(crate) async fn merge_queue_state(
    cx: &Ctx,
    _host: &str,
    repository: &str,
    number: u64,
) -> Result<MergeQueueState, GhError> {
    let (owner, name) = super::api::split_repository(repository).ok_or(GhError::Invalid)?;
    let data = cx
        .graphql(Graphql::new(
            "mergeQueueState",
            include_str!("detail_MergeQueueState.graphql"),
            "MergeQueueState",
            json!({"owner":owner,"name":name,"number":number}),
        ))
        .await?;
    parse_merge_queue_response(&data).ok_or(GhError::Invalid)
}

/// Enqueue a pull request node at the expected head; callers validate write preconditions.
pub(crate) async fn enqueue(
    cx: &Ctx,
    pull_request_id: &str,
    expected_head: &str,
) -> Result<Value, GhError> {
    cx.graphql(Graphql::new("mergeQueueMutation", "mutation EnqueuePullRequest($id:ID!$head:GitObjectID!){enqueuePullRequest(input:{pullRequestId:$id expectedHeadOid:$head}){mergeQueueEntry{id}}}", "EnqueuePullRequest", json!({"id":pull_request_id,"head":expected_head}))).await
}
/// Dequeue a pull request node; callers validate write preconditions.
pub(crate) async fn dequeue(cx: &Ctx, pull_request_id: &str) -> Result<Value, GhError> {
    cx.graphql(Graphql::new("mergeQueueMutation", "mutation DequeuePullRequest($id:ID!){dequeuePullRequest(input:{id:$id}){mergeQueueEntry{id}}}", "DequeuePullRequest", json!({"id":pull_request_id}))).await
}

pub(crate) async fn closing_issues(
    cx: &Ctx,
    host: &str,
    repository: &str,
    number: u64,
) -> Option<Value> {
    let (owner, name) = super::api::split_repository(repository)?;
    let mut q = Graphql::new(
        "getPullRequestClosingIssues",
        include_str!("detail_PullRequestClosingIssues.graphql"),
        "PullRequestClosingIssues",
        json!({"owner":owner,"name":name,"number":number}),
    );
    q.allow_reserve = true;
    let data = cx.graphql(q).await.ok()?;
    let conn = data.pointer("/repository/pullRequest/closingIssuesReferences")?;
    let rows = conn.get("nodes")?.as_array()?;
    let mut issues = Vec::new();
    for row in rows {
        if row.is_null() {
            continue;
        }
        let state = match row.get("state")?.as_str()? {
            "OPEN" => "open",
            "CLOSED" => "closed",
            _ => return None,
        };
        issues.push(json!({"number":row.get("number")?,"title":row.get("title")?,"state":state,"url":row.get("url")?,"repository":row.pointer("/repository/nameWithOwner")?}));
    }
    bounded_closing_issues(
        &json!({"totalCount":conn.get("totalCount")?,"issues":issues}),
        host,
    )
}
