//! `pr.assignee_candidates`, `pr.set_assignees`, `pr.milestone_candidates`, `pr.set_milestone`, and the assignee/milestone reads and permissions `pr.detail` and `pr.capabilities` use (`github-assignees.ts`, `github-milestone.ts`).
//!
//! Owner: GitHub lane worker W7. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_assignee_candidates(
    _cx: &Ctx,
    _params: &Value,
) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_set_assignees(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_milestone_candidates(
    _cx: &Ctx,
    _params: &Value,
) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_set_milestone(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
