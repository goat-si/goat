//! Per-tab state and the [TabHandle] ops use to talk to one tab.

use super::browser::Browser;
use super::guard::LoopbackGrants;
use super::socks::EgressProxy;
use super::transport::CdpError;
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

/// A pending JavaScript dialog (its message already redacted).
#[derive(Clone, Debug)]
pub(crate) struct PendingDialog {
    pub(crate) kind: String,
    pub(crate) message: String,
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
    pub(crate) request_id: String,
    pub(crate) deadline: Instant,
}

impl TabHandle {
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
        let until = until.min(self.deadline);
        if Instant::now() >= until {
            return Err(OpError::Expired);
        }
        Ok(self
            .browser
            .conn
            .call(Some(&self.session_id), method, params, until)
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
