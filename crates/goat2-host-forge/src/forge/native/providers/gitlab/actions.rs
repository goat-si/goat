//! pr.run_action and pr.update (v1 `runMergeRequestAction`, `updateMergeRequest`). Owner: worker W4.

use serde_json::Value;

use super::Call;
use super::api::GlError;
use super::model::Obj;
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn run_action(_call: &Call, _input: &Obj) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn update(_call: &Call, _input: &Obj) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
