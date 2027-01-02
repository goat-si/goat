//! [RoutingTabPort]: the [TabPort] screen cells use. It sends each `openTab` to the first ready
//! engine in the [super::routing::plan] order, keeps every later call on the engine that opened the tab
//! and records the [EngineChoice] the cell reports.
//!
//! No tab ever moves between engines. When an external engine stops answering, calls on its tabs
//! are refused (`disconnected`, `tab_closed`) and never retried in GOAT browser. A new tab may
//! open in another engine, and its choice then names every engine skipped and the engine the
//! thread used before.

use super::chrome::family::pinned_profile;
use super::chrome_authorizer::{
    ChromeAction, ChromeAuthContext, ChromeExecutionAuthorizer, authorize_chrome_access,
};
use super::routing::EngineSelection;
use crate::chrome_bridge::broker::ConnectedProfileInfo;
use crate::screen::browser_policy::BrowserPolicySource;
use crate::screen::handoff_lease::{Handoffs, Route};
use crate::screen::headless_browser::FallbackTabPort;
use crate::screen::relay::{TabPort, TabSend};
use async_trait::async_trait;
use goat2_contracts::screen_relay::ScreenTabRef;
use goat2_contracts::screen_relay::{
    ScreenBrowserPolicy, ScreenRelayShortText, ScreenRelayThreadKey, ScreenTabOutcome,
    ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::{BrowserEngine, EngineChoice, EngineDiagnosis, HostSettings, ThreadId};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use tokio::time::Instant;
#[cfg(test)]
use {
    super::routing,
    crate::screen::headless_browser::listed_tabs,
    goat2_contracts::{EngineAttempt, EngineDiagnosisState},
    helpers::{is_ok, refused},
    serde_json::json,
};

mod helpers;
mod open;
mod state;
mod state_handoff;
mod tab_port;

use state::RouteState;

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
    /// Trusted host-owned registry of browser state handoff consents, when supported.
    fn state_consents(
        &self,
    ) -> Option<&crate::direct_cdp::state_handoff::StateHandoffConsentRegistry> {
        None
    }
    /// AEAD sealing key for browser state handoff, when supported.
    fn state_seal_key(&self) -> Option<Arc<goat2_host_secrets::state_seal::StateSealKey>> {
        None
    }
    /// Consent-gated AEAD state export on a tab owned by this external engine.
    async fn export_browser_state(
        &self,
        _thread_key: &ScreenRelayThreadKey,
        _tab_ref: ScreenTabRef,
        _consent_id: &str,
        _deadline: Instant,
    ) -> TabSend {
        TabSend::Unavailable
    }
    /// Consent-gated AEAD state import on a tab owned by this external engine.
    async fn import_browser_state(
        &self,
        _thread_key: &ScreenRelayThreadKey,
        _tab_ref: ScreenTabRef,
        _consent_id: &str,
        _sealed_state: goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
        _navigate_url: Option<&str>,
        _deadline: Instant,
    ) -> TabSend {
        TabSend::Unavailable
    }
}

/// Routes agent tabs across Aside, Chrome, Ego and GOAT browser (PRD part3/engines.md & part6).
pub struct RoutingTabPort {
    pub handoffs: Handoffs,
    borrowed: Mutex<std::collections::HashMap<ScreenTabRef, String>>,
    builtin: Arc<dyn TabPort>,
    externals: Vec<Arc<dyn ExternalTabEngine>>,
    selection: EngineSelection,
    device: String,
    state: Mutex<RouteState>,
    policy_source: OnceLock<Arc<dyn BrowserPolicySource>>,
    sent_policy: tokio::sync::Mutex<Option<ScreenBrowserPolicy>>,
    chrome_authorizer: Mutex<Option<Arc<dyn ChromeExecutionAuthorizer>>>,
    state_consents: crate::direct_cdp::state_handoff::StateHandoffConsentRegistry,
    sealed_handles: crate::screen::state_handoff::SealedStateHandleStore,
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
            handoffs: Handoffs::default(),
            borrowed: Mutex::default(),
            builtin,
            externals,
            selection,
            device: device.into(),
            state: Mutex::new(RouteState::default()),
            policy_source: OnceLock::new(),
            sent_policy: tokio::sync::Mutex::new(None),
            chrome_authorizer: Mutex::new(None),
            state_consents: crate::direct_cdp::state_handoff::StateHandoffConsentRegistry::new(),
            sealed_handles: crate::screen::state_handoff::SealedStateHandleStore::default(),
        }
    }

    fn note_claim(&self, sent: &TabSend) {
        if let TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) = sent
            && let Some(run) = crate::screen::claim_run::current()
        {
            self.borrowed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(tab.clone(), run);
        }
    }

    pub(crate) fn handoff_route(&self, thread: &ThreadId, tab: &ScreenTabRef) -> Option<Route> {
        let key = self.thread_key(thread)?;
        if key.as_str() != tab.thread_id.as_str() {
            return None;
        }
        let id = tab.tab_id.as_str();
        let route = self
            .lock()
            .tabs
            .get(&(key.as_str().into(), id.into()))
            .cloned();
        let seq = route.as_ref().map_or(0, |r| r.seq);
        if let Some(r) = route
            && r.engine != BrowserEngine::Builtin
        {
            let engine = self.external(&r.engine)?;
            let profile = engine.tab_profile(id);
            if r.engine != BrowserEngine::Chrome
                || profile.is_none()
                || r.chrome_auth?.profile != profile
            {
                return None;
            }
            return Some((seq, r.engine, None, profile));
        }
        let backend = self.builtin.backend_of(thread, Some(id))?;
        if backend == goat2_contracts::EngineBackend::Desktop
            && self.borrowed.lock().ok()?.contains_key(tab)
        {
            return None;
        }
        Some((seq, BrowserEngine::Builtin, Some(backend), None))
    }

    // Done is a person's read of the already bound tab. There may be no running agent.
    pub(crate) async fn read_handoff(
        &self,
        thread: &ThreadId,
        tab: &ScreenTabRef,
        expected: &Route,
        until: Instant,
    ) -> TabSend {
        self.apply_external_browser_policy().await;
        let request = ScreenTabRequest::Observe {
            internal: Some(true),
            tab_ref: tab.clone(),
            limits: None,
            interactive_only: Some(false),
            full_page: Some(true),
            scope: None,
            query: None,
            compact: Some(false),
        };
        let engine = &expected.1;
        if self.handoff_route(thread, tab).as_ref() != Some(expected) {
            return TabSend::Unavailable;
        }
        if *engine == BrowserEngine::Builtin {
            return self.builtin.send(thread, request, until).await;
        }
        match (self.external(engine), self.thread_key(thread)) {
            (Some(port), Some(key)) => port.send(&key, request, until).await,
            _ => TabSend::Unavailable,
        }
    }

    pub fn set_chrome_authorizer(&self, authorizer: Arc<dyn ChromeExecutionAuthorizer>) {
        if let Ok(mut installed) = self.chrome_authorizer.lock() {
            *installed = Some(authorizer);
        }
    }

    pub(crate) fn chrome_context(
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

    /// The browsers connected through the extension; None when this host runs no bridge.
    fn connected_profiles(&self) -> Option<Vec<ConnectedProfileInfo>> {
        let chrome = self.external(&BrowserEngine::Chrome)?;
        Some(chrome.chrome_bridge_broker()?.connected_profiles())
    }

    /// Pins a call on the browser extension to one connected profile. `engine: "aside"` means a connected Aside when
    /// there is one, served by the Chrome engine. Consent comes first, so a refusal never tells what is connected.
    fn pin_profile(
        &self,
        thread: &ThreadId,
        mut request: ScreenTabRequest,
    ) -> Result<ScreenTabRequest, (BrowserEngine, ScreenTabRefusalReason)> {
        let (engine, profile, tab_id, action) = match &mut request {
            ScreenTabRequest::OpenInEngine {
                engine, profile, ..
            } => (engine, profile, None, ChromeAction::OpenTab),
            ScreenTabRequest::ListEngineTabs { engine, profile } => {
                (engine, profile, None, ChromeAction::ListTabs)
            }
            ScreenTabRequest::ClaimExternalTab {
                engine,
                profile,
                tab_id,
                ..
            } => (engine, profile, Some(&*tab_id), ChromeAction::ClaimTab),
            _ => return Ok(request),
        };
        let aside = *engine == BrowserEngine::Aside;
        if !aside && *engine != BrowserEngine::Chrome {
            return Ok(request);
        }
        let wanted = profile.as_ref().map(|p| p.as_str());
        if self.chrome_context(thread, wanted, action).is_none() {
            return Err((engine.clone(), helpers::consent_refusal()));
        }
        let Some(connected) = self.connected_profiles() else {
            return Ok(request);
        };
        let pinned = pinned_profile(&connected, aside, tab_id.map(|id| id.as_str()), wanted)
            .map_err(|reason| (engine.clone(), reason))?;
        if let Some(key) = pinned {
            *engine = BrowserEngine::Chrome;
            let Some(key) = ScreenRelayShortText::new(key) else {
                return Err((
                    engine.clone(),
                    ScreenTabRefusalReason::ProfileSelectionRequired,
                ));
            };
            *profile = Some(key);
        }
        Ok(request)
    }

    fn bind_chrome(&self, sent: &TabSend, ctx: Option<ChromeAuthContext>) {
        if let (
            Some(mut ctx),
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(tab), ..
            }),
        ) = (ctx, sent)
        {
            let key = (
                tab.thread_id.as_str().to_owned(),
                tab.tab_id.as_str().to_owned(),
            );
            let mut state = self.lock();
            let Some(route) = state.tabs.get_mut(&key) else {
                return;
            };
            if route.engine == BrowserEngine::Chrome
                && let Some(engine) = self.external(&BrowserEngine::Chrome)
            {
                if let Some(profile) = engine.tab_profile(tab.tab_id.as_str()) {
                    ctx.profile = Some(profile);
                } else if engine.chrome_bridge_broker().is_some() {
                    return;
                }
            }
            route.chrome_auth = Some(ctx);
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
        self.borrowed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, run| run != run_id);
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

    fn previous_engine(&self, thread_key: &ScreenRelayThreadKey) -> Option<BrowserEngine> {
        self.lock()
            .threads
            .get(thread_key.as_str())
            .map(|(_, choice)| choice.engine.clone())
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
}

#[cfg(test)]
#[path = "port_tests.rs"]
mod tests;
