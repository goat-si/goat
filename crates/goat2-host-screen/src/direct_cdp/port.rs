//! [DirectCdpTabPort]: the headless tab backend that drives Chromium over CDP from Rust.
//!
//! It serves [crate::screen::headless_browser::HeadlessBrowser] with the same requests and outcome
//! shapes as the desktop relay, so the fallback port can route to either. Requests are serialized
//! per tab; a lost browser answers `unknown lost_channel` for an effecting request (it may have
//! landed) and `refused disconnected` otherwise.

use super::browser::{Browser, BrowserOptions, OpenError, PolicyFn};
use super::egress::AgentPolicy;
use super::outcome::{self, refused};
use super::process::{self, LaunchError};
use super::tab::{Controller, TabHandle};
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

/// Tab limits (the retired Node helper's tabManager.ts defaults).
const DEFAULT_MAX_TABS_PER_THREAD: usize = 8;
const DEFAULT_MAX_TABS_TOTAL: usize = 32;
/// Receipts kept per thread for receipt lookups after a lost reply.
const RECEIPTS_PER_THREAD: usize = 256;

/// Trusted configuration of the direct backend.
#[derive(Clone, Debug)]
pub struct DirectCdpConfig {
    pub executable: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub sandbox: bool,
    pub allow_loopback: bool,
    pub max_tabs_per_thread: usize,
    pub max_tabs_total: usize,
    pub launch_timeout: Duration,
}

impl DirectCdpConfig {
    /// The configuration a host uses: its executable and cache settings and the sandbox
    /// switches.
    pub fn for_host(executable: Option<PathBuf>, cache_dir: Option<PathBuf>) -> Self {
        Self {
            executable,
            cache_dir,
            sandbox: !process::sandbox_disabled(&|key| std::env::var_os(key)),
            allow_loopback: true,
            max_tabs_per_thread: DEFAULT_MAX_TABS_PER_THREAD,
            max_tabs_total: DEFAULT_MAX_TABS_TOTAL,
            launch_timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Default)]
struct Receipts {
    by_thread: HashMap<String, (HashMap<String, Value>, VecDeque<String>)>,
}

impl Receipts {
    fn record(&mut self, thread: &str, request_id: &str, outcome: &Value) {
        if self.by_thread.len() > 1024 && !self.by_thread.contains_key(thread) {
            self.by_thread.clear();
        }
        let (map, order) = self.by_thread.entry(thread.to_owned()).or_default();
        if map.insert(request_id.to_owned(), outcome.clone()).is_none() {
            order.push_back(request_id.to_owned());
        }
        while order.len() > RECEIPTS_PER_THREAD {
            if let Some(oldest) = order.pop_front() {
                map.remove(&oldest);
            }
        }
    }

    fn lookup(&self, thread: &str, request_id: &str) -> Value {
        self.by_thread
            .get(thread)
            .and_then(|(map, _)| map.get(request_id))
            .cloned()
            .unwrap_or_else(|| json!({"kind": "unknown", "reason": "not_in_ledger"}))
    }
}

struct PortInner {
    config: DirectCdpConfig,
    external_only: bool,
    policy: Arc<Mutex<ScreenBrowserPolicy>>,
    browser: tokio::sync::Mutex<Option<Arc<Browser>>>,
    closed: AtomicBool,
    epoch: String,
    start: String,
    next_seq: AtomicU64,
    receipts: Mutex<Receipts>,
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

fn agent_policy(policy: &ScreenBrowserPolicy) -> AgentPolicy {
    AgentPolicy {
        agent_access: policy.agent_access,
        blocked_hosts: policy.blocked_browser_hosts.clone(),
    }
}

impl DirectCdpTabPort {
    pub fn new(config: DirectCdpConfig) -> Self {
        Self::new_with_mode(config, false)
    }

    fn new_with_mode(config: DirectCdpConfig, external_only: bool) -> Self {
        use rand::RngCore;
        let mut rng = rand::rng();
        Self {
            inner: Arc::new(PortInner {
                config,
                external_only,
                policy: Arc::new(Mutex::new(ScreenBrowserPolicy {
                    generation: 0,
                    agent_access: true,
                    blocked_browser_hosts: Vec::new(),
                })),
                browser: tokio::sync::Mutex::new(None),
                closed: AtomicBool::new(false),
                epoch: format!("{:016x}{:016x}", rng.next_u64(), rng.next_u64()),
                start: format!("{:016x}", rng.next_u64()),
                next_seq: AtomicU64::new(1),
                receipts: Mutex::new(Receipts::default()),
            }),
        }
    }

    /// Wraps an already-constructed `Browser` (for external transports such as Chrome MV3 or tests).
    /// Marks the port `external_only` so a mid-session disconnect never spawns a local headless browser.
    pub(crate) async fn from_browser(
        browser: Arc<Browser>,
        config: DirectCdpConfig,
        policy: ScreenBrowserPolicy,
    ) -> Self {
        let port = Self::new_with_mode(config, true);
        *port.inner.policy.lock().unwrap_or_else(|e| e.into_inner()) = policy;
        *port.inner.browser.lock().await = Some(browser);
        port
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

    /// Closes the port for good and ends the browser.
    pub async fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        let browser = self.inner.browser.lock().await.take();
        if let Some(browser) = browser {
            browser.shutdown().await;
        }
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
        // External-only ports (Chrome MV3) must NEVER spawn a local headless Chromium process on
        // mid-session disconnect: fail closed with lost_channel (effecting) or disconnected (read).
        if self.inner.external_only {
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
        };
        let launch_by = deadline.min(Instant::now() + self.inner.config.launch_timeout);
        match Browser::launch(&options, self.inner.epoch[..8].to_owned(), launch_by).await {
            Ok(browser) => {
                *slot = Some(browser.clone());
                Ok(browser)
            }
            Err(LaunchError::Timeout) => Err(refused("expired")),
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
        if opens && self.executable().is_none() {
            // The fallback port reports browser_not_installed from readiness().
            return TabSend::Unavailable;
        }
        let request_id = self.next_request_id();
        let thread = thread_key.as_str().to_owned();
        let result = self
            .dispatch(&thread, &op, &request_id, &wire, deadline, upload_roots)
            .await;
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
                self.open(&browser, thread, url, incognito, request_id, deadline)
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

    async fn open(
        &self,
        browser: &Arc<Browser>,
        thread: &str,
        url: &str,
        incognito: bool,
        request_id: &str,
        deadline: Instant,
    ) -> Value {
        if !super::egress::is_allowed_navigation_url(url, browser.egress) {
            return refused("params_not_allowed");
        }
        if agent_policy(&self.browser_policy()).refusal(url).is_some() {
            return refused("blocked_host");
        }
        {
            let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            let (per_thread, total) = state.tab_counts(thread);
            if total >= self.inner.config.max_tabs_total
                || per_thread >= self.inner.config.max_tabs_per_thread
            {
                return refused("tab_limit");
            }
        }
        let tab_id = match browser.open_tab(thread, incognito, deadline).await {
            Ok(tab_id) => tab_id,
            Err(OpenError::Expired) => return refused("expired"),
            Err(OpenError::Unavailable) => return refused("unavailable"),
        };
        let Some((session_id, external_tab_id, op_lock)) = browser.with_tab(&tab_id, |t| {
            (t.session_id.clone(), t.external_tab_id, t.op_lock.clone())
        }) else {
            return refused("disconnected");
        };
        let _guard = op_lock.lock().await;
        let handle = TabHandle {
            browser: browser.clone(),
            tab_id: tab_id.clone(),
            session_id,
            external_tab_id,
            request_id: request_id.to_owned(),
            deadline,
        };
        let opened = super::ops_nav::open_navigate(&handle, url).await;
        if opened.get("kind").and_then(Value::as_str) != Some("ok") {
            browser
                .close_tab(&tab_id, Instant::now() + Duration::from_secs(2))
                .await;
        }
        opened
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
        let Ok(_guard) = tokio::time::timeout_at(deadline, op_lock.lock()).await else {
            return refused("expired");
        };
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
        // blocks ALL ops (reads, claim, close, mutations) until explicit `HumanResume`.
        if matches!(
            lifecycle_state,
            super::tab::TabLifecycleState::UserInControl { .. }
        ) {
            return refused("user_in_control");
        }
        // While a paired person holds the tab, every agent op waits, the close included
        // (tabActions.ts takeover gate, tabManager.ts close).
        if held && !super::ops_live::allowed_during_takeover(op, request) {
            return refused("user_in_control");
        }
        if op == "close" {
            if controller == Controller::Human {
                return refused("user_in_control");
            }
            if external_tab_id.is_some() && !agent_owned {
                return refused("user_owned_tab");
            }
            // A person's live-view close whose caller lost its grant while it waited for this tab
            // never starts; one that starts runs to its end, cleanup included.
            if !crate::screen::admission::admitted() {
                return refused("not_authorized");
            }
            return match browser.close_tab_checked(tab_id, deadline).await {
                Ok(true) => outcome::dispatched_ok(
                    request_id,
                    Some(
                        json!({"_verification": {"verdict": "confirmed", "evidence": ["observed:tab_closed"]}}),
                    ),
                ),
                Ok(false) => outcome::lost_channel(),
                Err(err) => refused(err.wire_code()),
            };
        }
        let effecting = outcome::is_effecting(op);
        if effecting && op != "claim" && op != "keep" {
            if controller == Controller::Human {
                return refused("user_in_control");
            }
            if unknown_effect {
                return refused("unavailable");
            }
            if op != "dialog" && (needs_fresh || must_look_again) {
                return refused("stale_generation");
            }
        }
        let handle = TabHandle {
            browser: browser.clone(),
            tab_id: tab_id.to_owned(),
            session_id,
            external_tab_id,
            request_id: request_id.to_owned(),
            deadline,
        };
        let result = super::ops::dispatch(&handle, op, request, upload_roots).await;
        if matches!(op, "observe" | "screenshot")
            && result.get("kind").and_then(Value::as_str) == Some("ok")
        {
            browser.with_tab(tab_id, |t| {
                t.must_look_again = false;
                t.needs_fresh_observe = false;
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
