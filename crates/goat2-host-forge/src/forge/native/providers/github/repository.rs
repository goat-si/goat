//! `repository.parent` (`github-repository-parent.ts`).
//!
//! Owner: GitHub lane worker W5. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_repository_parent(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
