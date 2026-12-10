//! pr.capabilities, pr.merge_hold and pr.checkout_info. Owner: worker W1.

use serde_json::Value;

use super::Call;
use super::api::GlError;
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn capabilities(_call: &Call) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn merge_hold(_call: &Call) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn checkout_info(_call: &Call) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
