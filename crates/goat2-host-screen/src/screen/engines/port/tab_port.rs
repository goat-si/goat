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
        if matches!(request, ScreenTabRequest::ClaimExternalTab { .. }) {
            return self
                .claim_external_tab(thread, &thread_key, request, deadline)
                .await;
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
        let target = crate::screen::headless_browser::request_tab_owned(&request)
            .map(|tab| {
                (
                    tab.thread_id.as_str().to_owned(),
                    tab.tab_id.as_str().to_owned(),
                )
            })
            .or_else(|| match &request {
                ScreenTabRequest::SelectTab {
                    tab_id: Some(id), ..
                } => Some((thread_key.as_str().to_owned(), id.as_str().to_owned())),
                _ => None,
            });
        let own_tab = target
            .as_ref()
            .filter(|(tab_thread, _)| tab_thread == thread_key.as_str());
        let route = own_tab.and_then(|key| self.lock().tabs.get(key).cloned());
        let is_close = matches!(request, ScreenTabRequest::Close { .. });
        let engine = route
            .as_ref()
            .map_or(BrowserEngine::Builtin, |r| r.engine.clone());
        if engine != BrowserEngine::Builtin {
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
            let sent = external
                .send_with_upload_roots(&thread_key, request, deadline, upload_roots)
                .await;
            let gone = is_close && is_ok(&sent)
                || matches!(
                    sent,
                    TabSend::Answered(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::TabClosed,
                        ..
                    })
                );
            if gone && let Some(key) = own_tab {
                self.lock().tabs.remove(key);
            }
            return sent;
        }
        if let Some((_, tab_id)) = own_tab {
            let mut choice = route.map_or_else(|| self.builtin_tab_choice(), |r| r.choice);
            choice.backend = self.builtin.backend_of(thread, Some(tab_id));
            self.lock().record_thread(thread_key.as_str(), choice);
        }
        let sent = self
            .builtin
            .send_with_upload_roots(thread, request, deadline, upload_roots)
            .await;
        if is_close
            && is_ok(&sent)
            && let Some(key) = own_tab
        {
            self.lock().tabs.remove(key);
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
