//! Consent-gated browser state handoff and live origin grant accessors for
//! [`FallbackTabPort`], split from `fallback.rs` for file-length budget.

use super::*;
use crate::direct_cdp::state_handoff::{
    STATE_HANDOFF_CONSENT_REQUIRED_CODE, StateExportReceipt, StateHandoffOp,
};
use goat2_contracts::EngineBackend;
use goat2_contracts::screen_relay::{
    ScreenRelayValue, ScreenTabOutcome, ScreenTabRefusalReason, ScreenTabRequestUnknown,
};
use goat2_host_secrets::state_seal::{
    BrowserStatePayload, SealedBrowserStateEnvelope, open_browser_state, seal_browser_state,
};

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

fn refused_send(reason: ScreenTabRefusalReason) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Refused {
        reason,
        receipt: None,
        diagnostic: None,
    })
}

fn desktop_consent_json(
    consent: &crate::direct_cdp::state_handoff::StateHandoffConsent,
    allowed: &std::collections::BTreeSet<String>,
) -> Value {
    json!({
        "consentId": consent.consent_id,
        "allowedOrigins": allowed.iter().cloned().collect::<Vec<_>>(),
        "includeCookies": consent.include_cookies,
        "includeStorage": consent.include_storage,
        "expiresAtMs": consent.expires_at_ms,
    })
}

impl FallbackTabPort {
    /// Live per-session origin grant table for the headless browser, when configured.
    pub fn origin_grants(&self) -> Option<&crate::direct_cdp::origin_grants::OriginGrantTable> {
        self.headless.as_ref().and_then(|h| h.origin_grants())
    }

    /// Trusted host-owned registry of browser state handoff consents (headless when configured,
    /// otherwise Desktop's host-owned registry).
    pub fn state_consents(
        &self,
    ) -> Option<&crate::direct_cdp::state_handoff::StateHandoffConsentRegistry> {
        self.headless
            .as_ref()
            .and_then(|h| h.state_consents())
            .or(Some(&self.desktop_consents))
    }

    /// AEAD sealing key for builtin browser state handoff (headless when configured, otherwise
    /// Desktop's host-owned sealing key).
    pub fn state_seal_key_arc(&self) -> Option<Arc<goat2_host_secrets::state_seal::StateSealKey>> {
        self.headless
            .as_ref()
            .and_then(|h| h.state_seal_key_arc())
            .or_else(|| self.desktop_seal_key.clone())
    }

    fn routes_to_desktop(&self, thread: &ThreadId, tab_id: &str) -> bool {
        if !self.desktop_ready() {
            return false;
        }
        matches!(
            TabPort::backend_of(self, thread, Some(tab_id)),
            Some(EngineBackend::Desktop)
        ) || self.headless.is_none()
    }

    /// Consent-gated AEAD browser state export (`browser.export_state`) on a Desktop or Headless tab.
    pub async fn export_browser_state(
        &self,
        thread: &ThreadId,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        deadline: Instant,
    ) -> TabSend {
        let Some(thread_key) = self.desktop.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        if self.routes_to_desktop(thread, tab_ref.tab_id.as_str()) {
            let Some(consents) = self.state_consents() else {
                return TabSend::Unavailable;
            };
            let Some(seal_key) = self.state_seal_key_arc() else {
                return TabSend::Unavailable;
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            let Ok((consent, allowed)) = consents.verify(
                consent_id,
                thread_key.as_str(),
                StateHandoffOp::Export,
                now_ms,
            ) else {
                return refused_send(ScreenTabRefusalReason::Unknown(
                    STATE_HANDOFF_CONSENT_REQUIRED_CODE.into(),
                ));
            };
            let mut fields = std::collections::BTreeMap::new();
            let Ok(tab_ref_val) = serde_json::to_value(&tab_ref) else {
                return refused_send(ScreenTabRefusalReason::ParamsNotAllowed);
            };
            fields.insert("tabRef".into(), tab_ref_val);
            fields.insert("consent".into(), desktop_consent_json(&consent, &allowed));
            let request = ScreenTabRequest::Unknown(ScreenTabRequestUnknown {
                op: "export_browser_state".into(),
                fields,
            });
            let sent = self.desktop.send(thread, request, deadline).await;
            let raw = match sent {
                TabSend::Answered(ScreenTabOutcome::Ok {
                    value: Some(val), ..
                }) => val.as_value().clone(),
                other => return other,
            };
            let Ok(payload) = serde_json::from_value::<BrowserStatePayload>(raw) else {
                return TabSend::Unavailable;
            };
            // Defense-in-depth: fail closed if the Desktop relay returned any cookie or storage
            // record outside the host-verified consented origins.
            if payload.cookies.iter().any(|c| {
                !crate::direct_cdp::state_handoff::cookie_matches_consented_origins(c, &allowed)
            }) || payload.storage.iter().any(|s| {
                goat2_host_secrets::requests::normalize_secret_origin(&s.origin)
                    .is_none_or(|norm| !allowed.contains(&norm))
            }) {
                return refused_send(ScreenTabRefusalReason::Unknown(
                    STATE_HANDOFF_CONSENT_REQUIRED_CODE.into(),
                ));
            }
            let sorted_origins: Vec<String> = allowed.iter().cloned().collect();
            let cookie_count = payload.cookies.len() as u64;
            let storage_entry_count: u64 = payload
                .storage
                .iter()
                .map(|s| (s.local_storage.len() + s.session_storage.len()) as u64)
                .sum();
            let Ok(sealed_state) =
                seal_browser_state(&seal_key, thread_key.as_str(), &sorted_origins, &payload)
            else {
                return TabSend::Unavailable;
            };
            let receipt = StateExportReceipt {
                ok: true,
                sealed_state,
                origin_count: sorted_origins.len() as u64,
                cookie_count,
                storage_entry_count,
            };
            let Some(encoded) = serde_json::to_value(&receipt)
                .ok()
                .and_then(ScreenRelayValue::new)
            else {
                return TabSend::Unavailable;
            };
            return TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: Some(encoded),
                truncated: false,
                receipt: None,
            });
        }
        let Some(headless) = self.headless.as_ref() else {
            return TabSend::Unavailable;
        };
        headless
            .export_browser_state(&thread_key, tab_ref, consent_id, deadline)
            .await
    }

    /// Consent-gated AEAD browser state import (`browser.import_state`) on a Desktop or Headless tab.
    pub async fn import_browser_state(
        &self,
        thread: &ThreadId,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        sealed_state: SealedBrowserStateEnvelope,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        let Some(thread_key) = self.desktop.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        if self.routes_to_desktop(thread, tab_ref.tab_id.as_str()) {
            let Some(consents) = self.state_consents() else {
                return TabSend::Unavailable;
            };
            let Some(seal_key) = self.state_seal_key_arc() else {
                return TabSend::Unavailable;
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            let Ok((consent, allowed)) = consents.verify(
                consent_id,
                thread_key.as_str(),
                StateHandoffOp::Import,
                now_ms,
            ) else {
                return refused_send(ScreenTabRefusalReason::Unknown(
                    STATE_HANDOFF_CONSENT_REQUIRED_CODE.into(),
                ));
            };
            let sorted_origins: Vec<String> = allowed.iter().cloned().collect();
            if sealed_state.origins != sorted_origins {
                return refused_send(ScreenTabRefusalReason::Unknown(
                    STATE_HANDOFF_CONSENT_REQUIRED_CODE.into(),
                ));
            }
            let Ok(payload) = open_browser_state(
                &seal_key,
                thread_key.as_str(),
                &sorted_origins,
                &sealed_state,
            ) else {
                return refused_send(ScreenTabRefusalReason::ParamsNotAllowed);
            };
            let mut fields = std::collections::BTreeMap::new();
            let (Ok(tab_ref_val), Ok(payload_val)) = (
                serde_json::to_value(&tab_ref),
                serde_json::to_value(&payload),
            ) else {
                return refused_send(ScreenTabRefusalReason::ParamsNotAllowed);
            };
            fields.insert("tabRef".into(), tab_ref_val);
            fields.insert("consent".into(), desktop_consent_json(&consent, &allowed));
            fields.insert("payload".into(), payload_val);
            if let Some(nav) = navigate_url.map(str::trim).filter(|s| !s.is_empty()) {
                fields.insert("navigateUrl".into(), json!(nav));
            }
            let request = ScreenTabRequest::Unknown(ScreenTabRequestUnknown {
                op: "import_browser_state".into(),
                fields,
            });
            return self.desktop.send(thread, request, deadline).await;
        }
        let Some(headless) = self.headless.as_ref() else {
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
