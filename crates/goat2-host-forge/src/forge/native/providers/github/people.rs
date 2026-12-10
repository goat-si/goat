//! Assignee and milestone operations, ported from the GitHub forge helper.

use super::transport::Ctx;
use crate::forge::ForgeError;
use serde_json::Value;

#[path = "people_assignee.rs"]
mod assignee;
#[path = "people_milestone.rs"]
mod milestone;
#[cfg(test)]
#[path = "people_tests.rs"]
mod tests;

pub(crate) async fn rpc_assignee_candidates(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    assignee::candidates(cx, params).await
}
pub(crate) async fn rpc_set_assignees(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    assignee::set(cx, params).await
}
pub(crate) async fn rpc_milestone_candidates(
    cx: &Ctx,
    params: &Value,
) -> Result<Value, ForgeError> {
    milestone::candidates(cx, params).await
}
pub(crate) async fn rpc_set_milestone(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    milestone::set(cx, params).await
}

/// Complete current assignees; fails closed if GitHub truncates the connection.
pub(crate) async fn read_assignees(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    assignee::read(cx, params).await
}
/// The current viewer's permission to edit assignees.
pub(crate) async fn read_assignee_permission(cx: &Ctx, params: &Value) -> Result<bool, ForgeError> {
    assignee::permission(cx, params, false).await
}
/// Current milestone, checked against the canonical issue URL.
pub(crate) async fn read_milestone(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    milestone::read(cx, params).await
}
/// The current viewer's permission to edit milestones.
pub(crate) async fn read_milestone_permission(
    cx: &Ctx,
    params: &Value,
) -> Result<bool, ForgeError> {
    assignee::permission(cx, params, true).await
}
