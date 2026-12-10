//! pr.submit_review (v1 `submitReview`, `gitLabRequestChanges.ts`, `gitLabLineRange.ts`). Owner: worker W5.

use serde_json::Value;

use super::Call;
use super::api::GlError;
use super::model::Obj;
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn submit_review(_call: &Call, _input: &Obj) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
