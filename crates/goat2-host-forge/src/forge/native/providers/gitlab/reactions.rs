//! pr.set_reaction (v1 `gitLabAwards.ts`). Owner: worker W5.

use serde_json::Value;

use super::Call;
use super::api::GlError;
use super::model::Obj;
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn set_reaction(_call: &Call, _input: &Obj) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
