//! One running Chromium: its connection, egress proxies, browser contexts and agent tabs.
//!
//! Every new target starts paused (browser-level and per-session auto-attach with
//! `waitForDebuggerOnStart`) and only runs after `Fetch` interception, isolated-world sensitive
//! form tracking, and the headless virtual WebAuthn authenticator are installed. A browser-level
//! CDP `Fetch` fence also arms lazily on the first fenced tab start so `srcdoc` and OOPIF frames
//! enforce the exact same SSRF/URL policy without blocking tab initialization.

pub(crate) use super::browser_state::{
    BrowserOptions, NewTab, OpenError, PersistentDefault, PolicyFn, SessionRole, State,
    deny_blocking_permissions, new_tab_entry,
};
use super::egress::EgressOptions;
use super::fetch_fence::BrowserFetchFence;
#[cfg(test)]
use super::fetch_fence::FetchFenceState;
use super::guard::LoopbackGrants;
use super::lifecycle::{HeadlessChromiumLifecycle, TabLifecycleAdapter};
use super::new_pages::CreateInFlight;
use super::process::{
    BrowserProcess, LaunchError, LaunchSpec, ProfileMode, current_startup_timeout,
    default_browser_context_id,
};
use super::sensitive_redaction::SENSITIVE_TRACKER_SCRIPT;
use super::socks::{EgressProxy, ProxyConfig};
use super::stability::{BrowserOwnership, CallFenceRegistry, create_target_with_window_fallback};
use super::tab::{Context, DEFAULT_VIEWPORT, TabEntry, WORLD_NAME};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use super::webauthn::install_headless_virtual_authenticator;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// A running browser (headless Chromium or Chrome MV3 extension transport).
pub(crate) struct Browser {
    pub(crate) transport: Arc<dyn CdpTransport>,
    pub(crate) lifecycle: Arc<dyn TabLifecycleAdapter>,
    pub(crate) ownership: BrowserOwnership,
    /// True when backed by a Linux `Xvfb` headed virtual screen (keeps X11 drag interception armed).
    pub(crate) virtual_screen_headed: bool,
    /// Default on-disk context bound to at most one owning thread for persistent named profiles.
    pub(crate) persistent_default: Option<PersistentDefault>,
    process: Mutex<Option<BrowserProcess>>,
    _proxy: Option<EgressProxy>,
    pub(crate) state: Mutex<State>,
    pub(crate) fetch_fence: BrowserFetchFence,
    /// Where each browser context saves its downloads (ops_download.rs).
    pub(crate) downloads: super::ops_download::ContextDownloads,
    /// Secrets filled into pages, and what stays shut because of them (ops_fill.rs).
    pub(crate) fills: super::ops_fill::FillMemory,
    /// Live per-session origin grant table checked on navigation, fetch, observe, and reads.
    pub(crate) origin_grants: super::origin_grants::OriginGrantTable,
    /// Optional fixed session key for origin grants (Chrome MV3 profile key; `None` uses tab thread key).
    pub(crate) grant_session_key: Option<String>,
    /// Session AEAD sealing key for consent-gated browser state export/import (`None` disables handoff).
    pub(crate) state_seal_key: Option<Arc<goat2_host_secrets::state_seal::StateSealKey>>,
    /// Trusted host-owned registry of explicit browser state handoff approvals.
    pub(crate) state_consents: super::state_handoff::StateHandoffConsentRegistry,
    pub(crate) call_fences: CallFenceRegistry,
    pub(crate) reattaching_tabs: Mutex<HashSet<String>>,
    pub(crate) egress: EgressOptions,
    pub(crate) policy: PolicyFn,
    pub(crate) attached: Notify,
    event_task: Mutex<Option<JoinHandle<()>>>,
    pub(crate) tab_prefix: String,
    pub(crate) next_tab: AtomicU64,
    /// Held per thread while its shared context is made, so tabs opened at once wait for one context.
    making_context: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
    /// (per thread, total) open tab limits.
    pub(crate) tab_limits: (usize, usize),
}

/// A tab that is being opened. It holds one of its thread's places from before its context is chosen until
/// the tab is registered, so tabs opened at once cannot pass the limits together, and it keeps its context
/// from being disposed when another open there fails. An open that ends without its tab, also because
/// nobody waits for it any more, takes back what it made.
pub(crate) struct OpeningTab {
    browser: Arc<Browser>,
    thread_key: String,
    /// Its entry in [State::adopting]: a name of its own, then the id of its page.
    place: String,
    context: Option<Arc<Context>>,
    /// The page the browser made for it.
    page: Option<String>,
    /// The tab is open, or everything was taken back.
    settled: bool,
}

impl OpeningTab {
    fn uses(&mut self, state: &mut State, context: &Arc<Context>) {
        let held = (self.thread_key.clone(), context.id.clone());
        state.adopting.insert(self.place.clone(), held);
        self.context = Some(context.clone());
    }

    /// The page exists: registering the tab under its id gives the place back.
    fn created(&mut self, target_id: &str) {
        let mut state = self.browser.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(held) = state.adopting.remove(&self.place) {
            state.adopting.insert(target_id.to_owned(), held);
        }
        self.place = target_id.to_owned();
        self.page = Some(target_id.to_owned());
    }

    /// Gives the place back, and forgets the page and its tab unless the tab is open.
    fn give_back(&self) {
        let mut state = self.browser.state.lock().unwrap_or_else(|e| e.into_inner());
        state.adopting.remove(&self.place);
        let Some(page) = self.page.as_ref().filter(|_| !self.settled) else {
            return;
        };
        state.new_pages.forget(page);
        let tab = state.tabs.values().find(|t| t.target_id == *page);
        if let Some(tab_id) = tab.map(|t| t.tab_id.clone()) {
            state.drop_tab(&tab_id);
        }
    }

    /// Ends an open that failed: nothing it made stays.
    async fn undo(mut self) {
        self.give_back();
        let (context, page) = (self.context.clone(), self.page.clone());
        take_back(&self.browser, context, page).await;
        self.settled = true;
    }
}

impl Drop for OpeningTab {
    fn drop(&mut self) {
        self.give_back();
        if self.settled || self.context.is_none() {
            return;
        }
        // Without a runtime the host is stopping, and the browser goes with it.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let (browser, context, page) =
                (self.browser.clone(), self.context.take(), self.page.take());
            runtime.spawn(async move { take_back(&browser, context, page).await });
        }
    }
}

/// Closes the page of an open that failed and disposes its context when nothing else uses it.
async fn take_back(browser: &Arc<Browser>, context: Option<Arc<Context>>, page: Option<String>) {
    let deadline = Instant::now() + Duration::from_secs(2);
    if let Some(page) = page
        && close_unanswered(browser, &page, deadline).await
    {
        // Another tab may keep the context, and nothing else knows this page any more.
        let browser = browser.clone();
        tokio::spawn(async move {
            for _ in 0..CLOSE_RETRIES {
                if !close_unanswered(&browser, &page, Instant::now() + CLOSE_RETRY_BUDGET).await {
                    return;
                }
            }
            tracing::warn!("direct CDP: a page that was never opened could not be closed");
        });
    }
    if let Some(context) = context {
        browser.release_context(&context, deadline).await;
    }
}

/// How often, and how long each time, a page whose close got no answer is closed again.
const CLOSE_RETRIES: usize = 5;
const CLOSE_RETRY_BUDGET: Duration = Duration::from_secs(10);

/// Closes a page; true when the browser did not answer in time. An error it answers means the page is gone.
async fn close_unanswered(browser: &Browser, page: &str, deadline: Instant) -> bool {
    let params = json!({"targetId": page});
    let closed = browser.call_session(None, "Target.closeTarget", params, deadline);
    matches!(closed.await, Err(CdpError::Timeout))
}

impl std::fmt::Debug for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser")
            .field("ownership", &self.ownership)
            .field("closed", &self.transport.is_closed())
            .finish_non_exhaustive()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(task) = self
            .event_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
        // Only host-managed browsers own a Chromium process tree and profile folder.
        if self.ownership == BrowserOwnership::Managed {
            drop(
                self.process
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take(),
            );
        }
    }
}

impl Browser {
    /// Starts the browser-wide proxy and the browser, then turns on auto-attach, all before "deadline" and within
    /// the platform readiness timeout.
    pub(crate) async fn launch(
        options: &BrowserOptions,
        tab_prefix: String,
        deadline: Instant,
    ) -> Result<Arc<Self>, LaunchError> {
        let deadline = deadline.min(Instant::now() + current_startup_timeout());
        let is_persistent = matches!(options.profile_mode, ProfileMode::Persistent { .. });
        let default_grants = is_persistent.then(LoopbackGrants::default);
        let proxy = EgressProxy::start(ProxyConfig {
            allow_loopback: is_persistent && options.allow_loopback,
            authorize_loopback: default_grants
                .as_ref()
                .map(LoopbackGrants::proxy_authorizer),
            policy: options.policy.clone(),
            lookup: None,
        })
        .await
        .map_err(|_| LaunchError::Spawn)?;
        let spec = LaunchSpec {
            executable: options.executable.clone(),
            proxy_url: proxy.proxy_url(),
            by_pipe: super::process::wants_pipe(),
            sandbox: options.sandbox,
            language: LaunchSpec::host_language(),
            profile_mode: options.profile_mode.clone(),
            virtual_screen: options.virtual_screen,
            #[cfg(target_os = "linux")]
            xvfb_path: options.xvfb_path.clone(),
        };
        let (process, conn, events) =
            BrowserProcess::launch_guarded(&spec, deadline, options.ws_guard.clone()).await?;
        let virtual_screen_headed = process.is_headed_virtual_screen();
        let transport: Arc<dyn CdpTransport> = Arc::new(conn);
        let persistent_default = match default_grants {
            Some(grants) => {
                let default_id = default_browser_context_id(transport.as_ref(), deadline)
                    .await
                    .ok_or(LaunchError::Spawn)?;
                Some(PersistentDefault::new(default_id, grants))
            }
            None => None,
        };
        let lifecycle: Arc<dyn TabLifecycleAdapter> =
            Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
        let browser = Arc::new(Self {
            transport,
            lifecycle,
            ownership: BrowserOwnership::Managed,
            virtual_screen_headed,
            persistent_default,
            process: Mutex::new(Some(process)),
            _proxy: Some(proxy),
            state: Mutex::new(State::default()),
            fetch_fence: BrowserFetchFence::default(),
            downloads: Default::default(),
            fills: Default::default(),
            origin_grants: options.origin_grants.clone(),
            grant_session_key: None,
            state_seal_key: options.state_seal_key.clone(),
            state_consents: options.state_consents.clone(),
            call_fences: CallFenceRegistry::default(),
            reattaching_tabs: Mutex::new(HashSet::new()),
            egress: EgressOptions {
                allow_loopback: options.allow_loopback,
            },
            policy: options.policy.clone(),
            attached: Notify::new(),
            event_task: Mutex::new(None),
            tab_prefix,
            next_tab: AtomicU64::new(1),
            making_context: Mutex::default(),
            tab_limits: (options.max_tabs_per_thread, options.max_tabs_total),
        });
        let task = tokio::spawn(super::events::run(Arc::downgrade(&browser), events));
        *browser.event_task.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
        browser
            .call_session(
                None,
                "Target.setAutoAttach",
                json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
                deadline,
            )
            .await?;
        if virtual_screen_headed {
            deny_blocking_permissions(browser.transport.as_ref(), None, deadline).await;
        }
        Ok(browser)
    }

    /// Construct a `Browser` backed by an external `CdpTransport` + `TabLifecycleAdapter`
    /// with standalone origin grants and state handoff registries (used by tests).
    #[allow(dead_code)] // reason: helper for external-transport unit tests
    pub(crate) fn from_external_transport(
        transport: Arc<dyn CdpTransport>,
        lifecycle: Arc<dyn TabLifecycleAdapter>,
        events: mpsc::UnboundedReceiver<TransportEvent>,
        policy: PolicyFn,
        allow_loopback: bool,
        tab_prefix: String,
        tab_limits: (usize, usize),
    ) -> Arc<Self> {
        let state_seal_key = match goat2_host_secrets::state_seal::StateSealKey::generate() {
            Ok(key) => Some(Arc::new(key)),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "could not generate browser state handoff sealing key; state handoff disabled"
                );
                None
            }
        };
        Self::from_external_transport_shared(
            transport,
            lifecycle,
            events,
            policy,
            allow_loopback,
            tab_prefix,
            tab_limits,
            super::origin_grants::OriginGrantTable::new(),
            None,
            state_seal_key,
            super::state_handoff::StateHandoffConsentRegistry::new(),
        )
    }

    /// Construct a `Browser` backed by an external `CdpTransport` + `TabLifecycleAdapter`
    /// sharing authoritative origin grants, sealing key, and state-handoff consents with the
    /// Chrome bridge broker (so live revocations and consents stay unified without restarts).
    #[allow(clippy::too_many_arguments)] // reason: wires external transport with shared broker security state
    pub(crate) fn from_external_transport_shared(
        transport: Arc<dyn CdpTransport>,
        lifecycle: Arc<dyn TabLifecycleAdapter>,
        events: mpsc::UnboundedReceiver<TransportEvent>,
        policy: PolicyFn,
        allow_loopback: bool,
        tab_prefix: String,
        tab_limits: (usize, usize),
        origin_grants: super::origin_grants::OriginGrantTable,
        grant_session_key: Option<String>,
        state_seal_key: Option<Arc<goat2_host_secrets::state_seal::StateSealKey>>,
        state_consents: super::state_handoff::StateHandoffConsentRegistry,
    ) -> Arc<Self> {
        let browser = Arc::new(Self {
            transport,
            lifecycle,
            ownership: BrowserOwnership::External,
            virtual_screen_headed: false,
            persistent_default: None,
            process: Mutex::new(None),
            _proxy: None,
            state: Mutex::new(State::default()),
            fetch_fence: BrowserFetchFence::default(),
            downloads: Default::default(),
            fills: Default::default(),
            origin_grants,
            grant_session_key,
            state_seal_key,
            state_consents,
            call_fences: CallFenceRegistry::default(),
            reattaching_tabs: Mutex::new(HashSet::new()),
            egress: EgressOptions { allow_loopback },
            policy,
            attached: Notify::new(),
            event_task: Mutex::new(None),
            tab_prefix,
            next_tab: AtomicU64::new(1),
            making_context: Mutex::default(),
            tab_limits,
        });
        let task = tokio::spawn(super::events::run_transport_events(
            Arc::downgrade(&browser),
            events,
        ));
        *browser.event_task.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
        browser
    }

    /// Authoritative session key used for [Self::origin_grants] checks: the Chrome profile key
    /// for external bridge sessions, or the tab's thread key for headless Chromium.
    pub(crate) fn grant_session_for<'a>(&'a self, thread: &'a str) -> &'a str {
        self.grant_session_key.as_deref().unwrap_or(thread)
    }

    /// Access the tab lifecycle adapter attached to this browser.
    pub(crate) fn lifecycle(&self) -> &Arc<dyn TabLifecycleAdapter> {
        &self.lifecycle
    }

    /// Current state of the lazy browser-level CDP `Fetch` fence.
    #[cfg(test)]
    pub(crate) fn fetch_fence_state(&self) -> FetchFenceState {
        self.fetch_fence.state()
    }

    /// Sends one CDP command to the browser root or a headless flattened session.
    pub(crate) async fn call_session(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, CdpError> {
        let target = CdpTarget {
            external_tab_id: None,
            session_id: session_id.map(str::to_owned),
        };
        self.transport.call(&target, method, params, deadline).await
    }

    /// Sends one CDP command to an explicit [`CdpTarget`].
    pub(crate) async fn call_target(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, CdpError> {
        self.transport.call(target, method, params, deadline).await
    }

    /// Whether the browser connection is gone.
    pub(crate) fn is_closed(&self) -> bool {
        self.transport.is_closed()
    }

    /// The browser process id (process group on Unix), for the Linux zero-orphan tests.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn pid(&self) -> Option<u32> {
        self.process
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(BrowserProcess::pid)
    }

    /// Gracefully shuts down a managed browser (`Browser.close` 5s -> `SIGTERM` 2s -> `SIGKILL`).
    /// External browsers are never killed.
    pub(crate) async fn shutdown(&self) {
        if self.ownership == BrowserOwnership::Managed {
            let process = self
                .process
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(process) = process {
                process.shutdown_graceful(Some(&self.transport)).await;
            }
        }
        if let Some(task) = self
            .event_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
    }

    /// Marks a popup/tab focus disturbance on open tabs (other than `except_tab_id`) so any
    /// prematurely committed Korean IME composition can be recovered within the 1s window.
    pub(crate) fn note_focus_disturbance(&self, except_tab_id: Option<&str>) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for (id, tab) in &mut state.tabs {
            if except_tab_id != Some(id.as_str()) {
                tab.ime.note_focus_disturbance(now);
            }
        }
    }

    pub(crate) fn with_tab<T>(
        &self,
        tab_id: &str,
        f: impl FnOnce(&mut TabEntry) -> T,
    ) -> Option<T> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tabs
            .get_mut(tab_id)
            .map(f)
    }

    /// Holds a place for a tab `thread_key` is about to open; None when that would pass a limit.
    pub(crate) fn reserve_tab(
        self: &Arc<Self>,
        thread_key: &str,
        (max_per_thread, max_total): (usize, usize),
    ) -> Option<OpeningTab> {
        let opening = OpeningTab {
            browser: self.clone(),
            thread_key: thread_key.to_owned(),
            place: format!("opening-{}", self.next_tab.fetch_add(1, Ordering::Relaxed)),
            context: None,
            page: None,
            settled: false,
        };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (per_thread, total) = state.tab_counts(thread_key);
        if per_thread >= max_per_thread || total >= max_total {
            // Its drop takes the lock again.
            drop(state);
            return None;
        }
        let held = (thread_key.to_owned(), String::new());
        state.adopting.insert(opening.place.clone(), held);
        drop(state);
        Some(opening)
    }

    async fn new_context(
        &self,
        opening: &mut OpeningTab,
        ephemeral: bool,
        deadline: Instant,
    ) -> Result<Arc<Context>, OpenError> {
        let (id, context, is_default_ctx) = if !ephemeral
            && let Some(default) = &self.persistent_default
            && default.claim_for_thread(&opening.thread_key)
        {
            let ctx = Arc::new(Context {
                id: default.context_id.clone(),
                thread_key: opening.thread_key.clone(),
                ephemeral: false,
                grants: default.grants.clone(),
                _proxy: None,
            });
            (default.context_id.clone(), ctx, true)
        } else {
            let grants = LoopbackGrants::default();
            let proxy = EgressProxy::start(ProxyConfig {
                allow_loopback: self.egress.allow_loopback,
                authorize_loopback: Some(grants.proxy_authorizer()),
                policy: self.policy.clone(),
                lookup: None,
            })
            .await
            .map_err(|_| OpenError::Unavailable)?;
            let created = self
                .call_session(
                    None,
                    "Target.createBrowserContext",
                    json!({
                        "disposeOnDetach": true,
                        "proxyServer": proxy.proxy_url(),
                        "proxyBypassList": "<-loopback>",
                    }),
                    deadline,
                )
                .await?;
            let id = created
                .get("browserContextId")
                .and_then(Value::as_str)
                .ok_or(OpenError::Unavailable)?
                .to_owned();
            let ctx = Arc::new(Context {
                id: id.clone(),
                thread_key: opening.thread_key.clone(),
                ephemeral,
                grants,
                _proxy: Some(proxy),
            });
            (id, ctx, false)
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            opening.uses(&mut state, &context);
            state
                .contexts
                .entry(id.clone())
                .or_insert_with(|| context.clone());
        }
        super::ops_download::enable(self, &id, deadline).await;
        if !is_default_ctx && self.virtual_screen_headed {
            deny_blocking_permissions(self.transport.as_ref(), Some(&id), deadline).await;
        }
        if !ephemeral {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .thread_contexts
                .insert(opening.thread_key.clone(), context.clone());
        }
        Ok(context)
    }

    /// The thread's shared context, kept for `opening`.
    fn shared_context(&self, opening: &mut OpeningTab) -> Option<Arc<Context>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let context = state.thread_contexts.get(&opening.thread_key).cloned()?;
        opening.uses(&mut state, &context);
        Some(context)
    }

    fn making_context_of(&self, thread_key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut making = self
            .making_context
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        making.retain(|_, held| held.strong_count() > 0);
        if let Some(held) = making.get(thread_key).and_then(Weak::upgrade) {
            return held;
        }
        let held = Arc::default();
        making.insert(thread_key.to_owned(), Arc::downgrade(&held));
        held
    }

    async fn context_for(
        &self,
        opening: &mut OpeningTab,
        incognito: bool,
        deadline: Instant,
    ) -> Result<Arc<Context>, OpenError> {
        if incognito {
            return self.new_context(opening, true, deadline).await;
        }
        let making = self.making_context_of(&opening.thread_key);
        let Ok(_making) = tokio::time::timeout_at(deadline, making.lock()).await else {
            return Err(OpenError::Expired);
        };
        if let Some(existing) = self.shared_context(opening) {
            return Ok(existing);
        }
        self.new_context(opening, false, deadline).await
    }

    /// Disposes `context` when no tab uses it any more (incognito always, shared when empty).
    pub(crate) async fn release_context(&self, context: &Arc<Context>, deadline: Instant) {
        let unused = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let unused = !state.tabs.values().any(|t| t.context.id == context.id)
                && !state.adopting.values().any(|(_, id)| *id == context.id)
                && !state.new_pages.uses(&context.id);
            // Tabs that failed to open together each give it back: only the first disposes it.
            let unused = unused && state.contexts.remove(&context.id).is_some();
            if unused {
                state.new_pages.context_gone(&context.id);
                if state
                    .thread_contexts
                    .get(&context.thread_key)
                    .is_some_and(|c| c.id == context.id)
                {
                    state.thread_contexts.remove(&context.thread_key);
                }
            }
            unused
        };
        let is_default_ctx = self
            .persistent_default
            .as_ref()
            .is_some_and(|def| def.context_id == context.id);
        if unused && !is_default_ctx {
            let _ = self
                .call_session(
                    None,
                    "Target.disposeBrowserContext",
                    json!({"browserContextId": context.id}),
                    deadline,
                )
                .await;
            self.downloads.forget(&context.id);
        }
    }

    /// Refreshes the managed browser profile lock's heartbeat timestamp when owned by this host.
    pub(crate) fn touch_profile_heartbeat(&self) {
        if self.ownership == BrowserOwnership::Managed
            && let Some(proc) = self
                .process
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
        {
            proc.touch_profile_heartbeat();
        }
    }

    /// Probes whether `tab_id` is `Alive`, confirmed `Gone`, or `Unknown`.
    pub(crate) async fn probe_tab_liveness(
        &self,
        tab_id: &str,
        deadline: Instant,
    ) -> super::stability::TabLiveness {
        super::stability::probe_tab_liveness(self, tab_id, deadline).await
    }

    /// Opens an about:blank agent tab in the thread's context (or its own incognito context) with
    /// interception on, and registers it. Uses 0-window macOS `newWindow: true` fallback.
    pub(crate) async fn open_tab(
        self: &Arc<Self>,
        mut opening: OpeningTab,
        incognito: bool,
        deadline: Instant,
    ) -> Result<String, OpenError> {
        self.touch_profile_heartbeat();
        self.note_focus_disturbance(None);
        let context = self.context_for(&mut opening, incognito, deadline).await?;
        let creating = CreateInFlight::start(self, &context.id);
        let target_ctx = self
            .persistent_default
            .as_ref()
            .is_none_or(|def| def.context_id != context.id)
            .then_some(context.id.as_str());
        let created = create_target_with_window_fallback(
            self.transport.as_ref(),
            "about:blank",
            target_ctx,
            deadline,
        )
        .await;
        let made = match &created {
            Ok(reply) => reply
                .get("targetId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            Err(_) => None,
        };
        let Some(target_id) = made else {
            if let Err(error) = &created {
                creating.failed(error);
            }
            opening.undo().await;
            return Err(OpenError::Unavailable);
        };
        opening.created(&target_id);
        creating.created(&target_id);
        match self
            .setup_tab(&opening.thread_key, &context, &target_id, deadline)
            .await
        {
            Ok(tab_id) => {
                opening.settled = true;
                Ok(tab_id)
            }
            Err(error) => {
                opening.undo().await;
                Err(error)
            }
        }
    }

    async fn setup_tab(
        self: &Arc<Self>,
        thread_key: &str,
        context: &Arc<Context>,
        target_id: &str,
        deadline: Instant,
    ) -> Result<String, OpenError> {
        let session = self.claim_page(target_id, deadline).await?;
        let tab_id = format!(
            "tab-{}-{}",
            self.tab_prefix,
            self.next_tab.fetch_add(1, Ordering::Relaxed)
        );
        self.setup_session(
            thread_key, context, target_id, &session, tab_id, None, deadline,
        )
        .await
    }

    /// Turns a paused page session into the agent tab `tab_id`: lazily arms browser-level Fetch,
    /// installs per-tab Fetch fallback, page domains, persistent sensitive-field tracker, headless
    /// virtual WebAuthn authenticator, viewport and media, registers the tab, and resumes it.
    ///
    /// A page a link opened without an opener has no renderer until it runs, so a call its renderer answers
    /// would wait forever while it is paused. Such a page (`popup`) is registered once interception is on,
    /// and the renderer's calls are sent in order with the resume last: they reach the renderer before the
    /// page's own scripts run.
    #[allow(clippy::too_many_arguments)] // reason: one tab's identity, passed through once
    pub(crate) async fn setup_session(
        self: &Arc<Self>,
        thread_key: &str,
        context: &Arc<Context>,
        target_id: &str,
        session: &str,
        tab_id: String,
        popup: Option<super::tab::PopupOf>,
        deadline: Instant,
    ) -> Result<String, OpenError> {
        BrowserFetchFence::arm_if_needed(self);
        let call = |method: &'static str, params: Value| {
            self.call_session(Some(session), method, params, deadline)
        };
        call(
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
        )
        .await?;
        install_headless_virtual_authenticator(
            self.transport.as_ref(),
            &CdpTarget::session(session.to_owned()),
            deadline,
        )
        .await?;
        let entry = |main_frame_id: String, popup: Option<super::tab::PopupOf>| {
            new_tab_entry(NewTab {
                thread_key,
                context,
                target_id,
                session,
                tab_id: tab_id.clone(),
                main_frame_id,
                popup,
            })
        };
        if popup.is_some() {
            // A page's main frame has the id of its target.
            self.register_tab(entry(target_id.to_owned(), popup));
            let resumed = futures_util::future::join_all(
                page_setup_for(self.virtual_screen_headed)
                    .into_iter()
                    .chain([("Runtime.runIfWaitingForDebugger", json!({}), true)])
                    .map(|(method, params, required)| {
                        let sent = call(method, params);
                        async move {
                            sent.await
                                .map(drop)
                                .or_else(|e| if required { Err(e) } else { Ok(()) })
                        }
                    }),
            )
            .await
            .into_iter()
            .collect::<Result<(), CdpError>>();
            if let Err(error) = resumed {
                // Without its tab the guard fails every request the page still makes.
                self.state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .drop_tab(&tab_id);
                return Err(error.into());
            }
            return Ok(tab_id);
        }
        for (method, params, required) in page_setup_for(self.virtual_screen_headed) {
            let answered = call(method, params).await;
            if required {
                answered?;
            }
        }
        let tree = call("Page.getFrameTree", json!({})).await?;
        let main_frame_id = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .ok_or(OpenError::Unavailable)?
            .to_owned();
        self.register_tab(entry(main_frame_id, None));
        call("Runtime.runIfWaitingForDebugger", json!({})).await?;
        Ok(tab_id)
    }

    /// Makes the tab known to the guard and to every later op.
    fn register_tab(&self, entry: TabEntry) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.adopting.remove(&entry.target_id);
        state
            .frames
            .navigated(&entry.main_frame_id, "about:blank", None);
        state.sessions.insert(
            entry.session_id.clone(),
            SessionRole::Tab(entry.tab_id.clone()),
        );
        state.tabs.insert(entry.tab_id.clone(), entry);
    }
}

#[cfg(test)]
pub(crate) fn page_setup() -> Vec<(&'static str, Value, bool)> {
    page_setup_for(false)
}

/// Page setup commands; uses `deviceScaleFactor: 0` to preserve native display DPR and keeps
/// `Input.setInterceptDrags` armed in Linux virtual-screen headed mode.
pub(crate) fn page_setup_for(virtual_screen_headed: bool) -> Vec<(&'static str, Value, bool)> {
    let mut calls = vec![
        ("Page.enable", json!({}), true),
        (
            "Page.setLifecycleEventsEnabled",
            json!({"enabled": true}),
            true,
        ),
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": SENSITIVE_TRACKER_SCRIPT, "worldName": WORLD_NAME}),
            false,
        ),
        // Runtime.enable is visible to page scripts: it goes out when logs() asks (ops_logs_console.rs).
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": super::ops_logs::HISTORY_SCRIPT.as_str(), "worldName": WORLD_NAME}),
            false,
        ),
        ("Network.enable", json!({}), true),
        (
            "Target.setAutoAttach",
            json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
            true,
        ),
        (
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": DEFAULT_VIEWPORT.0,
                "height": DEFAULT_VIEWPORT.1,
                "deviceScaleFactor": 0,
                "mobile": false,
                "screenWidth": DEFAULT_VIEWPORT.0,
                "screenHeight": DEFAULT_VIEWPORT.1,
            }),
            true,
        ),
        (
            "Emulation.setEmulatedMedia",
            super::ops_emulate::media_params(None),
            true,
        ),
    ];
    if virtual_screen_headed {
        calls.push(("Input.setInterceptDrags", json!({"enabled": true}), false));
    }
    calls
}

#[cfg(test)]
#[path = "browser_tests.rs"]
mod tests;
