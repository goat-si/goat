//! `pr.search` (helper `searchPullRequestsAcross`, `github-search.ts`).
//!
//! Owner: GitHub lane worker W2. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_search(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
