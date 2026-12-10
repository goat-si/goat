//! Check, run and deployment actions: rerun-failed-checks, rerun-all-checks, cancel-workflow-run, dispatch-workflow, approve/reject-deployment.
//!
//! Owner: GitHub lane worker W10c. Scaffold: answers `Unavailable` until ported.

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
