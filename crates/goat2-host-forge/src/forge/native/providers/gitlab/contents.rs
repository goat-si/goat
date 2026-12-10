//! pr.diff_file_contents (v1 `getMergeRequestDiffFileContents` + helper `prReaders.contents`).
//! Owner: worker W3.

use serde_json::Value;

use super::api::GlError;
use super::{Call, ContentsParams};
use crate::forge::ForgeError;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn contents(_call: &Call, _params: &ContentsParams) -> Result<Value, GlError> {
    Err(GlError::Forge(ForgeError::Unavailable))
}
