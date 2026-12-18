//! Session & transport stability primitives:
//! - Per-tool-call scoped cancellation fence (`CallFence`)
//! - WebSocket instance identity guard (`WsInstanceGuard`, `current_ws != event_ws`)
//! - 3-state tab liveness probe (`TabLiveness::{Alive, Gone, Unknown}`)
//! - Single-flight re-attach on `-32001` & `Target.crashed` recovery
//! - Managed vs external browser ownership separation (`BrowserOwnership`)
//! - 0-window macOS `Target.createTarget` `newWindow: true` fallback
//! - Leak-free OOPIF detach cleanup across `sessions`, `frame_sessions`, and `frames`

use super::browser::{Browser, SessionRole, State};
use super::sensitive_redaction::SENSITIVE_TRACKER_SCRIPT;
use super::tab::WORLD_NAME;
use super::transport::{CdpError, CdpTarget, CdpTransport};
use super::webauthn::install_headless_virtual_authenticator;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
use tokio::time::Instant;

/// Distinguishes host-managed headless Chromium from externally owned user browsers.
///
/// External browsers are NEVER spawned, killed, or have their profile folders deleted by GOAT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserOwnership {
    Managed,
    External,
}

/// Result of a non-destructive 3-state tab liveness probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabLiveness {
    /// Tab responded and is confirmed alive.
    Alive,
    /// Browser explicitly reported the target/session no longer exists.
    Gone,
    /// Timeout, transient disconnect, or ambiguous error: cannot prove tab is gone.
    Unknown,
}

/// Per-tool-call scoped cancellation fence.
///
/// When a tool call times out or is cancelled, tripping its `CallFence` ensures late CDP
/// commands/events from that call are dropped cleanly while keeping the underlying WS socket alive.
#[derive(Debug, Default)]
pub(crate) struct CallFence {
    cancelled: AtomicBool,
    notify: Notify,
    tracked_ids: Mutex<Vec<u64>>,
}

impl CallFence {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn cancel(&self) {
        if !self.cancelled.swap(true, Ordering::AcqRel) {
            self.notify.notify_waiters();
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.notify.notified()
    }

    pub(crate) fn track_id(&self, id: u64) {
        self.tracked_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(id);
    }

    pub(crate) fn drain_tracked_ids(&self) -> Vec<u64> {
        std::mem::take(&mut *self.tracked_ids.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// RAII guard that cancels a [`CallFence`] when the owning tool call returns or is dropped.
pub(crate) struct CallFenceGuard {
    fence: Arc<CallFence>,
}

impl CallFenceGuard {
    pub(crate) fn new(fence: Arc<CallFence>) -> Self {
        Self { fence }
    }
}

impl Drop for CallFenceGuard {
    fn drop(&mut self) {
        self.fence.cancel();
    }
}

/// Bounded per-browser registry of tool-call [`CallFence`] instances keyed by `request_id`.
#[derive(Default)]
pub(crate) struct CallFenceRegistry {
    fences: Mutex<FenceMap>,
}

type FenceMap = (
    std::collections::HashMap<String, Arc<CallFence>>,
    std::collections::VecDeque<String>,
);

impl CallFenceRegistry {
    const MAX_ENTRIES: usize = 512;

    pub(crate) fn start(&self, request_id: &str) -> (Arc<CallFence>, CallFenceGuard) {
        let fence = CallFence::new();
        if !request_id.is_empty() {
            let mut inner = self.fences.lock().unwrap_or_else(|e| e.into_inner());
            if inner.0.len() >= Self::MAX_ENTRIES
                && let Some(oldest) = inner.1.pop_front()
            {
                inner.0.remove(&oldest);
            }
            if inner
                .0
                .insert(request_id.to_owned(), fence.clone())
                .is_none()
            {
                inner.1.push_back(request_id.to_owned());
            }
        }
        let guard = CallFenceGuard::new(fence.clone());
        (fence, guard)
    }

    pub(crate) fn get(&self, request_id: &str) -> Option<Arc<CallFence>> {
        if request_id.is_empty() {
            return None;
        }
        self.fences
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .get(request_id)
            .cloned()
    }
}

/// Guards against stale WebSocket reader/close events (`current_ws != event_ws`).
#[derive(Clone, Debug)]
pub(crate) struct WsInstanceGuard {
    next_id: Arc<AtomicU64>,
    current_id: Arc<AtomicU64>,
}

impl Default for WsInstanceGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl WsInstanceGuard {
    pub(crate) fn new() -> Self {
        Self {
            next_id: Arc::new(AtomicU64::new(1)),
            current_id: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Allocates and activates a fresh WebSocket instance id, invalidating all older sockets.
    pub(crate) fn activate_new(&self) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::AcqRel);
        self.current_id.store(id, Ordering::Release);
        id
    }

    /// Returns true only when `ws_id` matches the active WebSocket instance.
    pub(crate) fn is_current(&self, ws_id: u64) -> bool {
        ws_id != 0 && self.current_id.load(Ordering::Acquire) == ws_id
    }
}

/// Returns true when a CDP error indicates a detached/missing flattened session (`-32001`).
pub(crate) fn is_session_not_found_error(err: &CdpError) -> bool {
    match err {
        CdpError::Protocol { code, message } => {
            *code == -32001
                || message
                    .to_ascii_lowercase()
                    .contains("session with given id not found")
        }
        _ => false,
    }
}

/// Returns true when `Target.createTarget` failed because macOS/Chromium currently has 0 windows.
pub(crate) fn is_no_window_create_target_error(err: &CdpError) -> bool {
    match err {
        CdpError::Protocol { code, message } => {
            let lower = message.to_ascii_lowercase();
            *code == -32000
                && (lower.contains("no browser window")
                    || lower.contains("no window")
                    || lower.contains("failed to open a new tab")
                    || lower.contains("browser window"))
        }
        _ => false,
    }
}

/// Calls `Target.createTarget`, falling back once to `"newWindow": true` when the browser has 0
/// open windows (common on macOS headless/windowless Chromium instances).
pub(crate) async fn create_target_with_window_fallback(
    transport: &dyn CdpTransport,
    url: &str,
    browser_context_id: Option<&str>,
    deadline: Instant,
) -> Result<Value, CdpError> {
    let mut params = json!({"url": url});
    if let Some(ctx) = browser_context_id {
        params["browserContextId"] = json!(ctx);
    }
    match transport
        .call(
            &CdpTarget::browser(),
            "Target.createTarget",
            params.clone(),
            deadline,
        )
        .await
    {
        Ok(res) => Ok(res),
        Err(ref err) if is_no_window_create_target_error(err) => {
            params["newWindow"] = json!(true);
            transport
                .call(
                    &CdpTarget::browser(),
                    "Target.createTarget",
                    params,
                    deadline,
                )
                .await
        }
        Err(err) => Err(err),
    }
}

/// Probes whether `tab_id` is `Alive`, confirmed `Gone`, or `Unknown` (timeout/disconnect).
pub(crate) async fn probe_tab_liveness(
    browser: &Browser,
    tab_id: &str,
    deadline: Instant,
) -> TabLiveness {
    let Some((target_id, external_tab_id)) =
        browser.with_tab(tab_id, |t| (t.target_id.clone(), t.external_tab_id))
    else {
        return TabLiveness::Gone;
    };
    let res = if let Some(ext_id) = external_tab_id {
        browser
            .call_target(
                &CdpTarget::chrome_tab(ext_id, None),
                "Runtime.evaluate",
                json!({"expression": "1", "returnByValue": true}),
                deadline,
            )
            .await
    } else {
        browser
            .call_target(
                &CdpTarget::browser(),
                "Target.getTargetInfo",
                json!({"targetId": target_id}),
                deadline,
            )
            .await
    };
    match res {
        Ok(_) => TabLiveness::Alive,
        Err(CdpError::Protocol { code, message }) => {
            let lower = message.to_ascii_lowercase();
            if code == -32001
                || lower.contains("no target")
                || lower.contains("target closed")
                || lower.contains("session with given id not found")
            {
                TabLiveness::Gone
            } else {
                TabLiveness::Unknown
            }
        }
        Err(CdpError::Timeout | CdpError::Closed | CdpError::Connect) => TabLiveness::Unknown,
    }
}

struct ReattachFlightGuard<'a> {
    browser: &'a Browser,
    tab_id: String,
}

impl Drop for ReattachFlightGuard<'_> {
    fn drop(&mut self) {
        self.browser
            .reattaching_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.tab_id);
    }
}

/// Re-enables essential security and lifecycle domains on a freshly re-attached tab session.
async fn configure_reattached_session(
    browser: &Browser,
    session_id: &str,
    deadline: Instant,
) -> Result<(), CdpError> {
    let target = CdpTarget::session(session_id.to_owned());
    browser
        .call_target(
            &target,
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
            deadline,
        )
        .await?;
    let _ = browser
        .call_target(&target, "Page.enable", json!({}), deadline)
        .await;
    let _ = browser
        .call_target(
            &target,
            "Page.setLifecycleEventsEnabled",
            json!({"enabled": true}),
            deadline,
        )
        .await;
    let _ = browser
        .call_target(&target, "Runtime.enable", json!({}), deadline)
        .await;
    let _ = browser
        .call_target(&target, "Network.enable", json!({}), deadline)
        .await;
    let _ = browser
        .call_target(
            &target,
            "Target.setAutoAttach",
            json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
            deadline,
        )
        .await;
    let _ = browser
        .call_target(
            &target,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": SENSITIVE_TRACKER_SCRIPT, "worldName": WORLD_NAME}),
            deadline,
        )
        .await;
    let _ =
        install_headless_virtual_authenticator(browser.transport.as_ref(), &target, deadline).await;
    Ok(())
}

/// Performs a single-flight `Target.attachToTarget` recovery for a headless tab whose session
/// returned `-32001` ("Session with given id not found").
pub(crate) async fn reattach_session_once(
    browser: &Browser,
    tab_id: &str,
    stale_session_id: &str,
    deadline: Instant,
) -> Result<String, CdpError> {
    let Some((target_id, current_session, external_tab_id)) = browser.with_tab(tab_id, |t| {
        (t.target_id.clone(), t.session_id.clone(), t.external_tab_id)
    }) else {
        return Err(CdpError::Closed);
    };
    if external_tab_id.is_some() {
        return Err(CdpError::Protocol {
            code: -32001,
            message: "external tab reattach is managed by extension lifecycle".to_owned(),
        });
    }
    if current_session != stale_session_id && !stale_session_id.is_empty() {
        return Ok(current_session);
    }
    {
        let mut inflight = browser
            .reattaching_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !inflight.insert(tab_id.to_owned()) {
            return Err(CdpError::Protocol {
                code: -32001,
                message: "reattach already in flight".to_owned(),
            });
        }
    }
    let _guard = ReattachFlightGuard {
        browser,
        tab_id: tab_id.to_owned(),
    };

    let attached = browser
        .call_target(
            &CdpTarget::browser(),
            "Target.attachToTarget",
            json!({"targetId": target_id, "flatten": true}),
            deadline,
        )
        .await?;
    let new_session_id = attached
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(CdpError::Closed)?
        .to_owned();

    configure_reattached_session(browser, &new_session_id, deadline).await?;

    {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        state.sessions.remove(stale_session_id);
        state
            .sessions
            .insert(new_session_id.clone(), SessionRole::Tab(tab_id.to_owned()));
        if let Some(tab) = state.tabs.get_mut(tab_id) {
            tab.session_id = new_session_id.clone();
            tab.world = None;
            tab.frame_sessions.clear();
            tab.surface_generation = tab.surface_generation.saturating_add(1);
            tab.needs_fresh_observe = true;
            tab.changed.notify_waiters();
        }
    }
    Ok(new_session_id)
}

/// Performs a single-shot `Target.crashed` recovery by re-attaching the target and issuing
/// `Page.reload({ ignoreCache: true })`.
pub(crate) async fn recover_crashed_target_once(
    browser: &Browser,
    tab_id: &str,
    deadline: Instant,
) -> Result<String, CdpError> {
    let stale_session = browser
        .with_tab(tab_id, |t| t.session_id.clone())
        .ok_or(CdpError::Closed)?;
    let new_session = reattach_session_once(browser, tab_id, &stale_session, deadline).await?;
    browser
        .call_target(
            &CdpTarget::session(new_session.clone()),
            "Page.reload",
            json!({"ignoreCache": true}),
            deadline,
        )
        .await?;
    Ok(new_session)
}

/// Removes a detached OOPIF session/frame/target and all descendant frame records without leaving
/// orphaned entries in `state.sessions`, `tab.frame_sessions`, or `state.frames`.
pub(crate) fn cleanup_detached_oopif(
    state: &mut State,
    detached_session_id: Option<&str>,
    detached_frame_id: Option<&str>,
    destroyed_target_id: Option<&str>,
) {
    let mut removed_frames: HashSet<String> = HashSet::new();
    let mut removed_sessions: HashSet<String> = HashSet::new();

    if let Some(sid) = detached_session_id {
        removed_sessions.insert(sid.to_owned());
    }
    if let Some(fid) = detached_frame_id {
        removed_frames.insert(fid.to_owned());
    }
    if let Some(tid) = destroyed_target_id {
        removed_frames.insert(tid.to_owned());
    }

    // Collect matching frame<->session pairs across all tabs and prune `frame_sessions`.
    for tab in state.tabs.values_mut() {
        tab.frame_sessions.retain(|fid, sid| {
            let drop_entry = removed_frames.contains(fid) || removed_sessions.contains(sid);
            if drop_entry {
                removed_frames.insert(fid.clone());
                removed_sessions.insert(sid.clone());
            }
            !drop_entry
        });
    }

    for sid in &removed_sessions {
        if matches!(state.sessions.get(sid), Some(SessionRole::Child { .. })) {
            state.sessions.remove(sid);
        }
    }

    // Transitively collect descendant frames whose parent was detached (bounded by frame count).
    let max_iters = state.frames.parent.len().min(512);
    for _ in 0..max_iters {
        let mut added = false;
        let children: Vec<String> = state
            .frames
            .parent
            .iter()
            .filter(|&(child, parent)| {
                removed_frames.contains(parent) && !removed_frames.contains(child)
            })
            .map(|(child, _)| child.clone())
            .collect();
        for child in children {
            if removed_frames.insert(child) {
                added = true;
            }
        }
        if !added {
            break;
        }
    }

    for fid in &removed_frames {
        state.frames.detached(fid);
    }
}
