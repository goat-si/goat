//! The helper's closed DTOs for GitLab answers (`apps/forge-helper/src/drivers/mapping.ts`,
//! `checkout-info.ts`, `safeHttpUrl.ts`) and the answer checks `gitlab.ts` applies to them.

use serde_json::{Value, json};

use super::model::{Check, MergeRequest};

/// The pull request a call is about, as the request named it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MrKey {
    pub host: String,
    pub repository: String,
    pub number: u32,
}

/// v1 `GitLabMergeRequestListState` (pr.get only).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ListState {
    /// `PullRequestReviewDecision`; `None` covers both absent and `null`.
    pub review_decision: Option<String>,
    /// `PullRequestChecksState`; `None` is `null`.
    pub checks_state: Option<String>,
}

/// `PullRequestMergeCapabilities` (`gitLabMergeRequestJson.ts` decodeProjectMergeCapabilitiesJson).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MergeCapabilities {
    pub merge: bool,
    pub squash: bool,
    pub rebase: bool,
}

impl MergeCapabilities {
    pub fn to_json(self) -> Value {
        json!({"merge": self.merge, "squash": self.squash, "rebase": self.rebase})
    }
}

/// `new Date().toISOString()`.
pub(crate) fn synced_at() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// v1 `safeHttpUrl`: an http(s) URL with a host and no credentials, as WHATWG serializes it.
pub(crate) fn safe_http_url(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none_or(str::is_empty)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(parsed.to_string())
}

/// `gitlab.ts` `matchesPullRequestUrl`: the answer names exactly the requested merge request on the
/// admitted origin.
pub(crate) fn matches_pull_request_url(value: &str, key: &MrKey, origin: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    if url.origin().ascii_serialization() != origin
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let Ok(path) = percent_decode(url.path()) else {
        return false;
    };
    path.strip_suffix('/').unwrap_or(&path)
        == format!("/{}/-/merge_requests/{}", key.repository, key.number)
}

/// `decodeURIComponent`: a malformed escape or non-UTF-8 result is an error.
pub(crate) fn percent_decode(value: &str) -> Result<String, ()> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes.get(index + 1..index + 3).ok_or(())?;
            let text = std::str::from_utf8(hex).map_err(|_| ())?;
            out.push(u8::from_str_radix(text, 16).map_err(|_| ())?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

/// The helper's `containsCredential` (server side): any string or object key anywhere in the
/// answer that contains the token.
pub(crate) fn contains_credential(value: &Value, token: &str) -> bool {
    match value {
        Value::String(text) => !token.is_empty() && text.contains(token),
        Value::Array(items) => items.iter().any(|item| contains_credential(item, token)),
        Value::Object(map) => map.iter().any(|(key, item)| {
            (!token.is_empty() && key.contains(token)) || contains_credential(item, token)
        }),
        _ => false,
    }
}

fn label_ok(name: &str, color: Option<&str>) -> bool {
    !name.trim().is_empty()
        && name.len() <= 512
        && !name.chars().any(char::is_control)
        && color.is_none_or(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `mapping.ts` `toSummary`. `None` where the helper answers `transport` (another number, an
/// unsafe URL). `counts` is false for a v1 summary without line counts (`gitLabActionSummary`).
pub(crate) fn to_summary(
    key: &MrKey,
    mr: &MergeRequest,
    list: Option<&ListState>,
    counts: bool,
    synced_at: &str,
) -> Option<Value> {
    if mr.number != i64::from(key.number) {
        return None;
    }
    let url = safe_http_url(Some(&mr.url))?;
    let labels: Vec<Value> = mr
        .labels
        .iter()
        .take(20)
        .filter(|label| label_ok(&label.name, label.color.as_deref()))
        .map(|label| json!({"name": label.name.trim(), "color": label.color}))
        .collect();
    let mut summary = json!({
        "host": key.host,
        "repository": key.repository,
        "number": key.number,
        "url": url,
        "state": mr.state,
        "title": mr.title,
        "headBranch": mr.head_branch,
        "baseBranch": mr.base_branch,
        "isDraft": mr.is_draft,
        "updatedAt": mr.updated_at,
        "syncedAt": synced_at,
        "labels": labels,
        "mergeability": mr.mergeability,
    });
    if let Some(author) = &mr.author {
        summary["author"] = author.to_json();
    }
    if counts {
        summary["additions"] = json!(mr.additions);
        summary["deletions"] = json!(mr.deletions);
        summary["changedFiles"] = json!(mr.changed_files);
    }
    if let Some(list) = list {
        if let Some(decision) = &list.review_decision {
            summary["reviewDecision"] = json!(decision);
        }
        if let Some(state) = &list.checks_state {
            summary["checksState"] = json!(state);
        }
    }
    if let Some(rebase) = mr.rebase_required {
        summary["rebaseRequired"] = json!(rebase);
    }
    Some(summary)
}

/// `mapping.ts` `check`.
pub(crate) fn check_json(check: &Check) -> Value {
    let mut value = json!({
        "name": check.name,
        "status": check.status,
        "description": check.description,
        "url": safe_http_url(check.url.as_deref()),
    });
    if let Some(required) = check.required {
        value["required"] = json!(required);
    }
    if let Some(placeholder) = check.placeholder {
        value["placeholder"] = json!(placeholder);
    }
    value
}

/// `mapping.ts` `toDetail` for a GitLab `getChangeRequest` (merge request with line counts,
/// project merge capabilities and `behindBy` from the diverged commit count).
pub(crate) fn to_detail(
    key: &MrKey,
    mr: &MergeRequest,
    capabilities: MergeCapabilities,
    synced_at: &str,
) -> Option<Value> {
    let mut detail = json!({
        "summary": to_summary(key, mr, None, true, synced_at)?,
        "body": mr.body,
        "reviewers": mr.reviewers.iter().map(super::model::Actor::to_json).collect::<Vec<_>>(),
        "checks": mr.checks.iter().map(check_json).collect::<Vec<_>>(),
        "mergeCapabilities": capabilities.to_json(),
    });
    if let Some(behind) = mr.diverged_commits {
        detail["behindBy"] = json!(behind);
    }
    if let Some(head) = &mr.head_sha {
        detail["headSha"] = json!(head);
    }
    Some(detail)
}

/// `checkout-info.ts` `checkoutInfo` with GitLab's head ref; GitLab's detail names no head repository.
pub(crate) fn checkout_info(key: &MrKey, mr: &MergeRequest) -> Option<Value> {
    if mr.number != i64::from(key.number) {
        return None;
    }
    Some(json!({
        "number": mr.number,
        "title": mr.title,
        "url": mr.url,
        "baseBranch": mr.base_branch,
        "headBranch": mr.head_branch,
        "headSha": mr.head_sha,
        "headRepositoryNameWithOwner": null,
        "isCrossRepository": false,
        "headRef": format!("refs/merge-requests/{}/head", key.number),
        "headRepositoryCloneUrl": null,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::gitlab::model::decode_merge_request;

    fn key() -> MrKey {
        MrKey {
            host: "g.test".into(),
            repository: "team/repo".into(),
            number: 7,
        }
    }

    #[test]
    fn urls_are_checked_like_the_helper() {
        let k = key();
        assert!(matches_pull_request_url(
            "https://g.test/team/repo/-/merge_requests/7/",
            &k,
            "https://g.test"
        ));
        assert!(matches_pull_request_url(
            "https://g.test/team%2Frepo/-/merge_requests/7",
            &k,
            "https://g.test"
        ));
        assert!(!matches_pull_request_url(
            "https://g.test/team/repo/-/merge_requests/7?x",
            &k,
            "https://g.test"
        ));
        assert!(!matches_pull_request_url(
            "https://other.test/team/repo/-/merge_requests/7",
            &k,
            "https://g.test"
        ));
        assert!(!matches_pull_request_url(
            "https://g.test/team/repo/-/merge_requests/8",
            &k,
            "https://g.test"
        ));
        assert_eq!(
            safe_http_url(Some("https://g.test")),
            Some("https://g.test/".into())
        );
        assert_eq!(safe_http_url(Some("javascript:alert(1)")), None);
        assert_eq!(safe_http_url(Some("https://u:p@g.test/")), None);
        assert!(contains_credential(
            &json!({"a": [1, "x-secret-y"]}),
            "secret"
        ));
    }

    #[test]
    fn summaries_refuse_another_number() {
        let mut raw = json!({"iid": 8, "title": "T", "web_url": "https://g.test/team/repo/-/merge_requests/8",
            "source_branch": "f", "target_branch": "main",
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-02T00:00:00Z"});
        let mr = decode_merge_request(&raw).unwrap();
        assert!(to_summary(&key(), &mr, None, true, "now").is_none());
        raw["iid"] = json!(7);
        raw["labels"] = json!([" a ", ""]);
        let mr = decode_merge_request(&raw).unwrap();
        let summary = to_summary(
            &key(),
            &mr,
            Some(&ListState {
                review_decision: None,
                checks_state: Some("passing".into()),
            }),
            true,
            "now",
        )
        .unwrap();
        assert_eq!(summary["labels"], json!([{"name": "a", "color": null}]));
        assert_eq!(summary["checksState"], json!("passing"));
        assert!(summary.get("reviewDecision").is_none());
    }
}
