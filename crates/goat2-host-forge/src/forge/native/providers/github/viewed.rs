//! `pr.viewed_files` (helper `getPullRequestViewedFiles`, GraphQL `PullRequestFilesViewed`).
//!
//! Owner: GitHub lane worker W5. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_viewed_files(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
