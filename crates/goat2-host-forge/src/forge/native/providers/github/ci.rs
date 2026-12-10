//! `pr.workflow_runs`, `pr.check_log`, `pr.deployments` (`github-workflow-runs.ts`, `github-workflow-dispatch.ts`, `github-check-log.ts`, `github-deployments.ts`).
//!
//! Owner: GitHub lane worker W9. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_workflow_runs(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_check_log(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_deployments(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
