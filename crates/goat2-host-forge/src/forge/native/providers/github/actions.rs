//! `pr.run_action` (merge, close, reopen, draft, ready, update-branch, auto-merge, reruns, merge queue, deployments, workflow dispatch and cancel, dismiss review).
//!
//! Owner: GitHub lane worker W10. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_run_action(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
