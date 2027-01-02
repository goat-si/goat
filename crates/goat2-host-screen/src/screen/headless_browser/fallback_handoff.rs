//! Consent-gated browser state handoff and live origin grant accessors for
//! [`FallbackTabPort`], split from `fallback.rs` for file-length budget.

use super::*;

pub(crate) fn request_tab_owned(request: &ScreenTabRequest) -> Option<ScreenTabRef> {
    if let Some(tab) = request_tab(request) {
        return Some(tab.clone());
    }
    if let ScreenTabRequest::Unknown(unknown) = request
        && let Some(raw_tab) = unknown.fields.get("tabRef")
    {
        return serde_json::from_value::<ScreenTabRef>(raw_tab.clone()).ok();
    }
    None
}

impl FallbackTabPort {
    /// Live per-session origin grant table for the headless browser, when configured.
    pub fn origin_grants(&self) -> Option<&crate::direct_cdp::origin_grants::OriginGrantTable> {
        self.headless.as_ref().and_then(|h| h.origin_grants())
    }

    /// Trusted host-owned registry of browser state handoff consents, when headless is configured.
    pub fn state_consents(
        &self,
    ) -> Option<&crate::direct_cdp::state_handoff::StateHandoffConsentRegistry> {
        self.headless.as_ref().and_then(|h| h.state_consents())
    }

    /// AEAD sealing key for headless browser state handoff, when configured.
    pub fn state_seal_key_arc(
        &self,
    ) -> Option<Arc<goat2_host_secrets::state_seal::StateSealKey>> {
        self.headless.as_ref().and_then(|h| h.state_seal_key_arc())
    }

    /// Consent-gated AEAD browser state export (`browser.export_state`) on a headless tab.
    pub async fn export_browser_state(
        &self,
        thread: &ThreadId,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        deadline: Instant,
    ) -> TabSend {
        let (Some(thread_key), Some(headless)) =
            (self.desktop.thread_key(thread), self.headless.as_ref())
        else {
            return TabSend::Unavailable;
        };
        headless
            .export_browser_state(&thread_key, tab_ref, consent_id, deadline)
            .await
    }

    /// Consent-gated AEAD browser state import (`browser.import_state`) on a headless tab.
    pub async fn import_browser_state(
        &self,
        thread: &ThreadId,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        sealed_state: goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        let (Some(thread_key), Some(headless)) =
            (self.desktop.thread_key(thread), self.headless.as_ref())
        else {
            return TabSend::Unavailable;
        };
        headless
            .import_browser_state(
                &thread_key,
                tab_ref,
                consent_id,
                sealed_state,
                navigate_url,
                deadline,
            )
            .await
    }
}
