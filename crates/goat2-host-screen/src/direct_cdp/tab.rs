//! Per-tab state and the [TabHandle] ops use to talk to one tab.

use super::browser::Browser;
use super::guard::LoopbackGrants;
use super::socks::EgressProxy;
use super::transport::{CdpError, CdpTarget};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::Notify;
use tokio::time::Instant;

/// The isolated world every in-page script runs in (page scripts never see its globals).
pub(crate) const WORLD_NAME: &str = "goat2_direct_cdp";

/// The default viewport (tabManager.ts DEFAULT_VIEWPORT).
pub(crate) const DEFAULT_VIEWPORT: (u32, u32) = (1440, 900);

/// One browser context: a thread's shared context, or an incognito tab's own.
pub(crate) struct Context {
    pub(crate) id: String,
    pub(crate) thread_key: String,
    pub(crate) ephemeral: bool,
    pub(crate) grants: LoopbackGrants,
    /// The context's own egress proxy (loopback only while the agent opened a loopback page here).
    pub(crate) _proxy: EgressProxy,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("ephemeral", &self.ephemeral)
            .finish_non_exhaustive()
    }
}

/// Who drives the tab right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Controller {
    Agent,
    Human,
}

/// Fine-grained lifecycle state shared by headless and Chrome MV3 tabs (PRD Part 6 §4.1).
#[allow(dead_code)] // reason: external tab variants constructed by ChromeExtensionEngine in PR E4
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TabLifecycleState {
    DetachedIdle,
    Attached,
    Reattaching { deadline: Instant, generation: u64 },
    UserInControl { reason: String },
    DevtoolsOpen,
    Closed,
}

/// A pending JavaScript dialog (its message already redacted).
#[derive(Clone, Debug)]
pub(crate) struct PendingDialog {
    pub(crate) seq: u64,
    pub(crate) kind: String,
    pub(crate) message: String,
    /// Normalized `http`/`https` origin of the frame that opened the dialog (omitted if unparseable).
    pub(crate) origin: Option<String>,
    /// Sanitized `http`/`https` frame URL with credentials, query, and fragment stripped.
    pub(crate) url: Option<String>,
}

/// Parses a JS dialog frame URL, allowing only `http`/`https` URLs with a non-opaque origin,
/// stripping credentials, query string, and fragment. Unparseable or non-HTTP(S) inputs return
/// `(None, None)` so raw unparsed strings and query secrets are never exposed.
pub(crate) fn sanitize_dialog_location(raw: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return (None, None);
    };
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return (None, None);
    }
    let origin = parsed.origin().ascii_serialization();
    if origin.is_empty() || origin == "null" {
        return (None, None);
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    (Some(origin), Some(parsed.into()))
}

/// Redacts a sanitized dialog location value against static secret patterns (including Luhn card
/// numbers and password bullets) and known dynamic/cookie secrets (case-insensitive percent
/// encoding, longest-first matching, blank-secret skipping), then clamps to `max_chars`.
/// When `is_origin` is true, preserves exact WHATWG origin serialization without appending a path `/`.
pub(crate) fn redact_dialog_location_field(
    raw: &str,
    secrets: &[String],
    max_chars: usize,
    is_origin: bool,
) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut s = if is_origin {
        if super::redact::contains_luhn_card_number(raw) {
            crate::secrets::redact::replacement().to_owned()
        } else {
            super::redact::mask_password_bullets(&crate::secrets::redact::redact_text(raw))
        }
    } else {
        super::redact::redact_observed_text(raw)
    };
    let snapshot = super::dynamic_secrets::DynamicSecrets {
        cookies: Vec::new(),
        sensitive_values: secrets.to_vec(),
    };
    if let Some(redactor) = super::dynamic_secrets::DynamicSecretRedactor::new(&snapshot) {
        s = redactor.redact_text(&s);
    }
    let mut chars = s.chars();
    let out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{out}…[truncated]")
    } else {
        out
    }
}

/// Additively attaches sanitized, redacted `origin` and `url` fields onto `observation["dialog"]`.
pub(crate) fn attach_dialog_location(
    map: &mut serde_json::Map<String, Value>,
    dialog: &PendingDialog,
    secrets: &[String],
    include_url: bool,
    max_url_chars: usize,
) {
    let Some(Value::Object(dlg)) = map.get_mut("dialog") else {
        return;
    };
    if let Some(origin) = dialog.origin.as_deref() {
        let masked = redact_dialog_location_field(origin, secrets, max_url_chars, true);
        if !masked.is_empty() {
            dlg.insert("origin".into(), json!(masked));
        }
    }
    if include_url && let Some(url) = dialog.url.as_deref() {
        let masked = redact_dialog_location_field(url, secrets, max_url_chars, false);
        if !masked.is_empty() {
            dlg.insert("url".into(), json!(masked));
        }
    }
}

/// An intercepted `Page.fileChooserOpened` event awaiting file delivery.
#[derive(Clone, Debug)]
pub(crate) struct FileChooserEvent {
    pub(crate) session_id: Option<String>,
    pub(crate) frame_id: String,
    pub(crate) backend_node_id: u64,
    pub(crate) mode: String,
}

/// What makes a tab a popup: the root agent tab that opened it, and whether the agent selected it.
#[derive(Clone, Debug)]
pub(crate) struct PopupOf {
    pub(crate) opener: Option<String>,
    pub(crate) adopted: bool,
}

/// One open agent tab.
pub(crate) struct TabEntry {
    pub(crate) tab_id: String,
    pub(crate) thread_key: String,
    pub(crate) generation: u64,
    pub(crate) target_id: String,
    pub(crate) session_id: String,
    /// Numeric Chrome tab id when backed by Chrome MV3 extension; `None` for headless Chromium.
    pub(crate) external_tab_id: Option<i64>,
    /// True for agent-created tabs; false for in-place claimed user tabs.
    pub(crate) agent_owned: bool,
    pub(crate) lifecycle_state: TabLifecycleState,
    pub(crate) must_look_again: bool,
    /// Map of OOPIF `frameId` -> flattened child `sessionId`.
    pub(crate) frame_sessions: HashMap<String, String>,
    pub(crate) main_frame_id: String,
    pub(crate) context: Arc<Context>,
    pub(crate) url: String,
    pub(crate) title: String,
    pub(crate) loader_id: Option<String>,
    pub(crate) nav_phase: &'static str,
    pub(crate) surface_generation: u64,
    pub(crate) doc_generation: u64,
    pub(crate) controller: Controller,
    /// A paired person's live-view hold on the tab (ops_live.rs).
    pub(crate) live: super::ops_live::LiveState,
    /// Console messages, exceptions and failed requests, redacted when read (ops_logs.rs).
    pub(crate) logs: super::ops_logs::LogBuffer,
    /// Private copies of uploaded files the page may still read, removed with the tab (ops_upload.rs).
    pub(crate) uploads: super::ops_upload::TabUploads,
    /// Set when a page opened this tab (popup.rs).
    pub(crate) popup: Option<PopupOf>,
    /// Every sensitive field value seen on this tab while it lived (ops.rs field_secrets), so log
    /// text recorded while a value was present stays masked after the page clears it.
    pub(crate) seen_secrets: Vec<String>,
    /// More distinct values than are kept were seen: reads that depend on the set refuse.
    pub(crate) seen_overflow: bool,
    /// A background sweep runs (ops_logs.rs), and whether another was asked for meanwhile.
    pub(crate) sweep: (bool, bool),
    pub(crate) needs_fresh_observe: bool,
    pub(crate) unknown_effect: bool,
    pub(crate) kept: Option<Option<String>>,
    pub(crate) dialog: Option<PendingDialog>,
    pub(crate) dialog_seq: u64,
    /// What is emulated now (tabExtraActions.ts TabEmulationState), None when nothing is.
    pub(crate) emulation: Option<serde_json::Map<String, Value>>,
    /// Isolated world execution context for the current document, when created.
    pub(crate) world: Option<(String, i64)>,
    /// Raw backendNodeIds of non-sensitive closed-shadow nodes admitted by the latest observe().
    pub(crate) pierced_closed_nodes: HashSet<u64>,
    /// Intercepted file chooser event while `Page.setInterceptFileChooserDialog` is armed.
    pub(crate) pending_file_chooser: Option<FileChooserEvent>,
    /// Latest screenshot pixel -> CSS viewport mapping `(scale_x, scale_y, offset_x, offset_y)`.
    pub(crate) screenshot_scale: Option<(f64, f64, f64, f64)>,
    /// Serializes ops on this tab.
    pub(crate) op_lock: Arc<tokio::sync::Mutex<()>>,
    /// Woken on lifecycle and navigation events.
    pub(crate) changed: Arc<Notify>,
    pub(crate) load_fired: bool,
}

impl TabEntry {
    /// The wire tab ref.
    pub(crate) fn tab_ref(&self) -> Value {
        json!({"threadId": self.thread_key, "tabId": self.tab_id, "generation": self.generation})
    }

    /// Transition into bounded COOP/process-swap `Reattaching` state without destroying the tab.
    #[allow(dead_code)] // reason: wired by external transport event handler in PR E4
    pub(crate) fn enter_reattaching(&mut self, deadline: Instant) {
        self.surface_generation = self.surface_generation.saturating_add(1);
        self.world = None;
        self.frame_sessions.clear();
        self.lifecycle_state = TabLifecycleState::Reattaching {
            deadline,
            generation: self.surface_generation,
        };
        self.changed.notify_waiters();
    }

    /// Complete reattachment after a COOP/process swap and require fresh observation.
    #[allow(dead_code)] // reason: wired by ChromeExtensionEngine in PR E4
    pub fn finish_reattaching(&mut self, new_session_id: Option<String>) {
        if let Some(sid) = new_session_id {
            self.session_id = sid;
        }
        self.surface_generation = self.surface_generation.saturating_add(1);
        self.world = None;
        self.needs_fresh_observe = true;
        self.must_look_again = true;
        self.lifecycle_state = TabLifecycleState::Attached;
        self.changed.notify_waiters();
    }

    /// Yield tab control to the user (`canceled_by_user`, trusted click, Take over, drag-out).
    #[allow(dead_code)] // reason: wired by external transport event handler in PR E4
    pub(crate) fn mark_user_in_control(&mut self, reason: impl Into<String>) {
        self.controller = Controller::Human;
        self.lifecycle_state = TabLifecycleState::UserInControl {
            reason: reason.into(),
        };
        self.changed.notify_waiters();
    }

    /// Mark that user DevTools took over the tab (never compete with DevTools).
    #[allow(dead_code)] // reason: wired by external transport event handler in PR E4
    pub(crate) fn mark_devtools_open(&mut self) {
        self.lifecycle_state = TabLifecycleState::DevtoolsOpen;
        self.changed.notify_waiters();
    }

    /// User handed control back: resume agent eligibility but enforce `must_look_again`.
    #[allow(dead_code)] // reason: wired by external transport event handler in PR E4
    pub(crate) fn mark_human_resumed(&mut self) {
        self.controller = Controller::Agent;
        self.must_look_again = true;
        self.needs_fresh_observe = true;
        self.surface_generation = self.surface_generation.saturating_add(1);
        self.lifecycle_state = TabLifecycleState::DetachedIdle;
        self.changed.notify_waiters();
    }
}

/// Frame bookkeeping across every session (frame ids are browser-unique).
#[derive(Default)]
pub(crate) struct Frames {
    pub(crate) url: HashMap<String, String>,
    pub(crate) parent: HashMap<String, String>,
}

impl Frames {
    const MAX: usize = 8192;

    pub(crate) fn navigated(&mut self, frame_id: &str, url: &str, parent: Option<&str>) {
        if self.url.len() >= Self::MAX && !self.url.contains_key(frame_id) {
            self.url.clear();
            self.parent.clear();
        }
        self.url.insert(frame_id.to_owned(), url.to_owned());
        if let Some(parent) = parent {
            self.parent.insert(frame_id.to_owned(), parent.to_owned());
        }
    }

    pub(crate) fn attached(&mut self, frame_id: &str, parent: &str) {
        if self.parent.len() < Self::MAX {
            self.parent.insert(frame_id.to_owned(), parent.to_owned());
        }
    }

    pub(crate) fn detached(&mut self, frame_id: &str) {
        self.url.remove(frame_id);
        self.parent.remove(frame_id);
    }

    pub(crate) fn parent_url(&self, frame_id: &str) -> Option<&str> {
        self.parent
            .get(frame_id)
            .and_then(|p| self.url.get(p))
            .map(String::as_str)
    }
}

/// Why an op-level CDP call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OpError {
    /// The tab or browser went away.
    Closed,
    /// The deadline passed.
    Expired,
    /// The browser refused or the page threw.
    Failed,
}

impl From<CdpError> for OpError {
    fn from(error: CdpError) -> Self {
        match error {
            CdpError::Closed | CdpError::Connect => Self::Closed,
            CdpError::Timeout => Self::Expired,
            CdpError::Protocol { .. } => Self::Failed,
        }
    }
}

/// What ops hold while they run on one tab (the tab's op lock is held by the caller).
#[derive(Clone)]
pub(crate) struct TabHandle {
    pub(crate) browser: Arc<Browser>,
    pub(crate) tab_id: String,
    pub(crate) session_id: String,
    pub(crate) external_tab_id: Option<i64>,
    pub(crate) request_id: String,
    pub(crate) deadline: Instant,
}

impl TabHandle {
    /// Primary CDP target for this tab (headless flattened session or Chrome MV3 tab target).
    pub(crate) fn target(&self) -> CdpTarget {
        match self.external_tab_id {
            Some(id) => CdpTarget::chrome_tab(id, None),
            None => {
                let current_session = self
                    .with_tab(|t| t.session_id.clone())
                    .unwrap_or_else(|| self.session_id.clone());
                CdpTarget::session(current_session)
            }
        }
    }

    /// CDP target for a specific child frame (uses flattened child session when present).
    #[allow(dead_code)] // reason: wired by OOPIF CDP routing in PR E4
    pub fn frame_target(&self, frame_id: &str) -> CdpTarget {
        let child_session = self
            .with_tab(|t| t.frame_sessions.get(frame_id).cloned())
            .flatten();
        match (self.external_tab_id, child_session) {
            (Some(id), child) => CdpTarget::chrome_tab(id, child),
            (None, Some(child)) => CdpTarget::session(child),
            (None, None) => self.target(),
        }
    }

    /// Raw CDP call returning [`CdpError`] so callers can inspect protocol error codes.
    ///
    /// Enforces the per-tool-call cancellation fence and performs a single-flight session
    /// re-attach on `-32001` ("Session with given id not found") for headless tabs.
    pub(crate) async fn cdp_raw(
        &self,
        method: &str,
        params: Value,
        until: Instant,
    ) -> Result<Value, CdpError> {
        let fence = self.browser.call_fences.get(&self.request_id);
        if fence
            .as_deref()
            .is_some_and(super::stability::CallFence::is_cancelled)
        {
            return Err(CdpError::Timeout);
        }
        let until = until.min(self.deadline);
        if Instant::now() >= until {
            return Err(CdpError::Timeout);
        }
        let target = self.target();
        let first_attempt = if let Some(ref f) = fence {
            let cancelled = f.notified();
            tokio::pin!(cancelled);
            cancelled.as_mut().enable();
            if f.is_cancelled() {
                return Err(CdpError::Timeout);
            }
            tokio::select! {
                res = self.browser.transport.call(&target, method, params.clone(), until) => res,
                () = &mut cancelled => return Err(CdpError::Timeout),
            }
        } else {
            self.browser
                .transport
                .call(&target, method, params.clone(), until)
                .await
        };
        match first_attempt {
            Ok(val) => Ok(val),
            Err(err)
                if self.external_tab_id.is_none()
                    && super::stability::is_session_not_found_error(&err) =>
            {
                let stale_sid = target.session_id.as_deref().unwrap_or("");
                let new_sid = super::stability::reattach_session_once(
                    &self.browser,
                    &self.tab_id,
                    stale_sid,
                    until,
                )
                .await?;
                self.browser
                    .transport
                    .call(&CdpTarget::session(new_sid), method, params, until)
                    .await
            }
            Err(err) => Err(err),
        }
    }

    /// One CDP call on the tab's session, bounded by the op deadline.
    pub(crate) async fn cdp(&self, method: &str, params: Value) -> Result<Value, OpError> {
        self.cdp_until(method, params, self.deadline).await
    }

    /// One CDP call on the tab's session, bounded by `until` (never later than the op deadline).
    pub(crate) async fn cdp_until(
        &self,
        method: &str,
        params: Value,
        until: Instant,
    ) -> Result<Value, OpError> {
        Ok(self.cdp_raw(method, params, until).await?)
    }

    /// One CDP call routed to a specific child frame session (OOPIF-aware).
    #[allow(dead_code)] // reason: wired by OOPIF CDP routing in PR E4
    pub async fn cdp_frame(
        &self,
        frame_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, OpError> {
        if Instant::now() >= self.deadline {
            return Err(OpError::Expired);
        }
        let target = self.frame_target(frame_id);
        Ok(self
            .browser
            .transport
            .call(&target, method, params, self.deadline)
            .await?)
    }

    /// Reads a snapshot of the tab entry.
    pub(crate) fn with_tab<T>(&self, f: impl FnOnce(&mut TabEntry) -> T) -> Option<T> {
        self.browser.with_tab(&self.tab_id, f)
    }

    /// The isolated-world execution context of the current main-frame document (created once per
    /// document; same world name reuses the world, so per-document element ids stay stable).
    pub(crate) async fn world(&self) -> Result<i64, OpError> {
        let (frame_id, loader, cached) = self
            .with_tab(|t| {
                (
                    t.main_frame_id.clone(),
                    t.loader_id.clone(),
                    t.world.clone(),
                )
            })
            .ok_or(OpError::Closed)?;
        let loader = loader.unwrap_or_default();
        if let Some((for_loader, id)) = cached
            && for_loader == loader
        {
            return Ok(id);
        }
        let created = self
            .cdp(
                "Page.createIsolatedWorld",
                json!({"frameId": frame_id, "worldName": WORLD_NAME, "grantUniveralAccess": false}),
            )
            .await?;
        let id = created
            .get("executionContextId")
            .and_then(Value::as_i64)
            .ok_or(OpError::Failed)?;
        self.with_tab(|t| t.world = Some((loader, id)));
        Ok(id)
    }

    /// Calls an in-page function (a `(function (...) {...})` source) in the isolated world with
    /// JSON arguments and returns its JSON result. User text only ever travels as arguments.
    pub(crate) async fn call_world(
        &self,
        function: &str,
        args: &[Value],
    ) -> Result<Value, OpError> {
        let arguments: Vec<Value> = args.iter().map(|arg| json!({"value": arg})).collect();
        for attempt in 0..2 {
            let context = self.world().await?;
            let result = self
                .cdp(
                    "Runtime.callFunctionOn",
                    json!({
                        "functionDeclaration": function,
                        "executionContextId": context,
                        "arguments": arguments,
                        "returnByValue": true,
                        "awaitPromise": true,
                        "userGesture": true,
                    }),
                )
                .await;
            match result {
                Ok(result) => {
                    if result.get("exceptionDetails").is_some() {
                        return Err(OpError::Failed);
                    }
                    return Ok(result
                        .get("result")
                        .and_then(|r| r.get("value"))
                        .cloned()
                        .unwrap_or(Value::Null));
                }
                // The document changed under us: make the world again once.
                Err(OpError::Failed) if attempt == 0 => {
                    self.with_tab(|t| t.world = None);
                }
                Err(error) => return Err(error),
            }
        }
        Err(OpError::Failed)
    }

    /// Waits until the main frame fired load or `until` passed. False on timeout or close.
    pub(crate) async fn wait_loaded_until(&self, until: Instant) -> bool {
        loop {
            let Some((loaded, changed)) = self.with_tab(|t| (t.load_fired, t.changed.clone()))
            else {
                return false;
            };
            if loaded {
                return true;
            }
            let notified = changed.notified();
            if self.with_tab(|t| t.load_fired) == Some(true) {
                return true;
            }
            if tokio::time::timeout_at(until, notified).await.is_err() {
                return false;
            }
        }
    }
}
