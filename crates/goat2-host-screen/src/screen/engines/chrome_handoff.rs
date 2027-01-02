//! Consent-gated browser state handoff and live origin grant accessors for
//! [`ChromeExtensionEngine`], split from `chrome.rs` for file-length budget.

use super::*;

impl ChromeExtensionEngine {
    /// Live origin grant table shared across the Chrome bridge broker and every profile runtime.
    pub fn origin_grants(&self) -> Option<&crate::direct_cdp::origin_grants::OriginGrantTable> {
        self.broker.as_ref().map(|b| b.origin_grants())
    }

    /// Trusted host-owned registry of browser state handoff consents shared with the broker.
    pub fn state_consents(
        &self,
    ) -> Option<&crate::direct_cdp::state_handoff::StateHandoffConsentRegistry> {
        self.broker.as_ref().map(|b| b.state_consents())
    }

    /// AEAD sealing key shared with the Chrome bridge broker.
    pub fn state_seal_key_arc(
        &self,
    ) -> Option<Arc<goat2_host_secrets::state_seal::StateSealKey>> {
        self.broker.as_ref().map(|b| b.state_seal_key_arc())
    }

    /// Consent-gated AEAD browser state export (`browser.export_state`) on a Chrome tab.
    pub async fn export_browser_state(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        deadline: Instant,
    ) -> TabSend {
        let Some(runtime) = self.runtime_for_tab(tab_ref.tab_id.as_str()).await else {
            return refused_reason(ScreenTabRefusalReason::TabClosed);
        };
        runtime
            .port
            .export_browser_state(thread_key, tab_ref, consent_id, deadline)
            .await
    }

    /// Consent-gated AEAD browser state import (`browser.import_state`) on a Chrome tab.
    pub async fn import_browser_state(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        sealed_state: goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        let Some(runtime) = self.runtime_for_tab(tab_ref.tab_id.as_str()).await else {
            return refused_reason(ScreenTabRefusalReason::TabClosed);
        };
        runtime
            .port
            .import_browser_state(
                thread_key,
                tab_ref,
                consent_id,
                sealed_state,
                navigate_url,
                deadline,
            )
            .await
    }
}
