//! `pr.get` (helper `getPullRequest`: v1 `getChangeRequestSummary`, GraphQL `PullRequestSummary`).
//!
//! Owner: GitHub lane worker W1. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_get(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
