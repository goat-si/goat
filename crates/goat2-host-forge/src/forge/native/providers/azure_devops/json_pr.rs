//! Pull-request decoding adapted from azureDevOpsPullRequestJson.ts.

use super::super::v1_wire::{Actor, ChangeRequest, Label, MergeCapabilities};
use super::repo_ref::{RepoRef, check_link};
use crate::forge::ForgeError;
use serde_json::Value;

fn text(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
fn actor(value: &Value) -> Option<Actor> {
    let name = text(value.get("displayName"));
    let login = text(value.get("uniqueName")).or(name)?;
    Some(Actor {
        login: login.to_owned(),
        name: name.map(str::to_owned),
        avatar_url: text(value.get("imageUrl")).map(str::to_owned),
        is_bot: None,
    })
}

pub(super) fn decode(
    raw: &Value,
    repo: &RepoRef,
    number: u64,
    detail: bool,
) -> Result<ChangeRequest, ForgeError> {
    let actual = raw
        .get("pullRequestId")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    if actual != number {
        return Err(ForgeError::Transport);
    }
    let location = raw.get("repository").ok_or(ForgeError::Transport)?;
    let project = text(location.pointer("/project/name")).ok_or(ForgeError::Transport)?;
    let repository = text(location.get("name")).ok_or(ForgeError::Transport)?;
    if !project.eq_ignore_ascii_case(&repo.project)
        || !repository.eq_ignore_ascii_case(&repo.repository)
    {
        return Err(ForgeError::Transport);
    }
    let url = text(raw.pointer("/_links/web/href"))
        .map(str::to_owned)
        .or_else(|| {
            text(location.get("webUrl"))
                .map(|base| format!("{}/pullrequest/{number}", base.trim_end_matches('/')))
        })
        .or_else(|| text(raw.get("url")).map(str::to_owned))
        .ok_or(ForgeError::Transport)?;
    if !check_link(repo, &url, number) {
        return Err(ForgeError::Transport);
    }
    let branch = |key: &str| -> Result<String, ForgeError> {
        let name = text(raw.get(key)).ok_or(ForgeError::Transport)?;
        let name = name.strip_prefix("refs/heads/").unwrap_or(name).trim();
        if name.is_empty() {
            return Err(ForgeError::Transport);
        }
        Ok(name.to_owned())
    };
    let title = raw
        .get("title")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?
        .to_owned();
    let created = text(raw.get("creationDate")).ok_or(ForgeError::Transport)?;
    let state = match text(raw.get("status"))
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "completed" => "merged",
        "abandoned" => "closed",
        _ => "open",
    };
    let mergeability = match text(raw.get("mergeStatus"))
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "succeeded" => "mergeable",
        "conflicts" | "failure" | "rejectedbypolicy" => "conflicting",
        _ => "unknown",
    };
    let reviewers = raw
        .get("reviewers")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(actor).collect())
        .unwrap_or_default();
    let labels = raw
        .get("labels")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|l| {
                    text(l.get("name")).map(|name| Label {
                        name: name.to_owned(),
                        color: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ChangeRequest {
        number,
        title,
        url,
        head_branch: branch("sourceRefName")?,
        base_branch: branch("targetRefName")?,
        state: state.to_owned(),
        is_draft: Some(raw.get("isDraft").and_then(Value::as_bool).unwrap_or(false)),
        updated_at: Some(text(raw.get("closedDate")).unwrap_or(created).to_owned()),
        author: raw.get("createdBy").and_then(actor),
        mergeability: Some(mergeability.to_owned()),
        additions: detail.then_some(0),
        deletions: detail.then_some(0),
        labels: detail.then_some(labels),
        body: raw
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        reviewers,
        merge_capabilities: MergeCapabilities {
            merge: true,
            squash: true,
            rebase: false,
            fast_forward: None,
        },
        auto_merge_enabled: Some(raw.get("autoCompleteSetBy").is_some_and(|v| !v.is_null())),
        ..ChangeRequest::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn maps_summary_and_rejects_cross_repository_answers() {
        let repo = super::super::repo_ref::for_key(
            "https://dev.azure.com",
            "dev.azure.com",
            "org/proj/_git/repo",
        )
        .unwrap();
        let mut raw = json!({"pullRequestId":7,"title":"Fix","sourceRefName":"refs/heads/work","targetRefName":"refs/heads/main","creationDate":"2026-01-01T00:00:00Z","status":"active","repository":{"name":"repo","project":{"name":"proj"},"webUrl":"https://dev.azure.com/org/proj/_git/repo"}});
        let decoded = decode(&raw, &repo, 7, false).unwrap();
        assert_eq!(decoded.head_branch, "work");
        assert_eq!(decoded.state, "open");
        assert_eq!(decoded.labels, None);
        raw["repository"]["name"] = json!("other");
        assert!(matches!(
            decode(&raw, &repo, 7, false),
            Err(ForgeError::Transport)
        ));
    }
}
