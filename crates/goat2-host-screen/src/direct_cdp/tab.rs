//! Per-tab state and the [TabHandle] ops use to talk to one tab.

use super::browser::{Browser, State};
use super::guard::LoopbackGrants;
use super::socks::EgressProxy;
use super::stability::{CallFence, ReattachError};
use super::transport::{ADMITTED_LOADER, CdpError, CdpTarget, QUEUED};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::task::Poll;
use tokio::sync::Notify;
use tokio::time::Instant;
use zeroize::Zeroizing;

#[path = "tab_dialog.rs"]
mod dialog;
pub(crate) use dialog::{
    PendingDialog, attach_dialog_location, redact_dialog_location_field, sanitize_dialog_location,
};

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
    /// None for an external browser: it was not started with our proxy, so nothing would use one.
    pub(crate) _proxy: Option<EgressProxy>,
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

/// Only the trigger frame on its armed session can supply the file input.
#[derive(Clone, Debug)]
pub(crate) struct PendingFileChooser {
    pub(crate) accepting: bool,
    pub(crate) session_id: String,
    pub(crate) frame_id: String,
    pub(crate) selection: Option<(u64, String)>,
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
    /// HTTP and WebSocket record, and the open requests networkIdle waits for (network_record.rs).
    pub(crate) network: super::network_record::NetworkRecorder,
    /// What the agent's routes do with matching requests (ops_routes.rs).
    pub(crate) routes: super::ops_routes::TabRoutes,
    /// Downloads the tab started, and their private folder (ops_download.rs).
    pub(crate) downloads: super::ops_download::TabDownloads,
    /// Private copies of uploaded files the page may still read, removed with the tab (ops_upload.rs).
    pub(crate) uploads: super::ops_upload::TabUploads,
    /// Set when a page opened this tab (popup.rs).
    pub(crate) popup: Option<PopupOf>,
    /// Every sensitive field value seen on this tab while it lived (ops.rs field_secrets), so log
    /// text recorded while a value was present stays masked after the page clears it.
    pub(crate) seen_secrets: Zeroizing<Vec<String>>,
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
    /// Child frames whose elements were handed out, by element id range (oopif.rs).
    pub(crate) oopif: super::oopif::OopifFrames,
    /// Intercepted file chooser event while `Page.setInterceptFileChooserDialog` is armed.
    pub(crate) pending_file_chooser: Option<PendingFileChooser>,
    /// Latest screenshot pixel -> CSS viewport mapping `(scale_x, scale_y, offset_x, offset_y)`.
    pub(crate) screenshot_scale: Option<(f64, f64, f64, f64)>,
    /// Serializes ops on this tab.
    pub(crate) op_lock: Arc<tokio::sync::Mutex<()>>,
    /// Backend-reported paint, visibility, discard, and viewport readiness (paint_guard.rs).
    pub(crate) paint_state: super::paint_guard::TabPaintState,
    /// Woken on lifecycle and navigation events.
    pub(crate) changed: Arc<Notify>,
    pub(crate) load_fired: bool,
}

impl TabEntry {
    /// The wire tab ref.
    pub(crate) fn tab_ref(&self) -> Value {
        json!({"threadId": self.thread_key, "tabId": self.tab_id, "generation": self.generation})
    }

    /// The page the tab shows now. The ref stays the same when another one loads.
    pub(crate) fn page(&self) -> (u64, u64) {
        (self.doc_generation, self.surface_generation)
    }

    /// The main frame shows another document: everything tied to the old one is void.
    pub(crate) fn invalidate_document(&mut self) {
        self.doc_generation = self.doc_generation.saturating_add(1);
        self.surface_generation = self.surface_generation.saturating_add(1);
        self.world = None;
        self.pierced_closed_nodes.clear();
        self.oopif.clear();
        self.pending_file_chooser = None;
        self.screenshot_scale = None;
        self.paint_state.mark_unpainted();
    }

    /// [Self::invalidate_document] when only the tab strip reported the change. The new document may
    /// also live in another main frame (a prerendered page that was shown), so its id is read again.
    pub(crate) fn invalidate_external_document(&mut self) {
        self.invalidate_document();
        self.main_frame_id = UNRESOLVED_MAIN_FRAME.to_owned();
    }

    /// The debugger left the tab, and its routes and the ends of its open requests went with it.
    fn interception_ended(&mut self) {
        self.routes.session_ended();
        self.network.document_changed(None, Instant::now());
    }

    /// Transition into bounded COOP/process-swap `Reattaching` state without destroying the tab.
    #[allow(dead_code)] // reason: wired by external transport event handler in PR E4
    pub(crate) fn enter_reattaching(&mut self, deadline: Instant) {
        self.interception_ended();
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
        self.interception_ended();
        self.controller = Controller::Human;
        self.lifecycle_state = TabLifecycleState::UserInControl {
            reason: reason.into(),
        };
        self.changed.notify_waiters();
    }

    /// Mark that user DevTools took over the tab (never compete with DevTools).
    #[allow(dead_code)] // reason: wired by external transport event handler in PR E4
    pub(crate) fn mark_devtools_open(&mut self) {
        self.interception_ended();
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

fn is_page_input(method: &str) -> bool {
    method.starts_with("Input.") && method != "Input.setInterceptDrags"
}

/// Runs a browser call only while `allowed` holds, and answers None once it does not. Every poll runs under the state
/// lock, after the check: a transport queues its command during a poll and never takes that lock, so nothing that
/// needs the lock, such as a person's takeover, fits between the check and the command.
pub(crate) async fn call_while<F: Future>(
    browser: &Browser,
    call: F,
    mut allowed: impl FnMut(&mut State) -> bool,
) -> Option<F::Output> {
    tokio::pin!(call);
    std::future::poll_fn(|cx| {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        if !allowed(&mut state) {
            return Poll::Ready(None);
        }
        let polled = call.as_mut().poll(cx).map(Some);
        drop(state);
        polled
    })
    .await
}

/// A dialog that was answered without asking the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AcceptedDialog {
    pub(crate) seq: u64,
    pub(crate) kind: String,
    /// Normalized `http`/`https` origin of the page that opened it.
    pub(crate) origin: Option<String>,
    /// Unix milliseconds.
    pub(crate) at: i64,
}

/// A drag whose HTML5 part is intercepted.
struct WatchedDrag {
    /// The sessions interception is on for.
    targets: Vec<CdpTarget>,
    /// What the browser said the page drags, until it was dropped.
    data: Option<Value>,
}

/// What pages reported about themselves that an op looks up later, by tab id.
#[derive(Default)]
pub(crate) struct PageEvents {
    /// The drag that runs on a tab (ops_input/drag.rs).
    drags: HashMap<String, WatchedDrag>,
    accepted: HashMap<String, VecDeque<AcceptedDialog>>,
    /// The dialog of each tab that is about to be accepted, while it is still the open one.
    accepting: HashMap<String, u64>,
}

impl PageEvents {
    const MAX_ACCEPTED: usize = 32;

    pub(crate) fn watch_drag(&mut self, tab: &str, targets: Vec<CdpTarget>) {
        let watched = WatchedDrag {
            targets,
            data: None,
        };
        self.drags.insert(tab.to_owned(), watched);
    }

    /// Keeps the first drag reported while the tab is watched.
    pub(crate) fn drag_reported(&mut self, tab: &str, data: &Value) {
        if let Some(drag) = self.drags.get_mut(tab) {
            drag.data.get_or_insert_with(|| data.clone());
        }
    }

    /// Whether a drag that runs on the tab needs interception on this session.
    pub(crate) fn is_watching_drag(&self, tab: &str, target: &CdpTarget) -> bool {
        self.drags
            .get(tab)
            .is_some_and(|drag| drag.targets.contains(target))
    }

    pub(crate) fn drag(&self, tab: &str) -> Option<&Value> {
        self.drags.get(tab)?.data.as_ref()
    }

    /// The reported drag reached its drop.
    pub(crate) fn drag_dropped(&mut self, tab: &str) {
        if let Some(drag) = self.drags.get_mut(tab) {
            drag.data = None;
        }
    }

    /// Stops watching; answers a reported drag that never reached its drop.
    pub(crate) fn end_drag(&mut self, tab: &str) -> Option<Value> {
        self.drags.remove(tab)?.data
    }

    /// Records a dialog as accepted. Records of tabs that are gone go with it.
    pub(crate) fn dialog_accepted(
        &mut self,
        tab: &str,
        dialog: AcceptedDialog,
        is_open: impl Fn(&str) -> bool,
    ) {
        self.accepted.retain(|id, _| is_open(id));
        self.accepting.retain(|id, _| is_open(id));
        let kept = self.accepted.entry(tab.to_owned()).or_default();
        if kept.len() >= Self::MAX_ACCEPTED {
            kept.pop_front();
        }
        self.accepting.insert(tab.to_owned(), dialog.seq);
        kept.push_back(dialog);
    }

    /// The tab's open dialog closed, accepted or not, or another one took its place.
    pub(crate) fn dialog_ended(&mut self, tab: &str, accepted: bool) {
        if let Some(seq) = self.accepting.remove(tab)
            && !accepted
        {
            self.dialog_not_accepted(tab, seq);
        }
    }

    /// Whether the dialog is still the open one its accepting answer is meant for.
    pub(crate) fn is_accepting(&self, tab: &str, seq: u64) -> bool {
        self.accepting.get(tab) == Some(&seq)
    }

    /// The answer was not sent or not taken: the dialog was never accepted.
    pub(crate) fn dialog_not_accepted(&mut self, tab: &str, seq: u64) {
        if self.is_accepting(tab, seq) {
            self.accepting.remove(tab);
        }
        if let Some(kept) = self.accepted.get_mut(tab) {
            kept.retain(|dialog| dialog.seq != seq);
        }
    }

    /// Dialogs of the tab accepted after the dialog `seq`, oldest first.
    pub(crate) fn accepted_since(&self, tab: &str, seq: u64) -> Vec<AcceptedDialog> {
        let kept = self.accepted.get(tab).into_iter().flatten();
        kept.filter(|dialog| dialog.seq > seq).cloned().collect()
    }
}

/// How a wait for a page to load ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoadWait {
    Loaded,
    /// A JavaScript dialog opened: the page loads no further until it is answered.
    Dialog,
    /// Time is up, or the tab closed.
    Over,
}

/// Frame bookkeeping across every session (frame ids are browser-unique).
#[derive(Default)]
pub(crate) struct Frames {
    pub(crate) url: HashMap<String, String>,
    pub(crate) parent: HashMap<String, String>,
    /// The session that last reported a navigation of the frame, and the document (CDP loader id).
    pub(crate) loader: HashMap<String, (String, String)>,
    /// Addresses the frame's document had before it moved within itself, oldest first.
    moved: HashMap<String, Vec<String>>,
    /// Drags and answered dialogs, kept beside the frames that reported them.
    pub(crate) page: PageEvents,
}

impl Frames {
    const MAX: usize = 8192;

    pub(crate) fn navigated(&mut self, frame_id: &str, url: &str, parent: Option<&str>) {
        if self.url.len() >= Self::MAX && !self.url.contains_key(frame_id) {
            self.url.clear();
            self.parent.clear();
            self.loader.clear();
            self.moved.clear();
        }
        self.url.insert(frame_id.to_owned(), url.to_owned());
        if let Some(parent) = parent {
            self.parent.insert(frame_id.to_owned(), parent.to_owned());
        }
    }

    /// The frame's document changed its own address (pushState, a fragment).
    pub(crate) fn moved_within(&mut self, frame_id: &str, url: &str) {
        const MAX_MOVES: usize = 64;
        if let Some(before) = self.url.get(frame_id).filter(|before| *before != url) {
            let moves = self.moved.entry(frame_id.to_owned()).or_default();
            if moves.len() < MAX_MOVES {
                moves.push(before.clone());
            } else if let Some(last) = moves.last_mut() {
                // Past the cap the addresses are not known, which counts as closed to agents.
                last.clear();
            }
        }
        self.navigated(frame_id, url, None);
    }

    /// The frame shows a new document.
    pub(crate) fn new_document(&mut self, frame_id: &str) {
        self.moved.remove(frame_id);
    }

    /// Every address the frame's document had.
    pub(crate) fn addresses(&self, frame_id: &str) -> impl Iterator<Item = &str> {
        self.moved
            .get(frame_id)
            .into_iter()
            .flatten()
            .chain(self.url.get(frame_id))
            .map(String::as_str)
    }

    pub(crate) fn attached(&mut self, frame_id: &str, parent: &str) {
        if self.parent.len() < Self::MAX {
            self.parent.insert(frame_id.to_owned(), parent.to_owned());
        }
    }

    pub(crate) fn detached(&mut self, frame_id: &str) {
        self.url.remove(frame_id);
        self.parent.remove(frame_id);
        self.loader.remove(frame_id);
        self.moved.remove(frame_id);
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admission {
    /// Admitted for this `(doc_generation, surface_generation)` before its first page input.
    Page((u64, u64)),
    /// The first page input already went out; later calls may proceed, but inputs still never retry on a new session.
    Sent,
}

impl Admission {
    fn page(self) -> Option<(u64, u64)> {
        match self {
            Self::Page(page) => Some(page),
            Self::Sent => None,
        }
    }
}

tokio::task_local! {
    /// The page an op that acts on it was admitted for, until its first input. That input may itself bring up another
    /// one. Until then no call of the op reaches another page, whether it reads or acts.
    pub(crate) static ADMITTED: Cell<Admission>;
}

/// The main frame id of an external tab until the browser reported the real one.
pub(crate) const UNRESOLVED_MAIN_FRAME: &str = "main";

/// One document of an admitted cross-origin child frame, and the CDP session that serves it: the
/// frame's own, or the one of the page around it when both run in one process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrameScope {
    pub(crate) frame_id: String,
    pub(crate) session_id: String,
    pub(crate) loader_id: String,
    /// A payment gateway's frame, open to one card fill only (oopif.rs card_gateways).
    pub(crate) card_gateway: bool,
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
    /// Set for an op inside a cross-origin child frame: every call goes to that frame's session,
    /// and points are in that frame's own viewport.
    pub(crate) frame: Option<FrameScope>,
}

impl TabHandle {
    /// This handle with every call going to the child frame `scope` (admitted by oopif.rs).
    pub(crate) fn scoped(&self, scope: FrameScope) -> Self {
        Self {
            frame: Some(scope),
            ..self.clone()
        }
    }

    /// Primary CDP target of this handle: the tab (headless flattened session or Chrome MV3 tab
    /// target), or the child frame session it is scoped to.
    pub(crate) fn target(&self) -> CdpTarget {
        if let Some(scope) = &self.frame
            && self.with_tab(|t| t.session_id == scope.session_id) != Some(true)
        {
            return self.child_target(&scope.session_id);
        }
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

    fn child_target(&self, session_id: &str) -> CdpTarget {
        match self.external_tab_id {
            Some(id) => CdpTarget::chrome_tab(id, Some(session_id.to_owned())),
            None => CdpTarget::session(session_id.to_owned()),
        }
    }

    /// CDP target of a child frame that has its own session. None for any other frame: a call meant
    /// for a frame that detached must not reach the tab's main document instead.
    pub(crate) fn frame_target(&self, frame_id: &str) -> Option<CdpTarget> {
        let session = self
            .with_tab(|t| t.frame_sessions.get(frame_id).cloned())
            .flatten()?;
        Some(self.child_target(&session))
    }

    /// Runs `fut` under an optional [`CallFence`], immediately returning `CdpError::Timeout` if the
    /// fence is already cancelled or cancels while awaiting.
    async fn run_under_fence<T>(
        fence: Option<&Arc<CallFence>>,
        fut: impl std::future::Future<Output = Result<T, CdpError>>,
    ) -> Result<T, CdpError> {
        let Some(f) = fence else {
            return fut.await;
        };
        if f.is_cancelled() {
            return Err(CdpError::Timeout);
        }
        let cancelled = f.notified();
        tokio::pin!(cancelled);
        cancelled.as_mut().enable();
        if f.is_cancelled() {
            return Err(CdpError::Timeout);
        }
        tokio::select! {
            res = fut => res,
            () = &mut cancelled => Err(CdpError::Timeout),
        }
    }

    pub(crate) fn still_admitted(&self) -> bool {
        let admitted = ADMITTED.try_with(Cell::get).ok().and_then(Admission::page);
        admitted.is_none() || self.with_tab(|t| t.page()) == admitted
    }

    /// One call to the browser. For an op admitted for a page, or a handle scoped to a child frame, the page and frame
    /// scope are compared and the call is queued under the state lock, including across queue waits and NO_SCRIPT retries.
    async fn send(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        until: Instant,
    ) -> Result<Value, CdpError> {
        let transport = &self.browser.transport;
        let mut call = transport.call(target, method, params, until);
        let admitted = ADMITTED.try_with(Cell::get).ok().and_then(Admission::page);
        if admitted.is_none() && self.frame.is_none() {
            return call.await;
        }
        let blocked_hosts = self
            .frame
            .is_some()
            .then(|| (self.browser.policy)().blocked_hosts);
        let loader = admitted.and_then(|page| {
            self.with_tab(|t| (t.page() == page).then(|| t.loader_id.clone()))
                .flatten()
                .flatten()
        });
        let guarded = std::future::poll_fn(|cx| {
            if QUEUED.with(Cell::get) {
                return call.as_mut().poll(cx);
            }
            let state = self.browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(admitted) = admitted
                && state.tabs.get(&self.tab_id).map(TabEntry::page) != Some(admitted)
            {
                return Poll::Ready(Err(CdpError::Protocol {
                    code: -32000,
                    message: "the tab shows another page".to_owned(),
                }));
            }
            if let Some(scope) = &self.frame
                && super::oopif::scope_is_open_in(
                    &state,
                    blocked_hosts.as_deref().unwrap_or(&[]),
                    scope,
                )
                .is_err()
            {
                return Poll::Ready(Err(CdpError::Protocol {
                    code: -32001,
                    message: "child frame is gone or closed to agents".to_owned(),
                }));
            }
            let polled = call.as_mut().poll(cx);
            let sent = (!transport.says_when_queued() && !matches!(polled, Poll::Ready(Err(_))))
                || QUEUED.with(Cell::get);
            if sent {
                QUEUED.with(|q| q.set(true));
                if admitted.is_some() && is_page_input(method) {
                    let _ = ADMITTED.try_with(|a| a.set(Admission::Sent));
                }
            }
            drop(state);
            polled
        });
        let run = QUEUED.scope(Cell::new(false), guarded);
        if admitted.is_some() {
            ADMITTED_LOADER.scope(loader, run).await
        } else {
            run.await
        }
    }

    /// Raw CDP call returning [`CdpError`] so callers can inspect protocol error codes.
    ///
    /// Enforces the per-tool-call cancellation fence across both the primary call and any
    /// single-flight session re-attach + retry on `-32001` ("Session with given id not found").
    pub(crate) async fn cdp_raw(
        &self,
        method: &str,
        params: Value,
        until: Instant,
    ) -> Result<Value, CdpError> {
        let fence = self.browser.call_fences.get(&self.request_id);
        let until = until.min(self.deadline);
        if Instant::now() >= until {
            return Err(CdpError::Timeout);
        }
        if self.frame.is_some() {
            // No re-attach here: that recovers the tab's own session, never a child frame's.
            return Self::run_under_fence(
                fence.as_ref(),
                self.send(&self.target(), method, params, until),
            )
            .await;
        }
        let target = self.target();
        let first_attempt = Self::run_under_fence(
            fence.as_ref(),
            self.send(&target, method, params.clone(), until),
        )
        .await;
        // Nobody looked at the page a new session shows, so an input is never sent again there.
        let once = is_page_input(method) && ADMITTED.try_with(|_| ()).is_ok();
        match first_attempt {
            Ok(val) => Ok(val),
            Err(err)
                if !once
                    && self.external_tab_id.is_none()
                    && super::stability::is_session_not_found_error(&err) =>
            {
                let stale_sid = target.session_id.as_deref().unwrap_or("");
                let reattached = Self::run_under_fence(fence.as_ref(), async {
                    super::stability::reattach_session_once(
                        &self.browser,
                        &self.tab_id,
                        stale_sid,
                        until,
                    )
                    .await
                    .map_err(|re| match re {
                        ReattachError::AlreadyInFlight => err.clone(),
                        ReattachError::Failed(e) => e,
                    })
                })
                .await?;
                Self::run_under_fence(
                    fence.as_ref(),
                    self.send(&CdpTarget::session(reattached), method, params, until),
                )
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

    /// One CDP call routed to a specific child frame session (OOPIF-aware), enforcing `CallFence`.
    pub(crate) async fn cdp_frame(
        &self,
        frame_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, OpError> {
        if Instant::now() >= self.deadline {
            return Err(OpError::Expired);
        }
        let fence = self.browser.call_fences.get(&self.request_id);
        let target = self.frame_target(frame_id).ok_or(OpError::Failed)?;
        Ok(Self::run_under_fence(
            fence.as_ref(),
            self.send(&target, method, params, self.deadline),
        )
        .await?)
    }

    /// Reads a snapshot of the tab entry.
    pub(crate) fn with_tab<T>(&self, f: impl FnOnce(&mut TabEntry) -> T) -> Option<T> {
        self.browser.with_tab(&self.tab_id, f)
    }

    async fn create_world(&self, frame_id: &str) -> Result<i64, OpError> {
        let created = self
            .cdp(
                "Page.createIsolatedWorld",
                json!({"frameId": frame_id, "worldName": WORLD_NAME, "grantUniveralAccess": false}),
            )
            .await?;
        created
            .get("executionContextId")
            .and_then(Value::as_i64)
            .ok_or(OpError::Failed)
    }

    /// An external tab is registered before its frame tree is known. The browser refuses the
    /// placeholder id, so the real main frame id is read before the first isolated world is made.
    async fn resolve_main_frame(&self) -> Result<(), OpError> {
        let unresolved = self.external_tab_id.is_some()
            && self.with_tab(|t| t.main_frame_id == UNRESOLVED_MAIN_FRAME) == Some(true);
        if !unresolved {
            return Ok(());
        }
        let tree = self.cdp("Page.getFrameTree", json!({})).await?;
        if let Some(id) = tree.pointer("/frameTree/frame/id").and_then(Value::as_str) {
            self.with_tab(|t| {
                if t.main_frame_id == UNRESOLVED_MAIN_FRAME {
                    t.main_frame_id = id.to_owned();
                }
            });
        }
        Ok(())
    }

    /// The isolated-world execution context of the current main-frame document (created once per
    /// document; same world name reuses the world, so per-document element ids stay stable), or of
    /// the child frame this handle is scoped to.
    pub(crate) async fn world(&self) -> Result<i64, OpError> {
        if let Some(scope) = &self.frame {
            return self.create_world(&scope.frame_id).await;
        }
        self.resolve_main_frame().await?;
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
        let id = self.create_world(&frame_id).await?;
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
                // The document changed under us: make the world again once. A child frame's ids and
                // admission belong to the document that is gone, so an op there ends instead.
                Err(OpError::Failed) if attempt == 0 && self.frame.is_none() => {
                    self.with_tab(|t| t.world = None);
                }
                Err(error) => return Err(error),
            }
        }
        Err(OpError::Failed)
    }

    /// Waits until the main frame fired load, a dialog holds the page, or `until` passed.
    pub(crate) async fn wait_loaded_until(&self, until: Instant) -> LoadWait {
        loop {
            let Some(changed) = self.with_tab(|t| t.changed.clone()) else {
                return LoadWait::Over;
            };
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.with_tab(|t| (t.load_fired, t.dialog.is_some())) {
                Some((true, _)) => return LoadWait::Loaded,
                Some((false, true)) => return LoadWait::Dialog,
                Some((false, false)) => {}
                None => return LoadWait::Over,
            }
            if tokio::time::timeout_at(until, notified).await.is_err() {
                return LoadWait::Over;
            }
        }
    }
}
