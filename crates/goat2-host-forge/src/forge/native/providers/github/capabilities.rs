//! `pr.capabilities` and `pr.merge_hold`.
//!
//! Owner: GitHub lane worker W10. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_capabilities(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}

pub(crate) async fn rpc_merge_hold(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
