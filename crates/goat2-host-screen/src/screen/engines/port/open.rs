use super::super::chrome::family::format_profile_labels;
use super::super::chrome_authorizer::ChromeAction;
use super::super::routing::{self, EngineSelection};
use super::RoutingTabPort;
use super::helpers::{
    attempt, chrome_refused, diagnosis_to_refusal, missing_engine, nothing_reached_a_page, refused,
    requested_plan,
};
use crate::screen::headless_browser::{append_tabs, listed_tabs, tag_tabs};
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::{
    ScreenRelayShortText, ScreenRelayThreadKey, ScreenTabOutcome, ScreenTabRefusalReason,
    ScreenTabRequest,
};
use goat2_contracts::{BrowserEngine, EngineAttempt, EngineChoice, EngineDiagnosisState, ThreadId};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use tokio::time::Instant;

impl RoutingTabPort {
    pub(super) async fn list_builtin(&self, thread: &ThreadId, deadline: Instant) -> TabSend {
        let mut sent = self
            .builtin
            .send(thread, ScreenTabRequest::ListTabs {}, deadline)
            .await;
        tag_tabs(&mut sent, "engine", BrowserEngine::Builtin.as_str());
        sent
    }

    /// GOAT browser's list plus the tabs this thread holds in other engines. The person's other tabs in those
    /// engines are left out: they are listed only when the agent names the engine.
    pub(super) async fn list_all(
        &self,
        thread: &ThreadId,
        thread_key: &ScreenRelayThreadKey,
        deadline: Instant,
    ) -> TabSend {
        let held = self.lock().external_tabs(thread_key.as_str());
        let (sent, more) = tokio::join!(
            self.list_builtin(thread, deadline),
            futures_util::future::join_all(held.into_values().map(|(engine, held)| async move {
                self.held_entries(thread, thread_key, &engine, held, deadline)
                    .await
            }))
        );
        append_tabs(sent, more.into_iter().flatten().collect())
    }

    /// The thread's tabs in one external engine: the engine's own entries, and the bare id of a tab the engine
    /// did not describe (it cannot list, did not answer, or may not be asked now), so no held tab goes missing.
    async fn held_entries(
        &self,
        thread: &ThreadId,
        thread_key: &ScreenRelayThreadKey,
        engine: &BrowserEngine,
        mut held: BTreeSet<String>,
        deadline: Instant,
    ) -> Vec<Value> {
        let allowed = *engine != BrowserEngine::Chrome
            || self
                .chrome_context(thread, None, ChromeAction::ListTabs)
                .is_some();
        let mut entries = Vec::new();
        if allowed && let Some(external) = self.external(engine) {
            // Each connected profile lists only its own tabs.
            let profiles: BTreeSet<_> = held.iter().map(|id| external.tab_profile(id)).collect();
            for profile in profiles {
                let request = match profile.and_then(ScreenRelayShortText::new) {
                    Some(profile) => ScreenTabRequest::ListEngineTabs {
                        engine: engine.clone(),
                        profile: Some(profile),
                    },
                    None => ScreenTabRequest::ListTabs {},
                };
                let mut sent = external.send(thread_key, request, deadline).await;
                tag_tabs(&mut sent, "engine", engine.as_str());
                let mut listed = listed_tabs(&sent);
                listed.retain(|tab| tab["tabId"].as_str().is_some_and(|id| held.remove(id)));
                entries.append(&mut listed);
            }
        }
        entries.extend(
            held.into_iter()
                .map(|id| json!({ "tabId": id, "engine": engine.as_str() })),
        );
        entries
    }

    pub(super) async fn open(
        &self,
        thread: &ThreadId,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        let url = match &request {
            ScreenTabRequest::Open { url } => url.as_str().to_owned(),
            _ => return TabSend::Unavailable,
        };
        let plan = routing::plan(&self.selection, &url);
        let previous = self.previous_engine(thread_key);
        let mut attempts = Vec::new();
        for engine in &plan.order {
            if *engine == BrowserEngine::Chrome && self.external(engine).is_none() {
                attempts.push(EngineAttempt {
                    engine: engine.clone(),
                    ok: false,
                    reason: Some(routing::NO_ADAPTER_REASON.to_owned()),
                });
                continue;
            }
            let chrome_auth = if *engine == BrowserEngine::Chrome {
                match self.chrome_context(thread, None, ChromeAction::OpenTab) {
                    Some(ctx) => Some(ctx),
                    None => {
                        if matches!(
                            self.selection,
                            EngineSelection::Explicit(BrowserEngine::Chrome)
                        ) {
                            return chrome_refused();
                        }
                        attempts.push(EngineAttempt {
                            engine: engine.clone(),
                            ok: false,
                            reason: Some("chrome_access_refused".into()),
                        });
                        continue;
                    }
                }
            } else {
                None
            };
            if *engine == BrowserEngine::Builtin {
                let sent = self
                    .builtin
                    .send_with_upload_roots(thread, request.clone(), deadline, upload_roots)
                    .await;
                attempts.push(attempt(engine, &sent));
                return self.settle(thread, &plan, engine, previous, attempts, sent);
            }
            let Some(external) = self.external(engine) else {
                attempts.push(EngineAttempt {
                    engine: engine.clone(),
                    ok: false,
                    reason: Some(routing::NO_ADAPTER_REASON.to_owned()),
                });
                continue;
            };
            let diagnosis = external.diagnose().await;
            if diagnosis.state != EngineDiagnosisState::Ready {
                attempts.push(EngineAttempt {
                    engine: engine.clone(),
                    ok: false,
                    reason: Some(routing::diagnosis_reason(&diagnosis)),
                });
                continue;
            }
            let sent = external.send(thread_key, request.clone(), deadline).await;
            attempts.push(attempt(engine, &sent));
            if nothing_reached_a_page(&sent) {
                continue;
            }
            // Opened, or possibly opened: the tab stays here and is never opened twice.
            let sent = self.settle(thread, &plan, engine, previous, attempts, sent);
            self.bind_chrome(&sent, chrome_auth);
            return sent;
        }
        TabSend::Unavailable
    }

    pub(super) async fn open_in_engine(
        &self,
        thread: &ThreadId,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        let ScreenTabRequest::OpenInEngine {
            url,
            engine,
            profile,
        } = request
        else {
            return TabSend::Unavailable;
        };
        let chrome_auth = if matches!(engine, BrowserEngine::Chrome | BrowserEngine::Aside) {
            match self.chrome_context(
                thread,
                profile.as_ref().map(|p| p.as_str()),
                ChromeAction::OpenTab,
            ) {
                Some(ctx) => Some(ctx),
                None => return chrome_refused(),
            }
        } else {
            None
        };
        let previous = self.previous_engine(thread_key);
        let plan = requested_plan(&engine, routing::is_local_dev_url(url.as_str()));
        if engine == BrowserEngine::Builtin {
            let sent = self
                .builtin
                .send_with_upload_roots(
                    thread,
                    ScreenTabRequest::Open { url },
                    deadline,
                    upload_roots,
                )
                .await;
            let attempts = vec![attempt(&BrowserEngine::Builtin, &sent)];
            return self.settle(
                thread,
                &plan,
                &BrowserEngine::Builtin,
                previous,
                attempts,
                sent,
            );
        }
        // Strict per-call engine pinning (PRD Part 6 §7.4): an explicit `engine: "chrome"` call
        // NEVER silently falls back to `builtin`.
        let Some(external) = self.external(&engine) else {
            return refused(ScreenTabRefusalReason::ExtensionNotConnected);
        };
        // Only a browser connected through the extension has named profiles; the Aside CLI has none.
        if engine == BrowserEngine::Aside && profile.is_some() {
            return refused(ScreenTabRefusalReason::ExtensionNotConnected);
        }
        let diagnosis = external
            .diagnose_profile(profile.as_ref().map(|p| p.as_str()))
            .await;
        if diagnosis.state != EngineDiagnosisState::Ready {
            let attempts = vec![EngineAttempt {
                engine: engine.clone(),
                ok: false,
                reason: Some(routing::diagnosis_reason(&diagnosis)),
            }];
            let sent = refused(diagnosis_to_refusal(&diagnosis.state));
            return self.settle(thread, &plan, &engine, previous, attempts, sent);
        }
        let request = if engine == BrowserEngine::Aside {
            ScreenTabRequest::Open { url }
        } else {
            ScreenTabRequest::OpenInEngine {
                url,
                engine: engine.clone(),
                profile,
            }
        };
        let sent = external.send(thread_key, request, deadline).await;
        let attempts = vec![attempt(&engine, &sent)];
        let sent = self.settle(thread, &plan, &engine, previous, attempts, sent);
        self.bind_chrome(&sent, chrome_auth);
        sent
    }

    pub(super) async fn claim_external_tab(
        &self,
        thread: &ThreadId,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        let ScreenTabRequest::ClaimExternalTab {
            ref engine,
            ref profile,
            ..
        } = request
        else {
            return TabSend::Unavailable;
        };
        let engine = engine.clone();
        let profile_str = profile.as_ref().map(|p| p.as_str().to_owned());
        let chrome_auth = if engine == BrowserEngine::Chrome {
            match self.chrome_context(thread, profile_str.as_deref(), ChromeAction::ClaimTab) {
                Some(ctx) => Some(ctx),
                None => return chrome_refused(),
            }
        } else {
            None
        };
        if engine == BrowserEngine::Builtin {
            let previous = self.previous_engine(thread_key);
            let plan = requested_plan(&engine, false);
            let sent = self.builtin.send(thread, request, deadline).await;
            let attempts = vec![attempt(&engine, &sent)];
            return self.settle(thread, &plan, &engine, previous, attempts, sent);
        }
        let Some(external) = self.external(&engine) else {
            return refused(missing_engine(&engine));
        };
        let diagnosis = external.diagnose_profile(profile_str.as_deref()).await;
        if diagnosis.state != EngineDiagnosisState::Ready {
            return refused(diagnosis_to_refusal(&diagnosis.state));
        }
        let previous = self.previous_engine(thread_key);
        let plan = requested_plan(&engine, false);
        let sent = external.send(thread_key, request, deadline).await;
        let attempts = vec![attempt(&engine, &sent)];
        let sent = self.settle(thread, &plan, &engine, previous, attempts, sent);
        self.bind_chrome(&sent, chrome_auth);
        sent
    }

    /// Refuses a call no single profile fits, and names the connected ones in the attempt.
    pub(super) fn refuse_pin(
        &self,
        thread: &ThreadId,
        thread_key: &ScreenRelayThreadKey,
        engine: &BrowserEngine,
        reason: ScreenTabRefusalReason,
    ) -> TabSend {
        let sent = refused(reason.clone());
        let broker = self
            .external(&BrowserEngine::Chrome)
            .and_then(|chrome| chrome.chrome_bridge_broker());
        let (Some(broker), ScreenTabRefusalReason::ProfileSelectionRequired) = (broker, reason)
        else {
            return sent;
        };
        let attempts = vec![EngineAttempt {
            engine: engine.clone(),
            ok: false,
            reason: Some(format!(
                "profile selection required: connected profiles are {}",
                format_profile_labels(&broker.connected_profiles())
            )),
        }];
        let plan = requested_plan(engine, false);
        let previous = self.previous_engine(thread_key);
        self.settle(thread, &plan, engine, previous, attempts, sent)
    }

    fn settle(
        &self,
        thread: &ThreadId,
        plan: &routing::EnginePlan,
        engine: &BrowserEngine,
        previous: Option<BrowserEngine>,
        attempts: Vec<EngineAttempt>,
        sent: TabSend,
    ) -> TabSend {
        let Some(thread_key) = self.builtin.thread_key(thread) else {
            return sent;
        };
        let opened = match &sent {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab), ..
            }) => Some(tab.tab_id.as_str()),
            _ => None,
        };
        let choice = EngineChoice {
            device: self.device.clone(),
            engine: engine.clone(),
            backend: self.backend_of_engine(engine, thread, opened),
            reason: routing::choice_reason(plan, engine, previous.as_ref()),
            attempts,
        };
        let mut state = self.lock();
        state.record_thread(thread_key.as_str(), choice.clone());
        if let TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) = &sent
        {
            state.record_tab(
                (
                    tab.thread_id.as_str().to_owned(),
                    tab.tab_id.as_str().to_owned(),
                ),
                engine.clone(),
                choice,
            );
        }
        sent
    }
}
