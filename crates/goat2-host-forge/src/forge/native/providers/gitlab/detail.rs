//! pr.get and pr.detail (v1 `getChangeRequestSummary` / `getChangeRequest`). Owner: worker W1.

use serde_json::Value;

use super::Call;
use super::api::GlError;
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn summary(_call: &Call) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn detail(_call: &Call) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
