//! `pr.list` (helper `listPullRequests`: viewer, v1 `listChangeRequests`, list cursor).
//!
//! Owner: GitHub lane worker W2. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_list(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
