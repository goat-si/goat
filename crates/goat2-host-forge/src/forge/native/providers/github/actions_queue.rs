//! dismiss-review and enqueue/dequeue-merge-queue.
//!
//! Owner: GitHub lane worker W10d. Scaffold: answers `Unavailable` until ported.

use serde_json::{Map, Value};

use super::super::transport::Ctx;
use crate::forge::ForgeError;

/// `params` are the full RPC params (cwd, host, repository, number, ...); `input` the checked action input.
pub(super) async fn run(
    _cx: &Ctx,
    _params: &Value,
    _input: &Map<String, Value>,
) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
