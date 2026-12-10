//! The helper's v1-to-wire mapping (`apps/forge-helper/src/drivers/mapping.ts`,
//! `provider-writes.ts` `capabilityMetadata`, `pr-writes.ts` `failClosedPermissions` and
//! `pullRequestHoldReason`, `safeHttpUrl.ts`). A provider decodes its API into [ChangeRequest] (the
//! v1 `ProviderChangeRequestDetail` shape) and these build the exact wire JSON (the same keys and values;
//! `serde_json` maps keep keys sorted, so only values and presence are compared).

use serde_json::{Map, Value, json};

use super::markdown_lines::markdown_text_lines;
use crate::forge::ForgeError;

/// v1 `PullRequestActor`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Actor {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub is_bot: Option<bool>,
}

impl Actor {
    pub(in super::super) fn to_wire(&self) -> Value {
        let mut actor =
            json!({"login": self.login, "name": self.name, "avatarUrl": self.avatar_url});
        if let (Some(is_bot), Some(object)) = (self.is_bot, actor.as_object_mut()) {
            object.insert("isBot".to_owned(), json!(is_bot));
        }
        actor
    }
}

/// v1 `PullRequestCheck`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Check {
    pub name: String,
    /// `pending`, `action-required`, `success`, `failure`, `skipped`, `neutral` or `cancelled`.
    pub status: String,
    pub description: Option<String>,
    pub url: Option<String>,
    pub required: Option<bool>,
    pub placeholder: Option<bool>,
}

/// v1 `PullRequestLabel`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Label {
    pub name: String,
    pub color: Option<String>,
}

/// v1 `PullRequestMergeCapabilities`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct MergeCapabilities {
    pub merge: bool,
    pub squash: bool,
    pub rebase: bool,
    pub fast_forward: Option<bool>,
}

/// The fields of v1 `ProviderChangeRequestSummary` / `ProviderChangeRequestDetail` the helper
/// maps. `None` is "not reported" (the key is left out), as in the helper.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct ChangeRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub head_branch: String,
    pub base_branch: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub is_draft: Option<bool>,
    /// Copied as is; `None` is written as JSON null, as a v1 null was.
    pub updated_at: Option<String>,
    pub author: Option<Actor>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub changed_files: Option<u64>,
    pub review_decision: Option<String>,
    pub checks_state: Option<String>,
    pub mergeability: Option<String>,
    pub rebase_required: Option<bool>,
    /// `None`: the provider value had no `labels` array.
    pub labels: Option<Vec<Label>>,
    // Detail only.
    pub merge_state_status: Option<String>,
    pub behind_by: Option<u64>,
    pub body: String,
    pub head_sha: Option<String>,
    pub reviewers: Vec<Actor>,
    pub checks: Vec<Check>,
    pub merge_capabilities: MergeCapabilities,
    pub auto_merge_enabled: Option<bool>,
    pub auto_merge_method: Option<String>,
    pub workflow_approvals_required: Option<u64>,
}

fn is_control(c: char) -> bool {
    c.is_control()
}

/// `safeHttpUrl`: an http(s) URL with a host and no user info, as WHATWG serializes it.
pub(in super::super) fn safe_http_url(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw
            .chars()
            .any(|c| ('\u{0}'..='\u{1f}').contains(&c) || c == '\u{7f}' || c.is_whitespace())
    {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(str::is_empty)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url.to_string())
}

fn wire_labels(labels: &[Label]) -> Value {
    Value::Array(
        labels
            .iter()
            .take(20)
            .filter_map(|label| {
                let name = super::frames::js_trim(&label.name);
                let color_ok = label.color.as_deref().is_none_or(|color| {
                    color.len() == 6 && color.bytes().all(|b| b.is_ascii_hexdigit())
                });
                (!name.is_empty()
                    && label.name.len() <= 512
                    && !label.name.chars().any(is_control)
                    && color_ok)
                    .then(|| json!({"name": name, "color": label.color}))
            })
            .collect(),
    )
}

/// `toSummary`: the provider must answer for the requested pull request.
pub(in super::super) fn to_summary(
    host: &str,
    repository: &str,
    number: u64,
    value: &ChangeRequest,
    synced_at: &str,
) -> Result<Value, ForgeError> {
    if value.number != number {
        return Err(ForgeError::Transport);
    }
    let url = safe_http_url(&value.url).ok_or(ForgeError::Transport)?;
    let mut summary = Map::new();
    summary.insert("host".into(), json!(host));
    summary.insert("repository".into(), json!(repository));
    summary.insert("number".into(), json!(number));
    summary.insert("url".into(), json!(url));
    summary.insert("state".into(), json!(value.state));
    summary.insert("title".into(), json!(value.title));
    summary.insert("headBranch".into(), json!(value.head_branch));
    summary.insert("baseBranch".into(), json!(value.base_branch));
    summary.insert("isDraft".into(), json!(value.is_draft.unwrap_or(false)));
    summary.insert("updatedAt".into(), json!(value.updated_at));
    summary.insert("syncedAt".into(), json!(synced_at));
    if let Some(labels) = &value.labels {
        summary.insert("labels".into(), wire_labels(labels));
    }
    if let Some(author) = &value.author {
        summary.insert("author".into(), author.to_wire());
    }
    let optional = [
        ("additions", value.additions.map(Value::from)),
        ("deletions", value.deletions.map(Value::from)),
        ("changedFiles", value.changed_files.map(Value::from)),
        (
            "reviewDecision",
            value.review_decision.clone().map(Value::from),
        ),
        ("checksState", value.checks_state.clone().map(Value::from)),
        ("mergeability", value.mergeability.clone().map(Value::from)),
        ("rebaseRequired", value.rebase_required.map(Value::from)),
    ];
    for (key, field) in optional {
        if let Some(field) = field {
            summary.insert(key.into(), field);
        }
    }
    Ok(Value::Object(summary))
}

/// `toDetail` (the GitHub-only merge queue removal never applies here).
pub(in super::super) fn to_detail(
    host: &str,
    repository: &str,
    number: u64,
    value: &ChangeRequest,
    synced_at: &str,
) -> Result<Value, ForgeError> {
    let mut detail = Map::new();
    detail.insert(
        "summary".into(),
        to_summary(host, repository, number, value, synced_at)?,
    );
    if let Some(status) = &value.merge_state_status {
        detail.insert("mergeStateStatus".into(), json!(status));
    }
    if let Some(behind) = value.behind_by {
        detail.insert("behindBy".into(), json!(behind));
    }
    detail.insert("body".into(), json!(value.body));
    if let Some(head) = &value.head_sha {
        detail.insert("headSha".into(), json!(head));
    }
    detail.insert(
        "reviewers".into(),
        Value::Array(value.reviewers.iter().map(Actor::to_wire).collect()),
    );
    detail.insert(
        "checks".into(),
        Value::Array(
            value
                .checks
                .iter()
                .map(|check| {
                    let mut wire = json!({
                        "name": check.name,
                        "status": check.status,
                        "description": check.description,
                        "url": check.url.as_deref().and_then(safe_http_url),
                    });
                    if let Some(object) = wire.as_object_mut() {
                        if let Some(required) = check.required {
                            object.insert("required".into(), json!(required));
                        }
                        if let Some(placeholder) = check.placeholder {
                            object.insert("placeholder".into(), json!(placeholder));
                        }
                    }
                    wire
                })
                .collect(),
        ),
    );
    let merge = value.merge_capabilities;
    let mut capabilities =
        json!({"merge": merge.merge, "squash": merge.squash, "rebase": merge.rebase});
    if let (Some(fast_forward), Some(object)) = (merge.fast_forward, capabilities.as_object_mut()) {
        object.insert("fast-forward".into(), json!(fast_forward));
    }
    detail.insert("mergeCapabilities".into(), capabilities);
    Ok(Value::Object(detail))
}

/// `capabilityMetadata`: reported auto-merge and approval facts, and the routing account.
pub(in super::super) fn capability_metadata(
    value: &ChangeRequest,
    account_id: Option<&str>,
) -> Map<String, Value> {
    let mut metadata = Map::new();
    if let Some(account_id) = account_id {
        metadata.insert("accountId".into(), json!(account_id));
    }
    if let Some(enabled) = value.auto_merge_enabled {
        metadata.insert("autoMergeEnabled".into(), json!(enabled));
    }
    if let Some(method) = &value.auto_merge_method {
        metadata.insert("autoMergeMethod".into(), json!(method));
    }
    if let Some(required) = value.workflow_approvals_required {
        metadata.insert("workflowApprovalsRequired".into(), json!(required));
    }
    metadata
}

/// `failClosedPermissions`: unreported write permissions are false.
pub(in super::super) fn fail_closed_permissions(
    mut viewer: Map<String, Value>,
) -> Map<String, Value> {
    for key in ["labels", "editChangeRequest", "maintainerEdits"] {
        let granted = viewer.get(key) == Some(&Value::Bool(true));
        viewer.insert(key.into(), json!(granted));
    }
    viewer
}

/// `pullRequestHoldReason`: a draft, a hold label, or a description line that starts with HOLD.
pub(in super::super) fn hold_reason(value: &ChangeRequest) -> Option<&'static str> {
    if value.is_draft == Some(true) {
        return Some("draft");
    }
    const HOLDS: [&str; 4] = ["hold", "on-hold", "do-not-merge", "dont-merge"];
    let normalized = |name: &str| {
        let lowered: String = super::frames::js_trim(name)
            .to_lowercase()
            .chars()
            .filter(|c| *c != '\'' && *c != '\u{2019}')
            .collect();
        let mut dashed = String::with_capacity(lowered.len());
        let mut in_run = false;
        for c in lowered.chars() {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                dashed.push(c);
                in_run = false;
            } else if !in_run {
                dashed.push('-');
                in_run = true;
            }
        }
        // `replaceAll(/^-|-$/g, "")` removes one dash at each end.
        let trimmed = dashed.strip_prefix('-').unwrap_or(&dashed);
        let trimmed = trimmed.strip_suffix('-').unwrap_or(trimmed);
        trimmed.to_owned()
    };
    if value
        .labels
        .iter()
        .flatten()
        .any(|label| HOLDS.contains(&normalized(&label.name).as_str()))
    {
        return Some("label");
    }
    let starts_with_hold = |line: &str| {
        line.strip_prefix("HOLD").is_some_and(|rest| {
            rest.chars()
                .next()
                .is_none_or(|next| !(next.is_ascii_alphanumeric() || next == '_'))
        })
    };
    markdown_text_lines(&value.body)
        .iter()
        .any(|line| starts_with_hold(line))
        .then_some("description")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change() -> ChangeRequest {
        ChangeRequest {
            number: 7,
            title: "Fix".into(),
            url: "https://forge.example/acme/web/pull-requests/7".into(),
            head_branch: "feature".into(),
            base_branch: "main".into(),
            state: "open".into(),
            updated_at: Some("2026-01-01T00:00:00Z".into()),
            ..ChangeRequest::default()
        }
    }

    #[test]
    fn summary_keeps_helper_keys_and_absence() {
        let mut value = change();
        value.labels = Some(vec![
            Label {
                name: " ok ".into(),
                color: Some("a1b2c3".into()),
            },
            Label {
                name: "bad".into(),
                color: Some("red".into()),
            },
        ]);
        let summary = to_summary("forge.example", "acme/web", 7, &value, "now").unwrap();
        let mut keys: Vec<&str> = summary
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "baseBranch",
                "headBranch",
                "host",
                "isDraft",
                "labels",
                "number",
                "repository",
                "state",
                "syncedAt",
                "title",
                "updatedAt",
                "url"
            ]
        );
        assert_eq!(
            summary["labels"],
            json!([{"name": "ok", "color": "a1b2c3"}])
        );
        assert_eq!(
            to_summary("forge.example", "acme/web", 8, &value, "now"),
            Err(ForgeError::Transport)
        );
    }

    #[test]
    fn unsafe_urls_are_refused() {
        assert_eq!(safe_http_url("https://a.example/x y"), None);
        assert_eq!(safe_http_url("https://u:p@a.example/"), None);
        assert_eq!(safe_http_url("javascript:alert(1)"), None);
        assert_eq!(
            safe_http_url("HTTPS://A.example"),
            Some("https://a.example/".into())
        );
    }

    #[test]
    fn hold_reasons_follow_the_helper() {
        let mut value = change();
        assert_eq!(hold_reason(&value), None);
        value.labels = Some(vec![Label {
            name: "Don’t merge".into(),
            color: None,
        }]);
        assert_eq!(hold_reason(&value), Some("label"));
        value.labels = None;
        value.body = "Intro\n\nHOLD until Friday".into();
        assert_eq!(hold_reason(&value), Some("description"));
        value.body = "HOLDING".into();
        assert_eq!(hold_reason(&value), None);
        value.is_draft = Some(true);
        assert_eq!(hold_reason(&value), Some("draft"));
    }

    #[test]
    fn permissions_fail_closed() {
        let viewer = json!({"actions": [], "labels": "yes", "editChangeRequest": true});
        let closed = fail_closed_permissions(viewer.as_object().cloned().unwrap());
        assert_eq!(
            Value::Object(closed),
            json!({"actions": [], "labels": false, "editChangeRequest": true, "maintainerEdits": false})
        );
    }
}
