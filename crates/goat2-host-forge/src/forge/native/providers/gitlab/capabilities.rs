//! GitLab `pr.capabilities`, `pr.merge_hold`, and `pr.checkout_info`.
use super::{Call, api::GlError, detail, mapping};
use crate::forge::ForgeError;
use serde_json::{Value, json};
#[path = "capabilities_markdown.rs"]
mod markdown;

/// `gitlab.ts` `pr.capabilities` and `GitLabPullRequestProvider.ts` `gitLabViewerPermissions`.
pub(crate) async fn capabilities(call: &Call) -> Result<Value, GlError> {
    let ((viewer, viewer_raw), (full, _, full_raw)) =
        futures_util::try_join!(detail::read_detail(call, false, true), detail::full(call))?;
    let actions = [
        "merge",
        "ready",
        "draft",
        "close",
        "reopen",
        "update-branch",
        "enable-auto-merge",
        "disable-auto-merge",
        "revert",
    ];
    let privileged = [
        "merge",
        "update-branch",
        "enable-auto-merge",
        "disable-auto-merge",
        "revert",
    ];
    let allowed: Vec<_> = actions
        .iter()
        .filter(|a| viewer.viewer_can_merge && viewer_raw && full_raw || !privileged.contains(a))
        .copied()
        .collect();
    let methods = if viewer.viewer_can_merge && viewer_raw && full_raw {
        vec!["rebase"]
    } else {
        vec![]
    };
    let mut result = json!({"capabilities":{"diff":true,"comment":true,"actions":actions,"mergeMethods":["merge","squash","rebase"],"expectedHeadMergeMethods":["merge","squash"],"updateMethods":["rebase"],"search":true,"reactions":true,"mentions":true,"referenceSigils":["#","!"],"viewedFiles":"environment","review":{"inlineComment":true,"rangeComment":true,"reply":true,"resolve":true,"verdicts":["comment","approve","request-changes"]},"reviewers":{"request":true,"listCandidates":true,"searchCandidates":true},"labels":true,"edit":{"changeRequest":true,"comment":true,"maintainerEdits":true}},"viewerPermissions":{"actions":allowed,"comment":true,"resolve":true,"verdicts":["comment","approve","request-changes"],"requestReviewers":true,"labels":viewer.viewer_can_edit_labels==Some(true),"editChangeRequest":false,"maintainerEdits":viewer.viewer_can_edit_maintainer_edits==Some(true),"updateMethods":methods}});
    if let Some(v) = full.auto_merge_enabled {
        result["autoMergeEnabled"] = json!(v);
    }
    if let Some(v) = full.auto_merge_method {
        result["autoMergeMethod"] = json!(v);
    }
    Ok(result)
}

/// `pr-writes.ts` `pullRequestHoldReason`.
pub(crate) async fn merge_hold(call: &Call) -> Result<Value, GlError> {
    let (mr, _, _) = detail::full(call).await?;
    let label = mr.labels.iter().any(|l| {
        let mut normalized = String::new();
        for c in l.name.trim().chars().flat_map(char::to_lowercase) {
            if matches!(c, '\'' | '’') {
                continue;
            }
            if c.is_ascii_alphanumeric() {
                normalized.push(c)
            } else if !normalized.ends_with('-') {
                normalized.push('-')
            }
        }
        matches!(
            normalized.trim_matches('-'),
            "hold" | "on-hold" | "do-not-merge" | "dont-merge"
        )
    });
    let reason = if mr.is_draft {
        Some("draft")
    } else if label {
        Some("label")
    } else if markdown::has_hold(&mr.body) {
        Some("description")
    } else {
        None
    };
    Ok(json!({"reason":reason}))
}

/// `pr-reads.ts` `checkout`.
pub(crate) async fn checkout_info(call: &Call) -> Result<Value, GlError> {
    let (mr, _, _) = detail::full(call).await?;
    mapping::checkout_info(&call.key, &mr).ok_or(GlError::Forge(ForgeError::Transport))
}
