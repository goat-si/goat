//! One running Chromium: its connection, egress proxies, browser contexts and agent tabs.
//!
//! Every new target starts paused (browser-level and per-session auto-attach with
//! `waitForDebuggerOnStart`) and only runs after `Fetch` interception is on for it, so no page,
//! popup, frame or worker makes a request the guard did not see. Pages opened by a page (popups)
//! become managed `<root>:popup:<n>` tabs in their opener's context ([super::popup]).

use super::egress::{AgentPolicy, EgressOptions};
use super::guard::LoopbackGrants;
use super::lifecycle::{HeadlessChromiumLifecycle, TabLifecycleAdapter};
use super::process::{BrowserProcess, LaunchError, LaunchSpec};
use super::socks::{EgressProxy, ProxyConfig};
use super::tab::{Context, Controller, DEFAULT_VIEWPORT, Frames, TabEntry, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// Closed tab ids remembered to answer tab_closed / not_owner (tabManager.ts MAX_CLOSED_TABS).
const MAX_CLOSED_TABS: usize = 4096;
/// Redirect hops remembered for the previous-hop check.
const MAX_HOPS: usize = 2048;

/// The live agent policy, read on every request and connection.
pub(crate) type PolicyFn = Arc<dyn Fn() -> AgentPolicy + Send + Sync>;

/// How to start the browser.
#[derive(Clone)]
pub(crate) struct BrowserOptions {
    pub(crate) executable: PathBuf,
    pub(crate) sandbox: bool,
    pub(crate) allow_loopback: bool,
    pub(crate) policy: PolicyFn,
    /// Open tabs allowed per thread and in total (popups count too).
    pub(crate) max_tabs_per_thread: usize,
    pub(crate) max_tabs_total: usize,
}

/// What a session is attached to.
#[derive(Clone, Debug)]
pub(crate) enum SessionRole {
    /// The main session of an agent tab.
    Tab(String),
    /// A frame or worker under a tab, or a context-level worker.
    Child {
        tab: Option<String>,
        context: Option<String>,
        worker_url: Option<String>,
    },
}

/// Mutable browser state, behind one lock.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) tabs: HashMap<String, TabEntry>,
    pub(crate) sessions: HashMap<String, SessionRole>,
    /// Each thread's shared context.
    pub(crate) thread_contexts: HashMap<String, Arc<Context>>,
    /// Every context by id (shared and incognito).
    pub(crate) contexts: HashMap<String, Arc<Context>>,
    pub(crate) frames: Frames,
    pub(crate) hops: HashMap<String, String>,
    hop_order: VecDeque<String>,
    /// Pages auto-attached before their opener claimed them: target id -> session id.
    pub(crate) pending_pages: HashMap<String, String>,
    /// The last popup number given out under each root opener tab (never reused).
    pub(crate) popup_seq: HashMap<String, u64>,
    /// Popups being adopted: target id -> thread. They hold a tab slot until they are registered
    /// or discarded, so simultaneous popups cannot pass the tab limits together.
    pub(crate) adopting: HashMap<String, String>,
    closed: HashMap<String, String>,
    closed_order: VecDeque<String>,
}

impl State {
    pub(crate) fn remember_hop(&mut self, request_id: &str, url: &str) {
        if self.hops.len() >= MAX_HOPS
            && let Some(oldest) = self.hop_order.pop_front()
        {
            self.hops.remove(&oldest);
        }
        if self
            .hops
            .insert(request_id.to_owned(), url.to_owned())
            .is_none()
        {
            self.hop_order.push_back(request_id.to_owned());
        }
    }

    fn remember_closed(&mut self, tab_id: &str, thread_key: &str) {
        if self.closed.len() >= MAX_CLOSED_TABS
            && let Some(oldest) = self.closed_order.pop_front()
        {
            self.closed.remove(&oldest);
        }
        self.closed.insert(tab_id.to_owned(), thread_key.to_owned());
        self.closed_order.push_back(tab_id.to_owned());
    }

    /// The thread a closed tab belonged to.
    pub(crate) fn closed_thread(&self, tab_id: &str) -> Option<&str> {
        self.closed.get(tab_id).map(String::as_str)
    }

    /// Open tabs of `thread` and in total, counting popups still being adopted.
    pub(crate) fn tab_counts(&self, thread: &str) -> (usize, usize) {
        let per_thread = self
            .tabs
            .values()
            .filter(|t| t.thread_key == thread)
            .count()
            + self.adopting.values().filter(|t| *t == thread).count();
        (per_thread, self.tabs.len() + self.adopting.len())
    }

    /// Forgets a tab (closed, crashed or detached) and returns it.
    pub(crate) fn drop_tab(&mut self, tab_id: &str) -> Option<TabEntry> {
        let mut tab = self.tabs.remove(tab_id)?;
        tab.lifecycle_state = TabLifecycleState::Closed;
        self.sessions.remove(&tab.session_id);
        self.sessions.retain(
            |_, role| !matches!(role, SessionRole::Child { tab: Some(t), .. } if t == tab_id),
        );
        self.remember_closed(tab_id, &tab.thread_key);
        tab.changed.notify_waiters();
        Some(tab)
    }
}

/// A running browser (headless Chromium or Chrome MV3 extension transport).
pub(crate) struct Browser {
    pub(crate) transport: Arc<dyn CdpTransport>,
    pub(crate) lifecycle: Arc<dyn TabLifecycleAdapter>,
    process: Mutex<Option<BrowserProcess>>,
    _proxy: Option<EgressProxy>,
    pub(crate) state: Mutex<State>,
    pub(crate) egress: EgressOptions,
    pub(crate) policy: PolicyFn,
    pub(crate) attached: Notify,
    event_task: Mutex<Option<JoinHandle<()>>>,
    pub(crate) tab_prefix: String,
    pub(crate) next_tab: AtomicU64,
    /// (per thread, total) open tab limits.
    pub(crate) tab_limits: (usize, usize),
}

impl std::fmt::Debug for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser")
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
        // Dropping the process kills the whole tree and removes the profile folder.
        drop(
            self.process
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
        );
    }
}

/// Why a tab could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenError {
    Expired,
    Unavailable,
}

impl From<CdpError> for OpenError {
    fn from(error: CdpError) -> Self {
        match error {
            CdpError::Timeout => Self::Expired,
            _ => Self::Unavailable,
        }
    }
}

impl Browser {
    /// Starts the browser-wide proxy and the browser, then turns on auto-attach.
    pub(crate) async fn launch(
        options: &BrowserOptions,
        tab_prefix: String,
        deadline: Instant,
    ) -> Result<Arc<Self>, LaunchError> {
        // The browser-wide proxy never allows loopback; contexts get their own.
        let proxy = EgressProxy::start(ProxyConfig {
            allow_loopback: false,
            authorize_loopback: None,
            policy: options.policy.clone(),
            lookup: None,
        })
        .await
        .map_err(|_| LaunchError::Spawn)?;
        let spec = LaunchSpec {
            executable: options.executable.clone(),
            proxy_url: proxy.proxy_url(),
            sandbox: options.sandbox,
        };
        let (process, conn, events) = BrowserProcess::launch(&spec, deadline).await?;
        let transport: Arc<dyn CdpTransport> = Arc::new(conn);
        let lifecycle: Arc<dyn TabLifecycleAdapter> =
            Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
        let browser = Arc::new(Self {
            transport,
            lifecycle,
            process: Mutex::new(Some(process)),
            _proxy: Some(proxy),
            state: Mutex::new(State::default()),
            egress: EgressOptions {
                allow_loopback: options.allow_loopback,
            },
            policy: options.policy.clone(),
            attached: Notify::new(),
            event_task: Mutex::new(None),
            tab_prefix,
            next_tab: AtomicU64::new(1),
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
        Ok(browser)
    }

    /// Construct a `Browser` backed by an external `CdpTransport` + `TabLifecycleAdapter`
    /// (such as the Chrome MV3 Native Messaging bridge) sharing the full `direct_cdp` ops core.
    #[allow(dead_code)] // reason: wired by ChromeExtensionEngine in PR E4
    pub(crate) fn from_external_transport(
        transport: Arc<dyn CdpTransport>,
        lifecycle: Arc<dyn TabLifecycleAdapter>,
        events: mpsc::UnboundedReceiver<TransportEvent>,
        policy: PolicyFn,
        allow_loopback: bool,
        tab_prefix: String,
        tab_limits: (usize, usize),
    ) -> Arc<Self> {
        let browser = Arc::new(Self {
            transport,
            lifecycle,
            process: Mutex::new(None),
            _proxy: None,
            state: Mutex::new(State::default()),
            egress: EgressOptions { allow_loopback },
            policy,
            attached: Notify::new(),
            event_task: Mutex::new(None),
            tab_prefix,
            next_tab: AtomicU64::new(1),
            tab_limits,
        });
        let task = tokio::spawn(super::events::run_transport_events(
            Arc::downgrade(&browser),
            events,
        ));
        *browser.event_task.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
        browser
    }

    /// Access the tab lifecycle adapter attached to this browser.
    pub(crate) fn lifecycle(&self) -> &Arc<dyn TabLifecycleAdapter> {
        &self.lifecycle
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

    /// Kills the browser tree and waits for it (bounded).
    pub(crate) async fn shutdown(&self) {
        if let Some(task) = self
            .event_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
        let process = self
            .process
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(process) = process {
            process.shutdown().await;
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

    async fn new_context(
        &self,
        thread_key: &str,
        ephemeral: bool,
        deadline: Instant,
    ) -> Result<Arc<Context>, OpenError> {
        let grants = LoopbackGrants::default();
        let proxy_grants = grants.clone();
        let proxy = EgressProxy::start(ProxyConfig {
            allow_loopback: self.egress.allow_loopback,
            authorize_loopback: Some(Arc::new(move |_host: &str, _port: u16| proxy_grants.any())),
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
        let context = Arc::new(Context {
            id: id.clone(),
            thread_key: thread_key.to_owned(),
            ephemeral,
            grants,
            _proxy: proxy,
        });
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.contexts.insert(id, context.clone());
        if !ephemeral {
            state
                .thread_contexts
                .insert(thread_key.to_owned(), context.clone());
        }
        Ok(context)
    }

    async fn context_for(
        &self,
        thread_key: &str,
        incognito: bool,
        deadline: Instant,
    ) -> Result<Arc<Context>, OpenError> {
        if !incognito
            && let Some(existing) = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .thread_contexts
                .get(thread_key)
                .cloned()
        {
            return Ok(existing);
        }
        self.new_context(thread_key, incognito, deadline).await
    }

    /// Disposes `context` when no tab uses it any more (incognito always, shared when empty).
    pub(crate) async fn release_context(&self, context: &Arc<Context>, deadline: Instant) {
        let unused = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let unused = !state.tabs.values().any(|t| t.context.id == context.id);
            if unused {
                state.contexts.remove(&context.id);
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
        if unused {
            let _ = self
                .call_session(
                    None,
                    "Target.disposeBrowserContext",
                    json!({"browserContextId": context.id}),
                    deadline,
                )
                .await;
        }
    }

    async fn claim_page(&self, target_id: &str, deadline: Instant) -> Result<String, OpenError> {
        loop {
            let notified = self.attached.notified();
            if let Some(session) = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pending_pages
                .remove(target_id)
            {
                return Ok(session);
            }
            if self.is_closed() {
                return Err(OpenError::Unavailable);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Err(OpenError::Expired);
            }
        }
    }

    /// Opens an about:blank agent tab in the thread's context (or its own incognito context) with
    /// interception on, and registers it. Navigation is the caller's next step.
    pub(crate) async fn open_tab(
        &self,
        thread_key: &str,
        incognito: bool,
        deadline: Instant,
    ) -> Result<String, OpenError> {
        let context = self.context_for(thread_key, incognito, deadline).await?;
        let created = self
            .call_session(
                None,
                "Target.createTarget",
                json!({"url": "about:blank", "browserContextId": context.id}),
                deadline,
            )
            .await;
        let target_id = match created
            .ok()
            .and_then(|v| v.get("targetId").and_then(Value::as_str).map(str::to_owned))
        {
            Some(id) => id,
            None => {
                self.release_context(&context, deadline).await;
                return Err(OpenError::Unavailable);
            }
        };
        match self
            .setup_tab(thread_key, &context, &target_id, deadline)
            .await
        {
            Ok(tab_id) => Ok(tab_id),
            Err(error) => {
                let close_by = Instant::now() + std::time::Duration::from_secs(2);
                let _ = self
                    .call_session(
                        None,
                        "Target.closeTarget",
                        json!({"targetId": target_id}),
                        close_by,
                    )
                    .await;
                self.release_context(&context, close_by).await;
                Err(error)
            }
        }
    }

    async fn setup_tab(
        &self,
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

    /// Turns a paused page session into the agent tab `tab_id`: interception first, then the
    /// page domains, viewport and media, then registration, and only then the page runs.
    #[allow(clippy::too_many_arguments)] // reason: one tab's identity, passed through once
    pub(crate) async fn setup_session(
        &self,
        thread_key: &str,
        context: &Arc<Context>,
        target_id: &str,
        session: &str,
        tab_id: String,
        popup: Option<super::tab::PopupOf>,
        deadline: Instant,
    ) -> Result<String, OpenError> {
        let session = session.to_owned();
        let call = |method: &'static str, params: Value| {
            let session = session.clone();
            async move {
                self.call_session(Some(&session), method, params, deadline)
                    .await
            }
        };
        call(
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
        )
        .await?;
        call("Page.enable", json!({})).await?;
        call("Page.setLifecycleEventsEnabled", json!({"enabled": true})).await?;
        // Console messages, exceptions and failed requests for logs, from the page's first script
        // (Playwright enables the same domains for the helper).
        call("Runtime.enable", json!({})).await?;
        call("Network.enable", json!({})).await?;
        call(
            "Target.setAutoAttach",
            json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
        )
        .await?;
        call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": DEFAULT_VIEWPORT.0, "height": DEFAULT_VIEWPORT.1, "deviceScaleFactor": 1, "mobile": false}),
        )
        .await?;
        // The helper's (and Playwright's) default media, before the page runs: never the host theme.
        call(
            "Emulation.setEmulatedMedia",
            super::ops_emulate::media_params(None),
        )
        .await?;
        let tree = call("Page.getFrameTree", json!({})).await?;
        let main_frame_id = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .ok_or(OpenError::Unavailable)?
            .to_owned();
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.frames.navigated(&main_frame_id, "about:blank", None);
            state
                .sessions
                .insert(session.clone(), SessionRole::Tab(tab_id.clone()));
            state.tabs.insert(
                tab_id.clone(),
                TabEntry {
                    tab_id: tab_id.clone(),
                    thread_key: thread_key.to_owned(),
                    generation: 1,
                    target_id: target_id.to_owned(),
                    session_id: session.clone(),
                    external_tab_id: None,
                    agent_owned: true,
                    lifecycle_state: TabLifecycleState::Attached,
                    must_look_again: false,
                    frame_sessions: HashMap::new(),
                    main_frame_id,
                    context: context.clone(),
                    url: "about:blank".to_owned(),
                    title: String::new(),
                    loader_id: None,
                    nav_phase: "idle",
                    surface_generation: 1,
                    doc_generation: 1,
                    controller: Controller::Agent,
                    live: Default::default(),
                    logs: Default::default(),
                    uploads: Default::default(),
                    popup,
                    seen_secrets: Vec::new(),
                    seen_overflow: false,
                    sweep: (false, false),
                    needs_fresh_observe: false,
                    unknown_effect: false,
                    kept: None,
                    dialog: None,
                    dialog_seq: 0,
                    emulation: None,
                    world: None,
                    pierced_closed_nodes: Default::default(),
                    pending_file_chooser: None,
                    screenshot_scale: None,
                    op_lock: Arc::new(tokio::sync::Mutex::new(())),
                    changed: Arc::new(Notify::new()),
                    load_fired: true,
                },
            );
        }
        call("Runtime.runIfWaitingForDebugger", json!({})).await?;
        Ok(tab_id)
    }

    /// Registers an external Chrome MV3 tab (opened via `open_tab` or claimed in-place via
    /// `claim_user_tab`) into this `Browser`'s shared `direct_cdp` tab table.
    ///
    /// Idempotent when the same `(thread_key, external_tab_id)` is already registered.
    pub(crate) async fn register_external_tab(
        &self,
        thread_key: &str,
        tab_id: String,
        summary: &super::lifecycle::ExternalTabSummary,
        agent_owned: bool,
    ) -> Result<(u64, String), &'static str> {
        // Check idempotency and tab limits under the state lock first.
        let existing_context = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = state.tabs.values().find(|t| {
                t.thread_key == thread_key && t.external_tab_id == Some(summary.external_tab_id)
            }) {
                return Ok((existing.generation, existing.tab_id.clone()));
            }
            let thread_tabs = state
                .tabs
                .values()
                .filter(|t| t.thread_key == thread_key)
                .count();
            if thread_tabs >= self.tab_limits.0 || state.tabs.len() >= self.tab_limits.1 {
                return Err("tab_limit");
            }
            state
                .contexts
                .values()
                .find(|c| c.thread_key == thread_key && !c.ephemeral)
                .cloned()
        };

        let context = match existing_context {
            Some(ctx) => ctx,
            None => {
                let proxy = EgressProxy::start(ProxyConfig {
                    allow_loopback: self.egress.allow_loopback,
                    authorize_loopback: None,
                    policy: self.policy.clone(),
                    lookup: None,
                })
                .await
                .map_err(|_| "unavailable")?;
                let ctx_id = format!("chrome-ctx:{thread_key}");
                let ctx = Arc::new(Context {
                    id: ctx_id.clone(),
                    thread_key: thread_key.to_owned(),
                    ephemeral: false,
                    grants: super::guard::LoopbackGrants::default(),
                    _proxy: proxy,
                });
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state
                    .contexts
                    .entry(ctx_id)
                    .or_insert_with(|| ctx.clone())
                    .clone()
            }
        };

        let synthetic_id = format!("ext:{}", summary.external_tab_id);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .sessions
            .insert(synthetic_id.clone(), SessionRole::Tab(tab_id.clone()));
        state.tabs.insert(
            tab_id.clone(),
            TabEntry {
                tab_id: tab_id.clone(),
                thread_key: thread_key.to_owned(),
                generation: 1,
                target_id: synthetic_id.clone(),
                session_id: synthetic_id,
                external_tab_id: Some(summary.external_tab_id),
                agent_owned,
                lifecycle_state: TabLifecycleState::DetachedIdle,
                must_look_again: false,
                frame_sessions: HashMap::new(),
                main_frame_id: "main".to_owned(),
                context,
                url: summary.url.clone(),
                title: summary.title.clone(),
                loader_id: None,
                nav_phase: "loaded",
                surface_generation: 1,
                doc_generation: 1,
                controller: Controller::Agent,
                live: Default::default(),
                logs: Default::default(),
                uploads: Default::default(),
                popup: None,
                seen_secrets: Vec::new(),
                seen_overflow: false,
                sweep: (false, false),
                needs_fresh_observe: false,
                unknown_effect: false,
                kept: None,
                dialog: None,
                dialog_seq: 0,
                emulation: None,
                world: None,
                pierced_closed_nodes: Default::default(),
                pending_file_chooser: None,
                screenshot_scale: None,
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
                changed: Arc::new(Notify::new()),
                load_fired: true,
            },
        );
        Ok((1, tab_id))
    }

    /// Snapshot of tracked tabs for policy enforcement (`(tab_id, external_tab_id, url, agent_owned)`).
    pub(crate) fn tracked_tabs_for_policy(&self) -> Vec<(String, Option<i64>, String, bool)> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tabs
            .values()
            .map(|t| {
                (
                    t.tab_id.clone(),
                    t.external_tab_id,
                    t.url.clone(),
                    t.agent_owned,
                )
            })
            .collect()
    }

    /// Drops host tracking for an external tab without closing the user's browser tab.
    pub(crate) fn drop_tracked_tab(&self, tab_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.drop_tab(tab_id);
    }

    /// Closes an external or headless tab cleanly.
    ///
    /// Returns `Ok(true)` when confirmed closed, `Ok(false)` when the tab was already absent or
    /// transport lost before confirmation, or `Err(LifecycleError)` when the extension explicitly
    /// refused to close (e.g. `UserOwnedTab`, `UserInControl`, `DevtoolsOpen`), leaving host tab
    /// tracking intact.
    pub(crate) async fn close_tab_checked(
        &self,
        tab_id: &str,
        deadline: Instant,
    ) -> Result<bool, super::lifecycle::LifecycleError> {
        let external = self.with_tab(tab_id, |t| (t.external_tab_id, t.agent_owned));
        if let Some((Some(ext_id), agent_owned)) = external {
            if !agent_owned {
                return Err(super::lifecycle::LifecycleError::UserOwnedTab);
            }
            match self.lifecycle().close_tab(ext_id, deadline).await {
                Ok(()) => {
                    let _ = self
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .drop_tab(tab_id);
                    return Ok(true);
                }
                Err(super::lifecycle::LifecycleError::TabClosed) => {
                    let _ = self
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .drop_tab(tab_id);
                    return Ok(true);
                }
                Err(
                    err @ (super::lifecycle::LifecycleError::UserOwnedTab
                    | super::lifecycle::LifecycleError::UserInControl
                    | super::lifecycle::LifecycleError::DevtoolsOpen),
                ) => return Err(err),
                Err(_) => return Ok(false),
            }
        }
        let Some(tab) = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drop_tab(tab_id)
        else {
            return Ok(false);
        };
        let closed = self
            .call_session(
                None,
                "Target.closeTarget",
                json!({"targetId": tab.target_id}),
                deadline,
            )
            .await;
        self.release_context(&tab.context, deadline).await;
        Ok(closed.is_ok())
    }

    /// Closes a tab and disposes its context when nothing else uses it. False when the tab was not
    /// open or the browser did not confirm closing its target (it may still be open).
    pub(crate) async fn close_tab(&self, tab_id: &str, deadline: Instant) -> bool {
        self.close_tab_checked(tab_id, deadline)
            .await
            .unwrap_or(false)
    }

    /// Closes every tab whose page `condition` selects (policy changes); returns how many.
    pub(crate) async fn close_tabs_where(
        &self,
        condition: impl Fn(&TabEntry) -> bool,
        deadline: Instant,
    ) -> usize {
        let ids: Vec<String> = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tabs
            .values()
            .filter(|t| condition(t))
            .map(|t| t.tab_id.clone())
            .collect();
        let mut closed = 0;
        for id in ids {
            if self.close_tab(&id, deadline).await {
                closed += 1;
            }
        }
        closed
    }
}
