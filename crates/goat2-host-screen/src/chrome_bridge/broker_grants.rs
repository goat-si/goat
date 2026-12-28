//! Live origin-grant enforcement and consent-gated AEAD state handoff helpers for
//! [`ChromeBridgeBrokerHandle`], split from `broker.rs` for file-length budget.

use super::*;

impl ChromeBridgeBrokerHandle {
    /// Live per-session origin grant table checked on CDP navigation, fetch, and DOM observe.
    pub fn origin_grants(&self) -> &crate::direct_cdp::origin_grants::OriginGrantTable {
        &self.inner.origin_grants
    }

    /// AEAD sealing key for consent-gated browser state handoff on this broker.
    pub fn state_seal_key(&self) -> &goat2_host_secrets::state_seal::StateSealKey {
        &self.inner.state_seal_key
    }

    pub(crate) fn state_seal_key_arc(&self) -> Arc<goat2_host_secrets::state_seal::StateSealKey> {
        self.inner.state_seal_key.clone()
    }

    /// Trusted host-owned registry of explicit browser state handoff consents.
    pub fn state_consents(&self) -> &crate::direct_cdp::state_handoff::StateHandoffConsentRegistry {
        &self.inner.state_consents
    }

    /// Records the live URL of `(profile_key, tab_id)` so origin-grant enforcement tracks it.
    pub fn record_tab_url(&self, profile_key: &str, tab_id: i64, url: &str) {
        if let Some(origin) = crate::secrets::normalize_secret_origin(url)
            && let Ok(mut map) = self.inner.tab_origins.lock()
        {
            map.insert((profile_key.to_owned(), tab_id), origin);
        }
    }

    /// Revokes `origin` live for `profile_key`, immediately aborting any in-flight read RPCs
    /// on tabs matching `origin` with typed `origin_grant_revoked` without restarting Chrome.
    /// Returns the number of in-flight reads aborted.
    pub fn revoke_origin_live(
        &self,
        profile_key: &str,
        origin: &str,
    ) -> Result<usize, crate::direct_cdp::origin_grants::OriginGrantError> {
        let canonical = crate::secrets::normalize_secret_origin(origin)
            .ok_or(crate::direct_cdp::origin_grants::OriginGrantError::InvalidOrigin)?;
        self.inner
            .origin_grants
            .revoke_origin(profile_key, &canonical)?;

        let matching_tabs: std::collections::HashSet<i64> = self
            .inner
            .tab_origins
            .lock()
            .map(|map| {
                map.iter()
                    .filter(|((pk, _), tab_origin)| {
                        pk == profile_key && tab_origin.as_str() == canonical.as_str()
                    })
                    .map(|((_, tab_id), _)| *tab_id)
                    .collect()
            })
            .unwrap_or_default();

        let pending_map = self
            .inner
            .sessions
            .lock()
            .ok()
            .and_then(|sessions| sessions.get(profile_key).map(|s| s.pending.clone()));

        let mut aborted = 0usize;
        if let Some(pending) = pending_map
            && let Ok(mut guard) = pending.lock()
        {
            let abort_ids: Vec<String> = guard
                .iter()
                .filter(|(_, rpc)| {
                    rpc.is_read && rpc.tab_id.is_some_and(|tid| matching_tabs.contains(&tid))
                })
                .map(|(req_id, _)| req_id.clone())
                .collect();
            for req_id in abort_ids {
                if let Some(rpc) = guard.remove(&req_id) {
                    let _ = rpc.tx.send(Err(ChromeBridgeError::Remote {
                        code: crate::direct_cdp::origin_grants::ORIGIN_GRANT_REVOKED_CODE
                            .to_owned(),
                        cdp_code: None,
                        message: "Origin grant was revoked during an in-flight read.".to_owned(),
                        nothing_sent: false,
                        next_step: Some(
                            "Re-grant access to this origin before retrying.".to_owned(),
                        ),
                    }));
                    aborted += 1;
                }
            }
        }
        Ok(aborted)
    }

    /// Consent-gated AEAD browser state export over the Chrome bridge (`browser.export_state`).
    /// Resolves `consent_id` from [Self::state_consents] (fails closed if unregistered, mismatched,
    /// revoked, or expired).
    pub fn seal_exported_state(
        &self,
        profile_key: &str,
        consent_id: &str,
        thread_id: &str,
        now_ms: i64,
        payload: &goat2_host_secrets::state_seal::BrowserStatePayload,
    ) -> Result<
        crate::direct_cdp::state_handoff::StateExportReceipt,
        crate::direct_cdp::state_handoff::StateHandoffError,
    > {
        let (consent, allowed) = self.inner.state_consents.verify(
            consent_id,
            thread_id,
            crate::direct_cdp::state_handoff::StateHandoffOp::Export,
            now_ms,
        )?;
        for origin in &allowed {
            if self
                .inner
                .origin_grants
                .check_origin(profile_key, origin)
                .is_err()
            {
                return Err(
                    crate::direct_cdp::state_handoff::StateHandoffError::OriginNotConsented,
                );
            }
        }
        crate::direct_cdp::state_handoff::seal_consented_state(
            &self.inner.state_seal_key,
            profile_key,
            &consent,
            now_ms,
            payload,
        )
    }

    /// Consent-gated AEAD browser state open over the Chrome bridge (`browser.import_state`).
    /// Resolves `consent_id` from [Self::state_consents] (fails closed if unregistered, mismatched,
    /// revoked, or expired).
    pub fn open_imported_state(
        &self,
        profile_key: &str,
        consent_id: &str,
        thread_id: &str,
        now_ms: i64,
        envelope: &goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
    ) -> Result<
        goat2_host_secrets::state_seal::BrowserStatePayload,
        crate::direct_cdp::state_handoff::StateHandoffError,
    > {
        let (consent, allowed) = self.inner.state_consents.verify(
            consent_id,
            thread_id,
            crate::direct_cdp::state_handoff::StateHandoffOp::Import,
            now_ms,
        )?;
        for origin in &allowed {
            if self
                .inner
                .origin_grants
                .check_origin(profile_key, origin)
                .is_err()
            {
                return Err(
                    crate::direct_cdp::state_handoff::StateHandoffError::OriginNotConsented,
                );
            }
        }
        crate::direct_cdp::state_handoff::open_consented_state(
            &self.inner.state_seal_key,
            profile_key,
            &consent,
            now_ms,
            envelope,
        )
    }

    pub(super) fn precheck_cdp_call_grants(
        &self,
        profile_key: &str,
        tab_id: i64,
        method: &str,
        params: &Value,
    ) -> Result<Option<String>, ChromeBridgeError> {
        let target_url_origin = params
            .get("url")
            .and_then(Value::as_str)
            .and_then(crate::secrets::normalize_secret_origin);
        if let Some(ref target_origin) = target_url_origin
            && let Err(err) = self
                .inner
                .origin_grants
                .check_origin(profile_key, target_origin)
        {
            return Err(ChromeBridgeError::Remote {
                code: err.wire_code().to_owned(),
                cdp_code: None,
                message: err.to_string(),
                nothing_sent: true,
                next_step: Some("Grant access to this origin before navigating or reading.".into()),
            });
        }
        let tracked_origin = self
            .inner
            .tab_origins
            .lock()
            .ok()
            .and_then(|map| map.get(&(profile_key.to_owned(), tab_id)).cloned());
        if let Some(ref origin) = tracked_origin {
            if let Err(err) = self.inner.origin_grants.check_origin(profile_key, origin) {
                return Err(ChromeBridgeError::Remote {
                    code: err.wire_code().to_owned(),
                    cdp_code: None,
                    message: err.to_string(),
                    nothing_sent: true,
                    next_step: Some(
                        "Grant access to this origin before accessing this tab.".into(),
                    ),
                });
            }
        } else if self.inner.origin_grants.has_restrictions(profile_key)
            && method != "Page.navigate"
        {
            return Err(ChromeBridgeError::Remote {
                code: crate::direct_cdp::origin_grants::ORIGIN_GRANT_REVOKED_CODE.to_owned(),
                cdp_code: None,
                message: "Tab origin is unknown while scoped origin grants are active.".to_owned(),
                nothing_sent: true,
                next_step: Some(
                    "Wait for the tab's origin to be verified or navigate to a granted origin."
                        .into(),
                ),
            });
        }
        Ok(tracked_origin.or(target_url_origin))
    }

    pub(super) fn is_revoked_after_pending_insert(
        &self,
        profile_key: &str,
        tab_id: Option<i64>,
        checked_origin: Option<String>,
    ) -> bool {
        let current_origin = tab_id
            .and_then(|tid| {
                self.inner
                    .tab_origins
                    .lock()
                    .ok()
                    .and_then(|map| map.get(&(profile_key.to_owned(), tid)).cloned())
            })
            .or(checked_origin);
        match current_origin.as_deref() {
            Some(origin) => self
                .inner
                .origin_grants
                .check_origin(profile_key, origin)
                .is_err(),
            None => tab_id.is_some() && self.inner.origin_grants.has_restrictions(profile_key),
        }
    }
}

pub(super) fn is_cdp_read_method(method: &str) -> bool {
    if matches!(
        method,
        "Page.captureScreenshot"
            | "Page.captureSnapshot"
            | "Page.printToPDF"
            | "Page.getFrameTree"
            | "Page.getNavigationHistory"
            | "Page.getResourceContent"
            | "Page.getResourceTree"
            | "Page.getLayoutMetrics"
    ) {
        return true;
    }
    method.starts_with("Runtime.")
        || method.starts_with("DOM.")
        || method.starts_with("DOMSnapshot.")
        || method.starts_with("Accessibility.")
        || method.starts_with("Network.")
        || method.starts_with("Storage.")
        || method.starts_with("Fetch.")
        || method.starts_with("CSS.")
        || method.starts_with("IndexedDB.")
        || method.starts_with("CacheStorage.")
        || method.starts_with("Log.")
        || method.starts_with("Audits.")
        || method.starts_with("Performance.")
}

pub(super) fn update_attached_tabs(attached_tabs: &Arc<StdMutex<Vec<i64>>>, msg: &Value) {
    if let Some(arr) = msg.get("attachedTabs").and_then(Value::as_array) {
        let tabs: Vec<i64> = arr.iter().filter_map(Value::as_i64).collect();
        if let Ok(mut guard) = attached_tabs.lock() {
            *guard = tabs;
        }
    }
}

pub(super) async fn send_auth_error(stream: &mut IpcStream, err: &AuthError) {
    let payload = json!({
        "v": PROTOCOL_VERSION,
        "t": "auth.error",
        "code": err.wire_code(),
        "message": err.to_string(),
    });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = write_frame_async(stream, &bytes, MAX_PRE_AUTH_FRAME_BYTES).await;
    }
}

pub(super) fn fail_all_pending(pending: &Arc<StdMutex<HashMap<String, PendingRpc>>>) {
    if let Ok(mut guard) = pending.lock() {
        for (_, rpc) in guard.drain() {
            let _ = rpc.tx.send(Err(ChromeBridgeError::Disconnected));
        }
    }
}

pub(super) fn remaining_budget_ms(deadline: Instant) -> u64 {
    let now = Instant::now();
    deadline
        .saturating_duration_since(now)
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
