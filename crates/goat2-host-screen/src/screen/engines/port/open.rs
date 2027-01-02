use super::super::chrome::family::{engine_for_profile, is_aside, pinned_profile};
use super::super::chrome_authorizer::ChromeAction;
use super::super::routing::{self, EngineSelection};
use super::RoutingTabPort;
use super::helpers::{
    attempt, chrome_refused, diagnosis_to_refusal, missing_engine, nothing_reached_a_page, refused,
    requested_plan, unpinned_reason,
};
use crate::screen::headless_browser::{append_tabs, listed_tabs, tag_tabs};
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::{
    ScreenRelayShortText, ScreenRelayThreadKey, ScreenTabOutcome, ScreenTabRefusalReason,
    ScreenTabRequest,
};
use goat2_contracts::{BrowserEngine, EngineAttempt, EngineChoice, EngineDiagnosisState, ThreadId};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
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
        mut held: BTreeMap<String, BrowserEngine>,
        deadline: Instant,
    ) -> Vec<Value> {
        let allowed = *engine != BrowserEngine::Chrome
            || self
                .chrome_context(thread, None, ChromeAction::ListTabs)
                .is_some();
        let mut entries = Vec::new();
        if allowed && let Some(external) = self.external(engine) {
            // Each connected profile lists only its own tabs.
            let profiles: BTreeSet<_> = held.keys().map(|id| external.tab_profile(id)).collect();
            for profile in profiles {
                let shown = self.shown_engine(engine, profile.as_deref());
                let request = match profile.and_then(ScreenRelayShortText::new) {
                    Some(profile) => ScreenTabRequest::ListEngineTabs {
                        engine: engine.clone(),
                        profile: Some(profile),
                    },
                    None => ScreenTabRequest::ListTabs {},
                };
                let mut sent = external.send(thread_key, request, deadline).await;
                tag_tabs(&mut sent, "engine", shown.as_str());
                let mut listed = listed_tabs(&sent);
                listed.retain(|tab| {
                    tab["tabId"]
                        .as_str()
                        .is_some_and(|id| held.remove(id).is_some())
                });
                entries.append(&mut listed);
            }
        }
        entries.extend(
            held.into_iter()
                .map(|(id, shown)| json!({ "tabId": id, "engine": shown.as_str() })),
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
        let mut plan = routing::plan(&self.selection, &url);
        let previous = self.previous_engine(thread_key);
        let mut attempts = Vec::new();
        let skip = |engine: &BrowserEngine, reason: String| EngineAttempt {
            engine: engine.clone(),
            ok: false,
            reason: Some(reason),
        };
        // Aside and Chrome are the person's own browsers, whether the extension or a CLI drives them.
        let personal =
            |engine: &BrowserEngine| matches!(engine, BrowserEngine::Aside | BrowserEngine::Chrome);
        // Read again for each engine: a readiness check takes seconds, and both can change meanwhile.
        let consent_now = |engine: &BrowserEngine| {
            personal(engine)
                .then(|| self.chrome_context(thread, None, ChromeAction::OpenTab))
                .flatten()
        };
        let connected = plan
            .order
            .first()
            .and_then(consent_now)
            .and_then(|_| self.connected_profiles())
            .unwrap_or_default();
        plan.prefer_connected(
            connected.iter().any(is_aside),
            connected.iter().any(|p| !is_aside(p)),
        );
        for engine in &plan.order {
            if *engine == BrowserEngine::Chrome && self.external(engine).is_none() {
                attempts.push(skip(engine, routing::NO_ADAPTER_REASON.to_owned()));
                continue;
            }
            let (mut serving, mut sending) = (engine, request.clone());
            let mut profile = None;
            let mut unpinned_chrome = false;
            let mut consent = consent_now(engine);
            if personal(engine) {
                if consent.is_none() {
                    if self.selection == EngineSelection::Explicit(BrowserEngine::Chrome) {
                        return chrome_refused();
                    }
                    attempts.push(skip(engine, "chrome_access_refused".to_owned()));
                    continue;
                }
                let aside = *engine == BrowserEngine::Aside;
                let bridge = self.connected_profiles();
                let connected = bridge.as_deref().unwrap_or_default();
                match pinned_profile(connected, aside, None, None) {
                    Ok(None) => unpinned_chrome = !aside && bridge.is_some(),
                    Ok(Some(key)) => {
                        serving = &BrowserEngine::Chrome;
                        profile = ScreenRelayShortText::new(key);
                        if let ScreenTabRequest::Open { url } = sending {
                            sending = ScreenTabRequest::OpenInEngine {
                                url,
                                engine: BrowserEngine::Chrome,
                                profile: profile.clone(),
                            };
                        }
                    }
                    Err(reason) => {
                        attempts.push(skip(engine, unpinned_reason(&reason, aside, connected)));
                        continue;
                    }
                }
            }
            if *engine == BrowserEngine::Builtin {
                let sent = self
                    .builtin
                    .send_with_upload_roots(thread, request.clone(), deadline, upload_roots)
                    .await;
                attempts.push(attempt(engine, &sent));
                return self.settle(thread, &plan, (engine, engine), previous, attempts, sent);
            }
            let Some(external) = self.external(serving) else {
                attempts.push(skip(engine, routing::NO_ADAPTER_REASON.to_owned()));
                continue;
            };
            let diagnosis = external
                .diagnose_profile(profile.as_ref().map(|p| p.as_str()))
                .await;
            if diagnosis.state != EngineDiagnosisState::Ready {
                attempts.push(skip(engine, routing::diagnosis_reason(&diagnosis)));
                continue;
            }
            if unpinned_chrome {
                // A browser that connected during the check was not chosen, so nothing opens in it.
                attempts.push(skip(engine, "extension not connected".to_owned()));
                continue;
            }
            // The readiness check may have taken seconds, and consent can end meanwhile.
            consent = consent_now(engine);
            if personal(engine) && consent.is_none() {
                if self.selection == EngineSelection::Explicit(BrowserEngine::Chrome) {
                    return chrome_refused();
                }
                attempts.push(skip(engine, "chrome_access_refused".to_owned()));
                continue;
            }
            let sent = external.send(thread_key, sending, deadline).await;
            attempts.push(attempt(engine, &sent));
            if nothing_reached_a_page(&sent) {
                continue;
            }
            // Opened, or possibly opened: the tab stays here and is never opened twice.
            let sent = self.settle(thread, &plan, (engine, serving), previous, attempts, sent);
            self.bind_chrome(&sent, consent.filter(|_| personal(engine)));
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
        let personal = matches!(engine, BrowserEngine::Chrome | BrowserEngine::Aside);
        let named = profile.clone();
        let consent_now = || {
            let profile = named.as_ref().map(|p| p.as_str());
            self.chrome_context(thread, profile, ChromeAction::OpenTab)
        };
        if personal && consent_now().is_none() {
            return chrome_refused();
        }
        let previous = self.previous_engine(thread_key);
        let shown = self.shown_engine(&engine, profile.as_ref().map(|p| p.as_str()));
        let plan = requested_plan(&shown, routing::is_local_dev_url(url.as_str()));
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
            return self.settle(thread, &plan, (&engine, &engine), previous, attempts, sent);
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
                engine: shown.clone(),
                ok: false,
                reason: Some(routing::diagnosis_reason(&diagnosis)),
            }];
            let sent = refused(diagnosis_to_refusal(&diagnosis.state));
            return self.settle(thread, &plan, (&shown, &engine), previous, attempts, sent);
        }
        // As above: the readiness check takes time, and the tab belongs to the consent it was opened with.
        let chrome_auth = personal.then(consent_now).flatten();
        if personal && chrome_auth.is_none() {
            return chrome_refused();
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
        let attempts = vec![attempt(&shown, &sent)];
        let sent = self.settle(thread, &plan, (&shown, &engine), previous, attempts, sent);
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
        let shown = self.shown_engine(&engine, profile_str.as_deref());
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
            let plan = requested_plan(&shown, false);
            let sent = self.builtin.send(thread, request, deadline).await;
            let attempts = vec![attempt(&shown, &sent)];
            return self.settle(thread, &plan, (&shown, &engine), previous, attempts, sent);
        }
        let Some(external) = self.external(&engine) else {
            return refused(missing_engine(&engine));
        };
        let diagnosis = external.diagnose_profile(profile_str.as_deref()).await;
        if diagnosis.state != EngineDiagnosisState::Ready {
            return refused(diagnosis_to_refusal(&diagnosis.state));
        }
        let previous = self.previous_engine(thread_key);
        let plan = requested_plan(&shown, false);
        let sent = external.send(thread_key, request, deadline).await;
        let attempts = vec![attempt(&shown, &sent)];
        let sent = self.settle(thread, &plan, (&shown, &engine), previous, attempts, sent);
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
        if reason != ScreenTabRefusalReason::ProfileSelectionRequired {
            return sent;
        }
        let connected = self.connected_profiles().unwrap_or_default();
        let aside = *engine == BrowserEngine::Aside;
        let attempts = vec![EngineAttempt {
            engine: engine.clone(),
            ok: false,
            reason: Some(unpinned_reason(&reason, aside, &connected)),
        }];
        let plan = requested_plan(engine, false);
        let previous = self.previous_engine(thread_key);
        self.settle(thread, &plan, (engine, engine), previous, attempts, sent)
    }

    /// The browser people are told about: a connected Aside is served on the Chrome route.
    fn shown_engine(&self, engine: &BrowserEngine, profile: Option<&str>) -> BrowserEngine {
        if *engine == BrowserEngine::Chrome
            && let Some(profile_key) = profile
            && let Some(connected) = self.connected_profiles()
            && let Some(info) = connected.iter().find(|p| p.profile_key == profile_key)
        {
            return engine_for_profile(info);
        }
        engine.clone()
    }

    /// Records the engine a call used: the one people see, and the one whose route the tab keeps.
    fn settle(
        &self,
        thread: &ThreadId,
        plan: &routing::EnginePlan,
        (shown, engine): (&BrowserEngine, &BrowserEngine),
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
            engine: shown.clone(),
            backend: self.backend_of_engine(engine, thread, opened),
            reason: routing::choice_reason(plan, shown, previous.as_ref()),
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
