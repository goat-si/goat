//! [`Goat2PhoneConfig`]: how a [`super::Goat2PhoneAdapter`] is built.

use std::fmt;
use std::sync::Arc;

use crate::guards::{PixelGuard, PrivacyCurtainGate, ProtectedAppsConfig, UrlOpenPolicy};
use crate::protocol::{ClipboardCapabilityScope, PolicyGuard, SecretProvider};
use crate::sidecar::SidecarConfig;

/// Configuration for [`super::Goat2PhoneAdapter`].
#[derive(Default)]
pub struct Goat2PhoneConfig {
    pub sidecar: SidecarConfig,
    pub pixel_guard: PixelGuard,
    pub policy_guard: Option<Arc<dyn PolicyGuard>>,
    pub secret_provider: Option<Arc<dyn SecretProvider>>,
    pub privacy_curtain: Option<Arc<PrivacyCurtainGate>>,
    pub url_policy: UrlOpenPolicy,
    pub clipboard_scope: ClipboardCapabilityScope,
    pub protected_apps: Option<ProtectedAppsConfig>,
}

impl fmt::Debug for Goat2PhoneConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Goat2PhoneConfig")
            .field("sidecar", &self.sidecar)
            .field(
                "policy_guard",
                &self.policy_guard.as_ref().map(|g| g.profile_name()),
            )
            .field(
                "secret_provider",
                &self.secret_provider.as_ref().map(|p| p.provider_id()),
            )
            .finish()
    }
}
