//! pr.timeline (v1 `getChangeRequestActivity` + helper `prReaders.timeline`). Owner: worker W2.

use serde_json::Value;

use super::Call;
use super::api::GlError;
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn timeline(_call: &Call) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
