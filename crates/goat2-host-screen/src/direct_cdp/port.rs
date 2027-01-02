//! [DirectCdpTabPort]: the headless tab backend that drives Chromium over CDP from Rust.
//!
//! It serves [crate::screen::headless_browser::HeadlessBrowser] with the same requests and outcome
//! shapes as the desktop relay, so the fallback port can route to either. Requests are serialized
//! per tab; a lost browser answers `unknown lost_channel` for an effecting request (it may have
//! landed) and `refused disconnected` otherwise.

use super::browser::{Browser, BrowserOptions, PolicyFn};
use super::ops::on_heap;
use super::outcome::{self, refused};
use super::presence_lease::{
    BrowserPresenceLeaseRegistry, DEFAULT_PRESENCE_LEASE_TTL, LeaseOwnerKind,
};
use super::process::{self, LaunchError};
use super::stability::{BrowserOwnership, WsInstanceGuard};
use super::tab::{Controller, TabHandle};
use crate::screen::handoff_lease::READING;
use crate::screen::headless_browser::HeadlessReadiness;
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::{ScreenBrowserPolicy, ScreenRelayThreadKey, ScreenTabRequest};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

#[path = "port_receipts.rs"]
mod receipts;
pub use receipts::DirectCdpConfig;
use receipts::{Receipts, agent_policy, open_tab_request};

const MAX_FILL_DIAGNOSTICS_ENTRIES: usize = 128;
/// Bound polling `live_frame` lock wait so live frames never stall 2.5s behind a slow agent op.
const LIVE_FRAME_LOCK_WAIT: Duration = Duration::from_millis(200);

#[derive(Default)]
struct FillDiagnosticsCache {
    by_tab: HashMap<
        (String, String),
        (
            Option<crate::screen::auth_diagnostics::LocatorError>,
            Option<crate::screen::auth_diagnostics::SubmissionDiagnostics>,
        ),
    >,
    order: VecDeque<(String, String)>,
}

impl FillDiagnosticsCache {
    fn record(
        &mut self,
        thread: &str,
        tab_id: &str,
        locator_error: Option<crate::screen::auth_diagnostics::LocatorError>,
        diagnostics: Option<crate::screen::auth_diagnostics::SubmissionDiagnostics>,
    ) {
        if locator_error.is_none() && diagnostics.is_none() {
            return;
        }
        let key = (thread.to_owned(), tab_id.to_owned());
        if !self.by_tab.contains_key(&key) {
            while self.by_tab.len() >= MAX_FILL_DIAGNOSTICS_ENTRIES {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.by_tab.remove(&oldest);
            }
            self.order.push_back(key.clone());
        }
        self.by_tab.insert(key, (locator_error, diagnostics));
    }

    fn take(
        &mut self,
        thread: &str,
        tab_id: &str,
    ) -> Option<(
        Option<crate::screen::auth_diagnostics::LocatorError>,
        Option<crate::screen::auth_diagnostics::SubmissionDiagnostics>,
    )> {
        let key = (thread.to_owned(), tab_id.to_owned());
        let found = self.by_tab.remove(&key);
        if found.is_some()
            && let Some(pos) = self.order.iter().position(|k| k == &key)
        {
            self.order.remove(pos);
        }
        found
    }
}

struct PortInner {
    config: DirectCdpConfig,
    ownership: BrowserOwnership,
    ws_guard: WsInstanceGuard,
    policy: Arc<Mutex<ScreenBrowserPolicy>>,
    browser: tokio::sync::Mutex<Option<Arc<Browser>>>,
    closed: AtomicBool,
    epoch: String,
    start: String,
    next_seq: AtomicU64,
    receipts: Mutex<Receipts>,
    presence_leases: BrowserPresenceLeaseRegistry,
    origin_grants: super::origin_grants::OriginGrantTable,
    state_seal_key: Option<Arc<goat2_host_secrets::state_seal::StateSealKey>>,
    state_consents: super::state_handoff::StateHandoffConsentRegistry,
    fill_diagnostics: Mutex<FillDiagnosticsCache>,
}

/// The direct CDP tab backend (see the module docs).
#[derive(Clone)]
pub struct DirectCdpTabPort {
    inner: Arc<PortInner>,
}

impl std::fmt::Debug for DirectCdpTabPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectCdpTabPort")
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl DirectCdpTabPort {
    pub fn new(config: DirectCdpConfig) -> Self {
        Self::new_with_ownership(config, BrowserOwnership::Managed)
    }

    fn new_with_ownership(config: DirectCdpConfig, ownership: BrowserOwnership) -> Self {
        use rand::RngCore;
        let mut rng = rand::rng();
        Self {
            inner: Arc::new(PortInner {
                config,
                ownership,
                ws_guard: WsInstanceGuard::new(),
                policy: Arc::new(Mutex::new(ScreenBrowserPolicy {
                    generation: 0,
                    agent_access: true,
                    blocked_browser_hosts: Vec::new(),
                    capture_redaction: None,
                })),
                browser: tokio::sync::Mutex::new(None),
                closed: AtomicBool::new(false),
                epoch: format!("{:016x}{:016x}", rng.next_u64(), rng.next_u64()),
                start: format!("{:016x}", rng.next_u64()),
                next_seq: AtomicU64::new(1),
                receipts: Mutex::new(Receipts::default()),
                presence_leases: BrowserPresenceLeaseRegistry::default(),
                origin_grants: super::origin_grants::OriginGrantTable::new(),
                state_seal_key: match goat2_host_secrets::state_seal::StateSealKey::generate() {
                    Ok(key) => Some(Arc::new(key)),
                    Err(err) => {
                        tracing::warn!(
                            error = %err,
                            "could not generate browser state handoff sealing key; state handoff disabled"
                        );
                        None
                    }
                },
                state_consents: super::state_handoff::StateHandoffConsentRegistry::new(),
                fill_diagnostics: Mutex::new(FillDiagnosticsCache::default()),
            }),
        }
    }

    /// Wraps an already-constructed `Browser` (for external transports such as Chrome MV3 or tests).
    /// Marks the port `BrowserOwnership::External` so a mid-session disconnect never spawns a local
    /// headless browser or kills the external browser process.
    pub(crate) async fn from_browser(
        browser: Arc<Browser>,
        config: DirectCdpConfig,
        policy: ScreenBrowserPolicy,
    ) -> Self {
        use rand::RngCore;
        let mut rng = rand::rng();
        let origin_grants = browser.origin_grants.clone();
        let state_seal_key = browser.state_seal_key.clone();
        let state_consents = browser.state_consents.clone();
        Self {
            inner: Arc::new(PortInner {
                config,
                ownership: BrowserOwnership::External,
                ws_guard: WsInstanceGuard::new(),
                policy: Arc::new(Mutex::new(policy)),
                browser: tokio::sync::Mutex::new(Some(browser)),
                closed: AtomicBool::new(false),
                epoch: format!("{:016x}{:016x}", rng.next_u64(), rng.next_u64()),
                start: format!("{:016x}", rng.next_u64()),
                next_seq: AtomicU64::new(1),
                receipts: Mutex::new(Receipts::default()),
                presence_leases: BrowserPresenceLeaseRegistry::default(),
                origin_grants,
                state_seal_key,
                state_consents,
                fill_diagnostics: Mutex::new(FillDiagnosticsCache::default()),
            }),
        }
    }

    fn executable(&self) -> Option<PathBuf> {
        process::resolve_browser(
            self.inner.config.executable.as_deref(),
            self.inner.config.cache_dir.as_deref(),
        )
    }

    /// Whether a browser is installed (and the port is open).
    pub fn readiness(&self) -> HeadlessReadiness {
        if self.is_closed() {
            HeadlessReadiness::Unavailable
        } else if self.executable().is_some() {
            HeadlessReadiness::Ready
        } else {
            HeadlessReadiness::BrowserNotInstalled
        }
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    /// The policy requests run under now.
    pub fn browser_policy(&self) -> ScreenBrowserPolicy {
        self.inner
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Installs a newer policy and closes every open tab it no longer allows (all of them when
    /// agent access is off). Every request, connection and redirect reads it from then on.
    pub async fn set_browser_policy(&self, policy: ScreenBrowserPolicy) {
        {
            let mut current = self.inner.policy.lock().unwrap_or_else(|e| e.into_inner());
            if policy.generation < current.generation {
                return;
            }
            *current = policy.clone();
        }
        let browser = self.inner.browser.lock().await.clone();
        if let Some(browser) = browser {
            let rules = agent_policy(&policy);
            browser
                .close_tabs_where(
                    |tab| rules.refusal(&tab.url).is_some(),
                    Instant::now() + Duration::from_secs(5),
                )
                .await;
        }
    }

    /// Bounded presence lease registry gating interactive control per `(thread_id, tab_id)`.
    pub fn presence_leases(&self) -> &BrowserPresenceLeaseRegistry {
        &self.inner.presence_leases
    }

    /// Live per-session origin grant table checked on CDP navigation, fetch, observe, and reads.
    pub fn origin_grants(&self) -> &super::origin_grants::OriginGrantTable {
        &self.inner.origin_grants
    }

    /// Grants `origin` for `session` live (no browser restart).
    pub fn grant_origin(
        &self,
        session: &str,
        origin: &str,
    ) -> Result<String, super::origin_grants::OriginGrantError> {
        self.inner.origin_grants.grant_origin(session, origin)
    }

    /// Revokes `origin` for `session` live, immediately aborting in-flight reads on matching tabs.
    pub fn revoke_origin(
        &self,
        session: &str,
        origin: &str,
    ) -> Result<bool, super::origin_grants::OriginGrantError> {
        self.inner.origin_grants.revoke_origin(session, origin)
    }

    /// Trusted host-owned registry of explicit browser state handoff consents.
    pub fn state_consents(&self) -> &super::state_handoff::StateHandoffConsentRegistry {
        &self.inner.state_consents
    }

    /// AEAD sealing key for consent-gated browser state export/import (`None` if key generation failed).
    pub fn state_seal_key(&self) -> Option<&goat2_host_secrets::state_seal::StateSealKey> {
        self.inner.state_seal_key.as_deref()
    }

    /// Consumes the granular non-secret `locator_error` and `submission_diagnostics` captured from
    /// the last credential fill refusal/completion on `(thread_key, tab_id)`.
    pub fn take_last_fill_diagnostics(
        &self,
        thread_key: &str,
        tab_id: &str,
    ) -> Option<(
        Option<crate::screen::auth_diagnostics::LocatorError>,
        Option<crate::screen::auth_diagnostics::SubmissionDiagnostics>,
    )> {
        self.inner
            .fill_diagnostics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take(thread_key, tab_id)
    }

    /// Consent-gated AEAD browser state export (`browser.export_state`) on a direct-CDP tab.
    pub async fn export_browser_state(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: goat2_contracts::screen_relay::ScreenTabRef,
        consent_id: &str,
        deadline: Instant,
    ) -> TabSend {
        if self.is_closed() {
            return TabSend::Unavailable;
        }
        if Instant::now() >= deadline {
            return TabSend::NotSent;
        }
        let Ok(tab_ref_val) = serde_json::to_value(&tab_ref) else {
            return TabSend::Answered(outcome::to_outcome(refused("params_not_allowed"), false));
        };
        let mut wire = serde_json::Map::new();
        wire.insert("op".into(), json!("browser.export_state"));
        wire.insert("tabRef".into(), tab_ref_val);
        wire.insert("consentId".into(), json!(consent_id));
        let request_id = self.next_request_id();
        let thread = thread_key.as_str().to_owned();
        let result = self
            .dispatch(
                &thread,
                "browser.export_state",
                &request_id,
                &wire,
                deadline,
                &[],
            )
            .await;
        TabSend::Answered(outcome::to_outcome(result, false))
    }

    /// Consent-gated AEAD browser state import (`browser.import_state`) on a direct-CDP tab.
    pub async fn import_browser_state(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: goat2_contracts::screen_relay::ScreenTabRef,
        consent_id: &str,
        sealed_state: goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        if self.is_closed() {
            return TabSend::Unavailable;
        }
        if Instant::now() >= deadline {
            return TabSend::NotSent;
        }
        let (Ok(tab_ref_val), Ok(sealed_val)) = (
            serde_json::to_value(&tab_ref),
            serde_json::to_value(&sealed_state),
        ) else {
            return TabSend::Answered(outcome::to_outcome(refused("params_not_allowed"), true));
        };
        let mut wire = serde_json::Map::new();
        wire.insert("op".into(), json!("browser.import_state"));
        wire.insert("tabRef".into(), tab_ref_val);
        wire.insert("consentId".into(), json!(consent_id));
        wire.insert("sealedState".into(), sealed_val);
        if let Some(url) = navigate_url {
            wire.insert("navigateUrl".into(), json!(url));
        }
        let request_id = self.next_request_id();
        let thread = thread_key.as_str().to_owned();
        let result = self
            .dispatch(
                &thread,
                "browser.import_state",
                &request_id,
                &wire,
                deadline,
                &[],
            )
            .await;
        self.inner
            .receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(&thread, &request_id, &result);
        TabSend::Answered(outcome::to_outcome(result, true))
    }

    /// The moving picture of an open tab for a person's live view. It does not wait for the call that runs on the
    /// tab, so a long agent action never stops the view.
    pub(crate) async fn live_cast(
        &self,
        tab: &goat2_contracts::screen_relay::ScreenTabRef,
        width: u32,
    ) -> Option<super::ops_live::cast::CastFeed> {
        let browser = self.inner.browser.lock().await.clone()?;
        super::ops_live::cast::open(&browser, tab, width)
    }

    /// Closes the port for good and ends the browser.
    pub async fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        self.inner.presence_leases.clear();
        let browser = self.inner.browser.lock().await.take();
        if let Some(browser) = browser {
            browser.shutdown().await;
        }
    }

    #[cfg(test)]
    pub(crate) async fn running_browser(&self) -> Option<Arc<Browser>> {
        self.inner.browser.lock().await.clone()
    }

    /// The running browser's process id, for the Linux zero-orphan tests.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn browser_pid(&self) -> Option<u32> {
        self.inner
            .browser
            .lock()
            .await
            .as_ref()
            .and_then(|b| b.pid())
    }

    async fn ensure_browser(
        &self,
        deadline: Instant,
        effecting: bool,
    ) -> Result<Arc<Browser>, Value> {
        let mut slot = self.inner.browser.lock().await;
        if let Some(browser) = slot.as_ref()
            && !browser.is_closed()
        {
            return Ok(browser.clone());
        }
        // External-owned ports (Chrome MV3 / attached external Chromium) must NEVER spawn a local
        // headless Chromium process on mid-session disconnect: fail closed.
        if self.inner.ownership == BrowserOwnership::External {
            return Err(if effecting {
                outcome::lost_channel()
            } else {
                refused("disconnected")
            });
        }
        if let Some(stale) = slot.take() {
            stale.shutdown().await;
        }
        let executable = self.executable().ok_or_else(|| refused("unavailable"))?;
        let policy_source = self.inner.policy.clone();
        let policy: PolicyFn = Arc::new(move || {
            agent_policy(&policy_source.lock().unwrap_or_else(|e| e.into_inner()))
        });
        let options = BrowserOptions {
            executable,
            sandbox: self.inner.config.sandbox,
            allow_loopback: self.inner.config.allow_loopback,
            policy,
            max_tabs_per_thread: self.inner.config.max_tabs_per_thread,
            max_tabs_total: self.inner.config.max_tabs_total,
            ws_guard: self.inner.ws_guard.clone(),
            origin_grants: self.inner.origin_grants.clone(),
            state_seal_key: self.inner.state_seal_key.clone(),
            state_consents: self.inner.state_consents.clone(),
        };
        let launch_by = deadline.min(Instant::now() + self.inner.config.launch_timeout);
        match Browser::launch(&options, self.inner.epoch[..8].to_owned(), launch_by).await {
            Ok(browser) => {
                *slot = Some(browser.clone());
                Ok(browser)
            }
            Err(LaunchError::Timeout) => Err(refused("expired")),
            Err(LaunchError::Exited(Some(problem))) => Err(refused(problem.words().0)),
            Err(_) => Err(refused("unavailable")),
        }
    }

    fn next_request_id(&self) -> String {
        let seq = self.inner.next_seq.fetch_add(1, Ordering::Relaxed);
        format!("{}.host{}-1:{}", self.inner.epoch, self.inner.start, seq)
    }

    /// Serves one tab request (the HeadlessBrowser::send_with_upload_roots contract).
    pub async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        if self.is_closed() {
            return TabSend::Unavailable;
        }
        if Instant::now() >= deadline {
            return TabSend::NotSent;
        }
        let Ok(Value::Object(wire)) = serde_json::to_value(&request) else {
            return TabSend::Answered(outcome::to_outcome(refused("params_not_allowed"), false));
        };
        let op = wire
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let effecting = outcome::is_effecting(&op);
        let opens = matches!(op.as_str(), "open" | "open_with_profile");
        if opens && self.inner.ownership == BrowserOwnership::Managed && self.executable().is_none()
        {
            // The fallback port reports browser_not_installed from readiness().
            return TabSend::Unavailable;
        }
        let request_id = self.next_request_id();
        let thread = thread_key.as_str().to_owned();
        let result = self
            .dispatch(&thread, &op, &request_id, &wire, deadline, upload_roots)
            .await;
        if matches!(op.as_str(), "fill_secret" | "fill_login" | "fill_card")
            && let Some(tab_id) = wire
                .get("tabRef")
                .and_then(|r| r.get("tabId"))
                .and_then(Value::as_str)
        {
            let le = result
                .get("locator_error")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let sd = result
                .get("submission_diagnostics")
                .or_else(|| result.pointer("/value/submission_diagnostics"))
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            self.inner
                .fill_diagnostics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record(&thread, tab_id, le, sd);
        }
        if effecting {
            self.inner
                .receipts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record(&thread, &request_id, &result);
        }
        TabSend::Answered(outcome::to_outcome(result, effecting))
    }

    #[cfg(test)]
    pub(crate) async fn dispatch_for_test(
        &self,
        thread: &str,
        op: &str,
        request_id: &str,
        request: &serde_json::Map<String, Value>,
        deadline: Instant,
    ) -> Value {
        self.dispatch(thread, op, request_id, request, deadline, &[])
            .await
    }

    async fn dispatch(
        &self,
        thread: &str,
        op: &str,
        request_id: &str,
        request: &serde_json::Map<String, Value>,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> Value {
        if op == "receipt" {
            let Some(asked) = request.get("requestId").and_then(Value::as_str) else {
                return refused("params_not_allowed");
            };
            if !asked.starts_with(&self.inner.epoch) {
                return json!({"kind": "unknown", "reason": "epoch_changed"});
            }
            return self
                .inner
                .receipts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .lookup(thread, asked);
        }
        let policy = agent_policy(&self.browser_policy());
        if !policy.agent_access && op != "close" {
            return refused("blocked_host");
        }
        let browser = match self
            .ensure_browser(deadline, outcome::is_effecting(op))
            .await
        {
            Ok(browser) => browser,
            Err(refusal) => return refusal,
        };
        match op {
            "open" | "open_with_profile" => {
                let incognito = request
                    .get("profile")
                    .and_then(|p| p.get("incognito"))
                    .and_then(Value::as_bool)
                    == Some(true);
                if op == "open_with_profile" && !incognito {
                    return refused("unsupported_op");
                }
                let Some(url) = request.get("url").and_then(Value::as_str) else {
                    return refused("params_not_allowed");
                };
                open_tab_request(
                    &browser,
                    &self.browser_policy(),
                    &self.inner.config,
                    thread,
                    url,
                    incognito,
                    request_id,
                    deadline,
                )
                .await
            }
            "claim_external_tab" if self.inner.ownership == BrowserOwnership::Managed => {
                let Some(id) = request.get("tabId").and_then(Value::as_str) else {
                    return refused("params_not_allowed");
                };
                let Some(Some(tab_ref)) =
                    browser.with_tab(id, |tab| (tab.thread_key == thread).then(|| tab.tab_ref()))
                else {
                    return refused("tab_closed");
                };
                let mut claim = request.clone();
                claim.insert("tabRef".into(), tab_ref);
                self.tab_op(
                    &browser,
                    thread,
                    "claim",
                    request_id,
                    &claim,
                    deadline,
                    upload_roots,
                )
                .await
            }
            "list_tabs" => super::ops_nav::list_tabs(&browser, thread, deadline).await,
            "select_tab" => super::ops_nav::select_tab(&browser, thread, request, deadline).await,
            _ => {
                self.tab_op(
                    &browser,
                    thread,
                    op,
                    request_id,
                    request,
                    deadline,
                    upload_roots,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)] // reason: one request's routing context, passed through once
    async fn tab_op(
        &self,
        browser: &Arc<Browser>,
        thread: &str,
        op: &str,
        request_id: &str,
        request: &serde_json::Map<String, Value>,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> Value {
        let Some(tab_ref) = request.get("tabRef") else {
            return refused("params_not_allowed");
        };
        let (Some(ref_thread), Some(tab_id), Some(generation)) = (
            tab_ref.get("threadId").and_then(Value::as_str),
            tab_ref.get("tabId").and_then(Value::as_str),
            tab_ref.get("generation").and_then(Value::as_u64),
        ) else {
            return refused("params_not_allowed");
        };
        if ref_thread != thread {
            return refused("not_owner");
        }
        let lookup = {
            let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            match state.tabs.get(tab_id) {
                Some(tab) if tab.thread_key != thread => Err(refused("not_owner")),
                Some(tab) if tab.generation != generation => Err(refused("stale_generation")),
                Some(tab) => Ok(tab.op_lock.clone()),
                None => Err(match state.closed_thread(tab_id) {
                    Some(owner) if owner != thread => refused("not_owner"),
                    _ => refused("tab_closed"),
                }),
            }
        };
        let op_lock = match lookup {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let asks = matches!(op, "human_take_control" | "close");
        if asks {
            // An input that is held down ends for it at once. A call that is given up must not cut later ones.
            browser.with_tab(tab_id, |t| {
                t.live.wanted_until = Some(deadline.min(Instant::now() + Duration::from_secs(3)));
                t.changed.notify_waiters();
            });
        }
        let lock_deadline = if op == "live_frame" {
            deadline.min(Instant::now() + LIVE_FRAME_LOCK_WAIT)
        } else {
            deadline
        };
        let Ok(guard) = tokio::time::timeout_at(lock_deadline, op_lock.lock()).await else {
            return refused("expired");
        };
        if asks {
            browser.with_tab(tab_id, |t| t.live.wanted_until = None);
        }
        let (
            session_id,
            controller,
            unknown_effect,
            needs_fresh,
            held,
            external_tab_id,
            agent_owned,
            lifecycle_state,
            must_look_again,
        ) = loop {
            let Some((
                session_id,
                controller,
                unknown_effect,
                needs_fresh,
                held,
                external_tab_id,
                agent_owned,
                lifecycle_state,
                must_look_again,
                changed,
            )) = browser.with_tab(tab_id, |t| {
                (
                    t.session_id.clone(),
                    t.controller,
                    t.unknown_effect,
                    t.needs_fresh_observe,
                    t.live.active,
                    t.external_tab_id,
                    t.agent_owned,
                    t.lifecycle_state.clone(),
                    t.must_look_again,
                    t.changed.clone(),
                )
            })
            else {
                return refused("tab_closed");
            };
            if op != "close"
                && let super::tab::TabLifecycleState::Reattaching {
                    deadline: reattach_deadline,
                    ..
                } = lifecycle_state
            {
                let wait_until = reattach_deadline.min(deadline);
                if Instant::now() < wait_until {
                    let notified = changed.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    // Re-check after arming the waiter so a notify between lock release and await is never missed.
                    let still_reattaching = browser
                        .with_tab(tab_id, |t| {
                            matches!(
                                t.lifecycle_state,
                                super::tab::TabLifecycleState::Reattaching { .. }
                            )
                        })
                        .unwrap_or(false);
                    if !still_reattaching {
                        continue;
                    }
                    let _ = tokio::time::timeout_at(wait_until, notified).await;
                    continue;
                }
                return refused("unavailable");
            }
            break (
                session_id,
                controller,
                unknown_effect,
                needs_fresh,
                held,
                external_tab_id,
                agent_owned,
                lifecycle_state,
                must_look_again,
            );
        };
        if matches!(lifecycle_state, super::tab::TabLifecycleState::DevtoolsOpen) {
            return refused("devtools_open");
        }
        // External Chrome MV3 user yield (`canceled_by_user`, trusted input, Take over, drag-out)
        // blocks ALL ops (reads, claim, close, mutations) until explicit `HumanResume`,
        // except an authenticated local-owner passive mirror `live_frame` when not `canceled_by_user`.
        if let super::tab::TabLifecycleState::UserInControl { ref reason } = lifecycle_state
            && !(op == "live_frame"
                && super::script_effect::is_local_owner_view()
                && reason != "canceled_by_user")
        {
            return refused("user_in_control");
        }
        // While a paired person holds the tab, every agent op waits, the close included
        // (tabActions.ts takeover gate, tabManager.ts close).
        // A person closing a headless tab from a live view (host-only flag, live_control/close.rs) may
        // close the one they or another viewer took: nobody else can hold a headless tab.
        let person_closes = op == "close"
            && external_tab_id.is_none()
            && request.get("byPerson") == Some(&Value::Bool(true));
        if held && !person_closes && !super::ops_live::allowed_during_takeover(op, request) {
            return refused("user_in_control");
        }
        let effecting = outcome::is_effecting(op);
        // Clearing routes only gives the page back its own answers: it is never held up, so routes cannot
        // outlive the cell that made them.
        let clears_routes = op == "unroute";
        if effecting
            && op != "keep"
            && !clears_routes
            && !person_closes
            && let Err(conflict) = self.inner.presence_leases.check_interactive(
                thread,
                tab_id,
                thread,
                LeaseOwnerKind::Agent,
            )
        {
            return refused(conflict.wire_code());
        }
        // Active viewer and presence leases were checked above. A released tab still needs an explicit claim.
        let needs_control = effecting && !matches!(op, "claim" | "keep") && !clears_routes;
        if needs_control && controller == Controller::Human && !person_closes {
            return refused("not_in_control");
        }
        if op == "close" {
            if external_tab_id.is_some() && !agent_owned {
                return refused("user_owned_tab");
            }
            // A person's live-view close whose caller lost its grant while it waited for this tab
            // never starts; one that starts runs to its end, cleanup included.
            if !crate::screen::admission::admitted() {
                return refused("not_authorized");
            }
            return match browser.close_tab_checked(tab_id, deadline).await {
                Ok(true) => {
                    self.inner.presence_leases.release_tab(thread, tab_id);
                    outcome::dispatched_ok(
                        request_id,
                        Some(
                            json!({"_verification": {"verdict": "confirmed", "evidence": ["observed:tab_closed"]}}),
                        ),
                    )
                }
                Ok(false) => outcome::lost_channel(),
                Err(err) => refused(err.wire_code()),
            };
        }
        if needs_control {
            if unknown_effect {
                return refused("unavailable");
            }
            if op != "dialog" && (needs_fresh || must_look_again) {
                return refused("stale_generation");
            }
        }
        let leases = &self.inner.presence_leases;
        if let Err(conflict) = super::ops_live::hold_presence(leases, thread, tab_id, op, held) {
            return refused(conflict.wire_code());
        }
        // The agent holds the tab while its op runs and for the default lease time after it.
        let agent_lease = if effecting && op != "keep" && !clears_routes {
            let ttl = deadline
                .saturating_duration_since(Instant::now())
                .max(DEFAULT_PRESENCE_LEASE_TTL);
            match leases.acquire_shared_tab(thread, tab_id, Some(ttl)) {
                Ok(lease) => Some(lease.lease_id),
                Err(conflict) => return refused(conflict.wire_code()),
            }
        } else {
            None
        };
        // What the agent does next may start requests and downloads: networkIdle and download waits look
        // from here on.
        if effecting && !matches!(op, "claim" | "keep" | "route" | "unroute" | "emulate") {
            browser.with_tab(tab_id, |t| {
                t.network.touch(Instant::now());
                t.downloads.note_action(Instant::now());
            });
        }
        // A download wait may last minutes: it runs beside the tab's other calls.
        let _guard = (op != "wait_for_download").then_some(guard);
        let (_fence, _fence_guard) = browser.call_fences.start(request_id);
        let handle = TabHandle {
            browser: browser.clone(),
            tab_id: tab_id.to_owned(),
            session_id,
            external_tab_id,
            request_id: request_id.to_owned(),
            deadline,
            frame: None,
        };
        if effecting && !matches!(op, "claim" | "keep") {
            super::ops_routes::prepare_attached(&handle, op).await;
        }
        let result = if op == "human_navigate" {
            on_heap(|| super::ops_live::run(&handle, op, request)).await
        } else {
            on_heap(|| super::ops::dispatch(&handle, op, request, upload_roots)).await
        };
        super::ops_live::settle_presence(leases, thread, tab_id, op, &result);
        if let Some(lease_id) = agent_lease {
            let _ = leases.renew(thread, tab_id, lease_id, thread, None);
        }
        if matches!(op, "observe" | "screenshot")
            && request.get("internal") != Some(&Value::Bool(true))
            && READING.try_with(|_| ()).is_err()
            && result.get("kind").and_then(Value::as_str) == Some("ok")
        {
            browser.with_tab(tab_id, |t| {
                t.must_look_again = false;
                t.needs_fresh_observe = false;
                t.unknown_effect = false;
            });
        }
        let result =
            if browser.is_closed() && result.get("kind").and_then(Value::as_str) != Some("ok") {
                if effecting {
                    outcome::lost_channel()
                } else {
                    refused("disconnected")
                }
            } else {
                result
            };
        if effecting && op != "dialog" && outcome::is_unknown(&result) {
            browser.with_tab(tab_id, |t| t.unknown_effect = true);
        }
        result
    }
}

#[cfg(test)]
#[path = "port_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "port_live_view_tests.rs"]
mod live_view_tests;
