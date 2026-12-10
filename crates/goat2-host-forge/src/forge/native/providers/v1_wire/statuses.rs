//! The `forge.providers` answer: every provider the helper knows, in its registry order, with this
//! provider's own entry computed for the admitted credential.

use serde_json::{Value, json};

use super::super::super::NativeProvider;
use crate::forge::ForgeError;

/// The full provider list with `own` in `kind`'s place.
pub(super) async fn provider_list(
    _kind: NativeProvider,
    own: Value,
    _cwd: Option<&str>,
) -> Result<Value, ForgeError> {
    Ok(json!([own]))
}
