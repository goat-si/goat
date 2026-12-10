//! `pr.diff`, `pr.diff_file_contents` (helper `prReaders.diff`/`contents`, v1 `gitHubPullRequestDiff.ts`).
//!
//! Owner: GitHub lane worker W4. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_diff(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_diff_file_contents(
    _cx: &Ctx,
    _params: &Value,
) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
