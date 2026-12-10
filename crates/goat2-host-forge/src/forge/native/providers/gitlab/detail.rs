//! pr.get and pr.detail (v1 `getChangeRequestSummary` / `getChangeRequest`).
use super::{Call, api::GlError, checks, mapping, model::MergeRequest, reads};
use crate::forge::ForgeError;
use serde_json::Value;

/// `GitLabPullRequestCli.ts` `getMergeRequestDetail` with optional downstream checks.
pub(crate) async fn read_detail(
    call: &Call,
    downstream: bool,
    maintainer: bool,
) -> Result<(MergeRequest, bool), GlError> {
    let read = async {
        let path = format!(
            "{}?include_diverged_commits_count=true",
            reads::mr_path(call)
        );
        let value = call.api.get_json(&path).await?;
        let can_merge = value.pointer("/user/can_merge").and_then(Value::as_bool) == Some(true);
        let mr = super::model::decode_merge_request(&value).map_err(|_| GlError::Decode)?;
        Ok((mr, can_merge))
    };
    let ((mut mr, raw_can_merge), permission) =
        futures_util::try_join!(read, checks::label_permission(call))?;
    mr.viewer_can_edit_labels = Some(permission);
    if maintainer && mr.state == "open" && mr.maintainer_can_modify.is_some() {
        mr.viewer_can_edit_maintainer_edits = Some(checks::maintainer_permission(call).await?);
    }
    if downstream && let Some(pipeline) = mr.head_pipeline {
        if let Some(stages) = checks::stages(call, &mr.url).await? {
            mr.checks = stages;
        } else {
            mr.checks.extend(checks::bridges(call, pipeline).await?);
        }
    }
    Ok((mr, raw_can_merge))
}

/// `GitLabPullRequestProvider.ts` `getChangeRequestSummary`.
pub(crate) async fn summary(call: &Call) -> Result<Value, GlError> {
    let ((mut mr, _), stats, state) = futures_util::try_join!(
        read_detail(call, true, false),
        checks::stats(call),
        checks::list_state(call)
    )?;
    if let Some((a, d)) = stats {
        mr.additions = a;
        mr.deletions = d;
    }
    if !mapping::matches_pull_request_url(&mr.url, &call.key, call.api.origin()) {
        return Err(GlError::Forge(ForgeError::Transport));
    }
    mapping::to_summary(&call.key, &mr, state.as_ref(), true, &mapping::synced_at())
        .ok_or(GlError::Forge(ForgeError::Transport))
}

/// `GitLabPullRequestProvider.ts` `getChangeRequest`.
pub(crate) async fn full(
    call: &Call,
) -> Result<(MergeRequest, mapping::MergeCapabilities, bool), GlError> {
    let project = async {
        let value = call
            .api
            .get_json(&format!("{}?license=false", reads::project(call)))
            .await?;
        let obj = value.as_object().ok_or(GlError::Decode)?;
        let method = super::model::opt_string(obj, "merge_method")
            .map_err(|_| GlError::Decode)?
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let squash = super::model::opt_string(obj, "squash_option")
            .map_err(|_| GlError::Decode)?
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        Ok(mapping::MergeCapabilities {
            merge: method == "merge",
            rebase: matches!(method.as_str(), "rebase_merge" | "ff"),
            squash: matches!(squash.as_str(), "always" | "default_on" | "default_off"),
        })
    };
    let ((mut mr, raw_can_merge), stats, caps) =
        futures_util::try_join!(read_detail(call, true, true), checks::stats(call), project)?;
    if let Some((a, d)) = stats {
        mr.additions = a;
        mr.deletions = d;
    }
    if !mapping::matches_pull_request_url(&mr.url, &call.key, call.api.origin()) {
        return Err(GlError::Forge(ForgeError::Transport));
    }
    Ok((mr, caps, raw_can_merge))
}

pub(crate) async fn detail(call: &Call) -> Result<Value, GlError> {
    let (mr, caps, _) = full(call).await?;
    mapping::to_detail(&call.key, &mr, caps, &mapping::synced_at())
        .ok_or(GlError::Forge(ForgeError::Transport))
}
