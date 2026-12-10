//! forge.providers: GitLab's provider status entry. Owner: worker W6.

use std::path::Path;

use serde_json::Value;

use super::Shared;
use crate::forge::ForgeError;
use crate::forge::credentials::CredentialIdentity;
use crate::secrets::SecretValue;

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn provider_status(
    _shared: &Shared,
    _cwd: &Path,
    _identity: &CredentialIdentity,
    _value: Option<SecretValue>,
) -> Result<Value, ForgeError> {
    Err(ForgeError::Unavailable)
}
