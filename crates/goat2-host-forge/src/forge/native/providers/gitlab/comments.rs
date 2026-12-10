//! GitLab note and discussion writes (v1 `GitLabPullRequestCli.ts`).

use serde_json::{Value, json};

use super::Call;
use super::api::{GlError, encode_component};
use super::model::Obj;
use super::reads::mr_path;
use crate::forge::native::ForgeMethod;

// The helper admits only this path alphabet for REST mutations.
pub(super) fn encoded_id(id: &str) -> Result<String, GlError> {
    let encoded = encode_component(id);
    if encoded.contains("..")
        || !encoded
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'%' | b'.' | b'_' | b'-'))
    {
        return Err(GlError::Decode);
    }
    Ok(encoded)
}

/// v1 `commentOnMergeRequest`.
pub(crate) async fn comment(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let body = input
        .get("body")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    call.api
        .mutate(
            ForgeMethod::Post,
            &format!("{}/notes", mr_path(call)),
            Some(&json!({"body": body})),
        )
        .await?;
    Ok(json!({}))
}

/// v1 `updateNote`; both issue and review comments use the same note endpoint.
pub(crate) async fn update_comment(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let id = input
        .get("commentId")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    let body = input
        .get("body")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    call.api
        .mutate(
            ForgeMethod::Put,
            &format!("{}/notes/{}", mr_path(call), encoded_id(id)?),
            Some(&json!({"body": body})),
        )
        .await?;
    Ok(json!({}))
}

/// v1 `replyToDiscussion`.
pub(crate) async fn reply_thread(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let id = input
        .get("threadId")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    let body = input
        .get("body")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    call.api
        .mutate(
            ForgeMethod::Post,
            &format!("{}/discussions/{}/notes", mr_path(call), encoded_id(id)?),
            Some(&json!({"body": body})),
        )
        .await?;
    Ok(json!({}))
}

/// v1 `setDiscussionResolution`.
pub(crate) async fn set_thread_resolution(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let id = input
        .get("threadId")
        .and_then(Value::as_str)
        .ok_or(GlError::Decode)?;
    let resolved = input
        .get("resolved")
        .and_then(Value::as_bool)
        .ok_or(GlError::Decode)?;
    call.api
        .mutate(
            ForgeMethod::Put,
            &format!("{}/discussions/{}", mr_path(call), encoded_id(id)?),
            Some(&json!({"resolved": resolved})),
        )
        .await?;
    Ok(json!({}))
}
