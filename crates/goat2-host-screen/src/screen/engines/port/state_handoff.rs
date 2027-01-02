//! Consent registration and sealed state export/import coordination on [`RoutingTabPort`].

use super::RoutingTabPort;
use crate::direct_cdp::state_handoff::{
    StateExportReceipt, StateHandoffConsent, StateHandoffOp, StateHandoffReceipt,
};
use crate::screen::relay::TabSend;
use crate::screen::state_handoff::{
    BrowserStateHandoffError, BrowserStateImportSource, OpaqueStateExportReceipt,
    build_state_handoff_consent,
};
use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason,
};
use goat2_contracts::{BrowserEngine, ThreadId};
use tokio::time::Instant;

fn map_tab_send_error(sent: TabSend) -> Result<serde_json::Value, BrowserStateHandoffError> {
    match sent {
        TabSend::Unavailable => Err(BrowserStateHandoffError::Unavailable(
            "Browser engine is unavailable for state handoff.".into(),
        )),
        TabSend::NotSent => Err(BrowserStateHandoffError::Unavailable(
            "Browser state handoff timed out before dispatch.".into(),
        )),
        TabSend::NoAnswer => Err(BrowserStateHandoffError::Unavailable(
            "Browser engine did not answer state handoff request in time.".into(),
        )),
        TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => Ok(value
            .map(|v| v.as_value().clone())
            .unwrap_or(serde_json::Value::Null)),
        TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
            Err(map_refusal_reason(reason))
        }
        TabSend::Answered(ScreenTabOutcome::Unknown { .. } | ScreenTabOutcome::Other(_)) => {
            Err(BrowserStateHandoffError::Unavailable(
                "Browser state handoff outcome was interrupted.".into(),
            ))
        }
    }
}

fn map_refusal_reason(reason: ScreenTabRefusalReason) -> BrowserStateHandoffError {
    match reason {
        ScreenTabRefusalReason::BlockedHost => BrowserStateHandoffError::BlockedHost(
            "Target origin is blocked by host browser policy.".into(),
        ),
        ScreenTabRefusalReason::TabClosed => {
            BrowserStateHandoffError::TabNotFound("Browser tab is closed or unknown.".into())
        }
        ScreenTabRefusalReason::ParamsNotAllowed => BrowserStateHandoffError::InvalidParams(
            "Browser state handoff arguments or AEAD envelope were rejected.".into(),
        ),
        ScreenTabRefusalReason::Unknown(ref code)
            if code == crate::direct_cdp::state_handoff::STATE_HANDOFF_CONSENT_REQUIRED_CODE =>
        {
            BrowserStateHandoffError::ConsentRequired(
                "Valid, unexpired origin-scoped consent is required for browser state handoff."
                    .into(),
            )
        }
        ScreenTabRefusalReason::Unknown(ref code)
            if code == crate::direct_cdp::origin_grants::ORIGIN_GRANT_REVOKED_CODE =>
        {
            BrowserStateHandoffError::OriginRevoked(
                "Origin grant was revoked for this browser session.".into(),
            )
        }
        _ => BrowserStateHandoffError::Unavailable(format!(
            "Browser state handoff refused ({}).",
            reason.as_str()
        )),
    }
}

impl RoutingTabPort {
    /// Registers an explicit human-approved browser state handoff consent bound to `thread` and
    /// canonical normalized origins, mirroring it across builtin and external browser engines.
    #[allow(clippy::too_many_arguments)]
    pub fn register_state_handoff_consent(
        &self,
        thread: &ThreadId,
        op: StateHandoffOp,
        origins: &[String],
        include_cookies: bool,
        include_storage: bool,
        ttl_ms: u64,
        consent_id: Option<&str>,
    ) -> Result<StateHandoffConsent, BrowserStateHandoffError> {
        let Some(thread_key) = self.builtin.thread_key(thread) else {
            return Err(BrowserStateHandoffError::Unavailable(
                "Host screen relay environment is not initialized.".into(),
            ));
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let consent = build_state_handoff_consent(
            thread_key.as_str(),
            op,
            origins,
            include_cookies,
            include_storage,
            ttl_ms,
            consent_id,
            now_ms,
        )?;
        let stored = self.state_consents.register(consent, now_ms)?;
        if let Some(builtin_consents) = self.builtin.state_consents() {
            let _ = builtin_consents.register(stored.clone(), now_ms);
        }
        for external in &self.externals {
            if let Some(ext_consents) = external.state_consents() {
                let _ = ext_consents.register(stored.clone(), now_ms);
            }
        }
        Ok(stored)
    }

    /// Immediately revokes a registered state handoff consent across all browser engines.
    pub fn revoke_state_handoff_consent(&self, consent_id: &str) -> bool {
        let mut removed = self.state_consents.revoke(consent_id);
        if let Some(builtin_consents) = self.builtin.state_consents() {
            removed |= builtin_consents.revoke(consent_id);
        }
        for external in &self.externals {
            if let Some(ext_consents) = external.state_consents() {
                removed |= ext_consents.revoke(consent_id);
            }
        }
        removed
    }

    fn check_state_handoff_policy(
        &self,
        origins: &std::collections::BTreeSet<String>,
    ) -> Result<(), BrowserStateHandoffError> {
        let Some(source) = self.policy_source.get() else {
            return Ok(());
        };
        let policy = source.browser_policy();
        if !policy.allows_agents() {
            return Err(BrowserStateHandoffError::BrowserDisabled(
                "Agent browser access is disabled on this host.".into(),
            ));
        }
        for origin in origins {
            if goat2_contracts::blocked_browser_hosts::url_is_blocked(origin, &policy.blocked_hosts)
            {
                return Err(BrowserStateHandoffError::BlockedHost(
                    "One or more consented origins are blocked by host browser policy.".into(),
                ));
            }
        }
        Ok(())
    }

    fn resolve_state_tab_and_engine(
        &self,
        thread: &ThreadId,
        thread_key: &goat2_contracts::screen_relay::ScreenRelayThreadKey,
        tab_id: &str,
    ) -> Result<(ScreenTabRef, BrowserEngine), BrowserStateHandoffError> {
        let trimmed = tab_id.trim();
        let Some(parsed_tab_id) = ScreenRelayTabId::new(trimmed) else {
            return Err(BrowserStateHandoffError::InvalidParams(
                "tabId must be a valid non-empty tab identifier.".into(),
            ));
        };
        let key = (thread_key.as_str().to_owned(), trimmed.to_owned());
        if let Some(route) = self.lock().tabs.get(&key).cloned()
            && route.engine != BrowserEngine::Builtin
        {
            return Ok((
                ScreenTabRef {
                    thread_id: ThreadId::new(thread_key.as_str()),
                    tab_id: parsed_tab_id,
                    generation: 1,
                },
                route.engine,
            ));
        }
        if let Some(tab_ref) = self.builtin.resolve_state_tab(thread, trimmed) {
            return Ok((tab_ref, BrowserEngine::Builtin));
        }
        Ok((
            ScreenTabRef {
                thread_id: ThreadId::new(thread_key.as_str()),
                tab_id: parsed_tab_id,
                generation: 1,
            },
            BrowserEngine::Builtin,
        ))
    }

    /// Consent-gated AEAD browser state export returning ONLY an opaque handle & non-secret counts.
    pub async fn export_browser_state_handle(
        &self,
        thread: &ThreadId,
        tab_id: &str,
        consent_id: &str,
        deadline: Instant,
    ) -> Result<OpaqueStateExportReceipt, BrowserStateHandoffError> {
        let Some(thread_key) = self.builtin.thread_key(thread) else {
            return Err(BrowserStateHandoffError::Unavailable(
                "Host screen relay environment is not initialized.".into(),
            ));
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (_consent, allowed) = self.state_consents.verify(
            consent_id,
            thread_key.as_str(),
            StateHandoffOp::Export,
            now_ms,
        )?;
        self.check_state_handoff_policy(&allowed)?;
        let (tab_ref, engine) = self.resolve_state_tab_and_engine(thread, &thread_key, tab_id)?;

        let (sent, source_key) = if engine != BrowserEngine::Builtin {
            let Some(external) = self.external(&engine) else {
                return Err(BrowserStateHandoffError::Unavailable(
                    "Browser engine is disconnected.".into(),
                ));
            };
            let sent = external
                .export_browser_state(&thread_key, tab_ref, consent_id, deadline)
                .await;
            (sent, external.state_seal_key())
        } else {
            let sent = self
                .builtin
                .export_browser_state_raw(thread, tab_ref, consent_id, deadline)
                .await;
            (sent, self.builtin.state_seal_key())
        };

        let raw_val = map_tab_send_error(sent)?;
        let receipt: StateExportReceipt = serde_json::from_value(raw_val).map_err(|_| {
            BrowserStateHandoffError::Unavailable(
                "Browser engine returned an invalid export state receipt.".into(),
            )
        })?;
        let origins = receipt.sealed_state.origins.clone();
        let schema_version = receipt.sealed_state.schema_version;
        let key_id = receipt.sealed_state.key_id.clone();
        let state_handle = self.sealed_handles.insert(
            thread_key.as_str().to_owned(),
            origins.clone(),
            receipt.sealed_state,
            source_key,
            now_ms,
        );
        Ok(OpaqueStateExportReceipt {
            ok: receipt.ok,
            state_handle,
            origins,
            origin_count: receipt.origin_count,
            cookie_count: receipt.cookie_count,
            storage_entry_count: receipt.storage_entry_count,
            schema_version,
            key_id,
        })
    }

    /// Consent-gated AEAD browser state import from an opaque handle or sealed envelope.
    pub async fn import_browser_state_handle(
        &self,
        thread: &ThreadId,
        tab_id: &str,
        consent_id: &str,
        source: BrowserStateImportSource,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> Result<StateHandoffReceipt, BrowserStateHandoffError> {
        let Some(thread_key) = self.builtin.thread_key(thread) else {
            return Err(BrowserStateHandoffError::Unavailable(
                "Host screen relay environment is not initialized.".into(),
            ));
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (_consent, allowed) = self.state_consents.verify(
            consent_id,
            thread_key.as_str(),
            StateHandoffOp::Import,
            now_ms,
        )?;
        self.check_state_handoff_policy(&allowed)?;
        if let Some(nav) = navigate_url.map(str::trim).filter(|s| !s.is_empty()) {
            let Some(nav_origin) = goat2_host_secrets::requests::normalize_secret_origin(nav)
            else {
                return Err(BrowserStateHandoffError::InvalidParams(
                    "navigateUrl must be a valid http(s) URL.".into(),
                ));
            };
            if !allowed.contains(&nav_origin) {
                return Err(BrowserStateHandoffError::ConsentRequired(
                    "navigateUrl origin is outside the consented origins.".into(),
                ));
            }
        }
        let (tab_ref, engine) = self.resolve_state_tab_and_engine(thread, &thread_key, tab_id)?;
        let target_key = if engine != BrowserEngine::Builtin {
            self.external(&engine).and_then(|e| e.state_seal_key())
        } else {
            self.builtin.state_seal_key()
        };

        let envelope = match source {
            BrowserStateImportSource::Handle(handle) => self.sealed_handles.resolve(
                &handle,
                thread_key.as_str(),
                &allowed,
                target_key.as_deref(),
                now_ms,
            )?,
            BrowserStateImportSource::SealedEnvelope(env) => {
                let expected_vec: Vec<String> = allowed.iter().cloned().collect();
                if env.origins != expected_vec {
                    return Err(BrowserStateHandoffError::ConsentRequired(
                        "Sealed state origins do not match the consented import origins.".into(),
                    ));
                }
                env
            }
        };

        let sent = if engine != BrowserEngine::Builtin {
            let Some(external) = self.external(&engine) else {
                return Err(BrowserStateHandoffError::Unavailable(
                    "Browser engine is disconnected.".into(),
                ));
            };
            external
                .import_browser_state(
                    &thread_key,
                    tab_ref,
                    consent_id,
                    envelope,
                    navigate_url,
                    deadline,
                )
                .await
        } else {
            self.builtin
                .import_browser_state_raw(
                    thread,
                    tab_ref,
                    consent_id,
                    envelope,
                    navigate_url,
                    deadline,
                )
                .await
        };

        let raw_val = map_tab_send_error(sent)?;
        serde_json::from_value::<StateHandoffReceipt>(raw_val).map_err(|_| {
            BrowserStateHandoffError::Unavailable(
                "Browser engine returned an invalid import state receipt.".into(),
            )
        })
    }
}
