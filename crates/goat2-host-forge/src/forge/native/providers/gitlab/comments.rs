//! pr.comment, pr.update_comment, pr.reply_thread and pr.set_thread_resolution. Owner: worker W5.

use serde_json::Value;

use super::Call;
use super::api::GlError;
use super::model::Obj;
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn comment(_call: &Call, _input: &Obj) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn update_comment(_call: &Call, _input: &Obj) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn reply_thread(_call: &Call, _input: &Obj) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn set_thread_resolution(_call: &Call, _input: &Obj) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
