use super::super::chrome_authorizer::ChromeAction;
use super::RoutingTabPort;
use super::helpers::{chrome_refused, is_ok, missing_engine, refused};
use crate::screen::relay::{TabPort, TabSend, TabUnavailableReason};
use async_trait::async_trait;
use goat2_contracts::screen_relay::{
    ScreenRelayThreadKey, ScreenTabOutcome, ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::{BrowserEngine, ThreadId};
use std::path::PathBuf;
use tokio::time::Instant;

#[async_trait]
impl TabPort for RoutingTabPort {
    fn enabled(&self) -> bool {
        self.builtin.enabled()
            || (self.selection.uses_external_engines() && !self.externals.is_empty())
    }

    fn desktop_attached(&self) -> bool {
        self.builtin.desktop_attached()
    }

    fn tab_engine(&self, thread: &ThreadId, tab_id: &str) -> Option<BrowserEngine> {
        let thread_key = self.thread_key(thread)?;
        let key = (thread_key.as_str().to_owned(), tab_id.to_owned());
        self.lock().tabs.get(&key).map(|r| r.engine.clone())
    }

    fn unavailable_reason(&self) -> Option<TabUnavailableReason> {
        self.builtin.unavailable_reason()
    }

    fn browser_install_note(&self) -> Option<crate::screen::relay::BrowserInstallNote> {
        self.builtin.browser_install_note()
    }

    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        self.builtin.thread_key(thread)
    }

    fn chrome_bridge_broker(
        &self,
    ) -> Option<crate::chrome_bridge::broker::ChromeBridgeBrokerHandle> {
        self.externals
            .iter()
            .find_map(|engine| engine.chrome_bridge_broker())
    }

    fn take_last_fill_diagnostics(
        &self,
        thread: &ThreadId,
        tab_id: &str,
    ) -> Option<(
        Option<crate::screen::auth_diagnostics::LocatorError>,
        Option<crate::screen::auth_diagnostics::SubmissionDiagnostics>,
    )> {
        self.builtin.take_last_fill_diagnostics(thread, tab_id)
    }

    fn state_consents(
        &self,
    ) -> Option<&crate::direct_cdp::state_handoff::StateHandoffConsentRegistry> {
        Some(&self.state_consents)
    }

    fn register_state_handoff_consent(
        &self,
        thread: &ThreadId,
        op: crate::direct_cdp::state_handoff::StateHandoffOp,
        origins: &[String],
        include_cookies: bool,
        include_storage: bool,
        ttl_ms: u64,
        consent_id: Option<&str>,
    ) -> Result<
        crate::direct_cdp::state_handoff::StateHandoffConsent,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        RoutingTabPort::register_state_handoff_consent(
            self,
            thread,
            op,
            origins,
            include_cookies,
            include_storage,
            ttl_ms,
            consent_id,
        )
    }

    fn revoke_state_handoff_consent(&self, consent_id: &str) -> bool {
        RoutingTabPort::revoke_state_handoff_consent(self, consent_id)
    }

    async fn export_browser_state_handle(
        &self,
        thread: &ThreadId,
        tab_id: &str,
        consent_id: &str,
        deadline: Instant,
    ) -> Result<
        crate::screen::state_handoff::OpaqueStateExportReceipt,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        RoutingTabPort::export_browser_state_handle(self, thread, tab_id, consent_id, deadline)
            .await
    }

    async fn import_browser_state_handle(
        &self,
        thread: &ThreadId,
        tab_id: &str,
        consent_id: &str,
        source: crate::screen::state_handoff::BrowserStateImportSource,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> Result<
        crate::direct_cdp::state_handoff::StateHandoffReceipt,
        crate::screen::state_handoff::BrowserStateHandoffError,
    > {
        RoutingTabPort::import_browser_state_handle(
            self,
            thread,
            tab_id,
            consent_id,
            source,
            navigate_url,
            deadline,
        )
        .await
    }

    async fn send(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        self.send_with_upload_roots(thread, request, deadline, &[])
            .await
    }

    async fn send_with_upload_roots(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        let Some(thread_key) = self.builtin.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        self.apply_external_browser_policy().await;
        let request = match self.pin_profile(thread, request) {
            Ok(request) => request,
            Err((engine, reason)) => {
                return self.refuse_pin(thread, &thread_key, &engine, reason);
            }
        };
        if matches!(request, ScreenTabRequest::Open { .. }) {
            return self
                .open(thread, &thread_key, request, deadline, upload_roots)
                .await;
        }
        if matches!(request, ScreenTabRequest::OpenInEngine { .. }) {
            return self
                .open_in_engine(thread, &thread_key, request, deadline, upload_roots)
                .await;
        }
        if let ScreenTabRequest::ClaimExternalTab {
            engine,
            tab_id,
            profile,
            ..
        } = &request
        {
            if self.handoffs.claim_blocked(
                engine,
                tab_id.as_str(),
                profile.as_ref().map(|p| p.as_str()),
            ) {
                return refused(ScreenTabRefusalReason::UserInControl);
            }
            let builtin = *engine == BrowserEngine::Builtin;
            let sent = self
                .claim_external_tab(thread, &thread_key, request, deadline)
                .await;
            if builtin {
                self.note_claim(&sent);
            }
            return sent;
        }
        if let ScreenTabRequest::ListEngineTabs {
            ref engine,
            ref profile,
        } = request
        {
            if *engine == BrowserEngine::Chrome
                && self
                    .chrome_context(
                        thread,
                        profile.as_ref().map(|p| p.as_str()),
                        ChromeAction::ListTabs,
                    )
                    .is_none()
            {
                return chrome_refused();
            }
            if *engine == BrowserEngine::Builtin {
                return self.list_builtin(thread, deadline).await;
            }
            let Some(external) = self.external(engine) else {
                return refused(missing_engine(engine));
            };
            return external.send(&thread_key, request, deadline).await;
        }
        if matches!(request, ScreenTabRequest::ListTabs {}) {
            return self.list_all(thread, &thread_key, deadline).await;
        }
        let tab = crate::screen::headless_browser::request_tab_owned(&request);
        let own = tab
            .as_ref()
            .filter(|t| t.thread_id.as_str() == thread_key.as_str());
        if own.is_some_and(|t| self.handoffs.blocks(t)) {
            return refused(ScreenTabRefusalReason::Unknown("bot_challenge".into()));
        }
        let (selected, mentioned) = match &request {
            ScreenTabRequest::SelectTab {
                tab_id, mention_id, ..
            } => (tab_id.as_ref(), mention_id.is_some()),
            _ => (own.map(|t| &t.tab_id), false),
        };
        let key = selected.map(|id| (thread_key.as_str().to_owned(), id.as_str().to_owned()));
        let own_tab = key.as_ref();
        let route = own_tab.and_then(|key| self.lock().tabs.get(key).cloned());
        let is_close = matches!(request, ScreenTabRequest::Close { .. });
        let engine = route
            .as_ref()
            .map_or(BrowserEngine::Builtin, |r| r.engine.clone());
        let sent = if engine != BrowserEngine::Builtin {
            // A tab the CLI of Aside opened by name carries the consent it was opened with.
            if engine == BrowserEngine::Chrome
                || route.as_ref().is_some_and(|r| r.chrome_auth.is_some())
            {
                let Some(prior) = route.as_ref().and_then(|r| r.chrome_auth.as_ref()) else {
                    return chrome_refused();
                };
                let Some(current) = self.chrome_context(
                    thread,
                    prior.profile.as_deref(),
                    ChromeAction::UseClaimedTab,
                ) else {
                    return chrome_refused();
                };
                if let Some(key) = own_tab
                    && let Some(route) = self.lock().tabs.get_mut(key)
                {
                    route.chrome_auth = Some(current);
                }
            }
            // A tab of an external engine stays there; GOAT browser never takes it over.
            let Some(external) = self.external(&engine) else {
                return refused(ScreenTabRefusalReason::Disconnected);
            };
            if let Some(route) = &route {
                self.lock()
                    .record_thread(thread_key.as_str(), route.choice.clone());
            }
            external
                .send_with_upload_roots(&thread_key, request, deadline, upload_roots)
                .await
        } else {
            if let Some((_, tab_id)) = own_tab {
                let mut choice = route.map_or_else(|| self.builtin_tab_choice(), |r| r.choice);
                choice.backend = self.builtin.backend_of(thread, Some(tab_id));
                self.lock().record_thread(thread_key.as_str(), choice);
            }
            let sent = self
                .builtin
                .send_with_upload_roots(thread, request, deadline, upload_roots)
                .await;
            if mentioned {
                self.note_claim(&sent);
            }
            sent
        };
        let closed = is_close && is_ok(&sent)
            || matches!(
                sent,
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::TabClosed,
                    ..
                })
            );
        if closed && let Some(key) = own_tab {
            if let Some(tab) = tab {
                self.handoffs.closed(&tab);
            }
            if engine != BrowserEngine::Builtin || is_close && is_ok(&sent) {
                self.lock().tabs.remove(key);
            }
        }
        sent
    }

    async fn notify_turn_ended(&self, thread: &ThreadId) {
        let Some(thread_key) = self.builtin.thread_key(thread) else {
            return;
        };
        for external in &self.externals {
            external.notify_turn_ended(&thread_key).await;
        }
    }
}
