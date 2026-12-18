//! Session & transport stability primitives:
//! - Per-tool-call scoped cancellation fence (`CallFence`, `CallFenceRegistry`)
//! - WebSocket instance identity guard (`WsInstanceGuard`, `current_ws != event_ws`)
//! - 3-state tab liveness probe (`TabLiveness::{Alive, Gone, Unknown}`)
//! - Managed vs external browser ownership separation (`BrowserOwnership`)
//! - 0-window macOS `Target.createTarget` `newWindow: true` fallback
//! - Re-exports of single-flight `-32001` / `Target.crashed` recovery & leak-free OOPIF cleanup

use super::browser::Browser;
use super::transport::{CdpError, CdpTarget, CdpTransport};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
use tokio::time::Instant;

#[cfg(test)]
pub(crate) use super::stability_recovery::recover_crashed_target_once;
pub(crate) use super::stability_recovery::{
    ReattachError, cleanup_detached_oopif, reattach_session_once, spawn_crashed_tab_recovery,
};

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

type FenceMap = (HashMap<String, Arc<CallFence>>, VecDeque<String>);

/// Bounded per-browser registry of tool-call [`CallFence`] instances keyed by `request_id`.
#[derive(Default)]
pub(crate) struct CallFenceRegistry {
    fences: Mutex<FenceMap>,
}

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

    /// Invalidates `ws_id` ONLY if it is still the active WebSocket instance, so closing an older
    /// superseded socket never disturbs a newer active socket sharing this guard.
    pub(crate) fn invalidate_if_current(&self, ws_id: u64) {
        if ws_id != 0 {
            let _ = self
                .current_id
                .compare_exchange(ws_id, 0, Ordering::AcqRel, Ordering::Acquire);
        }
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
