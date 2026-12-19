//! The person's Phone Use guard choices (Settings > Devices) that this engine's adapter and
//! sidecar follow.

use super::Goat2PhoneEngine;

impl Goat2PhoneEngine {
    /// The person's Phone Use guard choices this engine's adapter and sidecar follow.
    pub fn guard_toggles(&self) -> std::sync::Arc<goat2_phone::PhoneGuardToggles> {
        self.adapter.guard_toggles()
    }

    /// Receives `(blockSensitiveApps, phoneSecureScreenCurtain)` from the device service.
    pub(super) fn guard_toggles_sink(&self) -> crate::screen::phone_port::PhoneGuardSink {
        let toggles = self.guard_toggles();
        std::sync::Arc::new(move |block_sensitive_apps, secure_screen_curtain| {
            toggles.set_block_sensitive_apps(block_sensitive_apps);
            toggles.set_secure_screen_curtain(secure_screen_curtain);
        })
    }
}
