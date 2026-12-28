//! [RoutingTabPort]: the [TabPort] screen cells use. It sends each `openTab` to the first ready
//! engine in the [routing::plan] order, keeps every later call on the engine that opened the tab
//! and records the [EngineChoice] the cell reports.
//!
//! No tab ever moves between engines. When an external engine stops answering, calls on its tabs
//! are refused (`disconnected`, `tab_closed`) and never retried in GOAT browser. A new tab may
//! open in another engine, and its choice then names every engine skipped and the engine the
//! thread used before.

use super::chrome_authorizer::{
    ChromeAction, ChromeAuthContext, ChromeExecutionAuthorizer, authorize_chrome_access,
};
use super::routing::{self, EngineSelection};
use crate::screen::browser_policy::BrowserPolicySource;
use crate::screen::headless_browser::{FallbackTabPort, append_tabs, listed_tabs, tag_tabs};
use crate::screen::relay::{TabPort, TabSend, TabUnavailableReason};
use async_trait::async_trait;
use goat2_contracts::screen_relay::{
    ScreenBrowserPolicy, ScreenRelayThreadKey, ScreenTabOutcome, ScreenTabReceiptKind,
    ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::{
    BrowserEngine, EngineAttempt, EngineChoice, EngineDiagnosis, EngineDiagnosisState,
    HostSettings, ThreadId,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use tokio::time::Instant;

/// Most tabs and threads remembered; the least recently used are forgotten first.
const MAX_TRACKED: usize = 4096;

/// A browser engine other than GOAT browser that can serve agent tabs.
#[async_trait]
pub trait ExternalTabEngine: Send + Sync {
    fn engine(&self) -> BrowserEngine;
    /// This engine's readiness on this machine. Asked only when a tab needs the engine, never at
    /// host start; an implementation may answer from a recent check.
    async fn diagnose(&self) -> EngineDiagnosis;
    /// Readiness narrowed to a specific profile label/key (default: delegates to [Self::diagnose]).
    async fn diagnose_profile(&self, _profile: Option<&str>) -> EngineDiagnosis {
        self.diagnose().await
    }
    /// Serves an `open` or a call on a tab this engine opened. Tab ids it mints never collide
    /// with GOAT browser's.
    async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend;
    /// Like [Self::send], forwarding authorized local upload roots for file upload containment.
    async fn send_with_upload_roots(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
        _upload_roots: &[PathBuf],
    ) -> TabSend {
        self.send(thread_key, request, deadline).await
    }
    /// Applies updated live browser policy (`agent_access` and `blocked_browser_hosts`) to this
    /// external engine (syncing rules and detaching/closing disallowed tabs).
    async fn apply_browser_policy(&self, _policy: ScreenBrowserPolicy) {}
    /// Notifies the external engine that an agent turn ended (e.g. Chrome MV3 idle detach).
    async fn notify_turn_ended(&self, _thread_key: &ScreenRelayThreadKey) {}
    /// Returns the Chrome Native Messaging broker handle when this engine is Chrome MV3.
    fn chrome_bridge_broker(
        &self,
    ) -> Option<crate::chrome_bridge::broker::ChromeBridgeBrokerHandle> {
        None
    }
    /// The profile that owns a previously opened external tab, when known.
    fn tab_profile(&self, _tab_id: &str) -> Option<String> {
        None
    }
}

#[derive(Clone)]
struct TabRoute {
    engine: BrowserEngine,
    choice: EngineChoice,
    seq: u64,
    chrome_auth: Option<ChromeAuthContext>,
}

#[derive(Default)]
struct RouteState {
    /// Bumped by every recorded choice.
    seq: u64,
    /// (thread key, tab id) -> the engine that opened the tab.
    tabs: HashMap<(String, String), TabRoute>,
    /// Thread key -> the last choice and its seq.
    threads: HashMap<String, (u64, EngineChoice)>,
}

impl RouteState {
    fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn record_thread(&mut self, thread_key: &str, choice: EngineChoice) {
        let seq = self.next();
        self.threads.insert(thread_key.to_owned(), (seq, choice));
        if self.threads.len() > MAX_TRACKED
            && let Some(oldest) = self
                .threads
                .iter()
                .min_by_key(|(_, (seq, _))| *seq)
                .map(|(key, _)| key.clone())
        {
            self.threads.remove(&oldest);
        }
    }

    /// Past [MAX_TRACKED] only GOAT browser bindings are forgotten: losing an external one would
    /// send that tab's next call to GOAT browser.
    fn record_tab(&mut self, key: (String, String), engine: BrowserEngine, choice: EngineChoice) {
        let seq = self.next();
        self.tabs.insert(
            key,
            TabRoute {
                engine,
                choice,
                seq,
                chrome_auth: None,
            },
        );
        if self.tabs.len() > MAX_TRACKED
            && let Some(oldest) = self
                .tabs
                .iter()
                .filter(|(_, route)| route.engine == BrowserEngine::Builtin)
                .min_by_key(|(_, route)| route.seq)
                .map(|(key, _)| key.clone())
        {
            self.tabs.remove(&oldest);
        }
    }

    /// The thread's tabs in an external engine, by engine.
    fn external_tabs(
        &self,
        thread_key: &str,
    ) -> BTreeMap<String, (BrowserEngine, BTreeSet<String>)> {
        let mut held = BTreeMap::new();
        for ((thread, tab_id), route) in &self.tabs {
            if thread == thread_key && route.engine != BrowserEngine::Builtin {
                held.entry(route.engine.as_str().to_owned())
                    .or_insert_with(|| (route.engine.clone(), BTreeSet::new()))
                    .1
                    .insert(tab_id.clone());
            }
        }
        held
    }
}

/// Routes agent tabs across Aside, Chrome, Ego and GOAT browser (PRD part3/engines.md & part6).
pub struct RoutingTabPort {
    builtin: Arc<dyn TabPort>,
    externals: Vec<Arc<dyn ExternalTabEngine>>,
    selection: EngineSelection,
    device: String,
    state: Mutex<RouteState>,
    policy_source: OnceLock<Arc<dyn BrowserPolicySource>>,
    sent_policy: tokio::sync::Mutex<Option<ScreenBrowserPolicy>>,
    chrome_authorizer: Mutex<Option<Arc<dyn ChromeExecutionAuthorizer>>>,
}

impl std::fmt::Debug for RoutingTabPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoutingTabPort")
            .field("selection", &self.selection)
            .field("externals", &self.externals.len())
            .finish()
    }
}

impl RoutingTabPort {
    /// `builtin` serves GOAT browser tabs; `externals` are the other engines this host can
    /// drive; `device` names this machine in each [EngineChoice].
    pub fn new(
        builtin: Arc<dyn TabPort>,
        externals: Vec<Arc<dyn ExternalTabEngine>>,
        selection: EngineSelection,
        device: impl Into<String>,
    ) -> Self {
        Self {
            builtin,
            externals,
            selection,
            device: device.into(),
            state: Mutex::new(RouteState::default()),
            policy_source: OnceLock::new(),
            sent_policy: tokio::sync::Mutex::new(None),
            chrome_authorizer: Mutex::new(None),
        }
    }

    pub fn set_chrome_authorizer(&self, authorizer: Arc<dyn ChromeExecutionAuthorizer>) {
        if let Ok(mut installed) = self.chrome_authorizer.lock() {
            *installed = Some(authorizer);
        }
    }

    fn chrome_context(
        &self,
        thread: &ThreadId,
        profile: Option<&str>,
        action: ChromeAction,
    ) -> Option<ChromeAuthContext> {
        let authorizer = self.chrome_authorizer.lock().ok()?.clone()?;
        let ctx = authorizer.context(thread, profile, action)?;
        (ctx.thread_id == *thread
            && ctx.action == action
            && ctx.profile.as_deref() == profile
            && authorize_chrome_access(&ctx))
        .then_some(ctx)
    }

    fn bind_chrome(&self, sent: &TabSend, ctx: Option<ChromeAuthContext>) {
        if let (
            Some(mut ctx),
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab), ..
            }),
        ) = (ctx, sent)
        {
            if let Some(engine) = self.external(&BrowserEngine::Chrome) {
                if let Some(profile) = engine.tab_profile(tab.tab_id.as_str()) {
                    ctx.profile = Some(profile);
                } else if engine.chrome_bridge_broker().is_some() {
                    return;
                }
            }
            let key = (
                tab.thread_id.as_str().to_owned(),
                tab.tab_id.as_str().to_owned(),
            );
            if let Some(route) = self.lock().tabs.get_mut(&key) {
                route.chrome_auth = Some(ctx);
            }
        }
    }

    /// Installs the live host browser policy (`agent_access` & `blocked_browser_hosts`) on both
    /// the built-in [FallbackTabPort] and every registered external engine (such as Chrome MV3),
    /// pushing live Settings updates in the background and before every external dispatch.
    pub fn install_browser_policy(
        self: &Arc<Self>,
        fallback: Arc<FallbackTabPort>,
        mut settings: tokio::sync::watch::Receiver<HostSettings>,
    ) -> Arc<dyn BrowserPolicySource> {
        let policy = fallback.install_browser_policy(settings.clone());
        let _ = self.policy_source.set(policy.clone());
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let weak = Arc::downgrade(self);
            let mut fence = goat2_engine_api::vault_fence::changes();
            rt.spawn(async move {
                if let Some(router) = weak.upgrade() {
                    router.apply_external_browser_policy().await;
                }
                loop {
                    tokio::select! {
                        changed = settings.changed() => if changed.is_err() { break },
                        Ok(()) = fence.changed() => {}
                    }
                    let Some(router) = weak.upgrade() else {
                        break;
                    };
                    router.apply_external_browser_policy().await;
                }
            });
        }
        policy
    }

    /// Reads the live browser policy and, when it changed, pushes it to all external engines.
    pub async fn apply_external_browser_policy(&self) {
        let Some(source) = self.policy_source.get() else {
            return;
        };
        let live = source.browser_policy();
        let mut sent = self.sent_policy.lock().await;
        let capture_redaction = Some(live.capture_redaction);
        let (agent_access, hosts) = (live.allows_agents(), live.blocked_hosts);
        if sent.as_ref().is_some_and(|p| {
            p.agent_access == agent_access
                && p.blocked_browser_hosts == hosts
                && p.capture_redaction == capture_redaction
        }) {
            return;
        }
        let policy = ScreenBrowserPolicy {
            generation: sent.as_ref().map_or(1, |p| p.generation + 1),
            agent_access,
            blocked_browser_hosts: hosts,
            capture_redaction,
        };
        *sent = Some(policy.clone());
        drop(sent);
        for external in &self.externals {
            external.apply_browser_policy(policy.clone()).await;
        }
    }

    pub fn selection(&self) -> &EngineSelection {
        &self.selection
    }

    /// Ends the run's hold on browser tabs: from this call on it claims none, and in the background the tabs it
    /// borrowed go back to the person and connected external engines hear that the turn ended (e.g. Chrome MV3
    /// idle debugger detach). Without a Tokio runtime only the first part happens.
    pub fn run_finished_bg(self: &Arc<Self>, thread: &ThreadId, run_id: &str) {
        let claimed = self.builtin.finish_run(thread, run_id);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let router = self.clone();
            let tid = thread.clone();
            rt.spawn(async move {
                if let Some(through) = claimed {
                    router.builtin.release_claims(&tid, through).await;
                }
                router.notify_turn_ended(&tid).await;
            });
        }
    }

    /// A mark to pass to [Self::choice_since] after a cell ran.
    pub fn choice_mark(&self) -> u64 {
        self.lock().seq
    }

    /// The engine choice behind the thread's latest tab call after `mark`: None when the thread
    /// used no tab since then.
    pub fn choice_since(&self, thread: &ThreadId, mark: u64) -> Option<EngineChoice> {
        let key = self.builtin.thread_key(thread)?;
        self.lock()
            .threads
            .get(key.as_str())
            .filter(|(seq, _)| *seq > mark)
            .map(|(_, choice)| choice.clone())
    }

    fn lock(&self) -> MutexGuard<'_, RouteState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn external(&self, engine: &BrowserEngine) -> Option<&Arc<dyn ExternalTabEngine>> {
        self.externals.iter().find(|e| e.engine() == *engine)
    }

    fn builtin_tab_choice(&self) -> EngineChoice {
        EngineChoice {
            device: self.device.clone(),
            engine: BrowserEngine::Builtin,
            backend: None,
            reason: "This tab is open in GOAT browser".to_owned(),
            attempts: Vec::new(),
        }
    }

    /// Which browser served a GOAT browser tab; the external engines have no backends.
    fn backend_of_engine(
        &self,
        engine: &BrowserEngine,
        thread: &ThreadId,
        tab_id: Option<&str>,
    ) -> Option<goat2_contracts::EngineBackend> {
        (*engine == BrowserEngine::Builtin)
            .then(|| self.builtin.backend_of(thread, tab_id))
            .flatten()
    }

    async fn list_builtin(&self, thread: &ThreadId, deadline: Instant) -> TabSend {
        let mut sent = self
            .builtin
            .send(thread, ScreenTabRequest::ListTabs {}, deadline)
            .await;
        tag_tabs(&mut sent, "engine", BrowserEngine::Builtin.as_str());
        sent
    }

    /// GOAT browser's list plus the tabs this thread holds in other engines. The person's other tabs in those
    /// engines are left out: they are listed only when the agent names the engine.
    async fn list_all(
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
            let mut sent = external
                .send(thread_key, ScreenTabRequest::ListTabs {}, deadline)
                .await;
            tag_tabs(&mut sent, "engine", engine.as_str());
            entries = listed_tabs(&sent);
            entries.retain(|tab| tab["tabId"].as_str().is_some_and(|id| held.remove(id)));
        }
        entries.extend(
            held.into_iter()
                .map(|id| json!({ "tabId": id, "engine": engine.as_str() })),
        );
        entries
    }

    async fn open(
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
        let previous = self
            .lock()
            .threads
            .get(thread_key.as_str())
            .map(|(_, choice)| choice.engine.clone());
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

    async fn open_in_engine(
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
        let chrome_auth = if engine == BrowserEngine::Chrome {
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
        let previous = self
            .lock()
            .threads
            .get(thread_key.as_str())
            .map(|(_, choice)| choice.engine.clone());
        let plan = routing::EnginePlan {
            order: vec![engine.clone()],
            why: routing::PlanWhy::Requested {
                local_dev_page: routing::is_local_dev_url(url.as_str()),
            },
        };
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
        let sent = external
            .send(
                thread_key,
                ScreenTabRequest::OpenInEngine {
                    url,
                    engine: engine.clone(),
                    profile,
                },
                deadline,
            )
            .await;
        let attempts = vec![attempt(&engine, &sent)];
        let sent = self.settle(thread, &plan, &engine, previous, attempts, sent);
        self.bind_chrome(&sent, chrome_auth);
        sent
    }

    async fn claim_external_tab(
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
            let previous = self
                .lock()
                .threads
                .get(thread_key.as_str())
                .map(|(_, choice)| choice.engine.clone());
            let plan = routing::EnginePlan {
                order: vec![engine.clone()],
                why: routing::PlanWhy::Requested {
                    local_dev_page: false,
                },
            };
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
        let previous = self
            .lock()
            .threads
            .get(thread_key.as_str())
            .map(|(_, choice)| choice.engine.clone());
        let plan = routing::EnginePlan {
            order: vec![engine.clone()],
            why: routing::PlanWhy::Requested {
                local_dev_page: false,
            },
        };
        let sent = external.send(thread_key, request, deadline).await;
        let attempts = vec![attempt(&engine, &sent)];
        let sent = self.settle(thread, &plan, &engine, previous, attempts, sent);
        self.bind_chrome(&sent, chrome_auth);
        sent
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

/// True when a send provably changed nothing, so trying the next engine opens no second tab.
///
/// Only an engine that could not serve at all (unavailable, disconnected, out of tabs) falls
/// through. Any other refusal (a blocked page, a permission) is the answer for this open, and a
/// refusal whose receipt says the request was dispatched (or is unknown) may have landed.
fn nothing_reached_a_page(sent: &TabSend) -> bool {
    match sent {
        TabSend::Unavailable | TabSend::NotSent => true,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason, receipt, ..
        }) => {
            matches!(
                reason,
                ScreenTabRefusalReason::Unavailable
                    | ScreenTabRefusalReason::Disconnected
                    | ScreenTabRefusalReason::TabLimit
            ) && receipt
                .as_ref()
                .is_none_or(|r| r.kind == ScreenTabReceiptKind::Refused)
        }
        _ => false,
    }
}

fn attempt(engine: &BrowserEngine, sent: &TabSend) -> EngineAttempt {
    let reason = match sent {
        TabSend::Answered(ScreenTabOutcome::Ok { .. }) => None,
        TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
            Some(format!("refused the tab ({})", reason.as_str()))
        }
        TabSend::Unavailable => Some("no browser was available".to_owned()),
        TabSend::NotSent => Some("the request was not sent in time".to_owned()),
        TabSend::Answered(ScreenTabOutcome::Unknown { reason })
            if matches!(reason.as_str(), "navigation_failed" | "navigation_blocked") =>
        {
            Some("the page did not load".to_owned())
        }
        TabSend::NoAnswer
        | TabSend::Answered(ScreenTabOutcome::Unknown { .. } | ScreenTabOutcome::Other(_)) => {
            Some("no answer; the tab may have opened".to_owned())
        }
    };
    EngineAttempt {
        engine: engine.clone(),
        ok: reason.is_none(),
        reason,
    }
}

fn refused(reason: ScreenTabRefusalReason) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Refused {
        reason,
        receipt: None,
        diagnostic: None,
    })
}

/// Only Chrome is reached through an extension; another engine this host does not run is just unavailable.
fn missing_engine(engine: &BrowserEngine) -> ScreenTabRefusalReason {
    if *engine == BrowserEngine::Chrome {
        ScreenTabRefusalReason::ExtensionNotConnected
    } else {
        ScreenTabRefusalReason::Unavailable
    }
}

fn chrome_refused() -> TabSend {
    refused(ScreenTabRefusalReason::Unknown(
        "chrome_access_refused".into(),
    ))
}

fn diagnosis_to_refusal(state: &EngineDiagnosisState) -> ScreenTabRefusalReason {
    match state {
        EngineDiagnosisState::ExtensionNotConnected => {
            ScreenTabRefusalReason::ExtensionNotConnected
        }
        EngineDiagnosisState::ProfileSelectionRequired => {
            ScreenTabRefusalReason::ProfileSelectionRequired
        }
        EngineDiagnosisState::VersionMismatch => ScreenTabRefusalReason::VersionMismatch,
        EngineDiagnosisState::NotRunning | EngineDiagnosisState::NotInstalled => {
            ScreenTabRefusalReason::Unavailable
        }
        EngineDiagnosisState::NotSignedIn => ScreenTabRefusalReason::NotAuthorized,
        EngineDiagnosisState::Busy => ScreenTabRefusalReason::Unavailable,
        EngineDiagnosisState::Ready | EngineDiagnosisState::Unknown(_) => {
            ScreenTabRefusalReason::Unavailable
        }
    }
}

fn is_ok(sent: &TabSend) -> bool {
    matches!(sent, TabSend::Answered(ScreenTabOutcome::Ok { .. }))
}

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
            if engine == BrowserEngine::Chrome {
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

#[cfg(test)]
#[path = "port_tests.rs"]
mod tests;
