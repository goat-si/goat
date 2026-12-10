//! `pr.activity` (helper `getPullRequestActivity`: activity, viewer, check runs, thread tails).
//!
//! Owner: GitHub lane worker W9. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_activity(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
