//! The glab CLI login as a GitLab credential (helper `credential.gitlab_cli`, `readGitLabCliCredential`,
//! `materialize`). Owner: worker W6.

use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;

use super::Shared;
use crate::forge::ForgeError;
use crate::forge::credentials::{
    CredentialError, CredentialIdentity, CredentialSnapshot, CredentialSource,
};
use crate::secrets::SecretValue;

/// Where the glab binary is found.
#[derive(Clone, Debug, Default)]
pub(crate) struct Glab {
    executable: Option<PathBuf>,
}

impl Glab {
    /// glab from `PATH`, resolved when first needed.
    pub(crate) fn from_path() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn at(executable: PathBuf) -> Self {
        Self {
            executable: Some(executable),
        }
    }
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) async fn materialize(
    _shared: &Shared,
    _identity: &CredentialIdentity,
) -> Result<SecretValue, ForgeError> {
    Err(ForgeError::Unavailable)
}

struct GlabSource;

#[async_trait]
impl CredentialSource for GlabSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Err(CredentialError::Unavailable)
    }
}

// Lane stub: replaced by its owning worker before the branch is published.
pub(crate) fn source(
    _shared: Arc<Shared>,
    _cwd: PathBuf,
    _origin: String,
    _account: Option<String>,
) -> Arc<dyn CredentialSource> {
    Arc::new(GlabSource)
}
