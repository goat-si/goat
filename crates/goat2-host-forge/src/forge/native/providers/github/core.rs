//! Pull request core shared by GitHub reads and writes (v1 `getChangeRequest`).
//!
//! The returned value is an owned snapshot: it must not mix checks from another head revision.

use super::api;
use super::transport::{Ctx, GhError, Graphql};
use serde::Serialize;
use serde_json::{Value, json};

#[path = "core_checks.rs"]
mod checks;
#[path = "core_query.rs"]
mod query;

/// A provider check, including the URL used by rerun actions and the optional required marker.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Check {
    pub name: String,
    pub status: String,
    pub description: Option<String>,
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<bool>,
}

/// Provider detail; field names follow `ProviderChangeRequestDetail` at the helper boundary.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangeRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub body: String,
    pub state: String,
    pub is_draft: bool,
    pub head_branch: String,
    pub base_branch: String,
    pub head_sha: Option<String>,
    pub head_repository_name_with_owner: Option<String>,
    pub is_cross_repository: bool,
    pub maintainer_can_modify: bool,
    pub labels: Vec<Value>,
    pub labels_complete: bool,
    pub checks: Vec<Check>,
    pub checks_state: Option<String>,
    pub reviewers: Vec<Value>,
    pub viewer_permissions: Value,
    pub viewer_access: Value,
    pub merge_capabilities: Value,
    pub merge_state_status: String,
    pub updated_at: String,
    pub author: Option<Value>,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub review_decision: Option<String>,
    pub mergeability: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind_by: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_queue_removal: Option<Value>,
    pub auto_merge_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_merge_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_approvals_required: Option<usize>,
    pub checks_truncated: bool,
    pub base_comparison: String,
}

/// The raw core request. Comparison-only NOT_FOUND is explicitly tolerated by the transport,
/// while any malformed body still fails the mapping.
async fn core_query(cx: &Ctx, host: &str, repository: &str, number: u64) -> Result<Value, GhError> {
    let (owner, name) = api::split_repository(repository).ok_or(GhError::Invalid)?;
    let github_com = host.eq_ignore_ascii_case("github.com");
    let vars = json!({"owner":owner,"name":name,"number":number,"headRef":format!("refs/pull/{number}/head"),"required":github_com,"requestedReviewers":100,"mergeQueue":github_com});
    let mut query = Graphql::new("getPullRequestDetail", query::CORE, "PullRequestCore", vars);
    query.tolerate_missing_pull_ref = true;
    match cx.graphql(query.clone()).await {
        Err(GhError::Failed {
            status: 200,
            ref types,
            ref paths,
            ..
        }) if !types.is_empty()
            && paths.len() == types.len()
            && paths.iter().zip(types).all(|(path, kind)| {
                let Some(path) = path else {
                    return false;
                };
                let reviewer = path.len() == 6
                    && path[0] == "repository"
                    && path[1] == "pullRequest"
                    && path[2] == "reviewRequests"
                    && path[3] == "nodes"
                    && path[4].as_u64().is_some()
                    && path[5] == "requestedReviewer";
                (kind.as_deref() == Some("FORBIDDEN") && reviewer)
                    || (kind.as_deref() == Some("NOT_FOUND")
                        && path
                            == &vec![
                                json!("repository"),
                                json!("pullRequest"),
                                json!("baseRef"),
                                json!("compare"),
                            ])
            }) =>
        {
            query.variables["requestedReviewers"] = json!(0);
            cx.graphql(query).await
        }
        result => result,
    }
}

fn text<'a>(item: &'a Value, field: &str) -> Result<&'a str, GhError> {
    item.get(field)
        .and_then(Value::as_str)
        .ok_or(GhError::Invalid)
}

fn boolean(item: &Value, field: &str) -> Result<bool, GhError> {
    item.get(field)
        .and_then(Value::as_bool)
        .ok_or(GhError::Invalid)
}

fn integer(item: &Value, field: &str) -> Result<u64, GhError> {
    item.get(field)
        .and_then(Value::as_u64)
        .ok_or(GhError::Invalid)
}

fn nullable_text(item: &Value, field: &str) -> Option<String> {
    item.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn workflow_run_id(check: &Check) -> Option<u64> {
    let url = check.url.as_deref()?;
    let tail = url.split_once("/actions/runs/")?.1;
    let digits = tail.split('/').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn validate_core(repo: &Value, pr: &Value) -> Result<(), GhError> {
    for field in ["viewerPermission", "pullRequest"] {
        repo.get(field).ok_or(GhError::Invalid)?;
    }
    for field in ["state", "createdAt", "updatedAt", "headRefOid"] {
        text(pr, field)?;
    }
    for field in [
        "mergedAt",
        "closedAt",
        "headRepositoryOwner",
        "headRepository",
        "headRef",
        "author",
        "autoMergeRequest",
        "baseRef",
        "reviewRequests",
        "labels",
        "commits",
        "reviewDecision",
    ] {
        pr.get(field).ok_or(GhError::Invalid)?;
    }
    if !matches!(pr["state"].as_str(), Some("OPEN" | "CLOSED" | "MERGED"))
        || !matches!(
            pr["mergeable"].as_str(),
            Some("MERGEABLE" | "CONFLICTING" | "UNKNOWN")
        )
    {
        return Err(GhError::Invalid);
    }
    for field in ["mergedAt", "closedAt"] {
        if !pr[field].is_null() && !pr[field].is_string() {
            return Err(GhError::Invalid);
        }
    }
    let commits = pr["commits"].get("nodes").ok_or(GhError::Invalid)?;
    if !commits.is_null() && !commits.is_array() {
        return Err(GhError::Invalid);
    }
    if !pr["labels"].is_null() {
        integer(&pr["labels"], "totalCount")?;
        boolean(&pr["labels"]["pageInfo"], "hasNextPage")?;
        let nodes = pr["labels"].get("nodes").ok_or(GhError::Invalid)?;
        if !nodes.is_null() {
            for node in nodes.as_array().ok_or(GhError::Invalid)? {
                if node.is_null() {
                    continue;
                }
                text(node, "name")?;
                text(node, "color")?;
                node.get("description").ok_or(GhError::Invalid)?;
            }
        }
    }
    Ok(())
}

/// Reads a pull request with the credential already pinned to `cx`.
pub(crate) async fn change_request(
    cx: &Ctx,
    host: &str,
    repository: &str,
    number: u64,
) -> Result<ChangeRequest, GhError> {
    let data = core_query(cx, host, repository, number).await?;
    let repo = data.get("repository").ok_or(GhError::Invalid)?;
    if repo.is_null() {
        return Err(GhError::NotFound {
            messages: Vec::new(),
        });
    }
    let pr = repo.get("pullRequest").ok_or(GhError::Invalid)?;
    if pr.is_null() {
        return Err(GhError::NotFound {
            messages: Vec::new(),
        });
    }
    validate_core(repo, pr)?;
    let state = if pr["mergedAt"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
        || pr["state"] == "MERGED"
    {
        "merged"
    } else if pr["state"] == "CLOSED" {
        "closed"
    } else {
        "open"
    }
    .to_owned();
    let labels = &pr["labels"];
    let nodes = labels.get("nodes").and_then(Value::as_array);
    let labels_complete = nodes.is_some_and(|nodes| {
        labels["pageInfo"]["hasNextPage"] == false
            && labels["totalCount"].as_u64() == Some(nodes.len() as u64)
            && nodes.len() <= 100
            && nodes.iter().all(|l| {
                l["name"]
                    .as_str()
                    .is_some_and(|n| !n.trim().is_empty() && !n.chars().any(char::is_control))
                    && l["color"]
                        .as_str()
                        .is_some_and(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit()))
            })
    });
    let labels = nodes.into_iter().flatten().filter_map(|label| {
        let name = nullable_text(label, "name")?;
        Some(json!({"name":name,"color":nullable_text(label,"color"),"description":nullable_text(label,"description")}))
    }).collect();
    let caps = json!({"merge":boolean(repo,"mergeCommitAllowed")?,"squash":boolean(repo,"squashMergeAllowed")?,"rebase":boolean(repo,"rebaseMergeAllowed")?});
    let mergeability = match text(pr, "mergeable")? {
        "MERGEABLE" => "mergeable",
        "CONFLICTING" => "conflicting",
        _ => "unknown",
    }
    .to_owned();
    let review_decision = match pr["reviewDecision"].as_str() {
        Some("APPROVED") => Some("approved"),
        Some("CHANGES_REQUESTED") => Some("changes-requested"),
        Some("REVIEW_REQUIRED") => Some("review-required"),
        _ => None,
    }
    .map(str::to_owned);
    let merge_state_status = text(pr, "mergeStateStatus")?.to_owned();
    let head_sha = nullable_text(pr, "headRefOid");
    let head_repository_name_with_owner = nullable_text(&pr["headRepository"], "nameWithOwner");
    let cross = boolean(pr, "isCrossRepository")?;
    let (mut checks, checks_state, checks_truncated) =
        checks::read(cx, host, repository, number, pr).await?;
    let mut approval_checks = Vec::new();
    let mut approvals_unavailable = false;
    if state == "open" && cross {
        match (
            head_sha.as_deref(),
            nullable_text(&pr["headRepositoryOwner"], "login"),
        ) {
            (Some(head), Some(owner)) => match checks::approvals(
                cx,
                repository,
                number,
                head,
                text(pr, "headRefName")?,
                &owner,
            )
            .await
            {
                Ok(found) => approval_checks = found,
                Err(error) if error.is_rate_limited() || error.fence().is_some() => {
                    return Err(error);
                }
                Err(_) => approvals_unavailable = true,
            },
            _ => approvals_unavailable = true,
        }
    }
    if state == "open"
        && let Some(head) = &head_sha
    {
        match checks::unfinished(cx, repository, head).await {
            Ok(runs) => {
                let represented: std::collections::HashSet<_> = checks
                    .iter()
                    .filter(|c| matches!(c.status.as_str(), "pending" | "action-required"))
                    .filter_map(workflow_run_id)
                    .collect();
                checks.extend(
                    runs.into_iter()
                        .filter_map(|(id, run)| (!represented.contains(&id)).then_some(run)),
                );
            }
            Err(error) if error.is_rate_limited() || error.fence().is_some() => return Err(error),
            Err(_) => {}
        }
    }
    let workflow_approvals_required = (!approvals_unavailable).then_some(approval_checks.len());
    let represented: std::collections::HashSet<_> = checks
        .iter()
        .filter(|c| c.status == "action-required")
        .filter_map(workflow_run_id)
        .collect();
    checks.extend(
        approval_checks
            .into_iter()
            .filter_map(|(id, run)| (!represented.contains(&id)).then_some(run)),
    );
    if approvals_unavailable {
        checks.push(Check {
            name: "Workflow approval status".into(),
            status: "action-required".into(),
            description: Some(
                "GitHub could not determine whether workflows are awaiting approval.".into(),
            ),
            url: None,
            required: None,
            placeholder: Some(true),
        });
    }
    let viewer_permission = &repo["viewerPermission"];
    let can_write = viewer_permission.is_null()
        || matches!(
            viewer_permission.as_str(),
            Some("WRITE" | "MAINTAIN" | "ADMIN")
        );
    let can_triage = can_write || viewer_permission == "TRIAGE";
    let can_update = boolean(pr, "viewerCanUpdate")?;
    let did_author = boolean(pr, "viewerDidAuthor")?;
    let update_branch = state == "open"
        && boolean(pr, "viewerCanUpdateBranch")?
        && !pr["baseRef"]["compare"].is_null();
    let delete_branch = !pr["headRef"].is_null()
        && (pr["headRepository"]["viewerPermission"].is_null()
            || matches!(
                pr["headRepository"]["viewerPermission"].as_str(),
                Some("WRITE" | "MAINTAIN" | "ADMIN")
            ))
        && !pr["headRepository"].is_null();
    let can_merge_now = matches!(
        merge_state_status.as_str(),
        "CLEAN" | "HAS_HOOKS" | "UNSTABLE"
    );
    let auto_merge_allowed = boolean(repo, "autoMergeAllowed")?;
    let viewer_access = json!({"canWrite":can_write,"canTriage":can_triage,"canUpdate":can_update,"didAuthor":did_author,"canDeleteBranch":delete_branch,"canMergeNow":can_merge_now,"autoMergeAllowed":auto_merge_allowed,"mergeCapabilities":caps});
    let mut actions: Vec<&str> = Vec::new();
    if delete_branch {
        actions.push("delete-branch");
    }
    if can_write {
        actions.push("merge");
        if auto_merge_allowed && !can_merge_now {
            actions.push("enable-auto-merge");
        }
        actions.extend(["disable-auto-merge", "revert", "approve-workflows"]);
    }
    if can_update {
        actions.extend(["ready", "draft", "close", "reopen"]);
    }
    if update_branch {
        actions.push("update-branch");
    }
    let can_edit_maintainer = state == "open"
        && cross
        && did_author
        && pr["headRepositoryOwner"]["__typename"] == "User"
        && !pr["headRepository"].is_null()
        && !pr["headRef"].is_null();
    let mut viewer_permissions = json!({"actions":actions,"comment":true,"resolve":can_write || did_author,"verdicts":if did_author { vec!["comment"] } else { vec!["comment","approve","request-changes"] },"requestReviewers":can_write,"labels":can_triage,"maintainerEdits":can_edit_maintainer});
    if can_write {
        viewer_permissions["stackRebase"] = json!(true);
    }
    if update_branch {
        viewer_permissions["updateMethods"] = json!(["merge", "rebase"]);
    }
    let reviewers = pr.pointer("/reviewRequests/nodes").and_then(Value::as_array).into_iter().flatten().filter_map(|v| {
        let reviewer = &v["requestedReviewer"];
        let login = nullable_text(reviewer,"login").or_else(|| nullable_text(reviewer,"combinedSlug"))?;
        Some(json!({"login":login,"name":if reviewer["__typename"] == "Team" { nullable_text(reviewer,"teamName") } else { None },"avatarUrl":if reviewer["__typename"] == "Team" { nullable_text(reviewer,"teamAvatarUrl") } else { None }}))
    }).collect();
    let author = if pr["author"].is_null() {
        None
    } else {
        let login = text(&pr["author"], "login")?.trim();
        if login.is_empty() {
            None
        } else {
            let avatar = nullable_text(&pr["author"], "avatarUrl").or_else(|| {
                (login.len() <= 39
                    && login
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && login
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                .then(|| format!("https://{host}/{login}.png?size=80"))
            });
            let mut actor = json!({"login":login,"name":nullable_text(&pr["author"],"name"),"avatarUrl":avatar});
            if pr["author"]["__typename"] == "Bot" {
                actor["isBot"] = json!(true);
            }
            Some(actor)
        }
    };
    let merge_queue_removal = pr
        .pointer("/mergeQueueRemovals/nodes")
        .and_then(Value::as_array)
        .and_then(|nodes| nodes.last())
        .filter(|v| v.get("id").is_some())
        .map(
            |v| json!({"id":v["id"],"removedAt":v["createdAt"],"reason":nullable_text(v,"reason")}),
        );
    let behind_by = if state == "open" {
        pr.pointer("/baseRef/compare/behindBy")
            .and_then(Value::as_u64)
    } else {
        None
    };
    let base_comparison = match behind_by {
        Some(0) => "up-to-date",
        Some(_) => "behind",
        None => "unknown",
    }
    .to_owned();
    let auto_merge_enabled = !pr["autoMergeRequest"].is_null();
    let auto_merge_method = match pr["autoMergeRequest"]["mergeMethod"].as_str() {
        Some("MERGE") => Some("merge"),
        Some("SQUASH") => Some("squash"),
        Some("REBASE") => Some("rebase"),
        _ => None,
    }
    .map(str::to_owned);
    Ok(ChangeRequest {
        number: integer(pr, "number")?,
        title: text(pr, "title")?.into(),
        url: text(pr, "url")?.into(),
        body: text(pr, "body")?.into(),
        state,
        is_draft: boolean(pr, "isDraft")?,
        head_branch: text(pr, "headRefName")?.into(),
        base_branch: text(pr, "baseRefName")?.into(),
        head_sha,
        head_repository_name_with_owner,
        is_cross_repository: cross,
        maintainer_can_modify: boolean(pr, "maintainerCanModify")?,
        labels,
        labels_complete,
        checks,
        checks_state,
        reviewers,
        viewer_permissions,
        viewer_access,
        merge_capabilities: caps,
        merge_state_status,
        updated_at: text(pr, "updatedAt")?.into(),
        author,
        additions: integer(pr, "additions")?,
        deletions: integer(pr, "deletions")?,
        changed_files: integer(pr, "changedFiles")?,
        review_decision,
        mergeability,
        behind_by,
        merge_queue_removal,
        auto_merge_enabled,
        auto_merge_method,
        workflow_approvals_required,
        checks_truncated,
        base_comparison,
    })
}
