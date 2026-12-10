//! `pr.checkout_info` (helper `prReaders.checkout` + `checkout-info.ts`).
//!
//! Owner: GitHub lane worker W1. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::Value;

use super::transport::Ctx;
use crate::forge::ForgeError;

pub(crate) async fn rpc_checkout_info(_cx: &Ctx, _params: &Value) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
