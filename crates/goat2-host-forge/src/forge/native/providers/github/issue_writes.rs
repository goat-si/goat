//! `issue.capabilities`, `issue.candidates`, `issue.create|comment|update|state` (`github-issue-capabilities.ts`, `github-issue-writes.ts`).
//!
//! Owner: GitHub lane worker W3. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_issue_capabilities(
    _cx: &Ctx,
    _params: &Value,
) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_issue_candidates(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_issue_write(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
