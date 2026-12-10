//! pr.diff (v1 `getMergeRequestDiff` + helper `prReaders.diff`). Owner: worker W3.

use serde_json::Value;

use super::api::GlError;
use super::{Call, DiffParams};
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn diff(_call: &Call, _params: &DiffParams) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
