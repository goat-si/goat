//! `pr.watch_fingerprints` (`github-watch-batch.ts`).
//!
//! Owner: GitHub lane worker W5. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_watch_fingerprints(
    _cx: &Ctx,
    _params: &Value,
) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
