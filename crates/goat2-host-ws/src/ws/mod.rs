//! Authenticated WebSocket subscriptions for the UI.

mod locate_thread;
pub mod peer;
mod peer_open;
pub mod phone;
mod push;
mod push_fold;
pub mod remote_panel;
mod remote_projects;
pub mod remote_settings;
mod remote_thread;
mod storage_measure;
#[cfg(any(test, feature = "test-support"))]
pub mod test_ping;
mod warm_thread;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    api::{CardUpdate, StreamingItem, ThreadLive, WsHost, is_command},
    store::{StoreError, ThreadStore},
    util,
};
use axum::{
    Router,
    extract::{
        Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    AgentCursorPhase, AgentCursorSnapshot, BotId, CardCursor, ClientFrame, Epoch, HostFrame,
    ItemId, LogLine, MachineRef, ResetReason, ThreadCursor, ThreadId, TurnItem, limits,
};
use goat2_mesh::{
    cards::CardChange,
    remote::{RemoteCards, RemoteEvent},
};
use serde::Deserialize;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
};

// The send buffer bound lives in goat2-host-kit (PART_HOT Wave 2 W2-boot) beside bind_exclusive.
pub use goat2_host_kit::net::{WS_SEND_BUFFER_BYTES, bound_send_buffer};

/// A loopback listener from the production bind path ([crate::server::bind_exclusive]), so the
/// ws tests fail if that path stops bounding the send buffer. The port guard lives as long as
/// the test process.
#[cfg(any(test, feature = "test-support"))]
pub fn test_listener() -> tokio::net::TcpListener {
    let (listener, guard) = crate::server::bind_exclusive(0).unwrap();
    std::mem::forget(guard);
    listener
}

#[derive(Clone, Copy)]
pub struct WsOptions {
    pub ping_interval: Duration,
    /// Bytes a connection may have queued for the client; past it, subscription frames are
    /// dropped and the subscription answers its client's cursor again once the client has caught
    /// up (PRD perf.md #14 invariant 6: a resume, a reset only when the store answers one).
    pub queue_cap_bytes: usize,
    /// Text deltas are coalesced per item for this long, or up to `coalesce_bytes`.
    pub coalesce: Duration,
    pub coalesce_bytes: usize,
    /// How long the first cards_caught_up of a cursorless includeRemote subscription may wait for remote machines
    /// ([FIRST_REMOTE_CAUGHT_UP_WAIT]; tests set their own so a loaded machine cannot race it).
    pub first_remote_wait: Duration,
    /// Serve the push budget (capability [goat2_contracts::PUSH_CAPABILITY]: `set_push`,
    /// `set_cards_open`, `subscribe_cards.options`). On by default since the phone consumes it
    /// (goat2_perf_mobile_fleet); `GOAT2_PUSH=0` turns it off ([push_from_env]). Clients that send none
    /// of those frames get the same frames either way.
    pub push: bool,
}
impl Default for WsOptions {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(limits::PING_INTERVAL_SECS),
            queue_cap_bytes: 8 * 1024 * 1024,
            coalesce: Duration::from_millis(25),
            coalesce_bytes: 4096,
            first_remote_wait: FIRST_REMOTE_CAUGHT_UP_WAIT,
            push: push_from_env(std::env::var("GOAT2_PUSH").ok().as_deref()),
        }
    }
}
/// `GOAT2_PUSH`: push/1 is served unless the variable says `0`, `false` or `off` (the opt-out).
pub fn push_from_env(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
}

#[derive(Clone)]
struct App {
    host: Arc<dyn WsHost>,
    options: WsOptions,
    locate_cache: Arc<locate_thread::Cache>,
    locate_slots: Arc<tokio::sync::Semaphore>,
    /// Each inbox snapshot's wire form, shared by every connection's subscriptions.
    inbox_wires: Arc<InboxWires>,
    /// Single-use short-TTL ticket store for browser WebSocket upgrades (`?ticket=`).
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    /// Tests only ([WriterPause]); None in a served router.
    pause: Option<Arc<WriterPause>>,
}

/// Tests: holds the socket writer of every connection of one router (frames stay queued) until
/// resumed, and reads how many bytes its connections have queued, so a test can have a
/// subscription queue frames and replace it before any of them is written.
#[derive(Default)]
pub(crate) struct WriterPause {
    held: tokio::sync::watch::Sender<bool>,
    queued: std::sync::Mutex<Vec<Arc<AtomicU64>>>,
    /// Frames held on the terminal and workspace channels, as a held writer last counted them.
    side: AtomicUsize,
}
impl WriterPause {
    fn held(&self) -> bool {
        *self.held.borrow()
    }
    /// Resumed, or a moment passed (a held writer counts its side channels each time).
    async fn resumed_or_tick(&self) {
        let mut held = self.held.subscribe();
        tokio::select! {
            _ = held.wait_for(|held| !held) => {}
            () = tokio::time::sleep(Duration::from_millis(2)) => {}
        }
    }
    fn note_side(&self, frames: usize) {
        self.side.store(frames, Ordering::SeqCst);
    }
    /// Frames held on one connection's terminal and workspace channels.
    #[cfg(test)]
    fn side(&self) -> usize {
        self.side.load(Ordering::SeqCst)
    }
    #[cfg(test)]
    fn hold(&self, held: bool) {
        self.held.send_replace(held);
    }
    /// Bytes ever queued on this router's connections.
    #[cfg(test)]
    fn queued(&self) -> u64 {
        let queued = self.queued.lock().unwrap_or_else(|p| p.into_inner());
        queued.iter().map(|q| q.load(Ordering::SeqCst)).sum()
    }
}

/// One subscription of a connection. Dropping it (a subscribe with the same subId replaces it,
/// an unsubscribe, the connection's end) retires its frames ([Outgoing::live]) and then aborts
/// its task: a frame it had queued and one its task queues before it stops are never written,
/// so the next subscription under that subId starts clean.
type PreviewSubCounts =
    Arc<std::sync::Mutex<HashMap<(ThreadId, goat2_contracts::PreviewFrameSurface), usize>>>;

struct PreviewSubGuard {
    counts: PreviewSubCounts,
    queue: Arc<LiveViewControlQueue>,
    thread_id: ThreadId,
    surface: goat2_contracts::PreviewFrameSurface,
}

impl Drop for PreviewSubGuard {
    fn drop(&mut self) {
        let remaining = {
            let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
            match counts.get_mut(&(self.thread_id.clone(), self.surface)) {
                Some(n) if *n > 1 => {
                    *n -= 1;
                    *n
                }
                Some(_) => {
                    counts.remove(&(self.thread_id.clone(), self.surface));
                    0
                }
                None => 0,
            }
        };
        if remaining == 0 {
            self.queue
                .release_thread_now(&self.thread_id, self.surface, None);
        }
    }
}

struct Sub {
    handle: JoinHandle<()>,
    resync: Option<mpsc::UnboundedSender<ItemId>>,
    live: Option<Arc<AtomicBool>>,
    /// A thread subscription's hold on its thread as the connection's focus ([push::PushPolicy]).
    _focus: Option<push::FocusGuard>,
    /// A preview subscription's hold on `(thread_id, surface)` so `Unsubscribe`, `sub_id`
    /// replacement, or disconnect synchronously releases any active live-view takeover lease.
    _preview_guard: Option<PreviewSubGuard>,
    /// A push/1 cards subscription's `set_cards_open` input.
    cards_open: Option<mpsc::UnboundedSender<Vec<goat2_contracts::CardKey>>>,
}
impl Sub {
    fn new(
        handle: JoinHandle<()>,
        resync: Option<mpsc::UnboundedSender<ItemId>>,
        live: Option<Arc<AtomicBool>>,
    ) -> Self {
        Self {
            handle,
            resync,
            live,
            _focus: None,
            _preview_guard: None,
            cards_open: None,
        }
    }
    fn with_focus(mut self, focus: push::FocusGuard) -> Self {
        self._focus = Some(focus);
        self
    }
    fn with_preview_guard(mut self, guard: PreviewSubGuard) -> Self {
        self._preview_guard = Some(guard);
        self
    }
}
impl Drop for Sub {
    fn drop(&mut self) {
        if let Some(live) = &self.live {
            live.store(false, Ordering::SeqCst);
        }
        self.handle.abort();
    }
}
#[derive(Deserialize)]
struct Auth {
    token: Option<String>,
    ticket: Option<String>,
}

pub fn router(host: Arc<dyn WsHost>) -> Router {
    router_with(host, WsOptions::default())
}
pub fn router_with(host: Arc<dyn WsHost>, options: WsOptions) -> Router {
    router_inner(host, options, None, None)
}
pub fn router_with_tickets(
    host: Arc<dyn WsHost>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
) -> Router {
    router_inner(host, WsOptions::default(), Some(tickets), None)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticsQuery {
    #[serde(default)]
    include_logs: Option<bool>,
    #[serde(default)]
    log_limit: Option<usize>,
    #[serde(default)]
    min_log_level: Option<crate::diagnostics::HostLogLevel>,
    #[serde(default)]
    log_category: Option<String>,
    #[serde(default)]
    rescan_strays: Option<bool>,
    #[serde(default)]
    rescan_storage: Option<bool>,
}

/// [router_with] with a test's [WriterPause].
#[cfg(test)]
fn router_paused(
    host: Arc<dyn WsHost>,
    options: WsOptions,
    pause: Option<Arc<WriterPause>>,
) -> Router {
    router_inner(host, options, None, pause)
}
fn router_inner(
    host: Arc<dyn WsHost>,
    options: WsOptions,
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    pause: Option<Arc<WriterPause>>,
) -> Router {
    Router::new()
        .route("/ws", get(upgrade))
        .route("/diagnostics", get(get_diagnostics))
        .with_state(App {
            host,
            options,
            inbox_wires: Arc::default(),
            locate_cache: Arc::default(),
            locate_slots: Arc::new(tokio::sync::Semaphore::new(8)),
            ws_tickets,
            pause,
        })
}

async fn get_diagnostics(
    State(app): State<App>,
    Query(query): Query<DiagnosticsQuery>,
    headers: HeaderMap,
) -> Response {
    let header = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let expected = app.host.ui_token();
    if !header.is_some_and(|s| util::token_eq(s, &expected)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let opts = crate::diagnostics::HostDiagnosticsOptions {
        include_logs: query.include_logs.unwrap_or(true),
        log_limit: query
            .log_limit
            .unwrap_or(100)
            .clamp(1, crate::diagnostics::DEFAULT_RING_CAPACITY),
        min_log_level: query.min_log_level,
        log_category: query.log_category,
        rescan_strays: query.rescan_strays.unwrap_or(false),
        rescan_storage: query.rescan_storage.unwrap_or(false),
    };
    match app.host.diagnostics_snapshot(opts).await {
        Some(snapshot) => axum::Json(snapshot).into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
fn phone_app(host: Arc<dyn WsHost>, options: WsOptions, inbox_wires: Arc<InboxWires>) -> App {
    App {
        host,
        options,
        inbox_wires,
        locate_cache: Arc::default(),
        locate_slots: Arc::new(tokio::sync::Semaphore::new(8)),
        ws_tickets: None,
        pause: None,
    }
}

async fn upgrade(
    State(app): State<App>,
    Query(auth): Query<Auth>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Some(raw_ticket) = auth.ticket.as_deref() {
        let Some(store) = &app.ws_tickets else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        let origin = headers
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        let Ok(principal) = store.consume_for_origin(raw_ticket, origin) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if principal.scope != "ws" {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    } else {
        let header = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "));
        let expected = app.host.ui_token();
        if !header.is_some_and(|s| util::token_eq(s, &expected))
            && !auth
                .token
                .as_deref()
                .is_some_and(|s| util::token_eq(s, &expected))
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| Box::pin(connection(socket, app, None)))
}
/// A connection's outgoing queue, counted in bytes. The connection's own sender (command
/// results, errors, pings) never drops a frame; a subscription's sender ([Tx::for_subscription])
/// drops its frames once the queue is over the cap and remembers it, so the subscription can
/// resume from its client's cursor when the client has caught up.
/// Not a frame: put on a connection's queue after the first cards frames, it tells the socket
/// writer to call [WsHost::cards_caught_up] once every frame before it was written (a failed
/// write ends the connection first, so it never fires for frames that did not go out). Frames
/// are JSON objects, so this text never collides with one.
const AFTER_CARDS_SENT: &str = "\u{0}goat2:after-cards-caught-up";

/// One frame on a connection's outgoing queue, with the subscription that queued it.
// `Tagged` lives in goat2-host-ports (PART_HOT Wave 2 W2-ports): the terminal and forge WebSocket handlers
// moved there send it.
pub(crate) use goat2_host_ports::ws::Tagged;

/// The subscription that sent a frame has been replaced or unsubscribed.
pub(crate) fn retired(live: &Option<Arc<AtomicBool>>) -> bool {
    live.as_ref()
        .is_some_and(|live| !live.load(Ordering::SeqCst))
}

#[derive(Debug)]
pub(crate) struct Outgoing {
    body: Body,
    /// The queuing subscription is still the one its subId names ([Sub]): cleared when it is
    /// replaced or unsubscribed, after which the socket writer skips this frame, so nothing an
    /// ended subscription had queued goes out under a reused subId. None: not a subscription's.
    live: Option<Arc<AtomicBool>>,
}
/// A frame's text. An `inbox` frame keeps the `items` JSON it shares with every other
/// subscription of the same snapshot ([InboxWire]) and becomes one text only when the socket
/// writer sends it, so a queued snapshot costs each subscription its own ids and part fields,
/// never another copy of the list.
#[derive(Debug)]
enum Body {
    Text(String),
    Inbox {
        /// The frame up to and including `"items":`.
        head: String,
        items: Arc<str>,
        /// The rest of the frame after the `items` array.
        tail: String,
    },
    /// A desktop relay request (P3-S): written only if its gate admits it right before the
    /// write (still pending on this attachment, deadline not passed, tab not known stale), which
    /// stamps its budgetMs; the write itself is bounded by the request's deadline. Otherwise
    /// dropped unsent.
    Relay {
        frame: Box<HostFrame>,
        /// Its serialized size when queued (queue accounting).
        len: usize,
        gate: crate::screen::relay::WriteGate,
    },
    /// Bounded 1-slot latest-only live desktop preview frame (N8): newer frames overwrite
    /// older unwritten JPEGs in place, and any JPEG whose control-state generation changed
    /// (Pause, Private, Stop, Revoke, mode narrowing) is dropped unsent right before socket write.
    PreviewFrame {
        slot: Arc<PreviewFrameSlot>,
    },
}

struct PreviewFrameSlot {
    state_signal: Arc<crate::cua::live_frames::LiveStateSignal>,
    private_frame: HostFrame,
    state: std::sync::Mutex<PreviewFrameSlotState>,
}

#[derive(Default)]
struct PreviewFrameSlotState {
    pending: Option<(HostFrame, u64)>,
    enqueued: bool,
    /// True once a `Private` wipe obligation entered this slot (either via `Private` itself or
    /// carried from `ViewerQueue` alongside a replacement `Frame`) until either `Private` or a
    /// fresh admissible `Frame` is actually written to the socket (`confirm_written`).
    undelivered_private: bool,
    private_epoch: u64,
}

struct PreviewWriteCommit {
    slot: Arc<PreviewFrameSlot>,
    private_epoch: u64,
}

impl PreviewWriteCommit {
    fn confirm(self) {
        let mut st = self.slot.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.private_epoch == self.private_epoch {
            st.undelivered_private = false;
        }
    }
}

impl std::fmt::Debug for PreviewFrameSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewFrameSlot").finish_non_exhaustive()
    }
}

/// Starts a live preview frame subscription of this host's own computer-use window for
/// `thread_id` on `tx` (a person's UI socket here, or a peer's `/mesh/panel_stream` for a person on
/// another machine): latest-only slot, JPEGs dropped or cancelled when the control-state generation
/// changes (Pause, Private, Stop, Revoke). Answers bad_frame or Unsupported itself; Some only when
/// a subscription runs.
#[allow(clippy::too_many_arguments)]
fn subscribe_preview_frames(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: String,
    thread_id: ThreadId,
    surface: Option<goat2_contracts::PreviewFrameSurface>,
    tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    bundle_id: Option<String>,
    target: Option<String>,
    max_width: Option<u32>,
    frame_interval_ms: Option<u32>,
) -> Option<Sub> {
    if max_width == Some(0) || frame_interval_ms == Some(0) {
        error(
            tx,
            Some(sub_id),
            None,
            "bad_frame",
            "maxWidth and frameIntervalMs must be positive",
        );
        return None;
    }
    match surface.unwrap_or_default() {
        goat2_contracts::PreviewFrameSurface::Browser => {
            let Some(hub) = host.browser_preview_frames() else {
                send(
                    tx,
                    HostFrame::PreviewFrame {
                        sub_id,
                        thread_id,
                        event: goat2_contracts::PreviewFrameEvent::Unavailable {
                            reason: goat2_contracts::PreviewFrameNoPicture::Unsupported,
                        },
                    },
                );
                return None;
            };
            let watch = crate::screen::live_frames::BrowserPreviewWatch {
                thread_id: thread_id.clone(),
                tab_id: tab_id.map(|id| id.as_str().to_owned()),
                ask: crate::screen::live_frames::BrowserViewerAsk::clamped(
                    max_width,
                    frame_interval_ms,
                ),
            };
            let mut rx = hub.subscribe(watch);
            let slot = PreviewFrameSlot::new(rx.state_signal(), sub_id.clone(), thread_id.clone());
            let tx = tx.tagged();
            let live = tx.live.clone();
            let handle = tokio::spawn(async move {
                while let Some((event, gate_gen, carry_private)) = rx.next_stamped().await {
                    let frame = HostFrame::PreviewFrame {
                        sub_id: sub_id.clone(),
                        thread_id: thread_id.clone(),
                        event,
                    };
                    if slot.put(frame, gate_gen, carry_private) {
                        enqueue(
                            &tx,
                            Outgoing {
                                body: Body::PreviewFrame { slot: slot.clone() },
                                live: None,
                            },
                        );
                    }
                }
            });
            Some(Sub::new(handle, None, live))
        }
        goat2_contracts::PreviewFrameSurface::Desktop => {
            let Some(hub) = host.preview_frames() else {
                send(
                    tx,
                    HostFrame::PreviewFrame {
                        sub_id,
                        thread_id,
                        event: goat2_contracts::PreviewFrameEvent::Unavailable {
                            reason: goat2_contracts::PreviewFrameNoPicture::Unsupported,
                        },
                    },
                );
                return None;
            };
            let watch = crate::cua::live_frames::PreviewFrameWatch {
                thread_id: thread_id.clone(),
                bundle_id,
                target,
                ask: crate::cua::live_frames::ViewerAsk::clamped(max_width, frame_interval_ms),
            };
            let mut rx = hub.subscribe(watch);
            let slot = PreviewFrameSlot::new(rx.state_signal(), sub_id.clone(), thread_id.clone());
            let tx = tx.tagged();
            let live = tx.live.clone();
            let handle = tokio::spawn(async move {
                while let Some((event, gate_gen, carry_private)) = rx.next_stamped().await {
                    let frame = HostFrame::PreviewFrame {
                        sub_id: sub_id.clone(),
                        thread_id: thread_id.clone(),
                        event,
                    };
                    if slot.put(frame, gate_gen, carry_private) {
                        enqueue(
                            &tx,
                            Outgoing {
                                body: Body::PreviewFrame { slot: slot.clone() },
                                live: None,
                            },
                        );
                    }
                }
            });
            Some(Sub::new(handle, None, live))
        }
    }
}

fn live_view_control_err(code: &str, message: impl Into<String>) -> goat2_contracts::CommandError {
    let surface_code = match code {
        "invalid_request" => goat2_contracts::AgentSurfaceErrorCode::InvalidRequest,
        "not_allowed" => goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
        "not_in_control" => goat2_contracts::AgentSurfaceErrorCode::Conflict,
        _ => goat2_contracts::AgentSurfaceErrorCode::Unavailable,
    };
    goat2_contracts::CommandError {
        code: surface_code,
        reason: code.to_owned(),
        message: message.into(),
        retryable: false,
        details: None,
    }
}

const LIVE_VIEW_CONTROL_QUEUE_CAP: usize = 64;

enum LiveViewControlOp {
    Take {
        req_id: String,
        alive: goat2_host_screen::screen::live_control::ControlAlive,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    },
    Release {
        req_id: String,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    },
    Input {
        req_id: String,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
        event: goat2_contracts::LiveViewInputEvent,
    },
}

type LiveViewThreadAliveMap =
    HashMap<(ThreadId, goat2_contracts::PreviewFrameSurface), Arc<AtomicBool>>;

/// Bounded per-connection FIFO worker for live-view takeover/release/input frames.
/// Preserves exact wire order (Mouse Down -> Up, Key Down -> Up, Take -> Input -> Release),
/// prevents unbounded task spawning on high-frequency pointer bursts, and guarantees that
/// `Unsubscribe`, `sub_id` replacement, and explicit "Give back" releases NEVER fail or drop
/// when the 64-slot input queue is full (Rules 4 & 5).
struct LiveViewControlQueue {
    host: Arc<dyn WsHost>,
    tx: Tx,
    conn_id: u64,
    op_tx: mpsc::Sender<LiveViewControlOp>,
    thread_alive: std::sync::Mutex<LiveViewThreadAliveMap>,
}

impl Drop for LiveViewControlQueue {
    fn drop(&mut self) {
        self.revoke_all_thread_tokens();
    }
}

impl LiveViewControlQueue {
    fn spawn(host: Arc<dyn WsHost>, tx: Tx, conn_id: u64) -> Self {
        let (op_tx, mut op_rx) = mpsc::channel::<LiveViewControlOp>(LIVE_VIEW_CONTROL_QUEUE_CAP);
        let worker_host = host.clone();
        let worker_tx = tx.clone();
        tokio::spawn(async move {
            while let Some(op) = op_rx.recv().await {
                match op {
                    LiveViewControlOp::Take {
                        req_id,
                        alive,
                        thread_id,
                        surface,
                        tab_id,
                    } => {
                        let reply = match surface {
                            goat2_contracts::PreviewFrameSurface::Browser => {
                                match worker_host.browser_preview_frames() {
                                    Some(hub) => {
                                        let revoke_tx = worker_tx.clone();
                                        let on_revoked = Arc::new(move |control| {
                                            send(
                                                &revoke_tx,
                                                HostFrame::LiveViewControlChanged { control },
                                            );
                                        });
                                        match hub
                                            .take_control(
                                                conn_id,
                                                alive,
                                                &thread_id,
                                                tab_id.as_ref().map(|t| t.as_str()),
                                                Some(on_revoked),
                                            )
                                            .await
                                        {
                                            Ok(control) => HostFrame::command_ok(
                                                req_id,
                                                goat2_contracts::CommandValue {
                                                    live_view_control: Some(Box::new(control)),
                                                    ..goat2_contracts::CommandValue::default()
                                                },
                                            ),
                                            Err(err) => HostFrame::command_err(
                                                req_id,
                                                live_view_control_err(err.code, err.message),
                                            ),
                                        }
                                    }
                                    None => HostFrame::command_err(
                                        req_id,
                                        live_view_control_err(
                                            "not_available",
                                            "Browser live view is not available on this host.",
                                        ),
                                    ),
                                }
                            }
                            goat2_contracts::PreviewFrameSurface::Desktop => {
                                match worker_host.preview_frames() {
                                    Some(hub) => {
                                        let revoke_tx = worker_tx.clone();
                                        let on_revoked = Arc::new(move |control| {
                                            send(
                                                &revoke_tx,
                                                HostFrame::LiveViewControlChanged { control },
                                            );
                                        });
                                        match hub
                                            .take_control(conn_id, alive, &thread_id, on_revoked)
                                            .await
                                        {
                                            Ok(control) => HostFrame::command_ok(
                                                req_id,
                                                goat2_contracts::CommandValue {
                                                    live_view_control: Some(Box::new(control)),
                                                    ..goat2_contracts::CommandValue::default()
                                                },
                                            ),
                                            Err(err) => HostFrame::command_err(
                                                req_id,
                                                live_view_control_err(err.code, err.message),
                                            ),
                                        }
                                    }
                                    None => HostFrame::command_err(
                                        req_id,
                                        live_view_control_err(
                                            "not_available",
                                            "Desktop computer-use live view is not available on this host.",
                                        ),
                                    ),
                                }
                            }
                        };
                        send(&worker_tx, reply);
                    }
                    LiveViewControlOp::Release {
                        req_id,
                        thread_id,
                        surface,
                        tab_id,
                    } => {
                        let control_result = match surface {
                            goat2_contracts::PreviewFrameSurface::Browser => {
                                match worker_host.browser_preview_frames() {
                                    Some(hub) => {
                                        hub.release_control(
                                            conn_id,
                                            &thread_id,
                                            tab_id.as_ref().map(|t| t.as_str()),
                                        )
                                        .await
                                    }
                                    None => Ok(goat2_contracts::LiveViewControlState {
                                        thread_id,
                                        surface,
                                        tab_id,
                                        controller: goat2_contracts::LiveViewController::None,
                                        can_operate: false,
                                        generation: 0,
                                        viewport_width: None,
                                        viewport_height: None,
                                    }),
                                }
                            }
                            goat2_contracts::PreviewFrameSurface::Desktop => {
                                match worker_host.preview_frames() {
                                    Some(hub) => hub.release_control(conn_id, &thread_id).await,
                                    None => Ok(goat2_contracts::LiveViewControlState {
                                        thread_id,
                                        surface,
                                        tab_id,
                                        controller: goat2_contracts::LiveViewController::None,
                                        can_operate: false,
                                        generation: 0,
                                        viewport_width: None,
                                        viewport_height: None,
                                    }),
                                }
                            }
                        };
                        let reply = match control_result {
                            Ok(control) => HostFrame::command_ok(
                                req_id,
                                goat2_contracts::CommandValue {
                                    live_view_control: Some(Box::new(control)),
                                    ..goat2_contracts::CommandValue::default()
                                },
                            ),
                            Err(err) => HostFrame::command_err(
                                req_id,
                                live_view_control_err(err.code, err.message),
                            ),
                        };
                        send(&worker_tx, reply);
                    }
                    LiveViewControlOp::Input {
                        req_id,
                        thread_id,
                        surface,
                        tab_id,
                        event,
                    } => {
                        let reply = match surface {
                            goat2_contracts::PreviewFrameSurface::Browser => {
                                match worker_host.browser_preview_frames() {
                                    Some(hub) => match hub
                                        .send_input(
                                            conn_id,
                                            &thread_id,
                                            tab_id.as_ref().map(|t| t.as_str()),
                                            event,
                                        )
                                        .await
                                    {
                                        Ok(ack) => HostFrame::command_ok(
                                            req_id,
                                            goat2_contracts::CommandValue {
                                                live_view_input: Some(Box::new(ack)),
                                                ..goat2_contracts::CommandValue::default()
                                            },
                                        ),
                                        Err(err) => HostFrame::command_err(
                                            req_id,
                                            live_view_control_err(err.code, err.message),
                                        ),
                                    },
                                    None => HostFrame::command_err(
                                        req_id,
                                        live_view_control_err(
                                            "not_available",
                                            "Browser live view is not available on this host.",
                                        ),
                                    ),
                                }
                            }
                            goat2_contracts::PreviewFrameSurface::Desktop => {
                                match worker_host.preview_frames() {
                                    Some(hub) => {
                                        match hub.send_input(conn_id, &thread_id, event).await {
                                            Ok(ack) => HostFrame::command_ok(
                                                req_id,
                                                goat2_contracts::CommandValue {
                                                    live_view_input: Some(Box::new(ack)),
                                                    ..goat2_contracts::CommandValue::default()
                                                },
                                            ),
                                            Err(err) => HostFrame::command_err(
                                                req_id,
                                                live_view_control_err(err.code, err.message),
                                            ),
                                        }
                                    }
                                    None => HostFrame::command_err(
                                        req_id,
                                        live_view_control_err(
                                            "not_available",
                                            "Desktop computer-use live view is not available on this host.",
                                        ),
                                    ),
                                }
                            }
                        };
                        send(&worker_tx, reply);
                    }
                }
            }
        });
        Self {
            host,
            tx,
            conn_id,
            op_tx,
            thread_alive: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn thread_token(
        &self,
        thread_id: &ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
    ) -> Arc<AtomicBool> {
        let mut map = self.thread_alive.lock().unwrap_or_else(|e| e.into_inner());
        map.entry((thread_id.clone(), surface))
            .or_insert_with(|| Arc::new(AtomicBool::new(true)))
            .clone()
    }

    pub(super) fn revoke_all_thread_tokens(&self) {
        let mut map = self.thread_alive.lock().unwrap_or_else(|e| e.into_inner());
        for (_, flag) in map.drain() {
            flag.store(false, Ordering::SeqCst);
        }
    }

    /// Synchronously cancels any queued or in-flight takeover and releases every active lease held
    /// by this connection on `(thread_id, surface)` (never subject to the 64-slot queue cap).
    pub(super) fn release_thread_now(
        &self,
        thread_id: &ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    ) -> goat2_contracts::LiveViewControlState {
        if let Some(flag) = self
            .thread_alive
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(thread_id.clone(), surface))
        {
            flag.store(false, Ordering::SeqCst);
        }
        match surface {
            goat2_contracts::PreviewFrameSurface::Browser => {
                match self.host.browser_preview_frames() {
                    Some(hub) => hub.release_thread_for_connection(
                        self.conn_id,
                        thread_id,
                        tab_id.as_ref().map(|t| t.as_str()),
                    ),
                    None => goat2_contracts::LiveViewControlState {
                        thread_id: thread_id.clone(),
                        surface,
                        tab_id,
                        controller: goat2_contracts::LiveViewController::None,
                        can_operate: false,
                        generation: 0,
                        viewport_width: None,
                        viewport_height: None,
                    },
                }
            }
            goat2_contracts::PreviewFrameSurface::Desktop => match self.host.preview_frames() {
                Some(hub) => hub.release_thread_for_connection(self.conn_id, thread_id),
                None => goat2_contracts::LiveViewControlState {
                    thread_id: thread_id.clone(),
                    surface,
                    tab_id,
                    controller: goat2_contracts::LiveViewController::None,
                    can_operate: false,
                    generation: 0,
                    viewport_width: None,
                    viewport_height: None,
                },
            },
        }
    }

    pub(super) fn enqueue_take(
        &self,
        req_id: String,
        conn_alive: Arc<AtomicBool>,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    ) {
        let alive = goat2_host_screen::screen::live_control::ControlAlive::with_thread(
            conn_alive,
            self.thread_token(&thread_id, surface),
        );
        if let Err(err) = self.op_tx.try_send(LiveViewControlOp::Take {
            req_id: req_id.clone(),
            alive,
            thread_id,
            surface,
            tab_id,
        }) {
            let msg = match err {
                mpsc::error::TrySendError::Full(_) => "Live-view input queue is full; slow down.",
                mpsc::error::TrySendError::Closed(_) => "Live-view control session closed.",
            };
            send(
                &self.tx,
                HostFrame::command_err(req_id, live_view_control_err("overloaded", msg)),
            );
        }
    }

    pub(super) fn enqueue_release(
        &self,
        req_id: String,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    ) {
        if let Err(err) = self.op_tx.try_send(LiveViewControlOp::Release {
            req_id,
            thread_id,
            surface,
            tab_id,
        }) {
            // Queue is full or closed: NEVER drop or reject an explicit "Give back" release
            // (Rule 4). Synchronously drop the lease, cancel queued takes, and reply ok.
            let op = match err {
                mpsc::error::TrySendError::Full(op) | mpsc::error::TrySendError::Closed(op) => op,
            };
            if let LiveViewControlOp::Release {
                req_id,
                thread_id,
                surface,
                tab_id,
            } = op
            {
                let control = self.release_thread_now(&thread_id, surface, tab_id);
                send(
                    &self.tx,
                    HostFrame::command_ok(
                        req_id,
                        goat2_contracts::CommandValue {
                            live_view_control: Some(Box::new(control)),
                            ..goat2_contracts::CommandValue::default()
                        },
                    ),
                );
            }
        }
    }

    pub(super) fn enqueue_input(
        &self,
        req_id: String,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
        event: goat2_contracts::LiveViewInputEvent,
    ) {
        if let Err(err) = self.op_tx.try_send(LiveViewControlOp::Input {
            req_id: req_id.clone(),
            thread_id,
            surface,
            tab_id,
            event,
        }) {
            let msg = match err {
                mpsc::error::TrySendError::Full(_) => "Live-view input queue is full; slow down.",
                mpsc::error::TrySendError::Closed(_) => "Live-view control session closed.",
            };
            send(
                &self.tx,
                HostFrame::command_err(req_id, live_view_control_err("overloaded", msg)),
            );
        }
    }
}

/// The person's side of a remote thread's live preview (H6): the owner gates and captures; this
/// host keeps its own latest-only slot whose gate closes on every refusal the owner sends, so a
/// JPEG still queued or mid-write here when the owner pauses, goes private or stops is dropped
/// or cancelled exactly as a local one would be.
struct PreviewRelay {
    signal: Arc<crate::cua::live_frames::LiveStateSignal>,
    slot: Arc<PreviewFrameSlot>,
}

impl PreviewRelay {
    fn new(sub_id: String, thread_id: ThreadId) -> Self {
        let signal = crate::cua::live_frames::LiveStateSignal::new();
        let slot = PreviewFrameSlot::new(signal.clone(), sub_id, thread_id);
        Self { signal, slot }
    }

    /// The stream to the thread's machine is gone (or silent): wipe whatever picture is shown or
    /// pending here, cancelling one mid-write.
    fn fail_closed(&self, tx: &Tx) {
        self.put(tx, self.slot.private_frame.clone());
    }

    fn put(&self, tx: &Tx, frame: HostFrame) {
        if PreviewFrameSlot::is_refusal(&frame) {
            self.signal.bump();
        }
        // Never the dropping queue: the slot has one wakeup at most, and losing it would lose the
        // wipe that follows (put leaves the slot marked enqueued).
        if self.slot.put(frame, self.signal.generation(), false) {
            enqueue(
                &tx.unbounded(),
                Outgoing {
                    body: Body::PreviewFrame {
                        slot: self.slot.clone(),
                    },
                    live: None,
                },
            );
        }
    }
}

enum WriteCancel {
    Relay(tokio::time::Instant),
    PreviewGate(Arc<crate::cua::live_frames::LiveStateSignal>, u64),
}

/// Resolves once the preview control-state generation moves past `expected_gen`.
async fn preview_gate_closed(signal: &crate::cua::live_frames::LiveStateSignal, expected_gen: u64) {
    loop {
        let notified = signal.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if signal.generation() != expected_gen {
            return;
        }
        notified.await;
    }
}

async fn write_frame_with_cancel<S, E>(
    sink: &mut S,
    text: String,
    cancel: Option<WriteCancel>,
) -> Result<(), ()>
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    match cancel {
        // Expiry wins every poll (biased): a write that becomes ready after the
        // deadline is abandoned with the connection, never completed late.
        Some(WriteCancel::Relay(deadline)) => tokio::select! { biased;
            _ = tokio::time::sleep_until(deadline) => Err(()),
            sent = sink.send(Message::Text(text.into())) => sent.map_err(|_| ()),
        },
        // Gate revocation wins every poll (biased): a backpressured JPEG write whose control-state
        // generation bumps mid-send is abandoned immediately rather than finishing after Stop,
        // Pause, Private, or Revoke.
        Some(WriteCancel::PreviewGate(signal, expected_gen)) => tokio::select! { biased;
            () = preview_gate_closed(&signal, expected_gen) => Err(()),
            sent = sink.send(Message::Text(text.into())) => sent.map_err(|_| ()),
        },
        None => sink.send(Message::Text(text.into())).await.map_err(|_| ()),
    }
}

impl PreviewFrameSlot {
    fn new(
        state_signal: Arc<crate::cua::live_frames::LiveStateSignal>,
        sub_id: String,
        thread_id: ThreadId,
    ) -> Arc<Self> {
        Arc::new(Self {
            state_signal,
            private_frame: HostFrame::PreviewFrame {
                sub_id,
                thread_id,
                event: goat2_contracts::PreviewFrameEvent::Unavailable {
                    reason: goat2_contracts::PreviewFrameNoPicture::Private,
                },
            },
            state: std::sync::Mutex::new(PreviewFrameSlotState::default()),
        })
    }

    fn is_private_refusal(frame: &HostFrame) -> bool {
        matches!(
            frame,
            HostFrame::PreviewFrame {
                event: goat2_contracts::PreviewFrameEvent::Unavailable {
                    reason: goat2_contracts::PreviewFrameNoPicture::Private,
                },
                ..
            }
        )
    }

    fn is_refusal(frame: &HostFrame) -> bool {
        matches!(
            frame,
            HostFrame::PreviewFrame {
                event: goat2_contracts::PreviewFrameEvent::Unavailable { .. },
                ..
            }
        )
    }

    fn put(&self, frame: HostFrame, gate_gen: u64, carry_private: bool) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if carry_private || Self::is_private_refusal(&frame) {
            st.undelivered_private = true;
            st.private_epoch = st.private_epoch.saturating_add(1);
        }
        // Preserve an undelivered `Private` wipe against subsequent `Paused`/`Stopped`/other
        // refusals — even if a replacement JPEG temporarily sat in `pending` before `Stop`!
        if st.undelivered_private && Self::is_refusal(&frame) {
            st.pending = Some((self.private_frame.clone(), gate_gen));
        } else {
            st.pending = Some((frame, gate_gen));
        }
        if st.enqueued {
            false
        } else {
            st.enqueued = true;
            true
        }
    }

    fn take_admitted(
        self: &Arc<Self>,
    ) -> Option<(String, Option<WriteCancel>, Option<PreviewWriteCommit>)> {
        let (frame, gate_gen, undelivered_private, private_epoch) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.enqueued = false;
            let (frame, gate_gen) = st.pending.take()?;
            (frame, gate_gen, st.undelivered_private, st.private_epoch)
        };
        let is_pixels = matches!(
            &frame,
            HostFrame::PreviewFrame {
                event: goat2_contracts::PreviewFrameEvent::Frame { .. },
                ..
            }
        );
        if is_pixels && self.state_signal.generation() != gate_gen {
            // The replacement JPEG was invalidated (Stop/Pause/Private/Revoke) before writing.
            // If a `Private` wipe obligation was still undelivered, emit `Private` immediately
            // so the card wipes its pre-private image instead of keeping it in stopped state.
            if undelivered_private {
                let text = serde_json::to_string(&self.private_frame)
                    .ok()
                    .map(within_frame_cap)?;
                return Some((
                    text,
                    None,
                    Some(PreviewWriteCommit {
                        slot: self.clone(),
                        private_epoch,
                    }),
                ));
            }
            return None;
        }
        let text = serde_json::to_string(&frame).ok().map(within_frame_cap)?;
        let cancel =
            is_pixels.then(|| WriteCancel::PreviewGate(self.state_signal.clone(), gate_gen));
        let commit =
            (undelivered_private && (is_pixels || Self::is_private_refusal(&frame))).then(|| {
                PreviewWriteCommit {
                    slot: self.clone(),
                    private_epoch,
                }
            });
        Some((text, cancel, commit))
    }
}
impl Outgoing {
    fn text(text: String) -> Self {
        Self {
            body: Body::Text(text),
            live: None,
        }
    }
    /// Bytes of the frame as it goes on the socket.
    fn len(&self) -> usize {
        match &self.body {
            Body::Text(text) => text.len(),
            Body::Inbox { head, items, tail } => head.len() + items.len() + tail.len(),
            Body::Relay { len, .. } => *len,
            Body::PreviewFrame { .. } => 0,
        }
    }
    fn is(&self, marker: &str) -> bool {
        matches!(&self.body, Body::Text(text) if text == marker)
    }
    /// Queued by a subscription that has since been replaced or unsubscribed: not to be sent.
    fn retired(&self) -> bool {
        retired(&self.live)
    }
    /// The frame's text, joined here for an `inbox` frame.
    fn into_text(self) -> String {
        match self.body {
            Body::Text(text) => text,
            Body::Relay { frame, .. } => serde_json::to_string(&frame).unwrap_or_default(),
            Body::PreviewFrame { slot } => slot
                .take_admitted()
                .map(|(text, _, _)| text)
                .unwrap_or_default(),
            Body::Inbox { head, items, tail } => {
                let mut text = String::with_capacity(head.len() + items.len() + tail.len());
                text.push_str(&head);
                text.push_str(&items);
                text.push_str(&tail);
                text
            }
        }
    }
}
#[derive(Clone)]
struct Tx {
    inner: mpsc::UnboundedSender<Outgoing>,
    queued: Arc<AtomicUsize>,
    /// Bytes ever queued and ever written to the socket on this connection.
    enqueued: Arc<AtomicU64>,
    sent: Arc<AtomicU64>,
    cap: usize,
    dropped: Option<Arc<AtomicBool>>,
    /// `enqueued` at the end of the connection's last whole burst (a reset's replay and
    /// snapshot, a full card list, a large flush). Until the client has read that far, bursts do
    /// not count against the cap: live frames get a whole cap of room on top of them. Shared by
    /// every subscription of the connection, so one subscription's unread replay never counts
    /// against another's live frames (review round 4 P2: two subscriptions reset each other).
    burst_end: Arc<AtomicU64>,
    /// This subscription is still current ([Sub]); every frame queued through this sender
    /// carries it ([Outgoing::live]). None on the connection's own sender.
    live: Option<Arc<AtomicBool>>,
}
impl Tx {
    fn new(inner: mpsc::UnboundedSender<Outgoing>, cap: usize) -> Self {
        Self {
            inner,
            queued: Arc::new(AtomicUsize::new(0)),
            enqueued: Arc::new(AtomicU64::new(0)),
            sent: Arc::new(AtomicU64::new(0)),
            cap,
            dropped: None,
            burst_end: Arc::new(AtomicU64::new(0)),
            live: None,
        }
    }
    fn for_subscription(&self) -> Self {
        Self {
            dropped: Some(Arc::new(AtomicBool::new(false))),
            ..self.tagged()
        }
    }
    /// The same queue for a new subscription whose frames are never dropped over the cap: every
    /// frame carries the subscription's own [Tx::live].
    fn tagged(&self) -> Self {
        Self {
            live: Some(Arc::new(AtomicBool::new(true))),
            ..self.clone()
        }
    }
    /// The same queue without the drop: a replay and snapshot, a cards answer and a
    /// providers list always go out whole (a replay larger than the cap would otherwise drop its
    /// own frames and recover forever). Memory: every recovery first waits until the whole queue is
    /// under half the cap ([Tx::wait_drained]) and a large flush goes out whole only then, so the
    /// queue holds at most half the cap, the bursts in flight (one per recovering subscription)
    /// and a cap of live frames; after a burst call [Tx::burst_done].
    fn unbounded(&self) -> Self {
        Self {
            dropped: None,
            ..self.clone()
        }
    }
    /// The whole burst just queued is not counted against the cap until the client has read
    /// past it.
    fn burst_done(&self) {
        self.burst_end
            .fetch_max(self.enqueued.load(Ordering::SeqCst), Ordering::SeqCst);
    }
    /// Queued bytes up to the end of the connection's last burst that the client has not read.
    fn unread_burst(&self) -> usize {
        let unread = self
            .burst_end
            .load(Ordering::SeqCst)
            .saturating_sub(self.sent.load(Ordering::SeqCst));
        usize::try_from(unread).unwrap_or(usize::MAX)
    }
    /// The queue has room for a whole burst: under half the cap, as a recovery waits for.
    fn has_burst_room(&self) -> bool {
        self.queued.load(Ordering::SeqCst) <= self.cap / 2
    }
    /// Treat this subscription as behind: it answers its client's cursor again once the client
    /// has caught up.
    fn mark_behind(&self) {
        if let Some(dropped) = &self.dropped {
            dropped.store(true, Ordering::SeqCst);
        }
    }
    /// A frame of this subscription was dropped over the cap (or the overflow trigger marked it). Every later frame
    /// on this sender is dropped too until the recovery ([Tx::wait_drained], then an answer over the unbounded
    /// sender), so a caller must not record anything as delivered (a cursor above all) for a frame sent while this
    /// is true: check it after the send.
    fn behind(&self) -> bool {
        self.dropped
            .as_ref()
            .is_some_and(|d| d.load(Ordering::SeqCst))
    }
    /// Waits until the client has read the queue down to half the cap, then sends again.
    async fn wait_drained(&self) {
        while self.queued.load(Ordering::SeqCst) > self.cap / 2 {
            if self.inner.is_closed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if let Some(dropped) = &self.dropped {
            dropped.store(false, Ordering::SeqCst);
        }
    }
}
/// Changes tab reads (vcs_diff / vcs_patch) one connection may have in flight (v1 review.ts:48 reads 4
/// patches at once); more are refused with busy.
const VCS_READS_IN_FLIGHT: usize = 4;

/// Maximum lifecycle `git_action_progress` frames emitted per `git_run_action`.
pub(crate) const MAX_GIT_ACTION_LIFECYCLE_EVENTS: usize = 256;
/// Maximum `hook_output` frames emitted per `git_run_action`.
pub(crate) const MAX_GIT_ACTION_OUTPUT_FRAMES: usize = 4_096;

/// Sends a serialized `git_action_progress` frame only when the connection queue stays under cap:
/// high-rate `hook_output` lines yield at half `tx.cap` (leaving headroom for lifecycle frames and
/// `command_result`), while lifecycle frames yield at `tx.cap`. Uses an atomic `fetch_update`
/// reservation on `tx.queued` so concurrent actions can never race past the connection byte cap.
pub(in crate::ws) fn try_send_bounded_git_progress_text(
    tx: &Tx,
    text: String,
    is_hook_output: bool,
) -> bool {
    let len = text.len();
    if tx.inner.is_closed() || len > limits::HOST_FRAME_MAX_BYTES {
        return false;
    }
    let limit = if is_hook_output { tx.cap / 2 } else { tx.cap };
    let reserved = tx
        .queued
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
            cur.checked_add(len).filter(|&next| next <= limit)
        })
        .is_ok();
    if !reserved {
        return false;
    }
    let mut out = Outgoing::text(text);
    out.live = tx.live.clone();
    if out.retired() {
        tx.queued.fetch_sub(len, Ordering::SeqCst);
        return false;
    }
    tx.enqueued.fetch_add(len as u64, Ordering::SeqCst);
    if tx.inner.send(out).is_err() {
        tx.queued.fetch_sub(len, Ordering::SeqCst);
        tx.sent.fetch_add(len as u64, Ordering::SeqCst);
        return false;
    }
    true
}

/// Builds a bounded [`crate::forge::git_actions::progress::GitActionProgressSink`] for one
/// `git_run_action` call on either the local UI WS or a peer `/mesh/panel_stream` connection.
pub(in crate::ws) fn make_bounded_git_progress_sink(
    tx: Tx,
    req_id: String,
    cwd: String,
    action: goat2_contracts::GitStackedAction,
    machine: Option<goat2_contracts::MachineRef>,
) -> crate::forge::git_actions::progress::GitActionProgressSink {
    let lifecycle_count = Arc::new(AtomicUsize::new(0));
    let output_count = Arc::new(AtomicUsize::new(0));
    Arc::new(move |event| {
        if tx.inner.is_closed() {
            return;
        }
        let is_hook_output = matches!(
            event,
            goat2_contracts::GitActionProgressEvent::HookOutput { .. }
        );
        let counter = if is_hook_output {
            &output_count
        } else {
            &lifecycle_count
        };
        let max_count = if is_hook_output {
            MAX_GIT_ACTION_OUTPUT_FRAMES
        } else {
            MAX_GIT_ACTION_LIFECYCLE_EVENTS
        };
        if counter
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                (cur < max_count).then_some(cur + 1)
            })
            .is_err()
        {
            return;
        }
        let frame = HostFrame::GitActionProgress {
            machine: machine.clone(),
            req_id: req_id.clone(),
            cwd: cwd.clone(),
            action,
            event,
        };
        let Ok(text) = serde_json::to_string(&frame) else {
            counter.fetch_sub(1, Ordering::SeqCst);
            return;
        };
        if !try_send_bounded_git_progress_text(&tx, text, is_hook_output) {
            counter.fetch_sub(1, Ordering::SeqCst);
        }
    })
}

fn send(tx: &Tx, frame: impl serde::Serialize) {
    let Ok(text) = serde_json::to_string(&frame) else {
        // Never the frame content (it can hold sign-in links): only that it was dropped.
        tracing::error!("a frame failed to serialize and was not sent");
        return;
    };
    send_text(tx, text);
}

/// A live frame larger than one flush piece (a big log line) goes out whole, like a large
/// text flush, while the queue is under half the cap; otherwise through the capped sender. So a
/// client that keeps up is not reset by one large line (perf review r5 P3).
fn send_whole_if_large(tx: &Tx, full: &Tx, frame: impl serde::Serialize) {
    let Ok(text) = serde_json::to_string(&frame) else {
        tracing::error!("a frame failed to serialize and was not sent");
        return;
    };
    if text.len() > FLUSH_PIECE_BYTES && !tx.behind() && tx.has_burst_room() {
        send_text(full, text);
        tx.burst_done();
    } else {
        send_text(tx, text);
    }
}

fn send_text(tx: &Tx, text: String) {
    // C5-28: a frame over the cap becomes its refusal before the queue sees it, so the
    // subscription queue's overflow drop below never swallows it (and the queue never holds it).
    enqueue(tx, Outgoing::text(within_frame_cap(text)));
}

/// Puts a frame within [limits::HOST_FRAME_MAX_BYTES] on the queue, or drops it on a
/// subscription's sender over the cap ([Tx::for_subscription]).
fn enqueue(tx: &Tx, mut out: Outgoing) {
    out.live = tx.live.clone();
    // A subscription already replaced or unsubscribed (its task not yet stopped) queues nothing.
    if out.retired() {
        return;
    }
    let len = out.len();
    if let Some(dropped) = &tx.dropped
        && (dropped.load(Ordering::SeqCst)
            || tx.queued.load(Ordering::SeqCst) + len > tx.cap.saturating_add(tx.unread_burst()))
    {
        dropped.store(true, Ordering::SeqCst);
        return;
    }
    tx.queued.fetch_add(len, Ordering::SeqCst);
    tx.enqueued.fetch_add(len as u64, Ordering::SeqCst);
    if tx.inner.send(out).is_err() {
        tx.queued.fetch_sub(len, Ordering::SeqCst);
        tx.sent.fetch_add(len as u64, Ordering::SeqCst);
    }
}

/// `code` of the `error` frame, and `reason` of the `command_result`, that replace a frame over
/// [limits::HOST_FRAME_MAX_BYTES] (C5-28).
const PAYLOAD_TOO_LARGE: &str = "payload_too_large";
/// Fixed text of a refused subscription or connection frame (never its size or content).
const FRAME_TOO_LARGE: &str = "this frame was larger than the host sends and was not sent";
/// Fixed text of a refused answer to a request.
const ANSWER_TOO_LARGE: &str =
    "the answer was larger than the host sends and was not sent; narrow the request";

/// The ids of an outgoing frame, read from its text only when it is over the cap: every other
/// field is skipped without being kept.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FrameIds {
    #[serde(rename = "type")]
    kind: Option<String>,
    sub_id: Option<String>,
    req_id: Option<String>,
}

/// C5-28 backstop on each frame's text where it enters a host socket's outgoing path, so every
/// producer is covered and nothing is serialized twice: [send_text], which every queued frame of
/// the UI connection and of the peer router ([peer]) goes through, before its queue's overflow
/// decision; and the UI connection's writer for the terminal and terminal/files channels, which
/// do not use that queue. A frame within [limits::HOST_FRAME_MAX_BYTES] goes on as it is; a
/// larger one is never cut and goes on as its refusal ([over_cap_refusal]). Inbox parts never
/// reach this over the cap: their producer applies the same refusal first and ends the
/// subscription (C5-28 rule 4, [inbox]).
fn within_frame_cap(text: String) -> String {
    if text.len() <= limits::HOST_FRAME_MAX_BYTES {
        return text;
    }
    let bytes = text.len();
    // A host frame is always a JSON object with string ids; anything else is refused without ids.
    let ids: FrameIds = serde_json::from_str(&text).unwrap_or_default();
    drop(text);
    let refusal = over_cap_refusal(ids.kind.as_deref(), bytes, ids.sub_id, ids.req_id);
    serde_json::to_string(&refusal).expect("a refusal frame serializes")
}

/// The frame that replaces one of `bytes` over [limits::HOST_FRAME_MAX_BYTES] (C5-28), logged at
/// warn with the frame type, its size and its ids only:
/// - `command_result`: the same `reqId` answered `resource_exhausted` / `payload_too_large`;
/// - a subscription frame: `error` `payload_too_large` for its `subId`; the subscription stays
///   open and its next frames go out;
/// - another answer to a request (`page`, `vcs_diff`, ...): `error` `payload_too_large` with its
///   `reqId`, as those requests are refused today;
/// - a frame with neither id: `error` `payload_too_large` without ids; the connection stays open.
fn over_cap_refusal(
    kind: Option<&str>,
    bytes: usize,
    sub_id: Option<String>,
    req_id: Option<String>,
) -> HostFrame {
    let frame_type = kind
        .filter(|t| {
            !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .unwrap_or("unknown");
    #[cfg(test)]
    tests::OVER_CAP_WARNINGS.with(|n| n.set(n.get() + 1));
    tracing::warn!(
        frame_type = %frame_type,
        bytes,
        cap = limits::HOST_FRAME_MAX_BYTES,
        sub_id = ?sub_id.as_deref(),
        req_id = ?req_id.as_deref(),
        "a frame over the host frame cap was not sent (C5-28)"
    );
    match (frame_type, sub_id, req_id) {
        ("command_result", _, Some(req_id)) => HostFrame::command_err(
            req_id,
            goat2_contracts::CommandError {
                code: goat2_contracts::AgentSurfaceErrorCode::ResourceExhausted,
                reason: PAYLOAD_TOO_LARGE.into(),
                message: ANSWER_TOO_LARGE.into(),
                retryable: false,
                details: None,
            },
        ),
        (_, Some(sub_id), _) => HostFrame::Error {
            sub_id: Some(sub_id),
            req_id: None,
            code: PAYLOAD_TOO_LARGE.into(),
            message: FRAME_TOO_LARGE.into(),
        },
        (_, None, Some(req_id)) => HostFrame::Error {
            sub_id: None,
            req_id: Some(req_id),
            code: PAYLOAD_TOO_LARGE.into(),
            message: ANSWER_TOO_LARGE.into(),
        },
        (_, None, None) => HostFrame::Error {
            sub_id: None,
            req_id: None,
            code: PAYLOAD_TOO_LARGE.into(),
            message: FRAME_TOO_LARGE.into(),
        },
    }
}
fn extract_client_frame_id(value: &Value, key: &str) -> Option<String> {
    let id = value.get(key)?.as_str()?;
    if id.is_empty()
        || id.encode_utf16().count() > goat2_contracts::limits::CLIENT_FRAME_ID_MAX_UTF16
    {
        return None;
    }
    Some(id.to_owned())
}

fn error(
    tx: &Tx,
    sub_id: Option<String>,
    req_id: Option<String>,
    code: &str,
    message: impl ToString,
) {
    send(
        tx,
        HostFrame::Error {
            sub_id,
            req_id,
            code: code.into(),
            message: message.to_string(),
        },
    );
}
/// The bad_frame message for a frame that failed to parse or decode. serde's own text can quote
/// the offending input (`invalid type: string "..."`), and a frame can carry secrets (credentials in
/// provider_auth_respond, message text), so the reply names only the position or the frame type.
// Only classify a path length error as a command refusal if the rest of the frame decodes. This
// preserves the normal bad_frame path for malformed requests and never includes the input in reply.
fn overlong_worktree_path(value: &Value) -> Option<String> {
    let key = match value.get("type")?.as_str()? {
        "list_worktrees" => "repo",
        "remove_worktree" => "path",
        _ => return None,
    };
    let raw = value.get(key)?.as_str()?;
    let path = goat2_contracts::ProjectText::parse(raw).ok()?;
    if path.as_str().encode_utf16().count() <= 4096 {
        return None;
    }
    let mut checked = value.clone();
    checked[key] = Value::String("/worktree".into());
    let frame: ClientFrame = serde_json::from_value(checked).ok()?;
    if !matches!(
        frame,
        ClientFrame::ListWorktrees { .. } | ClientFrame::RemoveWorktree { .. }
    ) {
        return None;
    }
    value.get("reqId")?.as_str().map(str::to_owned)
}

/// A `send_input` whose only fault is a `mode` this build does not know (P0 2026-12-03: an
/// unknown mode once reached the store and fenced the thread). Answered as that command's
/// `invalid_params` refusal, since a bad_frame carries no reqId and the sender would never hear
/// back. As [overlong_worktree_path], only when the rest of the frame decodes; the reply never
/// quotes the mode.
fn unknown_send_mode(value: &Value) -> Option<String> {
    if value.get("type")?.as_str()? != "send_input" {
        return None;
    }
    let mode = value.get("mode")?;
    if serde_json::from_value::<goat2_contracts::InputModeKnown>(mode.clone()).is_ok() {
        return None;
    }
    let mut checked = value.clone();
    checked["mode"] = Value::String("followup".into());
    let frame: ClientFrame = serde_json::from_value(checked).ok()?;
    if !matches!(frame, ClientFrame::SendInput { .. }) {
        return None;
    }
    value.get("reqId")?.as_str().map(str::to_owned)
}

/// The refusal [unknown_send_mode] answers with.
pub(crate) const UNKNOWN_SEND_MODE: &str =
    "mode must be one of steer, followup, collect or interrupt";

fn bad_frame_message(value: Option<&Value>, parse: Option<&serde_json::Error>) -> String {
    if let Some(e) = parse {
        return format!(
            "the frame is not valid JSON (line {}, column {})",
            e.line(),
            e.column()
        );
    }
    let tag = value
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        .filter(|t| {
            !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        });
    match tag {
        Some(tag) => format!("not a valid {tag} frame"),
        None => "not a valid client frame".into(),
    }
}
static NEXT_UI_CONN_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_live_view_conn_id() -> u64 {
    NEXT_UI_CONN_ID.fetch_add(1, Ordering::Relaxed)
}

struct UiConnGuard {
    host: Arc<dyn WsHost>,
    conn_id: u64,
    alive: Arc<AtomicBool>,
}

impl Drop for UiConnGuard {
    fn drop(&mut self) {
        // Mark dead BEFORE calling disconnect_ui so any detached command task racing into
        // InterestState either sees alive==false or runs before disconnect_ui removes conn_id.
        self.alive.store(false, Ordering::SeqCst);
        if let Some(hub) = self.host.browser_preview_frames() {
            hub.release_all_for_connection(self.conn_id);
        }
        if let Some(hub) = self.host.preview_frames() {
            hub.release_all_for_connection(self.conn_id);
        }
        self.host.disconnect_ui(self.conn_id);
        warm_thread::release_conn(self.conn_id);
    }
}

async fn connection(socket: WebSocket, app: App, mut phone: Option<phone::PhoneSession>) {
    let conn_id = NEXT_UI_CONN_ID.fetch_add(1, Ordering::Relaxed);
    let conn_alive = Arc::new(AtomicBool::new(true));
    let _ui_conn_guard = UiConnGuard {
        host: app.host.clone(),
        conn_id,
        alive: conn_alive.clone(),
    };
    let (mut sink, mut stream) = socket.split();
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    let live_view_queue = Arc::new(LiveViewControlQueue::spawn(
        app.host.clone(),
        tx.clone(),
        conn_id,
    ));
    let preview_sub_counts: PreviewSubCounts = Arc::new(std::sync::Mutex::new(HashMap::new()));
    // This connection's desktop tab relay attachment, once it attached with the relay credential.
    let mut relay_seq: Option<u64> = None;
    let mut subs: HashMap<String, Sub> = HashMap::new();
    // This connection's set_push and open threads (lane goat2_perf_host_push).
    let push_policy = Arc::new(push::PushPolicy::default());
    // Dropping the set aborts this connection's outstanding location probes.
    let mut locate_tasks = tokio::task::JoinSet::new();
    if let Some(pause) = &app.pause {
        pause
            .queued
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(tx.enqueued.clone());
    }
    // This connection's providers subscription ids (see the refresh_providers answer below).
    let providers_subs: ProvidersFlush = Arc::default();
    let mut last_seen = Instant::now();
    // Terminal output has its own bounded queue: a slow client makes terminal streams wait and catch
    // up from their buffers, never grows this process (lane P3-T).
    let (terminal_tx, mut terminal_rx) =
        mpsc::channel::<Tagged>(crate::terminal::ws::TERMINAL_FRAMES);
    let mut terminal_conn = crate::terminal::ws::Conn::new(terminal_tx);
    // Changes tab reads in flight on this connection (lane P3-D): at most VCS_READS_IN_FLIGHT, and
    // each answer waits for the client to read the queue down before it is queued.
    let vcs_slots = Arc::new(tokio::sync::Semaphore::new(VCS_READS_IN_FLIGHT));
    // Thread searches on this connection: two running, eight waiting, then search_busy (P5-S).
    let search_gate = crate::search::ws::Gate::default();
    // Workspace listings and open-folder watches (lane P3-F); their frames share the control channel.
    let mut files_conn = crate::files::ws::Conn::default();
    // Remote-thread Files, terminal and Git panel streams (lane N9).
    let mut remote_panel_conn = Box::new(remote_panel::RemotePanelConn::default());
    // Machine-scoped remote settings and providers streams/RPCs.
    let mut remote_settings_conn = Box::new(remote_settings::RemoteSettingsConn::default());
    // Terminal command results and errors: small control frames, never dropped.
    let (terminal_ctrl_tx, mut terminal_ctrl_rx) = mpsc::unbounded_channel::<Tagged>();
    struct AbortOnDrop(JoinHandle<()>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    // Push the live host-wide computer-use emergency stop state on local UI and paired phone
    // connect and on every transition (dropped/aborted when this connection ends).
    let _cua_state_task = app.host.watch_computer_use_state().map(|mut cua_rx| {
        let tx = tx.clone();
        let handle = tokio::spawn(async move {
            loop {
                let state = cua_rx.borrow_and_update().clone();
                send(&tx, HostFrame::computer_use_state(state));
                if cua_rx.changed().await.is_err() {
                    break;
                }
            }
        });
        AbortOnDrop(handle)
    });
    // Push `appearance_updated` frames to connected local UI clients whenever `AppearanceStore`
    // mutates (e.g. via `appearance.theme_set` / `machine.color_set`). Mark the current value seen
    // synchronously before spawning so mutations right after connect are never missed and connect
    // does not emit an unsolicited frame ahead of `computer_use_state`.
    let _appearance_task = if phone.is_none() {
        app.host.watch_appearance().map(|mut appearance_rx| {
            appearance_rx.borrow_and_update();
            let tx = tx.clone();
            let handle = tokio::spawn(async move {
                while appearance_rx.changed().await.is_ok() {
                    let appearance = appearance_rx.borrow_and_update().clone();
                    send(&tx, HostFrame::appearance_updated(appearance));
                }
            });
            AbortOnDrop(handle)
        })
    } else {
        None
    };
    // Push `keybindings_updated` to local UI clients after every saved keybindings change (any
    // window's `keybindings_save`), so each open window recompiles its shortcuts. The current value is
    // marked seen first: a client reads it with `keybindings_get`, connect sends nothing.
    let _keybindings_task = if phone.is_none() {
        app.host.watch_keybindings().map(|mut keybindings_rx| {
            keybindings_rx.borrow_and_update();
            let tx = tx.clone();
            let handle = tokio::spawn(async move {
                while keybindings_rx.changed().await.is_ok() {
                    let rules = keybindings_rx.borrow_and_update().clone();
                    send(&tx, HostFrame::keybindings_updated(rules));
                }
            });
            AbortOnDrop(handle)
        })
    } else {
        None
    };
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        // Tests only ([WriterPause]): every writer arm holds its frames.
        let held = app.pause.as_ref().is_some_and(|p| p.held());
        tokio::select! {
            _ = locate_tasks.join_next(), if !locate_tasks.is_empty() => {}
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break }; last_seen = Instant::now();
                if phone.as_ref().is_some_and(|session| !session.is_still_active()) {
                    break;
                }
                match msg {
                    Message::Text(text) => {
                        let value: Value = match serde_json::from_str(&text) { Ok(v) => v, Err(e) => { error(&tx,None,None,"bad_frame",bad_frame_message(None,Some(&e))); continue; } };
                        // The relay attach carries a secret: answered here from the raw frame (credential
                        // first, then version), never through the command path or its cache.
                        if value.get("type").and_then(Value::as_str) == Some("desktop_screen_attach") {
                            if phone.is_some() {
                                phone::deny_raw_frame(&tx, &value);
                            } else {
                                relay_attach(&app, &tx, &value, &mut relay_seq);
                            }
                            continue;
                        }
                        let req_id = value.get("reqId").and_then(Value::as_str).map(str::to_owned);
                        let frame: ClientFrame = match serde_json::from_value(value.clone()) { Ok(f) => f, Err(_) => {
                            if let Some(req_id) = overlong_worktree_path(&value) {
                                send(&tx, HostFrame::command_err(req_id, crate::api::command_error(crate::api::Reason::InvalidRequest, "worktree path is too long")));
                            } else if let Some(req_id) = unknown_send_mode(&value) {
                                send(&tx, HostFrame::command_err(req_id, crate::api::command_error(crate::api::Reason::InvalidParams, UNKNOWN_SEND_MODE)));
                            } else {
                                let bad_sub_id = extract_client_frame_id(&value, "subId");
                                let bad_req_id = extract_client_frame_id(&value, "reqId");
                                error(&tx, bad_sub_id, bad_req_id, "bad_frame", bad_frame_message(Some(&value), None));
                            }
                            continue;
                        } };
                        let send_trace = match &frame {
                            ClientFrame::SendInput { client_request_id, .. } => {
                                let trace = crate::send_trace::SendTrace::new(client_request_id.clone());
                                if let Some(trace) = &trace { trace.mark("frame_decoded"); }
                                trace
                            }
                            _ => None,
                        };
                        if let Some(ref p) = phone
                            && !p.frame_allowed(&frame)
                        {
                            let sub_id = value.get("subId").and_then(Value::as_str).map(str::to_owned);
                            phone::deny_frame(&tx, &frame, req_id, sub_id);
                            continue;
                        }
                        // A whole MCP server (command, arguments, URL, secret values) is added on its own
                        // machine: `upsert_mcp_server` has no `machine`, and one naming another machine is
                        // refused here instead of running on this host (R2 remote parity S2).
                        if let (ClientFrame::UpsertMcpServer { req_id, .. }, Some(m)) = (&frame, value.get("machine"))
                            && !m.is_null()
                        {
                            let mut refused = crate::api::command_error(crate::api::Reason::InvalidRequest, "Add MCP servers and change their command, arguments, URL or secret values on their own machine");
                            refused.reason = "local_only".into();
                            send(&tx, HostFrame::command_err(req_id.clone(), refused));
                            continue;
                        }
                        // Remote-thread Files, terminal and Git/Version Control frames route to the
                        // thread's owning machine over authenticated Pen 2 links before local guards run.
                        // A phone's panel and settings writes run in tasks of their own: they carry the phone's live
                        // authority, read again right before each request leaves this host (GOAT 1 #3148).
                        let phone_authority = phone.as_ref().map(phone::PhoneSession::authority);
                        let with_authority = |f: &mut dyn FnMut() -> Option<ClientFrame>| match phone_authority.clone() {
                            Some(authority) => authority.sync_scope(f),
                            None => f(),
                        };
                        let mut taken = Some(frame);
                        let Some(mut frame) = with_authority(&mut || remote_panel::handle_ui_frame(taken.take()?, &app.host, &tx, &mut remote_panel_conn, &mut subs)) else { continue };
                        // Machine-scoped settings and provider frames route to the named peer over Pen 2.
                        if remote_settings::is_settings_frame(&frame) {
                            let mut taken = Some(frame);
                            let Some(next) = with_authority(&mut || remote_settings::handle_ui_frame(taken.take()?, &app.host, &tx, &mut remote_settings_conn, &mut subs)) else { continue };
                            frame = next;
                        }
                        // A person's Add project on another machine goes to that machine (lane RP).
                        if matches!(frame, ClientFrame::BrowseDirectory { machine: Some(_), .. } | ClientFrame::OpenProjectFolder { machine: Some(_), .. } | ClientFrame::CreateProject { machine: Some(_), .. }) {
                            let mut taken = Some(frame);
                            let Some(next) = with_authority(&mut || remote_projects::handle_ui_frame(taken.take()?, &app.host, &tx)) else { continue };
                            frame = next;
                        }
                        // Several filesystem/process frames bypass core command dispatch below.
                        // Apply the same thread ownership check before any of their handlers run.
                        if matches!(
                            frame,
                            ClientFrame::TerminalOpen { .. }
                                | ClientFrame::TerminalList { .. }
                                | ClientFrame::TerminalClose { .. }
                                | ClientFrame::TerminalClear { .. }
                                | ClientFrame::TerminalRestart { .. }
                                | ClientFrame::SubscribeTerminal { .. }
                                | ClientFrame::TerminalInput { .. }
                                | ClientFrame::TerminalResize { .. }
                                | ClientFrame::SubscribeWorkspace { .. }
                                | ClientFrame::VcsCommits { .. }
        | ClientFrame::VcsDiff { .. }
                                | ClientFrame::VcsPatch { .. }
                                | ClientFrame::VcsDiffFileContents { .. }
                                | ClientFrame::GitStatus { .. }
                                | ClientFrame::VcsRefreshUpstream { .. }
                                | ClientFrame::ThreadPullRequest { .. }
                                | ClientFrame::SubscribePullRequest { .. }
                                | ClientFrame::SubscribeVcsStatus { .. }
                                | ClientFrame::SubscribeVcsBranch { .. }
                                | ClientFrame::WorkspaceListEntries { .. }
                                | ClientFrame::WorkspaceReadFile { .. }
                                | ClientFrame::WorkspaceAssetUrl { .. }
                                | ClientFrame::WorkspaceGitStatus { .. }
                                | ClientFrame::WorkspaceSearchEntries { .. }
                                | ClientFrame::WorkspaceSearchContents { .. }
                                | ClientFrame::ListRefs {
                                    thread_id: Some(_),
                                    ..
                                }
                                | ClientFrame::ForgeProviders { .. }
                                | ClientFrame::PullRequestList { .. }
                                | ClientFrame::PullRequestSearch { .. }
                                | ClientFrame::PullRequestGet { .. }
                                | ClientFrame::PullRequestRunAction { .. }
                                | ClientFrame::PullRequestUpdate { .. }
                                | ClientFrame::PullRequestComment { .. }
                                | ClientFrame::PullRequestUpdateComment { .. }
                                | ClientFrame::PullRequestSubmitReview { .. }
                                | ClientFrame::PullRequestReplyThread { .. }
                                | ClientFrame::PullRequestSetThreadResolution { .. }
                                | ClientFrame::PullRequestSetReaction { .. }
                                | ClientFrame::PullRequestSetFileViewed { .. }
                                | ClientFrame::PullRequestRequestReviewers { .. }
                                | ClientFrame::PullRequestSetLabels { .. }
                                | ClientFrame::PullRequestSetAssignees { .. }
                                | ClientFrame::PullRequestCapabilities { .. }
                                | ClientFrame::PullRequestReviewerCandidates { .. }
                                | ClientFrame::PullRequestLabelCandidates { .. }
                                | ClientFrame::PullRequestBaseCandidates { .. }
                                | ClientFrame::PullRequestAssigneeCandidates { .. }
                                | ClientFrame::PullRequestCheckLog { .. }
                                | ClientFrame::PullRequestWorkflowRuns { .. }
                                | ClientFrame::PullRequestTimeline { .. }
                                | ClientFrame::PullRequestViewedFiles { .. }
                                | ClientFrame::PullRequestDiff { .. }
                                | ClientFrame::PullRequestDiffFileContents { .. }
                                | ClientFrame::PullRequestLinkedThreads { .. }
                        )
                            && let Err(refusal) = crate::core::commands::require_local_thread_for_command(&*app.host, &frame) {
                            if matches!(frame, ClientFrame::WorkspaceReadFile { .. } | ClientFrame::WorkspaceAssetUrl { .. } | ClientFrame::WorkspaceGitStatus { .. } | ClientFrame::WorkspaceSearchEntries { .. } | ClientFrame::WorkspaceSearchContents { .. }) {
                                let mut args = serde_json::to_value(&frame).expect("serializable frame");
                                args.as_object_mut().expect("frame object").remove("reqId");
                                if let Err(error) = app.host.reserve_read(frame.client_request_id().expect("workspace read key"), args).await {
                                    send(&tx, HostFrame::command_err(req_id.expect("workspace read request"), error));
                                    continue;
                                }
                            }
                            if matches!(
                                frame,
                                ClientFrame::GitStatus { .. }
                                    | ClientFrame::VcsRefreshUpstream { .. }
                                    | ClientFrame::ForgeProviders { .. }
                                    | ClientFrame::PullRequestList { .. }
                                    | ClientFrame::PullRequestSearch { .. }
                                    | ClientFrame::PullRequestGet { .. }
                                    | ClientFrame::PullRequestCapabilities { .. }
                                    | ClientFrame::PullRequestReviewerCandidates { .. }
                                    | ClientFrame::PullRequestLabelCandidates { .. }
                                    | ClientFrame::PullRequestBaseCandidates { .. }
                                    | ClientFrame::PullRequestAssigneeCandidates { .. }
                                    | ClientFrame::PullRequestCheckLog { .. }
                                    | ClientFrame::PullRequestWorkflowRuns { .. }
                                | ClientFrame::PullRequestTimeline { .. }
                                | ClientFrame::PullRequestViewedFiles { .. }
                                    | ClientFrame::PullRequestDiff { .. }
                                    | ClientFrame::PullRequestDiffFileContents { .. }
                                    | ClientFrame::PullRequestLinkedThreads { .. }
                                    | ClientFrame::ThreadPullRequest { .. }
                            ) {
                                let taken = crate::forge::ws::take_read_frame(frame.clone()).expect("forge read");
                                if let Err(error) = app.host.reserve_read(frame.client_request_id().expect("forge read key"), taken.args()).await {
                                    send(&tx, HostFrame::command_err(req_id.expect("forge read request"), error));
                                    continue;
                                }
                            }
                            if matches!(
                                frame,
                                ClientFrame::VcsCommits { .. }
                                    | ClientFrame::VcsDiff { .. }
                                    | ClientFrame::VcsPatch { .. }
                                    | ClientFrame::VcsDiffFileContents { .. }
                            ) {
                                error(&tx, None, req_id, &refusal.reason, &refusal.message);
                            } else if let ClientFrame::SubscribePullRequest { sub_id, .. }
                                | ClientFrame::SubscribeVcsStatus { sub_id, .. }
                                | ClientFrame::SubscribeVcsBranch { sub_id, .. }
                                | ClientFrame::SubscribeWorkspace { sub_id, .. }
                                | ClientFrame::SubscribeTerminal { sub_id, .. } = &frame
                            {
                                subs.remove(sub_id);
                                error(&tx, Some(sub_id.clone()), None, &refusal.reason, &refusal.message);
                            } else if matches!(frame, ClientFrame::TerminalInput { .. } | ClientFrame::TerminalResize { .. }) {
                                error(&tx, None, None, &refusal.reason, &refusal.message);
                            } else if let Some(req_id) = req_id {
                                send(&tx, HostFrame::command_err(req_id, refusal));
                            }
                            continue;
                        }
                        // Terminal frames (lane P3-T) and workspace frames (lane P3-F) are served by their
                        // modules, outside the command lock.
                        let frame = { let mut spawn_sub = |sub_id: String, handle: JoinHandle<()>, live: Option<Arc<AtomicBool>>| { subs.insert(sub_id,Sub::new(handle,None,live)); };
                            let Some(frame) = crate::terminal::ws::handle(frame, &app.host, &terminal_ctrl_tx, &mut terminal_conn, &mut spawn_sub) else { continue };
                            match crate::files::ws::handle(frame, &app.host, &terminal_ctrl_tx, &mut files_conn, &mut spawn_sub) { Some(frame) => frame, None => continue } };
                        // list_refs (lane R-REF, remote N7) is a git read: answered outside the command lock.
                        let frame = match crate::vcs_refs::take_frame(frame) {
                            Ok((req_id, machine, request)) => {
                                let (tx, host) = (tx.clone(), app.host.clone());
                                tokio::spawn(async move {
                                    send(
                                        &tx,
                                        crate::vcs_refs::reply_for_host(
                                            &*host, req_id, machine, request,
                                        )
                                        .await,
                                    )
                                });
                                continue;
                            }
                            Err(frame) => frame,
                        };
                        if matches!(frame, ClientFrame::LocateThread { .. }) {
                            let Ok(permit) = app.locate_slots.clone().try_acquire_owned() else {
                                send(&tx, locate_thread::busy(&*app.host, &frame).await);
                                continue;
                            };
                            let (tx, host, cache) = (tx.clone(), app.host.clone(), app.locate_cache.clone());
                            locate_tasks.spawn(async move {
                                let _permit = permit;
                                send(&tx, locate_thread::serve(host, cache, frame).await)
                            });
                            continue;
                        }
                        // search_threads (P5-S) is an index read: answered by the search module, outside the command lock.
                        let frame = match crate::search::ws::take_frame(frame) {
                            Ok(taken) => {
                                let Some(admitted) = search_gate.admit() else { send(&tx, crate::search::ws::busy(taken.req_id)); continue; };
                                let (tx, host) = (tx.clone(), app.host.clone());
                                tokio::spawn(async move {
                                    if let Some(_slot) = admitted.slot().await { send(&tx, crate::search::ws::serve(&*host, taken).await) }
                                });
                                continue;
                            }
                            Err(frame) => frame,
                        };
                        // Forge & Git status reads (P3-G): answered outside the command lock.
                        let frame = match crate::forge::ws::take_read_frame(frame) {
                            Ok(taken) => { let (tx, host) = (tx.clone(), app.host.clone()); tokio::spawn(async move { send(&tx, crate::forge::ws::serve_read(&*host, taken).await) }); continue; }
                            Err(frame) => frame,
                        };
                        if is_command(&frame) && !matches!(frame, ClientFrame::CloneProject { .. } | ClientFrame::CancelProjectClone { .. }) {
                            // A machine the UI shows keeps a warm thread stream (warm_thread.rs); the command itself
                            // still sets the Pen link interest below.
                            if let ClientFrame::SetMachineInterest { machine, level, .. } = &frame
                                && remote_thread::is_remote(&*app.host, Some(machine))
                                && let Some(dialer) = app.host.peer_dialer()
                            {
                                warm_thread::hold(&dialer, conn_id, machine, matches!(level, goat2_contracts::MachineInterest::Focus | goat2_contracts::MachineInterest::Visible));
                            }
                            let Some(req_id) = req_id else { error(&tx,None,None,"bad_frame","missing reqId"); continue; };
                            let host=app.host.clone(); let tx=tx.clone();
                            // refresh_providers: before the answer, every providers subscription
                            // this connection has at that moment sends the current list from its
                            // own task (the only sender of its frames, so a list never arrives
                            // after a newer one), so the client has it when the answer arrives.
                            let refresh = matches!(frame, ClientFrame::RefreshProviders { .. }).then(|| providers_subs.clone());
                            let git_progress: Option<crate::forge::git_actions::progress::GitActionProgressSink> =
                                match &frame {
                                    ClientFrame::GitRunAction { cwd, action, .. } => Some(
                                        make_bounded_git_progress_sink(
                                            tx.clone(),
                                            req_id.clone(),
                                            cwd.as_str().to_owned(),
                                            *action,
                                            None,
                                        ),
                                    ),
                                    _ => None,
                                };
                            let conn_alive = conn_alive.clone();
                            let authority = phone.as_ref().map(phone::PhoneSession::authority);
                            let from_phone = phone.is_some();
                            tokio::spawn(async move {
                                let run_cmd = async {
                                    let execute = async {
                                        if from_phone { Box::pin(host.command_from_phone_connection(conn_id, conn_alive, frame)).await }
                                        else { Box::pin(host.command_from_connection(conn_id, conn_alive, frame)).await }
                                    };
                                    if let Some(trace) = send_trace {
                                        crate::send_trace::ACTIVE.scope(trace, Box::pin(execute)).await
                                    } else {
                                        Box::pin(execute).await
                                    }
                                };
                                // A phone's command carries the phone's live authority (GOAT 1 #3148): a message to
                                // another machine reads it again right before it leaves this host.
                                let run_cmd = async move {
                                    match authority {
                                        Some(authority) => authority.scope(run_cmd).await,
                                        None => run_cmd.await,
                                    }
                                };
                                let reply = if let Some(sink) = git_progress {
                                    crate::forge::git_actions::progress::ACTIVE_GIT_ACTION_PROGRESS
                                        .scope(sink, run_cmd)
                                        .await
                                } else {
                                    run_cmd.await
                                };
                                match reply {
                                    Ok(value) => {
                                        if let Some(subs) = refresh { flush_providers(&subs).await; }
                                        send(&tx,HostFrame::command_ok(req_id,value))
                                    }
                                    Err(e) => send(&tx,HostFrame::command_err(req_id,e)),
                                }
                            });
                            continue;
                        }
                        match frame {
                            ClientFrame::ScreenTabReply { id, outcome } => {
                                match (app.host.screen_relay(), relay_seq) {
                                    (Some(relay), Some(seq)) => { relay.reply(seq, &id, outcome); }
                                    _ => error(&tx,None,None,"not_authorized","this connection is not the attached screen relay"),
                                }
                            }
                            ClientFrame::PermissionGuideReply { id, outcome } => {
                                match (app.host.screen_relay(), relay_seq) {
                                    (Some(relay), Some(seq)) => { relay.guide_reply(seq, &id, outcome); }
                                    _ => error(&tx,None,None,"not_authorized","this connection is not the attached screen relay"),
                                }
                            }
                            ClientFrame::ScreenTabEvent { thread_key, tab_ref, kind, reset, controller, title, url, .. } => {
                                match (app.host.screen_relay(), relay_seq) {
                                    (Some(relay), Some(seq)) => { relay.event_with_metadata(seq, &thread_key, &tab_ref, &kind, reset.as_ref(), controller.as_ref(), title.as_deref().zip(url.as_deref())); }
                                    _ => error(&tx,None,None,"not_authorized","this connection is not the attached screen relay"),
                                }
                            }
                            ClientFrame::SubscribeCards { include_remote, sub_id, after, options } => {
                                // A host without push/1 ignores options, as an older host does.
                                let options = options.filter(|_| app.options.push);
                                if let Some(Err(reason)) = options.as_ref().map(|o| o.check(after.is_some())) { error(&tx,Some(sub_id),None,"bad_frame",reason); continue; }
                                subs.remove(&sub_id);
                                let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let remote=(include_remote==Some(true)).then_some(app.options.first_remote_wait);
                                if let Some(trigger) = app.host.overflow_trigger() { trigger.register(&tx.dropped); }
                                let (open_tx, open_rx) = mpsc::unbounded_channel();
                                let push = app.options.push.then(|| CardsPush { policy: push_policy.clone(), options: options.unwrap_or_default(), open: open_rx });
                                let handle=tokio::spawn(async move { cards(host,tx,id,after,remote,push).await }); let mut sub=Sub::new(handle,None,live); if app.options.push { sub.cards_open=Some(open_tx); } subs.insert(sub_id,sub);
                            }
                            ClientFrame::SetCardsOpen { sub_id, open } => {
                                if !app.options.push { error(&tx,Some(sub_id),None,"not_available","this host does not serve push/1"); }
                                else if open.len() > goat2_contracts::CARDS_OPEN_MAX { error(&tx,Some(sub_id),None,"bad_frame","too many open cards"); }
                                else if let Some(sender) = subs.get(&sub_id).and_then(|s| s.cards_open.as_ref()) { let _ = sender.send(open); }
                                else { error(&tx,Some(sub_id),None,"bad_frame","no cards subscription with this subId"); }
                            }
                            ClientFrame::SetPush { coalesce_ms } => {
                                if !app.options.push { error(&tx,None,None,"not_available","this host does not serve push/1"); }
                                else if !goat2_contracts::valid_coalesce_ms(coalesce_ms) { error(&tx,None,None,"bad_frame","coalesceMs must be 0 or 100..=2000"); }
                                else { push_policy.set(coalesce_ms); }
                            }
                            ClientFrame::SubscribeThread {
                                sub_id,
                                thread_id,
                                machine,
                                after,
                                compact_window,
                                max_turns,
                                max_bytes,
                                accept_batches,
                                include_inherited,
                            } => {
                                subs.remove(&sub_id);
                                let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let (resync_tx,resync_rx)=mpsc::unbounded_channel(); let coalesce=Coalesce{every:app.options.coalesce,bytes:app.options.coalesce_bytes};
                                let budget = TailBudget::from_subscribe(compact_window, max_turns, max_bytes);
                                let accept_batches = accept_batches == Some(true);
                                // The open thread is the connection's focus: its card is never held (push/1).
                                let focus = push_policy.focus((remote_thread::is_remote(&*app.host, machine.as_ref()).then(|| machine.as_ref().map(|m| m.node_id.clone())).flatten(), thread_id.clone()));
                                let handle=tokio::spawn(async move {
                                    if remote_thread::is_remote(&*host, machine.as_ref()) {
                                        let frame=ClientFrame::SubscribeThread { sub_id:id.clone(), thread_id, machine:None, after, compact_window, max_turns, max_bytes, accept_batches:Some(accept_batches), include_inherited };
                                        remote_thread::forward(host,tx,machine.expect("remote machine"),frame,Some(resync_rx)).await;
                                    } else { thread(host,tx,id,thread_id,after,budget,accept_batches,include_inherited == Some(true),resync_rx,coalesce,true).await }
                                }); subs.insert(sub_id,Sub::new(handle,Some(resync_tx),live).with_focus(focus));
                            }
                            ClientFrame::Unsubscribe { sub_id } => { providers_subs.lock().expect("providers subs").remove(&sub_id); subs.remove(&sub_id); }
                            ClientFrame::ResyncItem { sub_id, item_id } => { if let Some(sender)=subs.get(&sub_id).and_then(|s| s.resync.as_ref()) { let _=sender.send(item_id); } }
                            ClientFrame::ReadPage { req_id, thread_id, machine, before, limit, include_inherited, inherited_cursor } => {
                                if limit > 500 || limit == 0 { error(&tx,None,Some(req_id),"bad_frame","limit must be between 1 and 500"); continue; }
                                if inherited_cursor.is_some() && include_inherited != Some(true) { error(&tx,None,Some(req_id),"bad_frame","inherited cursor requires opt-in"); continue; }
                                if remote_thread::is_remote(&*app.host, machine.as_ref()) {
                                    let (host, tx) = (app.host.clone(), tx.clone());
                                    tokio::spawn(async move { remote_thread::forward(host, tx, machine.expect("remote machine"), ClientFrame::ReadPage { req_id, thread_id, machine:None, before, limit, include_inherited, inherited_cursor }, None).await });
                                    continue;
                                }
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let id=thread_id.clone(); let result=tokio::task::spawn_blocking(move || {
                                        local_page(store.as_ref(), &id, before, limit, include_inherited, inherited_cursor)
                                    }).await;
                                    // A page the client asked for is a burst (its unread rest does not
                                    // count against the subscriptions' live frames) only when the queue
                                    // had room for one, as for the other bursts: burst_done moves the
                                    // watermark every subscription shares, so a client asking for pages
                                    // without reading would otherwise free a full cap each time.
                                    match result { Ok(Ok((lines,has_more,inherited_history))) => { let room=tx.has_burst_room(); send(&tx,HostFrame::Page { machine: None,req_id,thread_id,lines,has_more,inherited_history}); if room { tx.burst_done(); } } Ok(Err(e)) => { let code = if e == "inherited history line exceeds frame limit" { "payload_too_large" } else { "store_error" }; error(&tx,None,Some(req_id),code,e) }, Err(e) => error(&tx,None,Some(req_id),"store_error",e) }
                                });
                            }
                            ClientFrame::Pong { .. } => {}
                            // Changes tab lists and patches (lane P3-D): read-only, outside the command lock.
                            ClientFrame::VcsCommits { req_id, thread_id, run_id, .. } => {
                                let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); continue; };
                                let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); continue; };
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let answer=crate::checkpoint::serve_commits(store.as_ref(),&svc,&thread_id,run_id.as_ref()).await;
                                    tx.wait_drained().await;
                                    match answer { Ok(list) => send(&tx,HostFrame::VcsCommits { machine: None,req_id,thread_id,list }), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                                    drop(slot);
                                });
                            }
                            ClientFrame::VcsDiff { req_id, thread_id, scope, run_id, ignore_whitespace, base_ref, commit_sha, .. } => {
                                if let Err((code,message)) = crate::checkpoint::validate_commit_selector(&scope, commit_sha.as_deref()) { error(&tx,None,Some(req_id),code,message); continue; }
                                let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); continue; };
                                let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); continue; };
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let answer = if let Some(sha) = commit_sha.as_deref() {
                                        crate::checkpoint::serve_commit_diff(store.as_ref(),&svc,&thread_id,run_id.as_ref(),sha,ignore_whitespace.unwrap_or(true)).await
                                    } else {
                                        crate::checkpoint::serve_diff(store.as_ref(),&svc,&thread_id,&scope,run_id.as_ref(),ignore_whitespace.unwrap_or(true),base_ref.as_ref().map(|b| b.as_str())).await.ok_or(("thread_not_found", "no such thread".to_owned()))
                                    };
                                    tx.wait_drained().await;
                                    match answer { Ok(diff) => send(&tx,HostFrame::VcsDiff { machine: None,req_id,thread_id,diff}), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                                    drop(slot);
                                });
                            }
                            ClientFrame::VcsPatch { req_id, thread_id, from, to, paths, ignore_whitespace, .. } => {
                                let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); continue; };
                                let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); continue; };
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let answer = crate::checkpoint::serve_patch(store.as_ref(),&svc,&thread_id,&from,&to,&paths,ignore_whitespace.unwrap_or(true)).await;
                                    tx.wait_drained().await;
                                    match answer { Ok(patch) => send(&tx,HostFrame::VcsPatch { machine: None,req_id,thread_id,patch}), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                                    drop(slot);
                                });
                            }
                            ClientFrame::VcsDiffFileContents { req_id, thread_id, from, to, old_path, new_path, change_type, .. } => {
                                let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); continue; };
                                let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); continue; };
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let answer = crate::checkpoint::serve_diff_file_contents(store.as_ref(),&svc,&thread_id,&from,&to,&old_path,&new_path,change_type).await;
                                    tx.wait_drained().await;
                                    match answer { Ok(contents) => send(&tx,HostFrame::VcsDiffFileContents { machine: None,req_id,thread_id,contents}), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                                    drop(slot);
                                });
                            }
                            ClientFrame::SubscribeProviders { sub_id, .. } => {
                                subs.remove(&sub_id);
                                let (flush_tx, flush_rx) = mpsc::unbounded_channel();
                                providers_subs.lock().expect("providers subs").insert(sub_id.clone(), flush_tx);
                                let rx=app.host.watch_providers(); let handoff=app.host.provider_handoff(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                                let handle=tokio::spawn(async move { providers(rx,tx,id,flush_rx,handoff).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                            }
                            ClientFrame::SubscribeInbox { sub_id, accept_parts } => {
                                subs.remove(&sub_id);
                                match app.host.watch_inbox() {
                                    Some(rx) => {
                                        let remote_cards = app.host.remote_cards();
                                        let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let accept = accept_parts == Some(true); let wires=app.inbox_wires.clone();
                                        let handle=tokio::spawn(async move { inbox_with_remote(rx,remote_cards,tx,id,accept,wires).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeAttention { sub_id, after_sequence } => {
                                subs.remove(&sub_id);
                                match app.host.watch_attention() {
                                    Some(rx) => { let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let handle=tokio::spawn(async move { attention(host,rx,tx,id,after_sequence).await }); subs.insert(sub_id,Sub::new(handle,None,live)); }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeProjectClones { sub_id } => {
                                subs.remove(&sub_id);
                                let Some(mut rx)=app.host.watch_project_clones() else { error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"); continue; }; let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                                let handle=tokio::spawn(async move { loop { let clones=rx.borrow_and_update().clone(); send(&tx.unbounded(), HostFrame::ProjectClones { sub_id:id.clone(), clones }); if rx.changed().await.is_err() { break; } } });
                                subs.insert(sub_id, Sub::new(handle,None,live));
                            }
                            ClientFrame::CloneProject { req_id, client_request_id, remote_url, destination_path, title, protocol } => {
                                let host=app.host.clone(); let tx=tx.clone();
                                tokio::spawn(async move { let req=crate::projects::StartProjectCloneRequest { client_request_id, remote_url, destination_path, title, protocol }; let frame=match host.start_project_clone(req) { Ok(started) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue { project_clone_started:Some(Box::new(started)), ..Default::default() }), Err(e) => HostFrame::command_err(req_id, *e) }; send(&tx,frame); });
                            }
                            ClientFrame::CancelProjectClone { req_id, client_request_id: _, clone_id } => {
                                let host=app.host.clone(); let tx=tx.clone();
                                tokio::spawn(async move { let action=host.cancel_project_clone(&clone_id).await; let frame=if let Some(action)=action { HostFrame::command_ok(req_id, goat2_contracts::CommandValue { project_clone_action:Some(action), ..Default::default() }) } else { HostFrame::command_err(req_id, goat2_contracts::CommandError { code:goat2_contracts::AgentSurfaceErrorCode::Unavailable, reason:"not_available".into(), message:"Project cloning is unavailable.".into(), retryable:false, details:None }) }; send(&tx,frame); });
                            }
                            ClientFrame::SubscribeProjects { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_projects() {
                                    Ok(rx) => {
                                        let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { projects(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    Err(reason) => error(&tx,Some(sub_id),None,"not_available",reason),
                                }
                            }
                            ClientFrame::SubscribeSettings { sub_id, .. } => {
                                subs.remove(&sub_id);
                                match app.host.watch_settings() {
                                    Some(rx) => { let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let handle=tokio::spawn(async move { settings_feed(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live)); }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeUsage { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_usage() {
                                    Some(rx) => {
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let policy = push_policy.clone();
                                        let handle = tokio::spawn(async move { usage_feed(rx, tx, id, policy).await });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "usage ledger is not available on this host"),
                                }
                            }
                            ClientFrame::SubscribePreviewFrames {
                                sub_id,
                                thread_id,
                                machine: _,
                                surface,
                                tab_id,
                                bundle_id,
                                target,
                                max_width,
                                frame_interval_ms,
                            } => {
                                subs.remove(&sub_id);
                                let effective_surface =
                                    surface.unwrap_or(goat2_contracts::PreviewFrameSurface::Desktop);
                                let guard_tid = thread_id.clone();
                                if let Some(sub) = subscribe_preview_frames(
                                    &app.host,
                                    &tx,
                                    sub_id.clone(),
                                    thread_id,
                                    surface,
                                    tab_id,
                                    bundle_id,
                                    target,
                                    max_width,
                                    frame_interval_ms,
                                ) {
                                    *preview_sub_counts
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .entry((guard_tid.clone(), effective_surface))
                                        .or_insert(0) += 1;
                                    let sub = sub.with_preview_guard(PreviewSubGuard {
                                        counts: preview_sub_counts.clone(),
                                        queue: live_view_queue.clone(),
                                        thread_id: guard_tid,
                                        surface: effective_surface,
                                    });
                                    subs.insert(sub_id, sub);
                                }
                            }
                            ClientFrame::LiveViewTakeControl {
                                req_id,
                                client_request_id: _,
                                thread_id,
                                machine: _,
                                surface,
                                tab_id,
                            } => {
                                if surface == goat2_contracts::PreviewFrameSurface::Desktop
                                    && preview_sub_counts
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .get(&(thread_id.clone(), surface))
                                        .copied()
                                        .unwrap_or(0)
                                        == 0
                                {
                                    send(
                                        &tx,
                                        HostFrame::command_err(
                                            req_id,
                                            live_view_control_err(
                                                "not_available",
                                                "Open desktop live view before taking control.",
                                            ),
                                        ),
                                    );
                                    continue;
                                }
                                live_view_queue.enqueue_take(
                                    req_id,
                                    conn_alive.clone(),
                                    thread_id,
                                    surface,
                                    tab_id,
                                );
                            }
                            ClientFrame::LiveViewReleaseControl {
                                req_id,
                                client_request_id: _,
                                thread_id,
                                machine: _,
                                surface,
                                tab_id,
                            } => {
                                live_view_queue.enqueue_release(
                                    req_id,
                                    thread_id,
                                    surface,
                                    tab_id,
                                );
                            }
                            ClientFrame::LiveViewInput {
                                req_id,
                                thread_id,
                                machine: _,
                                surface,
                                tab_id,
                                event,
                            } => {
                                if surface == goat2_contracts::PreviewFrameSurface::Desktop
                                    && preview_sub_counts
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .get(&(thread_id.clone(), surface))
                                        .copied()
                                        .unwrap_or(0)
                                        == 0
                                {
                                    send(
                                        &tx,
                                        HostFrame::command_err(
                                            req_id,
                                            live_view_control_err(
                                                "not_available",
                                                "Open desktop live view before sending input.",
                                            ),
                                        ),
                                    );
                                    continue;
                                }
                                live_view_queue.enqueue_input(
                                    req_id,
                                    thread_id,
                                    surface,
                                    tab_id,
                                    event,
                                );
                            }
                            ClientFrame::QueryUsage { req_id, refresh } => {
                                let host = app.host.clone();
                                let tx = tx.clone();
                                let refresh = refresh.unwrap_or(false);
                                tokio::spawn(async move {
                                    match host.query_usage(refresh).await {
                                        Some(snapshot) => {
                                            send(
                                                &tx,
                                                HostFrame::command_ok(
                                                    req_id,
                                                    goat2_contracts::CommandValue {
                                                        usage_ledger: Some(Box::new(snapshot)),
                                                        ..goat2_contracts::CommandValue::default()
                                                    },
                                                ),
                                            );
                                        }
                                        None => {
                                            send(
                                                &tx,
                                                HostFrame::command_err(
                                                    req_id,
                                                    crate::api::command_error(
                                                        crate::api::Reason::NotAvailable,
                                                        "usage ledger is not available on this host",
                                                    ),
                                                ),
                                            );
                                        }
                                    }
                                });
                            }
                            ClientFrame::ClientSettingsGet { req_id, .. } => {
                                let reply = match app.host.read_client_preferences() {
                                    Ok(value) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue {
                                        onboarding_started_at: value.onboarding_started_at,
                                        onboarding_completed_at: value.onboarding_completed_at,
                                        default_model_selection: value.default_model_selection,
                                        main_bot_model_chosen_by_person: app.host.main_bot_model_chosen_by_person(),
                                        ..Default::default()
                                    }),
                                    Err(error) => HostFrame::command_err(req_id, *error),
                                };
                                send(&tx, reply);
                            }
                            ClientFrame::MeasureStorage { req_id, .. } => {
                                let host = app.host.clone();
                                let tx = tx.clone();
                                tokio::spawn(async move {
                                    let reply = match storage_measure::measure(host.storage_measure_dir()).await {
                                        Ok(measurement) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue {
                                            storage_measurement: Some(Box::new(measurement)),
                                            ..Default::default()
                                        }),
                                        Err(error) => HostFrame::command_err(req_id, error),
                                    };
                                    send(&tx, reply);
                                });
                            }
                            ClientFrame::KeybindingsGet { req_id, .. } => {
                                let reply = match (app.host.watch_keybindings(), app.host.keybindings_config_path()) {
                                    (Some(rx), path) => HostFrame::command_ok(
                                        req_id,
                                        goat2_contracts::CommandValue {
                                            keybindings: Some(rx.borrow().clone()),
                                            keybindings_config_path: path,
                                            ..goat2_contracts::CommandValue::default()
                                        },
                                    ),
                                    (None, _) => HostFrame::command_err(
                                        req_id,
                                        crate::api::command_error(
                                            crate::api::Reason::NotAvailable,
                                            "keyboard shortcuts are not kept by this host",
                                        ),
                                    ),
                                };
                                send(&tx, reply);
                            }
                            ClientFrame::KeybindingsSave { req_id, rules, if_absent, .. } => {
                                // A whole-file write of at most 256 short rules: answered inline, in
                                // arrival order, so two windows' saves land in the order they were sent.
                                let reply = match app.host.save_keybindings(rules, if_absent.unwrap_or(false)) {
                                    Ok(saved) => HostFrame::command_ok(
                                        req_id,
                                        goat2_contracts::CommandValue {
                                            keybindings: Some(saved),
                                            keybindings_config_path: app.host.keybindings_config_path(),
                                            ..goat2_contracts::CommandValue::default()
                                        },
                                    ),
                                    Err(error) => HostFrame::command_err(req_id, *error),
                                };
                                send(&tx, reply);
                            }
                            ClientFrame::SubscribeFleet { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let _obs=app.host.register_fleet_observer();
                                        let policy=push_policy.clone(); let handle=tokio::spawn(async move { let _obs=_obs; fleet(host,rx,tx,id,policy).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeFleetSummary { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let _obs=app.host.register_fleet_observer();
                                        let policy=push_policy.clone(); let handle=tokio::spawn(async move { let _obs=_obs; fleet_summary(host,rx,tx,id,policy).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeFleetUsage { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_host_status().filter(|_| app.host.serves_fleet_usage()) {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let _obs=app.host.register_fleet_observer();
                                        let providers=app.host.watch_providers();
                                        let policy=push_policy.clone(); let handle=tokio::spawn(async move { let _obs=_obs; fleet_usage(host,rx,providers,tx,id,policy).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available on this host"),
                                }
                            }
                            ClientFrame::SubscribeHostStatus { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let policy=push_policy.clone(); let push=app.options.push; let local = phone.is_none(); let handle=tokio::spawn(async move { host_status(host,rx,tx,id,push,local,policy).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeArtifacts { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_artifacts() {
                                    Some(rx) => {
                                        let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { artifacts_feed(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","artifacts are not turned on on this host"),
                                }
                            }
                            ClientFrame::SubscribeStorageCleanup { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_storage_cleanup() {
                                    Some(rx) => {
                                        let runs = app.host.watch_storage_cleanup_run();
                                        let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { storage_cleanup_feed(rx,runs,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","storage cleanup is not available on this host yet"),
                                }
                            }
                            ClientFrame::SubscribeMemory { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_memory_status() {
                                    Some(rx) => {
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let handle = tokio::spawn(async move {
                                            crate::memory::commands::serve_memory_subscription(
                                                rx,
                                                id,
                                                move |frame| {
                                                    send(&tx, frame);
                                                    true
                                                },
                                            )
                                            .await
                                        });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "memory is not available on this host"),
                                }
                            }
                            // R-D phones: the feed exists once this host serves phones (slices 3-4)
                            ClientFrame::SubscribePhones { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.phones() {
                                    Some(phones) => {
                                        let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { phones_feed(phones,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribePullRequestRefreshes { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.forge() {
                                    Some(forge) => {
                                        let mut rx = forge.subscribe_refreshes();
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let handle = tokio::spawn(async move {
                                            let initial = *rx.borrow_and_update();
                                            send(
                                                &tx,
                                                HostFrame::PullRequestRefreshes {
                                                    sub_id: id.clone(),
                                                    epoch: initial,
                                                },
                                            );
                                            while rx.changed().await.is_ok() {
                                                let epoch = *rx.borrow_and_update();
                                                send(
                                                    &tx,
                                                    HostFrame::PullRequestRefreshes {
                                                        sub_id: id.clone(),
                                                        epoch,
                                                    },
                                                );
                                            }
                                        });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "forge is not available on this host"),
                                }
                            }
                            // P3-G pull request surface lease + check/detail polling subscription.
                            ClientFrame::SubscribePullRequest {
                                sub_id,
                                cwd,
                                pull_request,
                                thread_id,
                                ..
                            } => {
                                subs.remove(&sub_id);
                                match app.host.forge() {
                                    Some(forge) => {
                                        let host = app.host.clone();
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let cwd_path = std::path::PathBuf::from(cwd.as_str());
                                        let handle = tokio::spawn(async move {
                                            crate::forge::ws::serve_pull_request_subscription(
                                                host,
                                                forge,
                                                id,
                                                cwd_path,
                                                pull_request,
                                                thread_id,
                                                move |frame| send(&tx, frame),
                                            )
                                            .await
                                        });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "forge is not available on this host"),
                                }
                            }
                            ClientFrame::SubscribeVcsStatus {
                                sub_id,
                                cwd,
                                thread_id,
                                include_pr,
                                include_branch_changes,
                                ..
                            } => {
                                subs.remove(&sub_id);
                                match app.host.forge() {
                                    Some(forge) => {
                                        let host = app.host.clone();
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let cwd_wire = cwd.as_str().to_owned();
                                        let cwd_path = std::path::PathBuf::from(&cwd_wire);
                                        let handle = tokio::spawn(async move {
                                            crate::forge::ws::serve_vcs_status_subscription(
                                                host,
                                                forge,
                                                id,
                                                cwd_path,
                                                cwd_wire,
                                                thread_id,
                                                include_pr == Some(true),
                                                include_branch_changes == Some(true),
                                                move |frame| send(&tx, frame),
                                            )
                                            .await
                                        });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "live VCS status is not available on this host"),
                                }
                            }
                            ClientFrame::SubscribeVcsBranch {
                                sub_id,
                                cwd,
                                thread_id,
                                ..
                            } => {
                                subs.remove(&sub_id);
                                match app.host.forge() {
                                    Some(forge) => {
                                        let host = app.host.clone();
                                        let tx = tx.tagged();
                                        let live = tx.live.clone();
                                        let id = sub_id.clone();
                                        let cwd_wire = cwd.as_str().to_owned();
                                        let cwd_path = std::path::PathBuf::from(&cwd_wire);
                                        let handle = tokio::spawn(async move {
                                            crate::forge::ws::serve_vcs_branch_subscription(
                                                host,
                                                forge,
                                                id,
                                                cwd_path,
                                                cwd_wire,
                                                thread_id,
                                                move |frame| send(&tx, frame),
                                            )
                                            .await
                                        });
                                        subs.insert(sub_id, Sub::new(handle, None, live));
                                    }
                                    None => error(&tx, Some(sub_id), None, "not_available", "live VCS branch status is not available on this host"),
                                }
                            }
                            _ => error(&tx,None,None,"bad_frame","unsupported frame"),
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            _ = async { if let Some(pause) = &app.pause { pause.resumed_or_tick().await } }, if held => {
                if let Some(pause) = &app.pause { pause.note_side(terminal_rx.len() + terminal_ctrl_rx.len()); }
            }
            out = rx.recv(), if !held => {
                let Some(out)=out else { break };
                // Not a frame (never counted in the queue): every frame before it is written.
                if out.is(AFTER_CARDS_SENT) { if !out.retired() { app.host.cards_caught_up(); } continue; }
                let len=out.len();
                // An ended subscription's frame is not written; the client never asked for it.
                if out.retired() { tx.queued.fetch_sub(len, Ordering::SeqCst); tx.sent.fetch_add(len as u64, Ordering::SeqCst); continue; } let (text, write_cancel, write_commit) = match out.body {
                    // A relay request whose gate refuses is dropped unsent (its cell already ended it).
                    Body::Relay { mut frame, gate, .. } => {
                        let admitted = gate.admit(&mut frame).and_then(|deadline| serde_json::to_string(&frame).ok().map(|text| (text, WriteCancel::Relay(deadline))));
                        match admitted { Some((text, cancel)) => (text, Some(cancel), None), None => { tx.queued.fetch_sub(len, Ordering::SeqCst); tx.sent.fetch_add(len as u64, Ordering::SeqCst); continue; } }
                    }
                    // A live preview frame slot pops its single newest event right before writing,
                    // dropping any JPEG whose control-state generation changed since admission and
                    // cancelling an in-flight backpressured JPEG write if the gate closes mid-send.
                    Body::PreviewFrame { slot } => {
                        match slot.take_admitted() {
                            Some(triple) => triple,
                            None => { tx.queued.fetch_sub(len, Ordering::SeqCst); tx.sent.fetch_add(len as u64, Ordering::SeqCst); continue; }
                        }
                    }
                    body => (Outgoing { body, live: None }.into_text(), None, None),
                };
                let sent = write_frame_with_cancel(&mut sink, text, write_cancel).await;
                if sent.is_ok()
                    && let Some(commit) = write_commit
                {
                    commit.confirm();
                }
                tx.queued.fetch_sub(len, Ordering::SeqCst); tx.sent.fetch_add(len as u64, Ordering::SeqCst); if sent.is_err() { break; }
            }
            // An ended subscription's terminal output or workspace frame is not written ([Sub]).
            Some((value, live)) = terminal_rx.recv(), if !held => { if !retired(&live) && sink.send(Message::Text(within_frame_cap(value.to_string()).into())).await.is_err() { break; } }
            Some((value, live)) = terminal_ctrl_rx.recv(), if !held => { if !retired(&live) && sink.send(Message::Text(within_frame_cap(value.to_string()).into())).await.is_err() { break; } }
            () = async {
                if let Some(p) = phone.as_mut() {
                    p.wait_closed().await;
                }
            }, if phone.is_some() => {
                break;
            }
            _ = timer.tick() => {
                let silence=last_seen.elapsed().saturating_sub(Duration::from_millis(app.host.stalled_ms_since(last_seen)));
                if silence >= app.options.ping_interval.saturating_mul(3) { break; }
                send(&tx,HostFrame::Ping {at:util::now_rfc3339()});
            }
        }
    }
    // Every subscription's task stops with the connection ([Sub]).
    drop(subs);
    if let (Some(seq), Some(relay)) = (relay_seq, app.host.screen_relay()) {
        relay.detach(seq);
    }
    if phone.is_some() {
        let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
    }
}

/// desktop_screen_attach: credential, then version, then the whole frame; on success this
/// connection becomes the host's one desktop tab relay (replacing an older one). The answer is a
/// command_result for reqId; the frame itself is never echoed, logged or cached.
fn relay_attach(app: &App, tx: &Tx, value: &Value, relay_seq: &mut Option<u64>) {
    let Some(req_id) = value
        .get("reqId")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty() && r.encode_utf16().count() <= 256)
        .map(str::to_owned)
    else {
        error(
            tx,
            None,
            None,
            "bad_frame",
            "not a valid desktop_screen_attach frame",
        );
        return;
    };
    let refuse = |code, reason: &str, message: &str| {
        send(
            tx,
            HostFrame::command_err(
                req_id.clone(),
                goat2_contracts::CommandError {
                    code,
                    reason: reason.into(),
                    message: message.into(),
                    retryable: false,
                    details: None,
                },
            ),
        )
    };
    let Some(relay) = app.host.screen_relay() else {
        refuse(
            goat2_contracts::AgentSurfaceErrorCode::Unavailable,
            "not_available",
            "this host takes no desktop screen relay",
        );
        return;
    };
    if let Err(refusal) = relay.check_attach(value) {
        let (code, message) = match refusal {
            crate::screen::relay::AttachRefusal::Disabled => (
                goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                "the desktop screen relay is not switched on for this host",
            ),
            crate::screen::relay::AttachRefusal::NotAuthorized => (
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
                "the relay credential is missing or wrong",
            ),
            crate::screen::relay::AttachRefusal::VersionUnsupported => (
                goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition,
                "this host speaks screen relay version 2 only",
            ),
        };
        refuse(code, refusal.reason(), message);
        return;
    }
    let Ok(ClientFrame::DesktopScreenAttach {
        epoch,
        capabilities,
        ..
    }) = serde_json::from_value::<ClientFrame>(value.clone())
    else {
        error(
            tx,
            None,
            Some(req_id),
            "bad_frame",
            "not a valid desktop_screen_attach frame",
        );
        return;
    };
    let sink_tx = tx.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        if sink_tx.inner.is_closed() {
            return false;
        }
        let Ok(text) = serde_json::to_string(&frame) else {
            return false;
        };
        // Request frames are small (url <= 8192); one over the cap is not queued at all.
        if text.len() > limits::HOST_FRAME_MAX_BYTES {
            return false;
        }
        enqueue(
            &sink_tx,
            Outgoing {
                // budgetMs is stamped at write time (up to 10 digits).
                body: Body::Relay {
                    frame: Box::new(frame),
                    len: text.len() + 10,
                    gate,
                },
                live: None,
            },
        );
        !sink_tx.inner.is_closed()
    });
    if let Some(old) = relay_seq.take() {
        relay.detach(old);
    }
    // The answer is queued before the attachment is published, so the desktop always reads it
    // before any request (review r1 P2 on df50d014).
    send(tx, HostFrame::command_ok(req_id, Default::default()));
    // C5-44: a guide is only ever sent to an attachment that listed "permission_guide".
    let guide = capabilities.is_some_and(|c| {
        c.as_slice()
            .iter()
            .any(|cap| cap == crate::screen::relay::PERMISSION_GUIDE_CAPABILITY)
    });
    *relay_seq = Some(relay.attach_with(epoch, sink, guide));
}

/// subscribe_settings: the whole settings at once and after every change (docs/structure/71 I-2).
async fn settings_feed(
    mut rx: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    tx: Tx,
    sub_id: String,
) {
    loop {
        let settings = rx.borrow_and_update().clone();
        send(
            &tx,
            HostFrame::Settings {
                sub_id: sub_id.clone(),
                machine: None,
                settings,
                external_mcp_injection_enabled: Some(true),
            },
        );
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// subscribe_usage: sends the current cached usage snapshot immediately and subsequent changes.
async fn usage_feed(
    mut rx: tokio::sync::watch::Receiver<goat2_contracts::UsageLedgerSnapshot>,
    tx: Tx,
    sub_id: String,
    policy: Arc<push::PushPolicy>,
) {
    loop {
        let snapshot = rx.borrow_and_update().clone();
        send(
            &tx,
            HostFrame::Usage {
                sub_id: sub_id.clone(),
                snapshot: Box::new(snapshot),
            },
        );
        policy.pace().await;
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Largest inbox frame sent whole: the largest WebSocket message a client of this host is held to.
const INBOX_FRAME_MAX_BYTES: usize = limits::WS_MAX_CLIENT_MESSAGE_BYTES;

/// The wire form of one published inbox snapshot: the `items` JSON of the whole list and,
/// built the first time an `acceptParts` subscription needs them, of each C5-20 part. Built once
/// per snapshot ([InboxWires]) and shared by every subscription of every connection, whose queued
/// frames hold it ([Outgoing::Inbox]) until they are written.
struct InboxWire {
    whole: Arc<str>,
    /// None: an item failed to serialize (logged once).
    parts: std::sync::OnceLock<Option<Vec<Arc<str>>>>,
}

impl InboxWire {
    /// The `items` JSON of each part of at most [limits::INBOX_PART_MAX_BYTES] (C5-20).
    fn parts(&self, items: &[goat2_contracts::DecisionItem]) -> Option<&[Arc<str>]> {
        self.parts
            .get_or_init(
                || match split_inbox_parts(items, limits::INBOX_PART_MAX_BYTES) {
                    Ok(parts) => Some(parts),
                    Err(_) => {
                        tracing::error!("an inbox frame failed to split and was not sent");
                        None
                    }
                },
            )
            .as_deref()
    }
}

/// The wire form of each inbox snapshot ([InboxWire]), found here by the subscriptions sending
/// it. The cache holds it weakly: each subscription holds the wire of the list it last sent, so a
/// snapshot's JSON is freed once no subscription holds it (all moved on, or ended), and frames
/// already queued keep their own share of it. An entry whose snapshot or wire is gone is dropped
/// at the next lookup.
#[derive(Default)]
struct InboxWires {
    wires: std::sync::Mutex<Vec<(InboxSnapshot, std::sync::Weak<InboxWireCell>)>>,
    /// Snapshots serialized so far (a test probe).
    built: AtomicU64,
}

impl InboxWires {
    /// The wire form of `items`, serialized by the first subscription that asks for it; the
    /// others wait for it and share it. None: the list failed to serialize (logged once).
    fn wire(&self, items: &crate::core::inbox_feed::InboxItems) -> Option<Arc<InboxWireCell>> {
        let cell = {
            let mut wires = self.wires.lock().unwrap_or_else(|p| p.into_inner());
            // A snapshot nobody holds any more is never asked for again: its allocation stays
            // while a Weak points at it, so its address is not reused by a live one meanwhile.
            wires.retain(|(snapshot, cell)| snapshot.strong_count() > 0 && cell.strong_count() > 0);
            let held = wires
                .iter()
                .find(|(snapshot, _)| std::ptr::eq(snapshot.as_ptr(), Arc::as_ptr(items)))
                .and_then(|(_, cell)| cell.upgrade());
            match held {
                Some(cell) => cell,
                None => {
                    let cell: Arc<InboxWireCell> = Arc::default();
                    wires.push((Arc::downgrade(items), Arc::downgrade(&cell)));
                    cell
                }
            }
        };
        cell.get_or_init(|| {
            self.built.fetch_add(1, Ordering::SeqCst);
            match serde_json::to_string(&items.items) {
                Ok(whole) => Some(InboxWire {
                    whole: whole.into(),
                    parts: std::sync::OnceLock::new(),
                }),
                Err(_) => {
                    tracing::error!("an inbox frame failed to serialize and was not sent");
                    None
                }
            }
        });
        cell.get().is_some_and(Option::is_some).then_some(cell)
    }
}

type InboxWireCell = std::sync::OnceLock<Option<InboxWire>>;
/// A snapshot [InboxWires] keeps a wire for, without keeping the snapshot itself.
type InboxSnapshot = std::sync::Weak<crate::core::inbox_feed::InboxList>;

/// The `items` JSON of non-empty consecutive runs of `items` of at most `max_items_bytes`
/// each (C5-20). Never cuts an item: one whose JSON alone is over `max_items_bytes` travels
/// alone. An empty list is one empty part.
fn split_inbox_parts(
    items: &[goat2_contracts::DecisionItem],
    max_items_bytes: usize,
) -> Result<Vec<Arc<str>>, serde_json::Error> {
    let mut parts = Vec::new();
    let mut current = String::from("[");
    for item in items {
        let item = serde_json::to_string(item)?;
        // The run's items, the comma before this one and the closing bracket.
        if current.len() > 1 && current.len() + 1 + item.len() + 1 > max_items_bytes {
            current.push(']');
            parts.push(Arc::from(std::mem::replace(
                &mut current,
                String::from("["),
            )));
        }
        if current.len() > 1 {
            current.push(',');
        }
        current.push_str(&item);
    }
    current.push(']');
    parts.push(Arc::from(current));
    Ok(parts)
}

/// An `inbox` frame for `sub_id` whose `items` are the shared JSON `items` ([Outgoing::Inbox]):
/// the frame serialized with no items, cut around its empty `items` array. That key appears
/// once: inside the JSON string of an id every quote is escaped.
fn inbox_frame(
    sub_id: &str,
    part: Option<goat2_contracts::InboxPart>,
    unreadable: Option<goat2_contracts::InboxUnreadable>,
    items: &Arc<str>,
) -> Option<Outgoing> {
    const EMPTY_ITEMS: &str = "\"items\":[]";
    let empty = serde_json::to_string(&HostFrame::Inbox {
        sub_id: sub_id.to_owned(),
        items: Vec::new(),
        part,
        unreadable,
    })
    .ok()?;
    let at = empty.find(EMPTY_ITEMS)?;
    let key = EMPTY_ITEMS.len() - 2;
    Some(Outgoing {
        body: Body::Inbox {
            head: empty[..at + key].to_owned(),
            items: Arc::clone(items),
            tail: empty[at + EMPTY_ITEMS.len()..].to_owned(),
        },
        live: None,
    })
}

/// `subscribe_inbox` (docs/structure/71 I-1, v1 DecisionFeed; C5-20 `acceptParts`): every open item at
/// once, then the whole list again after each change the host publishes ([crate::core::inbox_feed]).
///
/// Without `accept_parts`: each frame is the whole list; a list larger than
/// [INBOX_FRAME_MAX_BYTES] is refused once with `not_available` until a list fits again.
/// With `accept_parts`: lists larger than [limits::INBOX_PART_MAX_BYTES] are split back-to-back
/// into `inbox` frames carrying `part: { snapshotId, index, last }` bounded at
/// [limits::INBOX_PART_MAX_BYTES] bytes of `items` JSON per part (single oversized items travel
/// alone without being cut). A part over [limits::HOST_FRAME_MAX_BYTES] (C5-28 rule 4) is never
/// sent: the parts before it go out, then the `payload_too_large` error frame for this `subId`
/// ([over_cap_refusal]), and the subscription ends (no later part, no later list); the client
/// subscribes again with a new `subId`.
///
/// Memory: the list's JSON is built once per snapshot for every subscription ([InboxWires]), and
/// each queued frame shares it ([Outgoing::Inbox]): many subscriptions to a large inbox hold one
/// copy of it, not one each.
/// Projects open requests (`card.needs_you`) from reachable remote peers in `hub` into
/// wire-clamped `DecisionItem`s with authoritative `machine` attribution (`B-F08`).
fn remote_inbox_items_from_cards(hub: &RemoteCards) -> Vec<goat2_contracts::DecisionItem> {
    let answer = hub.answer(None);
    let mut out = Vec::new();
    for machine_answer in answer.machines {
        if !machine_answer.reachable {
            continue;
        }
        let cards: Vec<&goat2_contracts::ThreadCard> = machine_answer
            .changes
            .iter()
            .filter_map(|change| match change {
                CardChange::Changed(card) => Some(card.as_ref()),
                CardChange::Removed { .. } => None,
            })
            .collect();
        let by_id: HashMap<&ThreadId, &goat2_contracts::ThreadCard> =
            cards.iter().map(|card| (&card.id, *card)).collect();
        let node_slug: String = machine_answer
            .machine
            .node_id
            .chars()
            .map(|ch| if ch == ':' { '-' } else { ch })
            .take(64)
            .collect();
        for card in cards {
            let Some(needs) = card.needs_you.as_ref() else {
                continue;
            };
            let durable = needs.kind == goat2_contracts::RequestKind::Decision;
            let prefix = if durable { "decision" } else { "pending" };
            let kind_slug: String = needs
                .kind
                .as_str()
                .chars()
                .map(|ch| if ch == ':' { '-' } else { ch })
                .take(32)
                .collect();
            let id = format!("{prefix}:{}:remote-{node_slug}-{kind_slug}", card.id);
            let parent = card
                .parent
                .as_ref()
                .and_then(|parent| by_id.get(&parent.thread_id).copied());
            let at = card
                .needs_you_at
                .clone()
                .unwrap_or_else(|| card.updated_at.clone());
            let title = if needs.summary.trim().is_empty() {
                card.title.clone()
            } else {
                needs.summary.clone()
            };
            let human_required = matches!(
                needs.kind,
                goat2_contracts::RequestKind::Approval
                    | goat2_contracts::RequestKind::Signin
                    | goat2_contracts::RequestKind::Secret
                    | goat2_contracts::RequestKind::Handoff
                    | goat2_contracts::RequestKind::Unknown(_)
            );
            let mut item = goat2_contracts::DecisionItem {
                machine: Some((*machine_answer.machine).clone()),
                kind: Some(needs.kind.clone()),
                bot_id: card
                    .bot_id
                    .clone()
                    .or_else(|| parent.and_then(|p| p.bot_id.clone())),
                counted: needs.kind != goat2_contracts::RequestKind::UsageLimit,
                dock: None,
                id,
                source: if durable {
                    goat2_contracts::DecisionSource::Decision
                } else {
                    goat2_contracts::DecisionSource::PendingRequest
                },
                from: goat2_contracts::DecisionFrom {
                    thread_id: Some(card.id.clone()),
                    thread_title: Some(card.title.clone()),
                    parent_thread_id: card.parent.as_ref().map(|p| p.thread_id.clone()),
                    parent_thread_title: parent.map(|p| p.title.clone()),
                },
                title,
                context: String::new(),
                options: Vec::new(),
                recommended: None,
                expires_at: None,
                status: goat2_contracts::DecisionStatus::Open,
                answer: None,
                answered_by: None,
                answered_by_label: None,
                created_at: at.clone(),
                updated_at: at,
                human_required,
                routed_to: Some(goat2_contracts::DecisionRoute::Person),
                escalation: None,
                pending: None,
                truncated: true,
            };
            item.clamp_for_wire();
            item.truncated = true;
            out.push(item);
        }
    }
    out
}

/// Merges the local inbox snapshot with live remote peer items from `remote_cards`. Preserves the
/// original `Arc` (and `InboxWires` zero-copy wire cache) when no remote peer items exist.
fn merge_inbox_with_remote(
    local: &crate::core::inbox_feed::InboxItems,
    remote_cards: Option<&Arc<RemoteCards>>,
) -> crate::core::inbox_feed::InboxItems {
    let Some(hub) = remote_cards else {
        return local.clone();
    };
    let remote = remote_inbox_items_from_cards(hub);
    if remote.is_empty() && local.items.iter().all(|item| item.machine.is_none()) {
        return local.clone();
    }
    let mut items: Vec<goat2_contracts::DecisionItem> = local
        .items
        .iter()
        .filter(|item| item.machine.is_none())
        .cloned()
        .collect();
    items.extend(remote);
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
    Arc::new(crate::core::inbox_feed::InboxList {
        items,
        unreadable: local.unreadable.clone(),
    })
}

#[cfg(test)]
async fn inbox(
    rx: tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>,
    tx: Tx,
    sub_id: String,
    accept_parts: bool,
    wires: Arc<InboxWires>,
) {
    inbox_with_remote(rx, None, tx, sub_id, accept_parts, wires).await;
}

async fn inbox_with_remote(
    mut rx: tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>,
    remote_cards: Option<Arc<RemoteCards>>,
    tx: Tx,
    sub_id: String,
    accept_parts: bool,
    wires: Arc<InboxWires>,
) {
    let full = tx.unbounded();
    // Subscribe to remote card events BEFORE reading the initial snapshot so no peer change is
    // missed between initial merge and the select loop.
    let mut remote_rx = remote_cards.as_ref().map(|hub| hub.subscribe());
    let mut last: Option<crate::core::inbox_feed::InboxItems> = None;
    // The wire form of `last`, held (never read) so other subscriptions sending it share it
    // ([InboxWires]).
    let mut _last_wire: Option<Arc<InboxWireCell>> = None;
    let mut snapshot_seq: u64 = 0;
    // The client was told the current list is too large (until one fits); the host logged it.
    let (mut refused, mut warned) = (false, false);
    // The client was told the inbox cannot be read (until a list is read again, C5-30).
    let mut unreadable = false;
    loop {
        if !tx.has_burst_room() {
            tx.wait_drained().await;
        }
        let state = rx.borrow_and_update().clone();
        let local_items = match state {
            Ok(items) => {
                unreadable = false;
                items
            }
            // Once per failure: the subscription stays open, the client keeps the list it has,
            // and the next list read goes out as usual.
            Err(err) => {
                if !unreadable {
                    error(
                        &full,
                        Some(sub_id.clone()),
                        None,
                        "store_error",
                        err.to_string(),
                    );
                    unreadable = true;
                }
                // The next list read goes out even when it equals the one sent before the
                // failure: it tells the client the inbox is current again (C5-30).
                last = None;
                _last_wire = None;
                if rx.changed().await.is_err() {
                    return;
                }
                continue;
            }
        };
        let items = merge_inbox_with_remote(&local_items, remote_cards.as_ref());
        if last
            .as_ref()
            .is_none_or(|sent| !Arc::ptr_eq(sent, &items) && **sent != *items)
        {
            let wire_cell = wires.wire(&items);
            let wire = wire_cell
                .as_ref()
                .and_then(|cell| cell.get())
                .and_then(Option::as_ref);
            let single_limit = if accept_parts {
                limits::INBOX_PART_MAX_BYTES
            } else {
                INBOX_FRAME_MAX_BYTES
            };
            match wire.and_then(|wire| {
                let frame = inbox_frame(&sub_id, None, items.unreadable.clone(), &wire.whole)?;
                Some((wire, frame))
            }) {
                Some((wire, frame)) if frame.len() > single_limit && accept_parts => {
                    if let Some(parts) = wire.parts(items.as_ref()) {
                        snapshot_seq += 1;
                        let snapshot_id = format!("s-{snapshot_seq}");
                        let total = parts.len();
                        let mut frames = Vec::with_capacity(total);
                        // C5-28 rule 4: the first part over the cap ends this snapshot.
                        let mut over_cap: Option<usize> = None;
                        let mut ok = true;
                        for (idx, part) in parts.iter().enumerate() {
                            let last = idx + 1 == total;
                            let meta = goat2_contracts::InboxPart {
                                snapshot_id: snapshot_id.clone(),
                                index: u32::try_from(idx).unwrap_or(u32::MAX),
                                last,
                            };
                            // C5-31: the unreadable threads ride on the last part only.
                            let unreadable = last.then(|| items.unreadable.clone()).flatten();
                            match inbox_frame(&sub_id, Some(meta), unreadable, part) {
                                Some(frame) if frame.len() > limits::HOST_FRAME_MAX_BYTES => {
                                    over_cap = Some(frame.len());
                                    break;
                                }
                                Some(frame) => frames.push(frame),
                                None => {
                                    tracing::error!(
                                        "a chunked inbox frame failed to serialize and was not sent"
                                    );
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            for frame in frames {
                                enqueue(&full, frame);
                            }
                            if let Some(bytes) = over_cap {
                                send(
                                    &full,
                                    over_cap_refusal(
                                        Some("inbox"),
                                        bytes,
                                        Some(sub_id.clone()),
                                        None,
                                    ),
                                );
                                tx.burst_done();
                                return;
                            }
                            tx.burst_done();
                            refused = false;
                        }
                    }
                }
                Some((_, frame)) if frame.len() > INBOX_FRAME_MAX_BYTES => {
                    if !warned {
                        tracing::warn!(
                            items = items.len(),
                            bytes = frame.len(),
                            "an inbox frame is larger than a WebSocket message; not sent"
                        );
                        warned = true;
                    }
                    if !refused {
                        error(
                            &full,
                            Some(sub_id.clone()),
                            None,
                            "not_available",
                            "the inbox is too large to send in one frame",
                        );
                        refused = true;
                    }
                }
                Some((_, frame)) => {
                    enqueue(&full, frame);
                    tx.burst_done();
                    refused = false;
                }
                None => tracing::error!("an inbox frame failed to serialize and was not sent"),
            }
            last = Some(items);
            _last_wire = wire_cell;
        }
        match remote_rx.as_mut() {
            Some(remote) => {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    event = remote.recv() => {
                        match event {
                            Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                                // Coalesce any immediately queued remote card updates into one merge.
                                while matches!(
                                    remote.try_recv(),
                                    Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_))
                                ) {}
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                remote_rx = None;
                            }
                        }
                    }
                }
            }
            None => {
                if rx.changed().await.is_err() {
                    return;
                }
            }
        }
    }
}

/// `subscribe_attention` (docs/structure/71 I-2, v1 channel attention stream): the events after the
/// client's `afterSequence` (all when absent) in pages, oldest first, then each new event as it
/// is written; one frame per page, none while there is nothing new.
///
/// The task remembers the last sequence it sent and reads the next page after it, on subscribe
/// and whenever the host's newest sequence changes, until a page comes back empty. Before each
/// page it waits until the connection's queue is under half its cap, and a page goes out whole
/// (never dropped), so a client that reads slowly resumes from its last sent sequence once it
/// drains: no backlog piles up in the queue, and no event is skipped or sent twice. A page is
/// read in spawn_blocking (the host's first read loads its event file); a read that fails ends
/// the subscription with a store_error for its subId.
///
/// The host keeps the newest 500 events for 7 days; events a client was behind on when they were
/// pruned are reported on the next frame as `gap {from, to}` (C5-22), measured from the
/// client's afterSequence (0 included) or its last sent event (a first page without
/// afterSequence has no gap), and logged at warn. As for every feed here, frames a replaced or
/// unsubscribed task had already queued are never written ([Sub]), so a reused subId gets only
/// its new subscription's frames.
async fn attention(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    after: Option<u64>,
) {
    let full = tx.unbounded();
    let mut last = after.unwrap_or(0);
    // The client has a position to measure a gap from: the afterSequence it gave (0 included),
    // or, without one, the first page this subscription sent.
    let mut cursor = after.is_some();
    loop {
        rx.borrow_and_update();
        loop {
            if !tx.has_burst_room() {
                tx.wait_drained().await;
            }
            let h = host.clone();
            let from = last;
            let Ok(Ok(page)) = tokio::task::spawn_blocking(move || h.attention_after(from)).await
            else {
                // The subscription ends; the client is told, so it never takes the silence for
                // an idle feed (it may subscribe again from its last sequence).
                tracing::error!("an attention read failed; the subscription ends");
                error(
                    &full,
                    Some(sub_id),
                    None,
                    "store_error",
                    "the attention feed stopped: reading its events failed",
                );
                return;
            };
            // C5-22 (C5-29 wording): the store names the lost span right after the position in
            // the same step as the page (from its recorded lost ranges; numbers that never had an
            // event are no loss), so the feed only forwards it. A gap counts only from a position
            // the client has: its afterSequence (0 included) or the last sent event; a first
            // page without afterSequence asked for every kept event and carries none.
            let lost = page.gap.filter(|gap| gap.to > last);
            let gap = lost
                .filter(|_| cursor)
                .map(|gap| goat2_contracts::AttentionGap {
                    from: gap.from.max(last + 1),
                    to: gap.to,
                });
            // Past the lost span either way (also when the gap is not the client's to hear).
            let floor = lost.map_or(last, |gap| gap.to);
            // Only what follows the position and the gap (a page never goes back).
            let events: Vec<_> = page
                .events
                .into_iter()
                .filter(|e| e.sequence > floor)
                .collect();
            let Some(newest) = events.last().map(|e| e.sequence).or(lost.map(|g| g.to)) else {
                break;
            };
            if events.is_empty() && gap.is_none() {
                // A lost span this subscription has no position for: move past it quietly and
                // read on, never stall on it.
                last = newest;
                continue;
            }
            if let Some(gap) = gap {
                tracing::warn!(
                    sub_id = %sub_id,
                    from = gap.from,
                    to = gap.to,
                    "attention events were lost before this subscription got them"
                );
            }
            last = newest;
            cursor = true;
            send(
                &full,
                HostFrame::Attention {
                    sub_id: sub_id.clone(),
                    events,
                    gap,
                },
            );
            tx.burst_done();
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// A connection's providers subscriptions by subId: a flush asks the subscription's task to send
/// the list now if it has not sent the current one yet, and answers once it has.
type ProvidersFlush =
    Arc<std::sync::Mutex<HashMap<String, mpsc::UnboundedSender<oneshot::Sender<()>>>>>;

/// Every providers subscription the connection has now sends the current list (also when it did
/// not change: the web port waits for a providers frame after its refresh request) and this
/// returns once each has queued it; frames go out in queue order, so before anything sent next.
/// No timeout: a subscription task only queues a frame (never blocks), and one that ended or
/// was aborted (unsubscribed, replaced) drops its flush receiver, which ends its wait at once.
async fn flush_providers(subs: &ProvidersFlush) {
    let waits: Vec<oneshot::Receiver<()>> = subs
        .lock()
        .expect("providers subs")
        .values()
        .filter_map(|flush| {
            let (done, wait) = oneshot::channel();
            flush.send(done).ok().map(|()| wait)
        })
        .collect();
    for wait in waits {
        let _ = wait.await;
    }
}

/// `subscribe_providers`: the whole list once it exists, then again on every change and on
/// every flush (refresh_providers, before it answers). This task is the only sender of the
/// subscription's frames and always sends the newest list, so a list never follows a newer one.
async fn providers(
    mut rx: tokio::sync::watch::Receiver<crate::providers::ProviderList>,
    tx: Tx,
    sub_id: String,
    mut flush: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
    provider_handoff: bool,
) {
    let send_current = |rx: &mut tokio::sync::watch::Receiver<crate::providers::ProviderList>| {
        let list = rx.borrow_and_update().clone();
        if let Some(providers) = list {
            send(
                &tx.unbounded(),
                HostFrame::Providers {
                    sub_id: sub_id.clone(),
                    machine: None,
                    providers,
                    provider_handoff,
                },
            );
        }
    };
    send_current(&mut rx);
    loop {
        tokio::select! {
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                send_current(&mut rx);
            }
            Some(done) = flush.recv() => {
                send_current(&mut rx);
                let _ = done.send(());
            }
        }
    }
}

/// Which card each thread was last sent at, for one cards subscription.
///
/// Each card is judged against its own thread's last one, never against the newest card of any
/// thread. That rule dates from when live cards could arrive out of cardSeq order (a global
/// high-water mark dropped thread X's card 9 after Y's card 10; lane D, Part 1 demo criterion 2).
/// Live cards now arrive in cardSeq order (core::card_forward); the rule stays, and it also
/// drops a live card the store answer already covered. The cursor handed to the client is the
/// store's ([cards_answer]).
#[derive(Debug, Default)]
struct CardsSeen {
    /// Cards at or below this are covered: while the store answer goes out, the client's resume
    /// cursor (its cache has them); after it, the answer's own cursor ([cards_answer]): the
    /// answer holds every change up to that cursor, a deletion included. A live card at or below
    /// it was numbered before the answer's read and only arrived late (the card relay runs
    /// behind the store); sent after cards_caught_up it would bring back a thread the answer
    /// already showed deleted.
    floor: u64,
    by_thread: HashMap<ThreadId, u64>,
}

impl CardsSeen {
    fn from_cursor(floor: u64) -> Self {
        Self {
            floor,
            by_thread: HashMap::new(),
        }
    }

    /// The subscriber already has this card version (a [CardUpdate::Refreshed] re-send of it).
    fn has(&self, thread: &ThreadId, card_seq: u64) -> bool {
        card_seq
            <= self
                .by_thread
                .get(thread)
                .copied()
                .unwrap_or(0)
                .max(self.floor)
    }

    /// True when this card (or removal) is newer than what the thread was last sent at.
    fn fresh(&mut self, thread: &ThreadId, card_seq: u64) -> bool {
        let seen = self
            .by_thread
            .get(thread)
            .copied()
            .unwrap_or(0)
            .max(self.floor);
        if card_seq <= seen {
            return false;
        }
        self.by_thread.insert(thread.clone(), card_seq);
        true
    }
}

/// `subscribe_projects` (C5-2c): the whole list of live projects at once, then again after every change.
async fn projects(
    mut rx: tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>,
    tx: Tx,
    sub_id: String,
) {
    loop {
        let projects = rx.borrow_and_update().clone();
        send(
            &tx.unbounded(),
            HostFrame::Projects {
                sub_id: sub_id.clone(),
                projects,
            },
        );
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// The whole host status at subscribe and after every change (lane C's host_status; never
/// stored). Changes coalesce: a burst of admission changes sends the latest value once.
async fn host_status(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    push: bool,
    local: bool,
    policy: Arc<push::PushPolicy>,
) {
    let mut providers = host.watch_providers();
    let mut settings = host.watch_settings();
    let mut lan = host.watch_lan_connections();
    let mut providers_open = true;
    let mut last: Option<(
        crate::api::HostStatusValue,
        Option<goat2_contracts::DevImportStatus>,
        Option<goat2_contracts::LanConnectionsStatus>,
    )> = None;
    loop {
        rx.borrow_and_update();
        if let Some(value) = host.host_status() {
            let dev_import = host.dev_import_status();
            // Connections on this network change on their own watch (lease, Pen's report): part of the compared value,
            // so that wake sends (slice 2b review r1).
            let lan_connections = host.lan_connections_status();
            let current = (value, dev_import, lan_connections);
            if last.as_ref() != Some(&current) {
                let (value, dev_import, lan_connections) = &current;
                send(
                    &tx,
                    HostFrame::HostStatus {
                        sub_id: sub_id.clone(),
                        // P1 backlog 2026-12-03: whether each provider instance reaches its model route.
                        provider_routes: value.provider_routes.clone(),
                        git_text_generation: value.git_text_generation,
                        pressure: value.pressure.clone(),
                        disk: value.disk.clone(),
                        admission: value.admission.clone(),
                        folders_not_responding: value.folders_not_responding.clone(),
                        // R-D phones: present when this host keeps a phone list, the same test subscribe_phones uses;
                        // without it the desktop's Settings > Devices pairing section stays Planned (apps/web DevicesSection).
                        phones: host.phones().map(|_| goat2_contracts::PhoneCapacity {
                            max: goat2_contracts::MAX_PHONES as u8,
                        }),
                        workspace_files_thread_scope: true,
                        remote_panels: true,
                        remote_mark_read: true,
                        remote_thread_commands: true,
                        remote_delete_archive: true,
                        remote_side_chat_fork: true,
                        remote_more_thread_commands: true,
                        remote_thread_workspace: true,
                        remote_remove_worktree: true,
                        // Lane WC: background cleanup answers and storage_cleanup_run frames, on a host
                        // that publishes run state (the same hook the cleanup feed uses).
                        storage_cleanup_background: host.watch_storage_cleanup_run().is_some(),
                        remote_merge_and_receipts: true,
                        soft_delete_receipts: host.soft_delete_receipts(),
                        remote_settings: true,
                        // R2 remote parity S1: provider install, cancel and sign-out for another machine.
                        remote_provider_setup: true,
                        remote_provider_flows: true,
                        // R2 remote parity S2: Settings > Skills & MCP for another machine.
                        remote_skills_mcp: true,
                        // P6-K: keybindings_get / keybindings_save / keybindings_updated (Settings > Shortcuts).
                        keybindings: host.watch_keybindings().is_some(),
                        storage_measure: local
                            && cfg!(any(target_os = "linux", target_os = "macos"))
                            && host.storage_measure_dir().is_some(),
                        remote_secret_answers: true,
                        // lane goat2_decision_free_text: a typed answer to a durable decision.
                        // The actor takes resolve_request answered + text on a decision, and
                        // decision.answer takes text (goat2-host-core bot/decisions.rs).
                        decision_free_text: true,
                        // lane goat2_perf_host_push: the push budget (set_push, set_cards_open, subscribe_cards.options)
                        push,
                        remote_assets: true,
                        remote_skills: true,
                        // backlog P1.md:318: goat2-host-checkpoint keeps the revert markers
                        // (threads/<id>/checkpoints/reverts.json) and vcs_diff sends them.
                        checkpoint_revert_markers: true,
                        remote_preview: true,
                        // lane goat2_p6_fleet_usage: subscribe_fleet_usage (every machine's provider limits).
                        fleet_usage: host.serves_fleet_usage(),
                        // v1 KeepAwake.ts:27: capability depends on the host platform.
                        keep_awake_while_agents_work: crate::keep_awake::supports_keep_awake(
                            std::env::consts::OS,
                        ),
                        // GOAT Artifacts P1-B: capability artifacts/1 (the store is open).
                        artifacts: host.watch_artifacts().is_some(),
                        // docs/design/pen-lan-off.md: connections on this network, where the host drives Pen's switch.
                        lan_connections: lan_connections.clone(),
                        // C5-47: true when this host runs the real computer-use engine.
                        computer_use_apps: host.serves_computer_use_apps(),
                        // G37: true when this host answers zero-prompt list_desktop_apps.
                        desktop_apps: host.serves_desktop_apps(),
                        // C5-38: where the host answers computer_use_permissions (crate::cua::status).
                        computer_use_permissions: host.serves_computer_use_permissions(),
                        // C5-44: macOS, relay served and a desktop that listed "permission_guide"
                        // attached (attach and detach wake this feed).
                        computer_use_permission_guide: host
                            .screen_relay()
                            .is_some_and(|relay| relay.serves_permission_guide()),
                        // P3-S: the desktop attaches only when this host serves the relay (the switch).
                        screen_relay: host.screen_relay().is_some_and(|relay| relay.serves()),
                        screen_relay_ready: value.screen_relay_ready,
                        screen_relay_owner_metadata: false,
                        // P3-G: forge/PR capability switch (true when this host has a forge service).
                        forge: host.serves_forge(),
                        // Live VCS status/branch subscriptions + isolated upstream refresh.
                        vcs_live_status: host.forge().is_some(),
                        // PR card state / watch toggle / refresh broadcast capability switch.
                        thread_pr_tracking: true,
                        git_pull: host.serves_forge(),
                        // CORE-P6-SECRETS-FIX: managed secrets vault capability switch.
                        secrets: host.serves_secrets(),
                        // S4a: Slack settings and the Socket Mode bridge.
                        slack_channel: host.serves_slack_channel(),
                        // CQ remote @thread context resolution capability.
                        remote_thread_context: host.serves_remote_thread_context(),
                        // lane goat2_p7_host_events S2: stall notices and work_stall_wait.
                        bot_stall_alerts: host.serves_bot_stall_alerts(),
                        bot_stall_stop: host.serves_bot_stall_stop(),
                        // lane goat2_p7_host_events S5: bot work rows.
                        bot_work_ledger: host.serves_bot_work_ledger(),
                        // Add a machine over SSH (lane goat2_ssh_fleet_connect): ssh_hosts_list / ssh_connect / ssh_forget.
                        ssh_connect: host.serves_ssh_connect(),
                        bot_proposals: host.serves_bot_proposals(),
                        // This tailnet's machines not in this fleet (Part 10 #2a): tailnet_peers_list.
                        tailnet_peers: host.serves_tailnet_peers(),
                        // Joining with a six-digit code (Part 10 #2b, Pen v1.10): the start/finish/answer commands, and
                        // the machines waiting to join through this one (the Home's dock).
                        code_join: host.serves_code_join(),
                        code_joins: host.code_joins(),
                        // lane goat2_p7_host_events S1: update_bot.tools is kept.
                        bot_tools: host.serves_bot_tools(),
                        // Part 10 first run and account menu: identity_read / identity_set.
                        machine_identity: host.serves_machine_identity(),
                        // N10 Dev-to-Nightly/Release import offer (owner sessions: local UI + owner-paired Pen).
                        dev_import: dev_import.clone(),
                        pull_request_methods: if host.serves_forge() {
                            [
                                "pull_request_list",
                                "pull_request_search",
                                "pull_request_get",
                                "thread_pull_request",
                                "link_thread_pull_request",
                                "unlink_thread_pull_request",
                                "subscribe_pull_request",
                                "pull_request_capabilities",
                                "pull_request_run_action",
                                "pull_request_update",
                                "pull_request_comment",
                                "pull_request_update_comment",
                                "pull_request_submit_review",
                                "pull_request_reply_thread",
                                "pull_request_set_thread_resolution",
                                "pull_request_set_reaction",
                                "pull_request_set_file_viewed",
                                "pull_request_reviewer_candidates",
                                "pull_request_request_reviewers",
                                "pull_request_assignee_candidates",
                                "pull_request_set_assignees",
                                "pull_request_label_candidates",
                                "pull_request_base_candidates",
                                "pull_request_set_labels",
                                "pull_request_check_log",
                                "pull_request_workflow_runs",
                                "pull_request_timeline",
                                "pull_request_viewed_files",
                                "pull_request_diff",
                                "pull_request_diff_file_contents",
                                "pull_request_linked_threads",
                                "git_prepare_pull_request_thread",
                                "pull_request_list_filters",
                            ]
                            .into_iter()
                            .map(str::to_owned)
                            .collect()
                        } else {
                            Vec::new()
                        },
                        bot_model_policy: host.bot_model_policy(),
                    },
                );
                last = Some(current);
                policy.pace().await;
            }
        }
        tokio::select! {
            change = rx.changed() => if change.is_err() { return; },
            change = providers.changed(), if providers_open => if change.is_err() { providers_open = false; },
            change = async { match &mut settings { Some(s) => s.changed().await, None => std::future::pending().await } } => if change.is_err() { settings = None; },
            change = async { match &mut lan { Some(l) => l.changed().await, None => std::future::pending().await } } => if change.is_err() { lan = None; },
        }
    }
}

/// C5-37 storage cleanup (v1 `server.getStorageCleanupReport`, a stream of the latest report or
/// null): the report on subscribe (absent until a run finishes) and again on every change. Lane WC:
/// then every run state this subscriber has not sent yet, in publish order (the runs that ended last,
/// then the latest run), so a run's end is never lost when the next run starts before this task woke.
/// A run's end publishes its report first; before sending an ended run the report is checked again,
/// so the report that run made goes out before the run's end.
/// The error code that ends a `subscribe_artifacts` feed which missed changes: the client lists
/// artifacts again and subscribes again.
const ARTIFACTS_RESYNC: &str = "artifacts_resync";

/// subscribe_artifacts (GOAT Artifacts P1-B): one `artifact_updated` per committed artifact change,
/// through the connection's capped sender. A client that falls behind (a frame dropped over the
/// queue cap, or the host channel lagged) is never left silently stale: once it has read its queue
/// down, it gets `error {subId, code: artifacts_resync}` and the feed ends.
async fn artifacts_feed(
    mut rx: tokio::sync::broadcast::Receiver<goat2_host_ports::api::ArtifactUpdate>,
    tx: Tx,
    sub_id: String,
) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match rx.recv().await {
            Ok(update) => {
                send(
                    &tx,
                    HostFrame::ArtifactUpdated {
                        sub_id: sub_id.clone(),
                        artifact: update.artifact,
                        deleted: update.deleted,
                    },
                );
                if tx.behind() {
                    break;
                }
            }
            Err(RecvError::Lagged(_)) => break,
            Err(RecvError::Closed) => return,
        }
    }
    tx.wait_drained().await;
    error(
        &tx,
        Some(sub_id),
        None,
        ARTIFACTS_RESYNC,
        "artifact changes were missed; list artifacts again and subscribe again",
    );
}

async fn storage_cleanup_feed(
    mut rx: tokio::sync::watch::Receiver<
        Option<std::sync::Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
    >,
    mut runs: Option<goat2_host_ports::api::StorageCleanupRunWatch>,
    tx: Tx,
    sub_id: String,
) {
    use goat2_contracts::storage_cleanup::StorageCleanupRunState;
    let send_report = |rx: &mut tokio::sync::watch::Receiver<
        Option<std::sync::Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
    >| {
        let report = rx.borrow_and_update().clone();
        send(
            &tx,
            HostFrame::StorageCleanupReport {
                sub_id: sub_id.clone(),
                report: report.map(|r| (*r).clone()),
            },
        );
    };
    let mut sent = 0u64;
    let mut send_runs = |runs: &mut goat2_host_ports::api::StorageCleanupRunWatch,
                         rx: &mut tokio::sync::watch::Receiver<_>| {
        let pending = runs.borrow_and_update().since(sent);
        for (seq, run) in pending {
            if run.state != StorageCleanupRunState::Running && rx.has_changed().unwrap_or(false) {
                send_report(rx);
            }
            send(
                &tx,
                HostFrame::StorageCleanupRun {
                    sub_id: sub_id.clone(),
                    run: (*run).clone(),
                },
            );
            sent = seq;
        }
    };
    send_report(&mut rx);
    if let Some(runs) = runs.as_mut() {
        send_runs(runs, &mut rx);
    }
    loop {
        // `changed()` marks what it waited for as seen, so remember which one woke.
        let (report_woke, run_woke) = match runs.as_mut() {
            Some(runs) => tokio::select! {
                changed = rx.changed() => match changed { Ok(()) => (true, false), Err(_) => return },
                changed = runs.changed() => match changed { Ok(()) => (false, true), Err(_) => return },
            },
            None => match rx.changed().await {
                Ok(()) => (true, false),
                Err(_) => return,
            },
        };
        if report_woke || rx.has_changed().unwrap_or(false) {
            send_report(&mut rx);
        }
        if let Some(runs) = runs.as_mut()
            && (run_woke || runs.has_changed().unwrap_or(false))
        {
            send_runs(runs, &mut rx);
        }
    }
}

/// This machine's phones (R-D phones slice 3b): the whole list on subscribe and on every change, then a
/// phone_pairing for every pairing still waiting (so a reconnect mid-pairing shows it again, R-E), then each
/// pairing as it starts and ends. Local UI socket only (the peer router refuses the frame; the phone router never
/// allows it).
async fn phones_feed(phones: Arc<crate::phones::Phones>, tx: Tx, sub_id: String) {
    use crate::phones::{PairingEvent, PairingView};
    let pairing = |v: PairingView| HostFrame::PhonePairing {
        sub_id: sub_id.clone(),
        pairing_id: v.pairing_id,
        invite_id: v.invite_id,
        code: v.code,
        name: v.name,
        platform: v.platform,
        expires_at: v.expires_at,
    };
    let mut rx = phones.subscribe();
    // before the snapshot of the waiting pairings, so none starts or ends unseen in between
    let mut events = phones.pairing_events();
    let mut shown = std::collections::BTreeSet::new();
    let rows = rx.borrow_and_update().clone();
    send(
        &tx,
        HostFrame::Phones {
            sub_id: sub_id.clone(),
            phones: rows,
        },
    );
    for view in phones.waiting() {
        shown.insert(view.pairing_id.clone());
        send(&tx, pairing(view));
    }
    loop {
        tokio::select! {
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                let rows = rx.borrow_and_update().clone();
                send(&tx, HostFrame::Phones { sub_id: sub_id.clone(), phones: rows });
            }
            event = events.recv() => match event {
                Ok(PairingEvent::Started(view)) => {
                    if shown.insert(view.pairing_id.clone()) {
                        send(&tx, pairing(view));
                    }
                }
                Ok(PairingEvent::Ended { pairing_id, outcome }) => {
                    shown.remove(&pairing_id);
                    send(&tx, HostFrame::PhonePairingEnded { sub_id: sub_id.clone(), pairing_id, outcome });
                }
                // fell behind: show what waits now; one shown that no longer waits has ended (how is not known
                // any more, and the list feed shows an accepted phone)
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let waiting = phones.waiting();
                    let gone: Vec<String> = shown
                        .iter()
                        .filter(|id| !waiting.iter().any(|v| &v.pairing_id == *id))
                        .cloned()
                        .collect();
                    for pairing_id in gone {
                        shown.remove(&pairing_id);
                        send(&tx, HostFrame::PhonePairingEnded {
                            sub_id: sub_id.clone(),
                            pairing_id,
                            outcome: goat2_contracts::PhonePairingOutcome::Expired,
                        });
                    }
                    for view in waiting {
                        if shown.insert(view.pairing_id.clone()) {
                            send(&tx, pairing(view));
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

/// The whole fleet at subscribe and after every change (lane C's fleet frame; never stored).
/// Wakes with the host status (each machine reading and admission change); an unchanged
/// snapshot is not resent, so an idle machine costs one frame per changed reading.
async fn fleet(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    policy: Arc<push::PushPolicy>,
) {
    let mut last = None;
    loop {
        rx.borrow_and_update();
        match host.fleet() {
            Some(Ok(snapshot)) if last.as_ref() != Some(&snapshot) => {
                send(
                    &tx,
                    HostFrame::Fleet {
                        sub_id: sub_id.clone(),
                        snapshot: snapshot.clone(),
                    },
                );
                last = Some(snapshot);
                policy.pace().await;
            }
            // The feed is off on this host: refuse once with the reason, as an unserved feed does.
            Some(Err(reason)) => {
                error(&tx, Some(sub_id), None, "not_available", &reason);
                return;
            }
            _ => {}
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Pure projection from a full [goat2_contracts::FleetSnapshot] to compact per-machine summaries
/// (sorted deterministically by `machine.node_id`) and the snapshot's alert count.
/// Unknown counts stay `None` (never fabricated as a measured 0).
pub(crate) fn project_fleet_summary(
    snapshot: &goat2_contracts::FleetSnapshot,
) -> (Vec<goat2_contracts::FleetMachineSummary>, u32) {
    let mut machines: Vec<goat2_contracts::FleetMachineSummary> = snapshot
        .machines
        .iter()
        .map(|m| {
            let running = m
                .work
                .as_ref()
                .map(|w| w.running)
                .or_else(|| m.sample.as_ref().map(|s| s.admission.running));
            let waiting = m
                .work
                .as_ref()
                .map(|w| w.attention)
                .or_else(|| m.sample.as_ref().map(|s| s.admission.waiting));
            let threads = m
                .work
                .as_ref()
                .map(|w| w.running.saturating_add(w.attention))
                .or_else(|| {
                    m.sample
                        .as_ref()
                        .map(|s| s.admission.running.saturating_add(s.admission.waiting))
                });
            let agents = m.work.as_ref().map(|w| w.agents.len() as u32);
            let cached = m.cached.filter(|c| *c);
            goat2_contracts::FleetMachineSummary {
                machine: m.status.machine.clone(),
                state: m.status.state.clone(),
                path: m.status.path.clone(),
                running,
                waiting,
                threads,
                agents,
                cached,
                last_seen_at: m.status.last_seen_at.clone(),
                version: m.status.version.clone(),
            }
        })
        .collect();
    machines.sort_by(|a, b| a.machine.node_id.cmp(&b.machine.node_id));
    (machines, snapshot.alerts.len() as u32)
}

/// Compare two compact machine summaries ignoring `last_seen_at` ticks alone so periodic
/// status refreshes that only bump the heartbeat timestamp never trigger spurious deltas.
fn summary_eq_for_delta(
    a: &goat2_contracts::FleetMachineSummary,
    b: &goat2_contracts::FleetMachineSummary,
) -> bool {
    a.machine == b.machine
        && a.state == b.state
        && a.path == b.path
        && a.running == b.running
        && a.waiting == b.waiting
        && a.threads == b.threads
        && a.agents == b.agents
        && a.cached == b.cached
        && a.version == b.version
}

/// Pure incremental diff between two compact fleet summaries. Returns `None` when nothing in the
/// compact summary changed (zero churn on telemetry-only or `lastSeenAt`-only ticks).
pub(crate) fn diff_fleet_summary(
    prev_machines: &BTreeMap<String, goat2_contracts::FleetMachineSummary>,
    prev_alert_count: u32,
    next_machines: &BTreeMap<String, goat2_contracts::FleetMachineSummary>,
    next_alert_count: u32,
) -> Option<(
    Vec<goat2_contracts::FleetMachineSummary>,
    Vec<String>,
    Option<u32>,
)> {
    let updated: Vec<goat2_contracts::FleetMachineSummary> = next_machines
        .iter()
        .filter(|(id, summary)| {
            prev_machines
                .get(*id)
                .is_none_or(|prev| !summary_eq_for_delta(prev, summary))
        })
        .map(|(_, summary)| summary.clone())
        .collect();
    let removed: Vec<String> = prev_machines
        .keys()
        .filter(|id| !next_machines.contains_key(*id))
        .cloned()
        .collect();
    let alert_count = (next_alert_count != prev_alert_count).then_some(next_alert_count);
    if updated.is_empty() && removed.is_empty() && alert_count.is_none() {
        None
    } else {
        Some((updated, removed, alert_count))
    }
}

/// Compact fleet feed (`subscribe_fleet_summary`): sends `fleet_summary` on the first snapshot,
/// then incremental `fleet_delta` frames only when a machine's summary fields, membership, or
/// alert count actually change.
async fn fleet_summary(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    policy: Arc<push::PushPolicy>,
) {
    let mut state: Option<(
        BTreeMap<String, goat2_contracts::FleetMachineSummary>,
        u32,
        u64,
    )> = None;
    loop {
        rx.borrow_and_update();
        match host.fleet() {
            Some(Ok(snapshot)) => {
                let (machines, alert_count) = project_fleet_summary(&snapshot);
                let next_map: BTreeMap<String, goat2_contracts::FleetMachineSummary> = machines
                    .iter()
                    .cloned()
                    .map(|m| (m.machine.node_id.clone(), m))
                    .collect();
                match &mut state {
                    None => {
                        send(
                            &tx,
                            HostFrame::FleetSummary {
                                sub_id: sub_id.clone(),
                                seq: 1,
                                machines,
                                alert_count,
                            },
                        );
                        state = Some((next_map, alert_count, 1));
                    }
                    Some((prev_map, prev_alerts, seq)) => {
                        if let Some((updated, removed, delta_alert_count)) =
                            diff_fleet_summary(prev_map, *prev_alerts, &next_map, alert_count)
                        {
                            *seq = seq.saturating_add(1);
                            send(
                                &tx,
                                HostFrame::FleetDelta {
                                    sub_id: sub_id.clone(),
                                    seq: *seq,
                                    updated,
                                    removed,
                                    alert_count: delta_alert_count,
                                },
                            );
                            *prev_map = next_map;
                            *prev_alerts = alert_count;
                            policy.pace().await;
                        }
                    }
                }
            }
            Some(Err(reason)) => {
                error(&tx, Some(sub_id), None, "not_available", &reason);
                return;
            }
            None => {}
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Every machine's provider limits (lane goat2_p6_fleet_usage): `fleet_usage` once, then a
/// `fleet_usage_delta` with only the machines whose readings changed (or left). Wakes with host
/// status (each machine's 15 s status read) and this machine's providers list; a wake that changes
/// no reading sends nothing, so CPU samples and last-seen ticks cost no frame. Paced like the
/// fleet feeds.
async fn fleet_usage(
    host: Arc<dyn WsHost>,
    mut status: tokio::sync::watch::Receiver<u64>,
    mut providers: tokio::sync::watch::Receiver<crate::providers::ProviderList>,
    tx: Tx,
    sub_id: String,
    policy: Arc<push::PushPolicy>,
) {
    let mut sent: Option<(BTreeMap<String, goat2_contracts::FleetMachineUsage>, u64)> = None;
    loop {
        status.borrow_and_update();
        providers.borrow_and_update();
        match host.fleet_usage() {
            Some(Ok(machines)) => {
                let next = goat2_fleet::usage::by_node(machines);
                match &mut sent {
                    None => {
                        send(
                            &tx,
                            HostFrame::FleetUsage {
                                sub_id: sub_id.clone(),
                                seq: 1,
                                machines: next.values().cloned().collect(),
                            },
                        );
                        sent = Some((next, 1));
                        policy.pace().await;
                    }
                    Some((prev, seq)) => {
                        if let Some((updated, removed)) = goat2_fleet::usage::diff(prev, &next) {
                            *seq = seq.saturating_add(1);
                            send(
                                &tx,
                                HostFrame::FleetUsageDelta {
                                    sub_id: sub_id.clone(),
                                    seq: *seq,
                                    updated,
                                    removed,
                                },
                            );
                            *prev = next;
                            policy.pace().await;
                        }
                    }
                }
            }
            Some(Err(reason)) => {
                error(&tx, Some(sub_id), None, "not_available", &reason);
                return;
            }
            None => {}
        }
        tokio::select! {
            changed = status.changed() => if changed.is_err() { return },
            changed = providers.changed() => if changed.is_err() { return },
        }
    }
}

async fn cards(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub_id: String,
    after: Option<CardCursor>,
    // Some: the subscription asked for remote cards; the first caught_up's longest wait for them
    include_remote: Option<Duration>,
    // Some: this host serves push/1 (the connection's policy and the subscription's options)
    push: Option<CardsPush>,
) {
    let full = tx.unbounded();
    let mut rx = host.watch_cards();
    // Only a subscription that asked for remote cards gets them; any other takes exactly the local path
    // below, frame for frame (lane E condition 5).
    let mut remote = include_remote.and_then(|wait| {
        host.remote_cards()
            .map(|hub| RemoteSide::new(hub, after.is_some(), wait))
    });
    let (push, mut open_rx) = match push {
        Some(CardsPush {
            policy,
            options,
            open,
        }) => (Some((policy, options)), Some(open)),
        None => (None, None),
    };
    let fold = push
        .as_ref()
        .filter(|(_, o)| o.fold_launched == Some(true))
        .map(|(_, o)| push_fold::LaunchFolds::new(host.this_machine().map(|m| m.node_id), &o.open));
    let mut client = CardsClient {
        cursor: after,
        bots: HashSet::new(),
        policy: push.as_ref().map(|(p, _)| p.clone()),
        held: push::HeldCards::default(),
        local_sent: None,
        known: push.and_then(|(_, o)| o.known),
        fold,
        answer_sent: Vec::new(),
        whole_next: true,
    };
    let mut seen = cards_answer(&host, &full, &sub_id, &mut client, remote.as_mut()).await;
    client.refold(&host, remote.as_ref(), &tx, &sub_id);
    // The writer calls cards_caught_up once these frames are on the socket (P5-S backfill). A peer stream's writer
    // (ws/peer.rs) skips this marker: a peer's cards never start the UI backfill.
    let _ = full.inner.send(Outgoing {
        live: full.live.clone(),
        ..Outgoing::text(AFTER_CARDS_SENT.to_owned())
    });
    tx.burst_done();
    loop {
        // Dropped over the cap, or the card feed overflowed this receiver: once the client has
        // read the queue down, it gets the answer for its own cursor, as a new subscription with
        // that cursor would (PRD perf.md #14 invariant 6). cards_reset only when the store
        // answers one for that cursor, never because of the overflow itself.
        let mut lagged = tx.behind();
        let mut remote_lag = false;
        if !lagged {
            let next_timer = remote.as_ref().and_then(RemoteSide::next_timer);
            let held_until = client.held.deadline;
            let local = match remote.as_mut() {
                None => tokio::select! {
                    local = rx.recv() => Some(local),
                    () = sleep_or_never(held_until) => {
                        flush_push(&tx, &sub_id, &mut client, None);
                        None
                    }
                    Some(open) = recv_or_never(&mut open_rx) => {
                        client.set_open(&tx, &sub_id, &open);
                        None
                    }
                },
                // Unbiased: a steady local flood must not starve the remote receiver into its catch-up path
                // (lane E P3 on 24168a6ca0). Order between sources is free; each source keeps its own.
                Some(r) => tokio::select! {
                    local = rx.recv() => Some(local),
                    event = r.rx.recv() => {
                        remote_lag = match event {
                            Ok(event) => !r.on_event(event, &tx, &sub_id, &mut client),
                            Err(broadcast::error::RecvError::Lagged(_)) => true,
                            // the hub lives as long as this side holds it
                            Err(broadcast::error::RecvError::Closed) => false,
                        };
                        None
                    }
                    () = sleep_or_never(next_timer) => {
                        r.on_timer(&tx, &sub_id, &mut client);
                        None
                    }
                    () = sleep_or_never(held_until) => {
                        flush_push(&tx, &sub_id, &mut client, Some(r));
                        None
                    }
                    Some(open) = recv_or_never(&mut open_rx) => {
                        client.set_open(&tx, &sub_id, &open);
                        None
                    }
                },
            };
            match local {
                None => {}
                Some(Ok(CardUpdate::Changed(card))) if seen.fresh(&card.id, card.card_seq) => {
                    client.local_live(card.card_seq);
                    client.card_frame(&tx, &sub_id, host.serve_card((*card).clone()));
                }
                // The same card with host-derived state changed (unread after mark_read, fenced
                // after a failed log write): re-sent once the subscriber has this version, never
                // ahead of it.
                Some(Ok(CardUpdate::Refreshed(card))) if seen.has(&card.id, card.card_seq) => {
                    client.card_frame(&tx, &sub_id, host.serve_card((*card).clone()));
                }
                Some(Ok(CardUpdate::Removed {
                    thread_id,
                    card_seq,
                })) if seen.fresh(&thread_id, card_seq) => {
                    client.local_live(card_seq);
                    client.held.forget(&(None, thread_id.clone()));
                    client.flush_held(&tx, &sub_id);
                    if let Some(fold) = client.fold.as_mut() {
                        fold.on_removed(&(None, thread_id.clone()));
                    }
                    send(
                        &tx,
                        HostFrame::CardRemoved {
                            machine: None,
                            sub_id: sub_id.clone(),
                            thread_id,
                            card_seq,
                        },
                    );
                    client.release_unfolded(&tx, &sub_id);
                    client.send_folds(&tx, &sub_id);
                }
                Some(Ok(CardUpdate::BotChanged(bot))) => {
                    client.flush_held(&tx, &sub_id);
                    client.bots.insert(bot.bot_id.clone());
                    send(
                        &tx,
                        HostFrame::BotChanged {
                            sub_id: sub_id.clone(),
                            bot: Box::new((*bot).clone()),
                        },
                    );
                }
                Some(Ok(CardUpdate::BotProposalChanged(proposal))) => {
                    client.flush_held(&tx, &sub_id);
                    send(
                        &tx,
                        HostFrame::BotProposalChanged {
                            sub_id: sub_id.clone(),
                            proposal: Box::new((*proposal).clone()),
                        },
                    );
                }
                Some(Ok(CardUpdate::BotWorkChanged { bot_id, rows })) => {
                    client.flush_held(&tx, &sub_id);
                    send(
                        &tx,
                        HostFrame::BotWorkChanged {
                            sub_id: sub_id.clone(),
                            bot_id: bot_id.clone(),
                            rows: (*rows).clone(),
                        },
                    );
                }
                Some(Ok(CardUpdate::BotRemoved { bot_id })) => {
                    client.flush_held(&tx, &sub_id);
                    send(
                        &tx,
                        HostFrame::BotRemoved {
                            sub_id: sub_id.clone(),
                            bot_id: bot_id.clone(),
                        },
                    );
                    // Queued unless this subscription is dropping (the first drop makes every
                    // later frame drop too); a dropped removal is sent again by the answer.
                    if !tx.behind() {
                        client.bots.remove(&bot_id);
                    }
                }
                // The host's card relay fell behind the store across a deletion and missed cards:
                // answer the client's cursor again, as after an overflow (the store decides
                // whether that is a cards_reset).
                Some(Ok(CardUpdate::Reset(_))) => lagged = true,
                Some(Ok(_)) => {}
                Some(Err(broadcast::error::RecvError::Lagged(_))) => lagged = true,
                Some(Err(broadcast::error::RecvError::Closed)) => break,
            }
        }
        if lagged {
            // The answer for the client's cursor covers what is held (and what was sent since it).
            client.held.discard();
            client.local_sent = None;
            tx.wait_drained().await;
            // A fresh receiver: the old one may have overflowed again while the queue drained,
            // which would send a second answer right after this one.
            rx = host.watch_cards();
            if let Some(r) = remote.as_mut() {
                r.rx = r.hub.subscribe();
            }
            seen = cards_answer(&host, &full, &sub_id, &mut client, remote.as_mut()).await;
            client.refold(&host, remote.as_ref(), &tx, &sub_id);
            tx.burst_done();
        } else if remote_lag && let Some(r) = remote.as_mut() {
            // the remote answer starts from the delivered marks, which count what is held: send it first
            client.flush_held(&tx, &sub_id);
            client.whole_next = true;
            // Behind on the remote source only (its receiver lagged, or a generation this subscription was never
            // answered for): answer the remote side from what this subscription already sent of each machine (its
            // delivered marks: nothing was dropped on the socket, so nothing is sent twice and no machine's seq goes
            // back), then a caught_up with the same local cursor. The local side is not read again (lane E P2 on
            // 24168a6ca0; review of 25fac5f8ee1, P1).
            r.rx = r.hub.subscribe();
            // also before a cursorless subscription's first caught_up (review of e13fc1e2575, P2 2): the local part
            // is then the last answer's, which only the remote side reads here
            let after = client
                .cursor
                .clone()
                .or_else(|| r.local.clone())
                .map(|mut cursor| {
                    cursor.remotes = r.delivered();
                    cursor
                });
            let sent = client.fold.is_some().then_some(&mut client.answer_sent);
            r.answer(&full, &sub_id, after.as_ref(), None, sent);
            if r.waiting.as_ref().is_none_or(|w| w.is_empty()) {
                r.caught_up(&full, &sub_id, &mut client);
            }
            client.refold(&host, Some(&*r), &tx, &sub_id);
            tx.burst_done();
        }
    }
}

/// The first `cards_caught_up` of a cursorless `includeRemote` subscription waits at most this long from
/// subscribe for the reachable machines that have not synced yet; then they count as caught up with what the
/// host holds of them (lane E condition 2, lane C's CardsCaughtUp rule). Local cards never wait.
const FIRST_REMOTE_CAUGHT_UP_WAIT: Duration = Duration::from_secs(2);

/// A later `cards_caught_up` (a machine synced after the first one went out) is sent at most this often.
const LATER_CAUGHT_UP_EVERY: Duration = Duration::from_millis(50);

/// One machine as an `includeRemote` subscription has been sent it.
struct RemoteMachine {
    generation: Epoch,
    /// Every change of this generation at or below this seq was sent or covered by an answer. A machine's
    /// changes arrive in its seq order (one feed per machine publishes in apply order), so one mark per machine
    /// is the freshness rule: card identity is (machine, threadId), and a remote seq is never judged against a
    /// local one or another machine's.
    delivered: u64,
    omitted: u64,
    synced: bool,
}

/// What a cards subscription with `includeRemote` holds for the remote machines (R-D S8; lane E's conditions
/// on the remote-card design, 2026-11-30). The hub's lock is taken only inside its own calls, which copy and
/// release; frames are sent after.
struct RemoteSide {
    hub: Arc<RemoteCards>,
    rx: broadcast::Receiver<RemoteEvent>,
    machines: BTreeMap<String, RemoteMachine>,
    /// The store's cursor from the last answer (the local part of every `cards_caught_up`).
    local: Option<CardCursor>,
    /// Machine-scoped resets may go out: the subscription sent a cursor, or its first caught_up went out.
    may_reset: bool,
    /// Some until the first caught_up of a cursorless subscription went out: the machines it still waits for.
    waiting: Option<HashSet<String>>,
    first_deadline: tokio::time::Instant,
    /// Machines that left before that first caught_up; their reset follows it (never before it).
    left_early: Vec<(Arc<MachineRef>, Epoch)>,
    /// Machines to start over right after that first caught_up (reset, every card, a caught_up): one that rejoined
    /// under a new generation, or whose entry could not be served, before it (review of e13fc1e2575, P2 2 and 3).
    restart_after_first: BTreeMap<String, ResetReason>,
    later: Option<tokio::time::Instant>,
}

impl RemoteSide {
    fn new(hub: Arc<RemoteCards>, has_cursor: bool, first_wait: Duration) -> Self {
        let rx = hub.subscribe();
        Self {
            hub,
            rx,
            machines: BTreeMap::new(),
            local: None,
            may_reset: has_cursor,
            waiting: (!has_cursor).then(HashSet::new),
            first_deadline: tokio::time::Instant::now() + first_wait,
            left_early: Vec::new(),
            restart_after_first: BTreeMap::new(),
            later: None,
        }
    }

    /// The remote part of an answer for the client's cursor: per machine a machine-scoped reset when its entry
    /// cannot be served, then what changed after it (one range read per machine, copied under the hub's lock).
    fn answer(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        after: Option<&CardCursor>,
        known: Option<&goat2_contracts::KnownCards>,
        mut sent: Option<&mut Vec<goat2_contracts::ThreadCard>>,
    ) {
        let answer = self.hub.answer(after.map(|c| c.remotes.as_slice()));
        let had_entry =
            |node: &str| after.is_some_and(|c| c.remotes.iter().any(|r| r.node_id == node));
        for (machine, epoch) in answer.gone {
            if self.may_reset {
                send_machine_reset(tx, sub_id, &machine, ResetReason::ThreadMissing, epoch);
            } else {
                self.left_early.push((machine, epoch));
            }
        }
        if let Some(waiting) = self.waiting.as_mut() {
            waiting.clear();
        }
        self.machines.clear();
        for m in answer.machines {
            match m.reset {
                Some(reason) if self.may_reset => {
                    send_machine_reset(tx, sub_id, &m.machine, reason, m.cursor.epoch.clone());
                    for change in &m.changes {
                        if let (Some(sent), CardChange::Changed(card)) =
                            (sent.as_deref_mut(), change)
                        {
                            sent.push((**card).clone());
                        }
                        send_remote_change(tx, sub_id, &m.machine, change);
                    }
                }
                // before a cursorless subscription's first caught_up no reset may go out: a machine it already
                // holds and cannot be served starts over right after that caught_up
                Some(reason) if had_entry(&m.cursor.node_id) => {
                    self.restart_after_first
                        .insert(m.cursor.node_id.clone(), reason);
                }
                _ => {
                    // push/1 known cards of this machine's generation (only without a cursor)
                    let held: HashMap<&ThreadId, u64> = known
                        .filter(|_| after.is_none())
                        .filter(|k| {
                            k.remotes
                                .iter()
                                .any(|r| r.node_id == m.cursor.node_id && r.epoch == m.cursor.epoch)
                        })
                        .map(|k| {
                            k.cards
                                .iter()
                                .filter(|c| c.node_id.as_deref() == Some(m.cursor.node_id.as_str()))
                                .map(|c| (&c.thread_id, c.card_seq))
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut present: HashSet<&ThreadId> = HashSet::new();
                    for change in &m.changes {
                        if let (Some(sent), CardChange::Changed(card)) =
                            (sent.as_deref_mut(), change)
                        {
                            sent.push((**card).clone());
                        }
                        if let CardChange::Changed(card) = change
                            && !held.is_empty()
                        {
                            present.insert(&card.id);
                            if held.get(&card.id) == Some(&card.card_seq) {
                                continue;
                            }
                        }
                        send_remote_change(tx, sub_id, &m.machine, change);
                    }
                    let mut gone: Vec<&&ThreadId> =
                        held.keys().filter(|id| !present.contains(**id)).collect();
                    gone.sort();
                    for thread_id in gone {
                        send_remote_change(
                            tx,
                            sub_id,
                            &m.machine,
                            &CardChange::Removed {
                                thread_id: (*thread_id).clone(),
                                card_seq: m.cursor.card_seq,
                            },
                        );
                    }
                }
            }
            if let Some(waiting) = self.waiting.as_mut()
                && !m.synced
                && m.reachable
            {
                waiting.insert(m.cursor.node_id.clone());
            }
            self.machines.insert(
                m.cursor.node_id,
                RemoteMachine {
                    generation: m.cursor.epoch,
                    delivered: m.cursor.card_seq,
                    omitted: m.omitted,
                    synced: m.synced,
                },
            );
        }
    }

    /// One hub event. False: the subscription must be answered again from its cursor (a generation it was
    /// never answered for, after it missed a machine leaving).
    fn on_event(
        &mut self,
        event: RemoteEvent,
        tx: &Tx,
        sub_id: &str,
        client: &mut CardsClient,
    ) -> bool {
        match event {
            RemoteEvent::Changes {
                machine,
                generation,
                seq,
                changes,
                synced,
                omitted,
            } => {
                let node = machine.node_id.clone();
                let may_reset = self.may_reset;
                let mut new_to_client = false;
                let m = match self.machines.entry(node.clone()) {
                    std::collections::btree_map::Entry::Occupied(e)
                        if e.get().generation == generation =>
                    {
                        e.into_mut()
                    }
                    std::collections::btree_map::Entry::Occupied(_) => return false,
                    // attached after this subscription's answer: every change of it comes through here. A client
                    // that holds a cursor has no entry for it: its reset first, then its cards, then a caught_up
                    // (lane C (a)/(b), 2026-11-30); never before a cursorless subscription's first caught_up.
                    std::collections::btree_map::Entry::Vacant(e) => {
                        if may_reset {
                            new_to_client = true;
                            client.machine_reset(tx, sub_id, &machine.node_id);
                            send_machine_reset(
                                tx,
                                sub_id,
                                &machine,
                                ResetReason::EpochChanged,
                                generation.clone(),
                            );
                        }
                        e.insert(RemoteMachine {
                            generation,
                            delivered: 0,
                            omitted: 0,
                            synced: false,
                        })
                    }
                };
                for change in changes.iter() {
                    if change_seq(change) > m.delivered {
                        client.remote_change(tx, sub_id, &machine, change);
                    }
                }
                m.delivered = m.delivered.max(seq);
                let truncation_changed = m.omitted != omitted;
                m.omitted = omitted;
                let newly = synced && !m.synced;
                m.synced |= synced;
                if newly {
                    self.ready(&node, tx, sub_id, client);
                } else if new_to_client || (truncation_changed && self.waiting.is_none()) {
                    self.caught_up_soon();
                }
            }
            RemoteEvent::Reachable {
                node_id,
                reachable: false,
            } => self.ready(&node_id, tx, sub_id, client),
            RemoteEvent::Reachable { .. } => {}
            RemoteEvent::Left {
                machine,
                generation,
            } => {
                if self
                    .machines
                    .get(&machine.node_id)
                    .is_some_and(|m| m.generation == generation)
                {
                    // dropped from what this subscription holds, so a rejoin under a new generation starts from
                    // nothing (lane E condition 7)
                    self.machines.remove(&machine.node_id);
                    let node = machine.node_id.clone();
                    if self.may_reset {
                        // then a caught_up without its entry (lane C (a), 2026-11-30)
                        client.machine_reset(tx, sub_id, &machine.node_id);
                        send_machine_reset(
                            tx,
                            sub_id,
                            &machine,
                            ResetReason::ThreadMissing,
                            generation,
                        );
                        self.caught_up_soon();
                    } else {
                        self.left_early.push((machine, generation));
                    }
                    if let Some(waiting) = self.waiting.as_mut()
                        && waiting.remove(&node)
                        && waiting.is_empty()
                    {
                        self.caught_up(tx, sub_id, client);
                    }
                }
            }
        }
        true
    }

    /// The machine synced or became unreachable: the first caught_up stops waiting for it; after the first, a
    /// later caught_up carries its entry.
    fn ready(&mut self, node: &str, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        match self.waiting.as_mut() {
            Some(waiting) => {
                if waiting.remove(node) && waiting.is_empty() {
                    self.caught_up(tx, sub_id, client);
                }
            }
            None => self.caught_up_soon(),
        }
    }

    /// Each machine as this subscription has been sent it, sorted by node id (the cursor of a remote-only catch-up).
    fn delivered(&self) -> Vec<goat2_contracts::RemoteCardCursor> {
        self.machines
            .iter()
            .map(|(node, m)| goat2_contracts::RemoteCardCursor {
                node_id: node.clone(),
                epoch: m.generation.clone(),
                card_seq: m.delivered,
            })
            .collect()
    }

    /// A later caught_up within [LATER_CAUGHT_UP_EVERY] (coalesced).
    fn caught_up_soon(&mut self) {
        self.later
            .get_or_insert_with(|| tokio::time::Instant::now() + LATER_CAUGHT_UP_EVERY);
    }

    fn next_timer(&self) -> Option<tokio::time::Instant> {
        let first = self.waiting.is_some().then_some(self.first_deadline);
        match (first, self.later) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn on_timer(&mut self, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        let now = tokio::time::Instant::now();
        let first_due = self.waiting.is_some() && self.first_deadline <= now;
        if first_due || self.later.is_some_and(|at| at <= now) {
            self.caught_up(tx, sub_id, client);
        }
    }

    /// `cards_caught_up` with the whole cursor: the store's local cursor and, sorted by node id, each machine's
    /// delivered seq (never behind an earlier one within a generation).
    ///
    /// Only a caught_up that is on the queue moves the client's cursor: once this subscription is behind (a frame of
    /// it was dropped over the cap or by the overflow trigger), this one would be dropped too, and a cursor the client
    /// never got would make the recovery skip the very cards that were dropped. The recovery answer then sends the
    /// caught_up (lane C flake report on the_first_caught_up_waits_for_a_slow_machine_but_local_cards_do_not).
    fn caught_up(&mut self, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        self.caught_up_with(tx, sub_id, client, false);
    }

    /// The caught_up that ends a push/1 flush: not sent when it would repeat the client's cursor.
    fn caught_up_from_flush(&mut self, tx: &Tx, sub_id: &str, client: &mut CardsClient) {
        self.caught_up_with(tx, sub_id, client, true);
    }

    fn caught_up_with(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        client: &mut CardsClient,
        from_flush: bool,
    ) {
        // every card the cursor below counts goes out first (push/1 holds card frames)
        client.flush_held(tx, sub_id);
        if tx.behind() {
            return;
        }
        let Some(mut cursor) = self.local.clone() else {
            return;
        };
        client.advance_local(&mut cursor);
        // machines that left before the first caught_up and have rejoined under a new generation since: the old
        // generation's cards must go too (review of e13fc1e2575, P2 3), so they start over below
        let left_early = std::mem::take(&mut self.left_early);
        for (machine, _) in &left_early {
            if self.machines.contains_key(&machine.node_id) {
                self.restart_after_first
                    .insert(machine.node_id.clone(), ResetReason::EpochChanged);
            }
        }
        // a machine about to start over has no entry in this cursor: if the socket drops before its reset, the next
        // subscribe gets that reset first (review of 3ba00cf9701, P2 1)
        cursor.remotes = self.delivered();
        cursor
            .remotes
            .retain(|r| !self.restart_after_first.contains_key(&r.node_id));
        let first = self.waiting.is_some();
        // push/1: a later caught_up that would repeat the client's cursor is not sent
        let wire = client.delta_from(&cursor, first, from_flush);
        let sends = !matches!(wire, Some(None));
        if sends {
            let (wire_cursor, delta) = match wire {
                Some(Some(moved)) => (moved, true),
                _ => (cursor.clone(), false),
            };
            send(
                tx,
                HostFrame::CardsCaughtUp {
                    remotes_truncated: goat2_mesh::remote::truncated(
                        self.machines
                            .iter()
                            .filter(|(node, _)| !self.restart_after_first.contains_key(*node))
                            .map(|(node, m)| (node.as_str(), m.omitted)),
                    ),
                    sub_id: sub_id.to_owned(),
                    cursor: wire_cursor,
                    delta,
                },
            );
            if tx.behind() {
                // dropped on the queue: the recovery answer sends it (with every card dropped before it)
                self.left_early = left_early;
                return;
            }
        }
        client.cursor = Some(cursor);
        if sends {
            client.whole_next = false;
        }
        self.waiting = None;
        self.later = None;
        self.may_reset = true;
        // machines that left before the first caught_up and are gone: their reset now, then one more caught_up
        // (lane C (a))
        for (machine, epoch) in left_early {
            if !self.machines.contains_key(&machine.node_id) {
                client.machine_reset(tx, sub_id, &machine.node_id);
                send_machine_reset(tx, sub_id, &machine, ResetReason::ThreadMissing, epoch);
                self.caught_up_soon();
            }
        }
        // a start over: the machine's reset, every card it holds (copied under the hub's lock; later changes come
        // through the receiver above that mark), then a caught_up
        for (node, reason) in std::mem::take(&mut self.restart_after_first) {
            // a machine that left again in between: its Left event reaches this subscription next (resets may go
            // out now) and drops it
            let Some(m) = self.hub.answer_one(&node) else {
                continue;
            };
            client.machine_reset(tx, sub_id, &m.machine.node_id);
            send_machine_reset(tx, sub_id, &m.machine, reason, m.cursor.epoch.clone());
            for change in &m.changes {
                send_remote_change(tx, sub_id, &m.machine, change);
                if let (Some(fold), CardChange::Changed(card)) = (client.fold.as_mut(), change) {
                    fold.note_sent(card);
                }
            }
            self.machines.insert(
                node,
                RemoteMachine {
                    generation: m.cursor.epoch,
                    delivered: m.cursor.card_seq,
                    omitted: m.omitted,
                    synced: m.synced,
                },
            );
            self.caught_up_soon();
        }
    }
}

/// The next frame on an optional channel; never when there is none or it closed.
async fn recv_or_never<T>(rx: &mut Option<mpsc::UnboundedReceiver<T>>) -> Option<T> {
    match rx {
        Some(rx) => match rx.recv().await {
            Some(v) => Some(v),
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

async fn sleep_or_never(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn change_seq(change: &CardChange) -> u64 {
    match change {
        CardChange::Changed(card) => card.card_seq,
        CardChange::Removed { card_seq, .. } => *card_seq,
    }
}

fn send_remote_change(tx: &Tx, sub_id: &str, machine: &Arc<MachineRef>, change: &CardChange) {
    match change {
        CardChange::Changed(card) => send(
            tx,
            HostFrame::CardChanged {
                sub_id: sub_id.to_owned(),
                card: Box::new((**card).clone()),
            },
        ),
        CardChange::Removed {
            thread_id,
            card_seq,
        } => send(
            tx,
            HostFrame::CardRemoved {
                machine: Some((**machine).clone()),
                sub_id: sub_id.to_owned(),
                thread_id: thread_id.clone(),
                card_seq: *card_seq,
            },
        ),
    }
}

fn send_machine_reset(
    tx: &Tx,
    sub_id: &str,
    machine: &MachineRef,
    reason: ResetReason,
    epoch: Epoch,
) {
    send(
        tx,
        HostFrame::CardsReset {
            machine: Some(machine.clone()),
            sub_id: sub_id.to_owned(),
            reason,
            epoch,
        },
    );
}

// The per-host test-only overflow trigger lives in goat2-host-peer (PART_HOT Wave 0b).
pub use goat2_host_peer::overflow::OverflowTrigger;

/// What a cards subscription has told its client, as far as a later answer needs it.
struct CardsClient {
    /// The cursor of the last `cards_caught_up` sent: the client's resume cursor (live frames do
    /// not move it). `None` until the first answer of a subscription without a cursor.
    cursor: Option<CardCursor>,
    /// Bots the client may still show: every bot sent, less the removals that were queued.
    bots: HashSet<BotId>,
    /// push/1: the connection's policy (None on a host without push/1 and on peer streams).
    policy: Option<Arc<push::PushPolicy>>,
    /// push/1: card frames held back under the policy.
    held: push::HeldCards,
    /// push/1 with coalescing on: every local change up to this cardSeq since the last answer went
    /// out or is held, so a caught_up may carry it as the local cursor.
    local_sent: Option<u64>,
    /// push/1: the card versions a cursorless client holds (answered while it has no cursor).
    known: Option<goat2_contracts::KnownCards>,
    /// push/1 `foldLaunched`: which launched threads fold, what they were sent, their summaries.
    fold: Option<push_fold::LaunchFolds>,
    /// push/1 `foldLaunched`: the cards the last answer sent (or confirmed through `known`), the
    /// only versions the fold may treat as the client's after it ([CardsClient::refold]).
    answer_sent: Vec<goat2_contracts::ThreadCard>,
    /// push/1: the next caught_up goes whole, never as a delta: an answer for the client's cursor (it may
    /// have sent a cards_reset) or a machine-scoped reset came since the last one, so the client's cursor
    /// may have dropped entries a delta would leave out (goat2_perf_mobile_fleet P2).
    whole_next: bool,
}

/// push/1 on one cards subscription: the connection's policy and the subscription's options.
struct CardsPush {
    policy: Arc<push::PushPolicy>,
    options: goat2_contracts::CardsOptions,
    /// `set_cards_open` frames for this subscription.
    open: mpsc::UnboundedReceiver<Vec<goat2_contracts::CardKey>>,
}

impl CardsClient {
    fn coalescing(&self) -> bool {
        self.policy.as_ref().is_some_and(|p| p.window().is_some())
    }

    /// A local change (card or removal) at this cardSeq went out or is held.
    fn local_live(&mut self, card_seq: u64) {
        if self.coalescing() {
            self.local_sent = Some(self.local_sent.unwrap_or(0).max(card_seq));
        }
    }

    /// The local part of a caught_up moves up to what went out live (push/1); never back.
    fn advance_local(&self, cursor: &mut CardCursor) {
        if let Some(seq) = self.local_sent {
            cursor.card_seq = cursor.card_seq.max(seq);
        }
    }

    /// One card frame: held under the policy, else sent now (after dropping an older held one).
    fn card_frame(&mut self, tx: &Tx, sub_id: &str, card: goat2_contracts::ThreadCard) {
        let key = push::key_of(&card);
        if let Some(fold) = self.fold.as_mut() {
            let focused = self.policy.as_ref().is_some_and(|p| p.focused(&key));
            if fold.on_card(&card, focused) == push_fold::Verdict::Withhold {
                return;
            }
        }
        self.send_card(tx, sub_id, key, card);
        self.release_unfolded(tx, sub_id);
        // a summary waits for the flush only while cards are held (it follows them)
        if !self.coalescing() || self.held.is_empty() {
            self.send_folds(tx, sub_id);
        }
    }

    /// A card frame past the fold: held under the policy, else sent now.
    fn send_card(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        key: push::CardKey,
        card: goat2_contracts::ThreadCard,
    ) {
        match self
            .policy
            .as_ref()
            .filter(|p| p.holds(&key))
            .and_then(|p| p.window())
        {
            Some(window) => self.held.hold(card, window),
            None => {
                self.held.forget(&key);
                send(
                    tx,
                    HostFrame::CardChanged {
                        sub_id: sub_id.to_owned(),
                        card: Box::new(card),
                    },
                );
            }
        }
    }

    /// A live remote change: a card as [CardsClient::card_frame]; a removal after what is held.
    fn remote_change(
        &mut self,
        tx: &Tx,
        sub_id: &str,
        machine: &Arc<MachineRef>,
        change: &CardChange,
    ) {
        match change {
            CardChange::Changed(card) => self.card_frame(tx, sub_id, (**card).clone()),
            CardChange::Removed { thread_id, .. } => {
                let key = (Some(machine.node_id.clone()), thread_id.clone());
                self.held.forget(&key);
                self.flush_held(tx, sub_id);
                send_remote_change(tx, sub_id, machine, change);
                if let Some(fold) = self.fold.as_mut() {
                    fold.on_removed(&key);
                }
                self.release_unfolded(tx, sub_id);
                self.send_folds(tx, sub_id);
            }
        }
    }

    /// A machine-scoped reset is about to go out: what is held goes first, and the fold forgets
    /// that machine's cards.
    fn machine_reset(&mut self, tx: &Tx, sub_id: &str, node: &str) {
        self.flush_held(tx, sub_id);
        self.whole_next = true;
        if let Some(fold) = self.fold.as_mut() {
            fold.drop_machine(node);
        }
        self.release_unfolded(tx, sub_id);
        self.send_folds(tx, sub_id);
    }

    /// Launched threads that just stopped being folded (their launcher snoozed, settled, removed, or an
    /// answer started over) get the version the client lacks, through the same hold rules.
    fn release_unfolded(&mut self, tx: &Tx, sub_id: &str) {
        let Some(fold) = self.fold.as_mut() else {
            return;
        };
        for card in fold.release() {
            let key = push::key_of(&card);
            self.send_card(tx, sub_id, key, card);
        }
    }

    /// `launch_fold` for every launcher whose summary changed (after what is held).
    fn send_folds(&mut self, tx: &Tx, sub_id: &str) {
        let Some(fold) = self.fold.as_mut() else {
            return;
        };
        let changed = fold.take_changed();
        if changed.is_empty() {
            return;
        }
        if !self.held.is_empty() {
            self.held.flush(tx, sub_id);
        }
        for (launcher, summary) in changed {
            send(
                tx,
                HostFrame::LaunchFold {
                    sub_id: sub_id.to_owned(),
                    launcher,
                    summary,
                },
            );
        }
    }

    /// After an answer: the fold starts over from every card the client now holds.
    fn refold(
        &mut self,
        host: &Arc<dyn WsHost>,
        remote: Option<&RemoteSide>,
        tx: &Tx,
        sub_id: &str,
    ) {
        let sent = std::mem::take(&mut self.answer_sent);
        let Some(fold) = self.fold.as_mut() else {
            return;
        };
        let mut deferred = Vec::new();
        let mut all: Vec<goat2_contracts::ThreadCard> = host
            .store()
            .cards_after(None)
            .cards
            .into_iter()
            .map(|card| {
                let (card, unknown) = host.serve_snapshot_card(card);
                if unknown {
                    deferred.push(card.id.clone());
                }
                card
            })
            .collect();
        if let Some(r) = remote {
            for m in r.hub.answer(None).machines {
                if !r.machines.contains_key(&m.cursor.node_id) {
                    continue;
                }
                for change in m.changes {
                    if let CardChange::Changed(card) = change {
                        all.push((*card).clone());
                    }
                }
            }
        }
        fold.reset(all.iter(), &sent);
        self.release_unfolded(tx, sub_id);
        self.send_folds(tx, sub_id);
        host.refresh_snapshot_cards(deferred);
    }

    /// `set_cards_open`: threads that stop being folded get their newest version now.
    fn set_open(&mut self, tx: &Tx, sub_id: &str, open: &[goat2_contracts::CardKey]) {
        let Some(fold) = self.fold.as_mut() else {
            error(
                tx,
                Some(sub_id.to_owned()),
                None,
                "bad_frame",
                "set_cards_open needs foldLaunched",
            );
            return;
        };
        for card in fold.set_open(open) {
            let key = push::key_of(&card);
            self.send_card(tx, sub_id, key, card);
        }
        self.send_folds(tx, sub_id);
    }

    /// Send what is held before any other frame of the subscription.
    fn flush_held(&mut self, tx: &Tx, sub_id: &str) {
        if !self.held.is_empty() {
            self.held.flush(tx, sub_id);
        }
    }

    /// How a later caught_up goes out under push/1. None: whole, as without push/1. Some(None):
    /// not at all (a flush's caught_up that would repeat the client's cursor). Some(Some(c)): as
    /// a delta, `c.remotes` only the entries that moved. Never for the first caught_up, nor when
    /// a machine left the cursor or the local epoch changed.
    fn delta_from(
        &self,
        cursor: &CardCursor,
        first: bool,
        from_flush: bool,
    ) -> Option<Option<CardCursor>> {
        if first || self.whole_next || !self.coalescing() {
            return None;
        }
        let prev = self.cursor.as_ref()?;
        if prev == cursor {
            return from_flush.then_some(None);
        }
        if prev.epoch != cursor.epoch
            || prev
                .remotes
                .iter()
                .any(|p| !cursor.remotes.iter().any(|c| c.node_id == p.node_id))
        {
            return None;
        }
        Some(Some(CardCursor {
            epoch: cursor.epoch.clone(),
            card_seq: cursor.card_seq,
            remotes: cursor
                .remotes
                .iter()
                .filter(|c| !prev.remotes.contains(c))
                .cloned()
                .collect(),
        }))
    }
}

/// push/1: the held cards go out, then one caught_up that carries them (when it moves the cursor).
fn flush_push(tx: &Tx, sub_id: &str, client: &mut CardsClient, remote: Option<&mut RemoteSide>) {
    client.flush_held(tx, sub_id);
    client.send_folds(tx, sub_id);
    match remote {
        Some(r) => {
            if r.waiting.is_none() {
                r.caught_up_from_flush(tx, sub_id, client);
            }
        }
        None => {
            if tx.behind() {
                return;
            }
            let Some(prev) = client.cursor.clone() else {
                return;
            };
            let mut next = prev.clone();
            client.advance_local(&mut next);
            if next != prev {
                send(
                    tx,
                    HostFrame::CardsCaughtUp {
                        remotes_truncated: Vec::new(),
                        sub_id: sub_id.to_owned(),
                        cursor: next.clone(),
                        delta: false,
                    },
                );
                if !tx.behind() {
                    client.cursor = Some(next);
                }
            }
        }
    }
}

/// The answer for the client's cursor: what a new subscription gets, and what a subscription gets
/// once its client has read the queue down after an overflow (PRD perf.md #14 invariant 6). One
/// function, so a reconnect and an overflow recovery always answer the same cursor the same way.
///
/// The store's cursor contract decides: the cards changed after the cursor, or (another epoch, a
/// cursor past the end, or one from before a deletion: no tombstones in Part 1) every card plus
/// `cards_reset`. Then `bot_removed` for bots the client may still show that are gone (bots have no
/// cursor), every bot, and `cards_caught_up` with the store's cursor, which becomes the client's.
/// `tx` is the whole-burst sender: like the first snapshot, the answer may exceed the cap once.
async fn cards_answer(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub_id: &str,
    client: &mut CardsClient,
    mut remote: Option<&mut RemoteSide>,
) -> CardsSeen {
    let resuming = client.cursor.is_some();
    let read = host.store().cards_after(client.cursor.as_ref());
    client.whole_next = true;
    let mut seen = CardsSeen::from_cursor(match (&read.reset, &client.cursor) {
        (None, Some(cursor)) => cursor.card_seq,
        _ => 0,
    });
    if let (Some(reason), Some(_)) = (read.reset, &client.cursor) {
        send(
            tx,
            HostFrame::CardsReset {
                machine: None,
                sub_id: sub_id.to_owned(),
                reason,
                epoch: read.cursor.epoch.clone(),
            },
        );
    }
    // push/1 known cards: a client without a cursor names what it holds; same epoch and cardSeq is
    // not sent again, and a listed card the store no longer has is removed.
    let known = client
        .cursor
        .is_none()
        .then(|| client.known.clone())
        .flatten();
    let known_local: HashMap<ThreadId, u64> = known
        .as_ref()
        .filter(|k| k.epoch == read.cursor.epoch)
        .map(|k| {
            k.cards
                .iter()
                .filter(|c| c.node_id.is_none())
                .map(|c| (c.thread_id.clone(), c.card_seq))
                .collect()
        })
        .unwrap_or_default();
    // Known cards carry only cardSeq. A same-sequence unread or runtime refresh
    // may have completed after the client disconnected.
    let refreshed: HashSet<_> = if known_local.is_empty() {
        HashSet::new()
    } else {
        host.read_refreshed_since(0)
            .into_iter()
            .chain(host.overlaid_threads())
            .collect()
    };
    let mut present: HashSet<ThreadId> = HashSet::new();
    // A combined remote answer takes its remote snapshot in this same burst. Keep it
    // synchronous so a remote catch-up cannot overtake a local overflow recovery.
    let stream_local = remote.is_none() && read.cards.len() >= 32;
    let mut sent = 0usize;
    let mut deferred = Vec::new();
    for card in read.cards {
        if !known_local.is_empty() {
            present.insert(card.id.clone());
        }
        if seen.fresh(&card.id, card.card_seq) {
            let (card, unknown) = host.serve_snapshot_card(card);
            if unknown {
                deferred.push(card.id.clone());
            }
            if client.fold.is_some() {
                client.answer_sent.push(card.clone());
            }
            if known_local.get(&card.id) == Some(&card.card_seq) && !refreshed.contains(&card.id) {
                continue;
            }
            send(
                tx,
                HostFrame::CardChanged {
                    sub_id: sub_id.to_owned(),
                    card: Box::new(card),
                },
            );
            // Let the socket writer deliver the first usable card while we encode the rest.
            if stream_local && sent.is_multiple_of(32) {
                tokio::task::yield_now().await;
            }
            sent += 1;
        }
    }
    let mut gone_known: Vec<&ThreadId> = known_local
        .keys()
        .filter(|id| !present.contains(*id))
        .collect();
    gone_known.sort();
    for thread_id in gone_known {
        send(
            tx,
            HostFrame::CardRemoved {
                machine: None,
                sub_id: sub_id.to_owned(),
                thread_id: thread_id.clone(),
                card_seq: read.cursor.card_seq,
            },
        );
    }
    // The store answers only cards changed after the cursor. A fenced thread's card at or below
    // it is in the client's cache without its fence (a fence moves no cardSeq): send it now, same
    // cardSeq, the client replaces it. Also after an overflow, where a Refreshed may have dropped.
    let store = host.store();
    let mut overlaid = host.overlaid_threads();
    // mark_read serves `unread` again at the same cardSeq; a subscriber that was away then resumes
    // at or past it, so the cards whose read state changed since its cursor go out again too.
    if let (None, Some(cursor)) = (&read.reset, &client.cursor) {
        overlaid.extend(host.read_refreshed_since(cursor.card_seq));
    }
    overlaid.sort();
    overlaid.dedup();
    for id in overlaid {
        if !seen.by_thread.contains_key(&id)
            && let Some(card) = store.card(&id)
            && seen.has(&card.id, card.card_seq)
        {
            let (card, unknown) = host.serve_snapshot_card(card);
            if unknown {
                deferred.push(card.id.clone());
            }
            send(
                tx,
                HostFrame::CardChanged {
                    sub_id: sub_id.to_owned(),
                    card: Box::new(card),
                },
            );
        }
    }
    if let Some(r) = remote.as_deref_mut() {
        let sent = client.fold.is_some().then_some(&mut client.answer_sent);
        r.answer(tx, sub_id, client.cursor.as_ref(), known.as_ref(), sent);
    }
    let bots = host.bots();
    let current: HashSet<BotId> = bots.iter().map(|bot| bot.bot_id.clone()).collect();
    let serves_work = host.serves_bot_work_ledger();
    let mut gone: Vec<BotId> = client.bots.difference(&current).cloned().collect();
    gone.sort();
    for bot_id in gone {
        send(
            tx,
            HostFrame::BotRemoved {
                sub_id: sub_id.to_owned(),
                bot_id,
            },
        );
    }
    for bot in bots {
        // S5 review R1 P1: rows a lagged or reset subscription missed come back with the answer
        // (live changes are sent once, only when a bot's rows change). An empty list is sent too,
        // so rows that left the ledger during the lag are cleared.
        let rows = serves_work.then(|| host.bot_work_rows(&bot.bot_id));
        let bot_id = bot.bot_id.clone();
        send(
            tx,
            HostFrame::BotChanged {
                sub_id: sub_id.to_owned(),
                bot: Box::new(bot),
            },
        );
        if let Some(rows) = rows {
            send(
                tx,
                HostFrame::BotWorkChanged {
                    sub_id: sub_id.to_owned(),
                    bot_id,
                    rows,
                },
            );
        }
    }
    // The store's cursor, read under its lock: the answer covers every change up to it, a
    // deletion included. The newest card's seq would sit below a later deletion, and every
    // answer for that cursor would be a reset.
    // Local cards at or below the store's cursor are covered by this answer (CardsSeen::floor);
    // remote cards keep their own positions (RemoteSide).
    seen.floor = seen.floor.max(read.cursor.card_seq);
    client.bots = current;
    match remote {
        None => {
            send(
                tx,
                HostFrame::CardsCaughtUp {
                    remotes_truncated: Vec::new(),
                    sub_id: sub_id.to_owned(),
                    cursor: read.cursor.clone(),
                    delta: false,
                },
            );
            client.cursor = Some(read.cursor);
        }
        Some(r) => {
            r.local = Some(read.cursor);
            if r.waiting.as_ref().is_none_or(|w| w.is_empty()) {
                r.caught_up(tx, sub_id, client);
            }
        }
    }
    // A resumed client can already hold cards that are absent from this delta. After a host
    // restart their historical unread cache is cold too, so arrange a refresh for those cards.
    if resuming {
        for card in host.store().cards_after(None).cards {
            let (card, unknown) = host.serve_snapshot_card(card);
            if unknown {
                deferred.push(card.id);
            }
        }
    }
    host.refresh_snapshot_cards(deferred);
    seen
}

struct Replay {
    epoch: Epoch,
    /// Replayed lines, oldest first, carrying each line's raw JSONL byte size.
    lines: Vec<(LogLine, usize)>,
    last: u64,
    reset: Option<ResetReason>,
    native: NativeAgents,
    /// Card & fold as of `last`, populated when a compact fresh replay truncated before any
    /// `Checkpoint` or `ThreadCreated` line so the client keeps full metadata, active run state,
    /// and older pending requests.
    snapshot_card: Option<Box<goat2_contracts::ThreadCard>>,
    snapshot_fold: Option<Box<goat2_contracts::Fold>>,
}

fn local_page(
    store: &dyn ThreadStore,
    id: &ThreadId,
    before: u64,
    limit: u32,
    include_inherited: Option<bool>,
    inherited_cursor: Option<goat2_contracts::InheritedHistoryCursor>,
) -> Result<
    (
        Vec<LogLine>,
        bool,
        Option<goat2_contracts::InheritedHistory>,
    ),
    String,
> {
    let (lines, mut more) = if inherited_cursor.is_some() {
        (vec![], false)
    } else {
        store
            .read_page(id, before, limit as usize)
            .map_err(|e| e.to_string())?
    };
    let inherited = if include_inherited == Some(true) {
        let used = serde_json::to_vec(&lines).map_err(|e| e.to_string())?.len();
        let budget = limits::REPLAY_MAX_BYTES.saturating_sub(used + 2048);
        let fork = store.card(id).is_some_and(|c| c.forked_from.is_some());
        if fork && (more || (!lines.is_empty() && budget < 4096)) {
            more = true;
            Some(crate::core::fork::history::pending_history())
        } else {
            let single_line_budget = if lines.is_empty() {
                limits::HOST_FRAME_MAX_BYTES.saturating_sub(used + 2048)
            } else {
                budget
            };
            match crate::core::fork::history::inherited_page(
                store,
                id,
                inherited_cursor.as_ref(),
                budget,
                single_line_budget,
                limit as usize,
            ) {
                Err("inherited history line exceeds frame limit") if !lines.is_empty() => {
                    more = true;
                    Some(crate::core::fork::history::pending_history())
                }
                Ok(Some(history))
                    if !lines.is_empty()
                        && budget < 256 * 1024
                        && matches!(
                            history.status,
                            goat2_contracts::InheritedHistoryStatus::Incomplete
                        ) =>
                {
                    more = true;
                    Some(crate::core::fork::history::pending_history())
                }
                Ok(history) => history,
                Err(e) => return Err(e.to_owned()),
            }
        }
    } else {
        None
    };
    Ok((lines, more, inherited))
}

/// A thread's native agent history (lane A's fold, lane C C5-8) as of a replay's last line:
/// what `thread_caught_up` carries.
#[derive(Default)]
struct NativeAgents {
    agents: Vec<goat2_contracts::NativeAgentSummary>,
    truncated: u32,
    from: Option<u64>,
}

/// The native agents of the fold the snapshot stands for: the fold of the thread's latest
/// checkpoint (or of its first line) with every later line up to `upto` applied, so the
/// history matches the replay's cursor, never a newer state. `from_checkpoint` starts at that
/// checkpoint line (or at seq 1). A tail that starts with neither gives no history (from is
/// absent: the UI reads it as partial); only a log cut outside the store can start that way.
fn native_agents_at(
    id: &ThreadId,
    epoch: &Epoch,
    from_checkpoint: &[LogLine],
    upto: u64,
) -> NativeAgents {
    let mut lines = from_checkpoint.iter().filter(|line| line.seq <= upto);
    let Some(first) = lines.next() else {
        return NativeAgents::default();
    };
    let (mut card, mut fold) = match &first.event {
        goat2_contracts::LogEvent::Checkpoint(checkpoint) => {
            (checkpoint.card.clone(), checkpoint.fold.clone())
        }
        goat2_contracts::LogEvent::ThreadCreated(created) => {
            goat2_thread_store::fold::initial(id, created, epoch, first.seq, &first.at)
        }
        _ => return NativeAgents::default(),
    };
    for line in lines {
        goat2_thread_store::fold::apply(&mut card, &mut fold, line);
    }
    NativeAgents {
        agents: fold.native_agents,
        truncated: fold.native_agents_truncated,
        from: fold.native_agents_from,
    }
}

/// Fold native agent history directly from an already-loaded replayed tail, starting at its newest
/// `Checkpoint` at or before `upto` (or `ThreadCreated` at index 0). Returns `None` when the tail
/// contains neither, so the caller can fall back to [native_agents_at_seq].
fn native_agents_from_tail(
    id: &ThreadId,
    epoch: &Epoch,
    lines: &[(LogLine, usize)],
    upto: u64,
) -> Option<NativeAgents> {
    let start = lines
        .iter()
        .rposition(|(line, _)| {
            line.seq <= upto && matches!(line.event, goat2_contracts::LogEvent::Checkpoint(_))
        })
        .or_else(|| {
            lines
                .first()
                .filter(|(line, _)| {
                    line.seq <= upto
                        && matches!(line.event, goat2_contracts::LogEvent::ThreadCreated(_))
                })
                .map(|_| 0)
        })?;
    let mut iter = lines[start..]
        .iter()
        .map(|(line, _)| line)
        .filter(|line| line.seq <= upto);
    let first = iter.next()?;
    let (mut card, mut fold) = match &first.event {
        goat2_contracts::LogEvent::Checkpoint(checkpoint) => {
            (checkpoint.card.clone(), checkpoint.fold.clone())
        }
        goat2_contracts::LogEvent::ThreadCreated(created) => {
            goat2_thread_store::fold::initial(id, created, epoch, first.seq, &first.at)
        }
        _ => return None,
    };
    for line in iter {
        goat2_thread_store::fold::apply(&mut card, &mut fold, line);
    }
    Some(NativeAgents {
        agents: fold.native_agents,
        truncated: fold.native_agents_truncated,
        from: fold.native_agents_from,
    })
}

/// Find the latest `Checkpoint` at or before `upto` (or the start of the log) in one backward scan
/// and fold native agent history up to `upto`. Never reads past `upto`, so a run finishing
/// concurrently cannot move the checkpoint past the replay cursor.
fn native_agents_at_seq(
    store: &dyn ThreadStore,
    id: &ThreadId,
    epoch: &Epoch,
    upto: u64,
) -> Result<NativeAgents, StoreError> {
    const NATIVE_PAGE: usize = 256;
    if upto == 0 {
        return Ok(NativeAgents::default());
    }
    let mut before = upto.saturating_add(1);
    let mut rev_lines: Vec<LogLine> = Vec::new();
    loop {
        let (lines, more, first) = store.read_page_cursor(id, before, NATIVE_PAGE)?;
        for line in lines.into_iter().rev() {
            if line.seq > upto {
                continue;
            }
            let is_checkpoint = matches!(line.event, goat2_contracts::LogEvent::Checkpoint(_));
            rev_lines.push(line);
            if is_checkpoint {
                rev_lines.reverse();
                return Ok(native_agents_at(id, epoch, &rev_lines, upto));
            }
        }
        match first {
            Some(first) if more && first < before => before = first,
            _ => break,
        }
    }
    rev_lines.reverse();
    Ok(native_agents_at(id, epoch, &rev_lines, upto))
}

/// The rule that picks a fresh replay's start, sent on every `thread_caught_up` so a client drops
/// lines it kept under another rule (owner 2026-12-01, G28: cached threads opened blank). Bump it
/// whenever the start rule changes. 1: the latest turns ([scan_fresh_tail]).
const REPLAY_RULE: u32 = 2;

/// How far back [scan_fresh_tail] reads for the latest turn, in log seqs (unknown event types count
/// too): a latest turn longer than this (items, inputs and requests, not text deltas) opens at its
/// run-end checkpoint as before in desktop mode. Far above a cursor replay's bound
/// ([limits::REPLAY_MAX_EVENTS]), since a fresh replay already sends a running turn whole.
const TURN_SCAN_MAX_LINES: u64 = 8192;
/// Turns a fresh replay opens with, and the encoded size the turns before the latest may add
/// (v1 apps/server/src/orchestration-v2/threadHistoryPaging.ts:16-21 @ 916b5ccc1b2: 10 user turns,
/// 1 MiB; the latest turn is always whole, as a running one is).
const FRESH_TURNS: usize = 10;
const FRESH_MAX_BYTES: usize = limits::REPLAY_MAX_BYTES;
const COMPACT_FRESH_TURNS: usize = limits::COMPACT_REPLAY_MAX_TURNS;
const COMPACT_FRESH_MAX_BYTES: usize = limits::COMPACT_REPLAY_MAX_BYTES;
const MAX_REQUESTED_TURNS: usize = 50;
const MIN_REQUESTED_BYTES: usize = 4096;

/// Fresh replay tail window policy derived from `ClientFrame::SubscribeThread`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TailBudget {
    compact: bool,
    max_turns: usize,
    max_bytes: usize,
}

impl Default for TailBudget {
    fn default() -> Self {
        Self {
            compact: false,
            max_turns: FRESH_TURNS,
            max_bytes: FRESH_MAX_BYTES,
        }
    }
}

impl TailBudget {
    fn from_subscribe(
        compact_window: Option<bool>,
        max_turns: Option<u32>,
        max_bytes: Option<u32>,
    ) -> Self {
        let compact = compact_window == Some(true);
        let default_turns = if compact {
            COMPACT_FRESH_TURNS
        } else {
            FRESH_TURNS
        };
        let default_bytes = if compact {
            COMPACT_FRESH_MAX_BYTES
        } else {
            FRESH_MAX_BYTES
        };
        Self {
            compact,
            max_turns: max_turns
                .map(|v| (v as usize).clamp(1, MAX_REQUESTED_TURNS))
                .unwrap_or(default_turns),
            max_bytes: max_bytes
                .map(|v| (v as usize).clamp(MIN_REQUESTED_BYTES, limits::REPLAY_MAX_BYTES))
                .unwrap_or(default_bytes),
        }
    }
}

/// Single bounded backward scan for a fresh replay (G28 + compact mobile tail).
///
/// Reads backwards from `last` via [ThreadStore::read_page_sized] in one pass with zero extra JSON
/// re-serialization:
/// - In desktop mode (`!budget.compact`), preserves exact G28 semantics: opens with up to
///   `budget.max_turns` turns (default 10), keeping the latest turn whole (up to
///   [TURN_SCAN_MAX_LINES] seqs) and adding older turns while they fit `budget.max_bytes` (1 MiB).
/// - In compact mobile mode (`budget.compact`), enforces BOTH `budget.max_turns` (default 3) AND
///   `budget.max_bytes` (default 128 KiB) across all lines including the latest turn, always
///   admitting at least one line so cursors never deadlock.
fn scan_fresh_tail(
    store: &dyn ThreadStore,
    id: &ThreadId,
    last: u64,
    budget: TailBudget,
) -> Result<Vec<(LogLine, usize)>, StoreError> {
    const DESKTOP_PAGE: usize = 256;
    const COMPACT_PAGE: usize = 64;
    if last == 0 {
        return Ok(Vec::new());
    }
    let page_size = if budget.compact {
        COMPACT_PAGE
    } else {
        DESKTOP_PAGE
    };
    let mut before = last.saturating_add(1);
    let mut rev_lines: Vec<(LogLine, usize)> = Vec::new();
    let mut runs = 0usize;
    // Inputs of the runs met so far whose input.accepted is not met yet.
    let mut waiting: HashSet<goat2_contracts::InputId> = HashSet::new();
    // Length of `rev_lines` at the newest complete-turn checkpoint boundary.
    let mut best_len: Option<usize> = None;

    if budget.compact {
        let mut total_bytes = 0usize;
        let mut stopped_by_budget = false;
        loop {
            let (lines, more, first) = store.read_page_sized(id, before, page_size)?;
            for (line, line_bytes) in lines.into_iter().rev() {
                if line.seq > last {
                    continue;
                }
                if !rev_lines.is_empty() && total_bytes + line_bytes > budget.max_bytes {
                    stopped_by_budget = true;
                    break;
                }
                let is_checkpoint = match &line.event {
                    goat2_contracts::LogEvent::RunStarted(started) => {
                        runs += 1;
                        waiting.extend(started.input_ids.iter().cloned());
                        false
                    }
                    goat2_contracts::LogEvent::InputAccepted(accepted) => {
                        waiting.remove(&accepted.input_id);
                        false
                    }
                    goat2_contracts::LogEvent::Checkpoint(_) => true,
                    _ => false,
                };
                total_bytes += line_bytes;
                rev_lines.push((line, line_bytes));
                if is_checkpoint && runs > 0 && waiting.is_empty() {
                    best_len = Some(rev_lines.len());
                    if runs >= budget.max_turns {
                        stopped_by_budget = true;
                        break;
                    }
                }
            }
            if stopped_by_budget {
                break;
            }
            match first {
                Some(first) if more && first < before => {
                    if best_len.is_none() && last.saturating_sub(first) > TURN_SCAN_MAX_LINES {
                        stopped_by_budget = true;
                        break;
                    }
                    before = first;
                }
                _ => break,
            }
        }
        if stopped_by_budget && let Some(len) = best_len {
            rev_lines.truncate(len);
        }
        rev_lines.reverse();
        return Ok(rev_lines);
    }

    let mut older_bytes = 0usize;
    let mut latest_checkpoint_len: Option<usize> = None;
    let mut stopped_by_budget = false;
    let mut hit_scan_limit = false;
    loop {
        let (lines, more, first) = store.read_page_sized(id, before, page_size)?;
        for (line, line_bytes) in lines.into_iter().rev() {
            if line.seq > last {
                continue;
            }
            if best_len.is_some() {
                older_bytes += line_bytes;
                if older_bytes > budget.max_bytes {
                    stopped_by_budget = true;
                    break;
                }
            }
            let is_checkpoint = match &line.event {
                goat2_contracts::LogEvent::RunStarted(started) => {
                    runs += 1;
                    waiting.extend(started.input_ids.iter().cloned());
                    false
                }
                goat2_contracts::LogEvent::InputAccepted(accepted) => {
                    waiting.remove(&accepted.input_id);
                    false
                }
                goat2_contracts::LogEvent::Checkpoint(_) => true,
                _ => false,
            };
            rev_lines.push((line, line_bytes));
            if is_checkpoint {
                if latest_checkpoint_len.is_none() {
                    latest_checkpoint_len = Some(rev_lines.len());
                }
                if runs > 0 && waiting.is_empty() {
                    if best_len.is_none() {
                        // The lines from here to the head count against the budget for the
                        // turns before (the latest turn itself is always sent whole).
                        older_bytes = 0;
                    }
                    best_len = Some(rev_lines.len());
                    if runs >= budget.max_turns {
                        stopped_by_budget = true;
                        break;
                    }
                }
            }
        }
        if stopped_by_budget {
            break;
        }
        match first {
            Some(first) if more && first < before => {
                if best_len.is_none() && last.saturating_sub(first) > TURN_SCAN_MAX_LINES {
                    hit_scan_limit = true;
                    break;
                }
                before = first;
            }
            // The start of the log; the whole log is within budget (or holds the latest turn).
            _ => break,
        }
    }
    if stopped_by_budget {
        if let Some(len) = best_len {
            rev_lines.truncate(len);
        }
    } else if hit_scan_limit {
        if let Some(len) = latest_checkpoint_len {
            rev_lines.truncate(len);
        } else {
            // Continue strictly backwards from `before <= last` so a run finishing concurrently
            // past `last` cannot race this fallback, and without re-reading pages already scanned.
            let mut rest_before = before;
            let mut found_checkpoint = false;
            loop {
                let (page_lines, more, first) =
                    store.read_page_sized(id, rest_before, page_size)?;
                for (line, line_bytes) in page_lines.into_iter().rev() {
                    if line.seq > last {
                        continue;
                    }
                    let is_checkpoint =
                        matches!(line.event, goat2_contracts::LogEvent::Checkpoint(_));
                    rev_lines.push((line, line_bytes));
                    if is_checkpoint {
                        found_checkpoint = true;
                        break;
                    }
                }
                if found_checkpoint {
                    break;
                }
                match first {
                    Some(first) if more && first < rest_before => rest_before = first,
                    _ => break,
                }
            }
        }
    }
    rev_lines.reverse();
    Ok(rev_lines)
}

fn replay(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
    budget: TailBudget,
) -> Result<Replay, StoreError> {
    // A thread deleted and recreated under the same id between the reads below would mix the
    // old thread's checkpoint with the new one's lines: read again when the epoch moved (once;
    // a second move answers what the second read saw, and the next resume resets on the epoch).
    let first = replay_once(store, id, after.clone(), forced, budget)?;
    if store.thread_epoch(id).as_ref() == Some(&first.epoch) {
        return Ok(first);
    }
    replay_once(store, id, after, forced, budget)
}

fn replay_once(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
    budget: TailBudget,
) -> Result<Replay, StoreError> {
    // Read `(card, fold)` atomically when available so `epoch`, `last`, and any compact fallback
    // snapshot all describe the exact same log position under a single slot lock.
    let (epoch, last, card_fold) = match store.card_and_fold(id) {
        Some((card, fold)) => (card.epoch.clone(), card.applied_seq, Some((card, fold))),
        None => {
            let epoch = store
                .thread_epoch(id)
                .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
            let last = store
                .last_seq(id)
                .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
            (epoch, last, None)
        }
    };
    let mut reset = forced;
    let start = match after {
        Some(cursor) if reset.is_none() && cursor.epoch != epoch => {
            reset = Some(ResetReason::EpochChanged);
            None
        }
        Some(cursor) if reset.is_none() && cursor.seq > last => {
            reset = Some(ResetReason::InvalidCursor);
            None
        }
        Some(cursor) if reset.is_none() => Some(cursor.seq),
        _ => None,
    };
    if let Some(seq) = start {
        // The store's cursor contract (subscribe.rs ResetReason::TooFarBehind): more than the replay
        // bound behind answers a fresh tail and a reset instead. `read_after_bounded_sized` stops
        // immediately on exceeding the bound before reading older pages or sealed segments.
        match store.read_after_bounded_sized(
            id,
            seq,
            limits::REPLAY_MAX_EVENTS,
            limits::REPLAY_MAX_BYTES,
        )? {
            None => {
                reset = Some(ResetReason::TooFarBehind);
            }
            Some(lines) => {
                let upto = lines.last().map_or(last, |(line, _)| line.seq.max(last));
                let native = match native_agents_from_tail(id, &epoch, &lines, upto) {
                    Some(native) => native,
                    None => native_agents_at_seq(store, id, &epoch, upto)?,
                };
                return Ok(Replay {
                    epoch,
                    lines,
                    last,
                    reset,
                    native,
                    snapshot_card: None,
                    snapshot_fold: None,
                });
            }
        }
    }
    let lines = scan_fresh_tail(store, id, last, budget)?;
    let upto = lines.last().map_or(last, |(line, _)| line.seq.max(last));
    let has_base_line = lines.iter().any(|(line, _)| {
        matches!(
            line.event,
            goat2_contracts::LogEvent::Checkpoint(_) | goat2_contracts::LogEvent::ThreadCreated(_)
        )
    });
    let (snapshot_card, snapshot_fold, native) = if budget.compact && !has_base_line {
        if let Some((card, fold)) = card_fold {
            let native = NativeAgents {
                agents: fold.native_agents.clone(),
                truncated: fold.native_agents_truncated,
                from: fold.native_agents_from,
            };
            (Some(Box::new(card)), Some(Box::new(fold)), native)
        } else {
            let native = match native_agents_from_tail(id, &epoch, &lines, upto) {
                Some(native) => native,
                None => native_agents_at_seq(store, id, &epoch, upto)?,
            };
            (None, None, native)
        }
    } else {
        let native = match native_agents_from_tail(id, &epoch, &lines, upto) {
            Some(native) => native,
            None => native_agents_at_seq(store, id, &epoch, upto)?,
        };
        (None, None, native)
    };
    Ok(Replay {
        epoch,
        lines,
        last,
        reset,
        native,
        snapshot_card,
        snapshot_fold,
    })
}
#[allow(clippy::too_many_arguments)]
async fn do_replay(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub: &str,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
    budget: TailBudget,
    accept_batches: bool,
    include_inherited: bool,
) -> Option<ThreadCursor> {
    let store = host.store();
    let read_id = id.clone();
    let fresh = after.is_none();
    let result = tokio::task::spawn_blocking(move || {
        let replay = replay(store.as_ref(), &read_id, after, forced, budget)?;
        let inherited = if include_inherited && (fresh || replay.reset.is_some()) {
            if replay.lines.first().is_some_and(|(line, _)| line.seq == 1) {
                crate::core::fork::history::inherited_page(
                    store.as_ref(),
                    &read_id,
                    None,
                    256 * 1024 - 64,
                    limits::HOST_FRAME_MAX_BYTES.saturating_sub(8192),
                    500,
                )
            } else {
                Ok(store.card(&read_id).and_then(|c| {
                    c.forked_from
                        .map(|_| crate::core::fork::history::pending_history())
                }))
            }
        } else {
            Ok(None)
        };
        Ok::<_, StoreError>((replay, inherited))
    })
    .await;
    let (replay, inherited_result) = match result {
        Ok(Ok(r)) => r,
        Ok(Err(StoreError::ThreadMissing(_))) => {
            send(
                tx,
                HostFrame::ThreadReset {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    reason: ResetReason::ThreadMissing,
                    epoch: Epoch::new(""),
                },
            );
            return None;
        }
        Ok(Err(e)) => {
            error(tx, Some(sub.into()), None, "store_error", e);
            return None;
        }
        Err(e) => {
            error(tx, Some(sub.into()), None, "store_error", e);
            return None;
        }
    };
    let inherited_history = match inherited_result {
        Ok(history) => history,
        Err(e) => {
            let code = if e == "inherited history line exceeds frame limit" {
                "payload_too_large"
            } else {
                "store_error"
            };
            error(tx, Some(sub.into()), None, code, e);
            return None;
        }
    };
    let had_reset = replay.reset.is_some();
    if let Some(reason) = replay.reset {
        send(
            tx,
            HostFrame::ThreadReset {
                machine: None,
                sub_id: sub.into(),
                thread_id: id.clone(),
                reason,
                epoch: replay.epoch.clone(),
            },
        );
    }
    let mut last = replay.last;
    if accept_batches {
        let mut chunk: Vec<LogLine> = Vec::new();
        let mut chunk_bytes = 0usize;
        for (line, line_bytes) in replay.lines {
            last = last.max(line.seq);
            if !chunk.is_empty()
                && (chunk.len() >= limits::REPLAY_BATCH_MAX_EVENTS
                    || chunk_bytes + line_bytes > limits::REPLAY_BATCH_MAX_BYTES)
            {
                send(
                    tx,
                    HostFrame::ThreadEventBatch {
                        machine: None,
                        sub_id: sub.into(),
                        thread_id: id.clone(),
                        lines: std::mem::take(&mut chunk),
                    },
                );
                chunk_bytes = 0;
            }
            chunk_bytes += line_bytes;
            chunk.push(line);
        }
        if !chunk.is_empty() {
            send(
                tx,
                HostFrame::ThreadEventBatch {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    lines: chunk,
                },
            );
        }
    } else {
        for (line, _) in replay.lines {
            last = last.max(line.seq);
            send(
                tx,
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    line: Box::new(line),
                },
            );
        }
    }
    let cursor = ThreadCursor {
        epoch: replay.epoch,
        seq: last,
    };
    let card = match replay.snapshot_card {
        Some(card) => Some(Box::new(host.serve_card(*card))),
        None => host
            .store()
            .card(id)
            .map(|raw| host.serve_card(raw))
            .filter(|served| {
                (!fresh && !had_reset) || served.start_hold.is_some() || served.run_stop.is_some()
            })
            .map(Box::new),
    };
    send(
        tx,
        HostFrame::ThreadCaughtUp {
            machine: None,
            sub_id: sub.into(),
            thread_id: id.clone(),
            cursor: cursor.clone(),
            inherited_history,
            native_agents: replay.native.agents,
            native_agents_truncated: replay.native.truncated,
            native_agents_from: replay.native.from,
            replay_rule: REPLAY_RULE,
            card,
            fold: replay.snapshot_fold,
        },
    );
    Some(cursor)
}

/// Why a thread subscription answers again.
enum Again {
    /// The client keeps what it has: lines after the last one queued for it, then the streaming
    /// snapshot and the agent cursors. Overflow recovery (frames dropped over the cap, the live
    /// feed or owner broadcast lagged, a resync the queue had no room for) and a stream buffer
    /// that missed a delta: none changes the log, so none needs a thread_reset (PRD perf.md #14
    /// invariant 6).
    Resume,
    /// The live feed said the thread itself reset (its epoch changed): a replay with that reason.
    Reset(ResetReason),
}

// Same wire shape as HostFrame::ItemStarted, borrowed to avoid cloning an item's body per
// subscriber. Only the serialized frame is allocated by `send`.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ItemStartedFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    thread_id: &'a ThreadId,
    item: &'a TurnItem,
}
fn started_frame<'a>(sub: &'a str, id: &'a ThreadId, item: &'a TurnItem) -> ItemStartedFrame<'a> {
    ItemStartedFrame {
        kind: "item_started",
        sub_id: sub,
        thread_id: id,
        item,
    }
}
fn send_started(tx: &Tx, sub: &str, id: &ThreadId, item: &TurnItem) {
    send(tx, started_frame(sub, id, item));
}
fn send_running(tx: &Tx, sub: &str, id: &ThreadId, items: Vec<Arc<TurnItem>>) {
    for item in items {
        send_started(tx, sub, id, &item);
    }
}
#[allow(clippy::too_many_arguments)]
async fn thread(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub: String,
    id: ThreadId,
    after: Option<ThreadCursor>,
    budget: TailBudget,
    accept_batches: bool,
    include_inherited: bool,
    mut resync: mpsc::UnboundedReceiver<ItemId>,
    coalesce: Coalesce,
    local_ui: bool,
) {
    let full = tx.unbounded();
    // While this subscription lives the thread is open: its remote children's machines stay linked.
    let _view = host.open_thread_view(&id);
    let (mut rx, snapshot) = host.watch_thread(&id);
    let Some(mut sent) = do_replay(
        &host,
        &full,
        &sub,
        &id,
        after,
        None,
        budget,
        accept_batches,
        include_inherited,
    )
    .await
    else {
        return;
    };
    // `sent` is the client's position: the last line queued for it. `last` is the last line this
    // subscription has seen (sent or dropped), which skips live lines the replay already carried.
    let mut last = sent.seq;
    let mut streams = Streams::default();
    streams.load(host.as_ref(), &full, &sub, &id, snapshot);
    send_running(&full, &sub, &id, host.running_items(&id));
    // The agent cursor (P3-K): after the snapshot and in the same burst, the latest snapshot of each
    // live target; then the host's coalesced snapshots. Ephemeral: never part of the replayed log.
    let (cursors, mut cursor_rx) = host.watch_cursor(&id);
    let mut drawn = Drawn::default();
    drawn.replay(&full, &sub, &id, cursors);
    let owner_relay = local_ui.then(|| host.screen_relay()).flatten();
    let owner_key = owner_relay
        .as_ref()
        .and_then(|relay| crate::screen::relay::TabPort::thread_key(relay.as_ref(), &id));
    let mut owner_rx = if let (Some(relay), Some(_)) = (&owner_relay, &owner_key) {
        let (owners, rx) = relay.watch_owners(&id);
        send_owners(&full, &sub, &id, owners, relay.owner_epoch());
        Some(rx)
    } else {
        None
    };
    let mut cursor_open = true;
    tx.burst_done();
    let mut tick = tokio::time::interval(coalesce.every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Start widget coalescing after one full window (not immediately at t=0) and re-arm on the
    // first delta of each fresh widget burst so idle gaps never cause a 0ms partial flush.
    let mut widget_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + WIDGET_COALESCE_EVERY,
        WIDGET_COALESCE_EVERY,
    );
    widget_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        // Over the connection's queue cap a frame of this subscription was dropped: once the
        // client has read most of what is queued, resume from the last line it was sent.
        let mut again = None;
        if tx.behind() {
            streams.pending.clear();
            streams.pending_bytes = 0;
            streams.pending_widget_bytes = 0;
            again = Some(Again::Resume);
        }
        if again.is_none() {
            tokio::select! {
                owner = async { owner_rx.as_mut().expect("enabled").recv().await }, if owner_rx.is_some() => match owner {
                    Ok(owner) if owner_key.as_ref().is_some_and(|key| owner.tab_ref.thread_id.as_str() == key.as_str()) => {
                        send_owner(&tx, &sub, &id, owner);
                        if tx.behind() {
                            again = Some(Again::Resume);
                        }
                    },
                    Ok(_) => {},
                    Err(broadcast::error::RecvError::Lagged(_)) => again = Some(Again::Resume),
                    Err(broadcast::error::RecvError::Closed) => {
                        error(&full, Some(sub.clone()), None, "owner_stream_lagged", "Browser ownership is unavailable.");
                        owner_rx = None;
                    },
                },
                _ = tick.tick(), if streams.has_pending_non_widget() => streams.flush_non_widget(host.as_ref(), &tx, &full, &sub, &id),
                _ = widget_tick.tick(), if streams.has_pending_widget() => streams.flush_widget(host.as_ref(), &tx, &full, &sub, &id),
                cursor = cursor_rx.recv(), if cursor_open => match cursor {
                    Some(snapshot) => {
                        streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        let noted = snapshot.clone();
                        send(&tx, HostFrame::AgentCursor { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            snapshot,
                        });
                        drawn.note_sent(&noted, tx.behind());
                    }
                    None => cursor_open = false,
                },
                requested = resync.recv() => {
                    streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                    // Only a stream still live now: an ended one's text is never sent again (its
                    // ending line reached or reaches the client after what was sent).
                    if let Some(item_id) = requested
                        && let Some(stream) = streams.live(host.as_ref(), &id, &item_id)
                    {
                        // The whole item, asked for by the client: a burst like a snapshot while
                        // the queue has room; otherwise the subscription resumes once the client
                        // has read the queue down, and that answer carries the item's snapshot (a
                        // client that repeats resync_item without reading cannot grow the queue).
                        if tx.has_burst_room() && !tx.behind() {
                            let (base, text) = stream.sendable();
                            send(&full, HostFrame::TextAppend { machine: None,
                                sub_id: sub.clone(),
                                thread_id: id.clone(),
                                item_id,
                                offset: base,
                                stream_kind: wire_kind(stream.kind),
                                text: text.to_owned(),
                                replace: true,
                            });
                            tx.burst_done();
                        } else {
                            tx.mark_behind();
                        }
                    }
                }
                update = rx.recv() => match update {
                    Ok(ThreadLive::Line(line)) if line.seq > last => {
                        streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        streams.past_replay = true;
                        last = line.seq;
                        send_whole_if_large(&tx, &full, HostFrame::ThreadEvent { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            line: Box::new((*line).clone()),
                        });
                        // Queued unless this subscription is dropping: the first drop makes every
                        // later frame drop too, so the client has every line up to this one.
                        if !tx.behind() {
                            sent.seq = line.seq;
                        }
                    }
                    Ok(ThreadLive::Text { item_id, stream, offset, stream_kind, text }) => {
                        let had_pending_widget = streams.has_pending_widget();
                        if !streams.append(item_id, stream, offset, stream_kind, text) {
                            // Refresh rather than retain an incomplete or divergent buffer: the
                            // resume's snapshot (offset 0) replaces the client's text of the item.
                            again = Some(Again::Resume);
                        } else if stream_kind == goat2_contracts::ContentStreamKind::WidgetHtml {
                            if streams.pending_widget_bytes >= WIDGET_COALESCE_BYTES {
                                streams.flush_widget(host.as_ref(), &tx, &full, &sub, &id);
                            } else if !had_pending_widget && streams.has_pending_widget() {
                                widget_tick.reset();
                            }
                        } else if streams.pending_bytes >= coalesce.bytes {
                            streams.flush_non_widget(host.as_ref(), &tx, &full, &sub, &id);
                        }
                    }
                    Ok(ThreadLive::ItemStarted(item)) => {
                        if host.item_is_running(&id, &item) {
                            streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                            // A large start (e.g. a Write carrying a whole file) goes whole, as log lines do.
                            send_whole_if_large(&tx, &full, started_frame(&sub, &id, &item));
                        }
                    }
                    Ok(ThreadLive::Usage { usage, updated_at }) => {
                        streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        send(&tx, HostFrame::ThreadUsage { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            usage: *usage,
                            updated_at,
                        });
                    }
                    Ok(ThreadLive::TextDone { item_id }) => {
                        streams.flush(host.as_ref(), &tx, &full, &sub, &id);
                        streams.texts.remove(&item_id);
                    }
                    Ok(ThreadLive::Reset { reason, .. }) => again = Some(Again::Reset(reason)),
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        again = Some(Again::Resume);
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
        if let Some(again) = again {
            if owner_rx.is_some() {
                // This frame bypasses the capped queue: the client must hide owner-dependent
                // pictures before waiting for a fresh snapshot. The thread stream stays open.
                error(
                    &full,
                    Some(sub.clone()),
                    None,
                    "owner_stream_lagged",
                    "Browser ownership is being refreshed.",
                );
            }
            // Never start a burst on top of an unread one (a lag during a replay would otherwise
            // queue replay after replay): wait until the client has read the queue down first.
            tx.wait_drained().await;
            let (new_rx, items) = host.watch_thread(&id);
            rx = new_rx;
            streams = Streams::default();
            let (after, forced) = match again {
                Again::Resume => (Some(sent.clone()), None),
                Again::Reset(reason) => (None, Some(reason)),
            };
            // The same answer a subscribe_thread with this cursor gets: the store may still answer
            // a reset for it (another epoch, or more than the replay bound behind).
            let Some(cursor) = do_replay(
                &host,
                &full,
                &sub,
                &id,
                after,
                forced,
                budget,
                accept_batches,
                include_inherited,
            )
            .await
            else {
                return;
            };
            last = cursor.seq;
            sent = cursor;
            streams.load(host.as_ref(), &full, &sub, &id, items);
            // The items still running, checked now: an item that completed while the client was
            // away is not started again (P3-R running tool rows, after a resume or a reset).
            send_running(&full, &sub, &id, host.running_items(&id));
            // The live cursors in the burst: the client drops what it showed on thread_reset, and
            // after a resume a hiding snapshot may have been dropped with the overflow.
            let (cursors, new_cursor_rx) = host.watch_cursor(&id);
            cursor_rx = new_cursor_rx;
            cursor_open = true;
            drawn.replay(&full, &sub, &id, cursors);
            if let (Some(relay), Some(_)) = (&owner_relay, &owner_key) {
                let (owners, rx) = relay.watch_owners(&id);
                owner_rx = Some(rx);
                send_owners(&full, &sub, &id, owners, relay.owner_epoch());
            }
            tx.burst_done();
        }
    }
}

fn send_owner(tx: &Tx, sub: &str, thread: &ThreadId, record: crate::screen::relay::TabOwner) {
    send(
        tx,
        HostFrame::BrowserTabOwner {
            machine: None,
            sub_id: sub.to_owned(),
            thread_id: thread.clone(),
            tab_id: record.tab_ref.tab_id.as_str().to_owned(),
            generation: record.tab_ref.generation,
            owner: record.owner,
            sequence: record.sequence,
            title: None,
            url: None,
            closed: record.closed,
        },
    );
}

fn send_owners(
    tx: &Tx,
    sub: &str,
    thread: &ThreadId,
    owners: Vec<crate::screen::relay::TabOwner>,
    epoch: &str,
) {
    for owner in owners {
        send_owner(tx, sub, thread, owner);
    }
    send(
        tx,
        HostFrame::BrowserTabOwnersCaughtUp {
            sub_id: sub.to_owned(),
            thread_id: thread.clone(),
            owner_epoch: Some(epoch.to_owned()),
        },
    );
}

/// Agent cursors a thread subscription may have drawn on its client: per target, the last
/// snapshot sent that did not hide it (hidden and yielded hide it, as in the cursor relay).
#[derive(Default)]
struct Drawn(HashMap<String, AgentCursorSnapshot>);

/// Hidden and yielded take a target's cursor off the client's screen.
fn hides(snapshot: &AgentCursorSnapshot) -> bool {
    matches!(
        snapshot.phase,
        AgentCursorPhase::Hidden | AgentCursorPhase::Yielded
    )
}

impl Drawn {
    /// A replay burst's snapshot (never dropped): the target is drawn unless it hides.
    fn note(&mut self, snapshot: &AgentCursorSnapshot) {
        let target = &snapshot.identity.target_id;
        if hides(snapshot) {
            self.0.remove(target);
        } else {
            self.0.insert(target.clone(), snapshot.clone());
        }
    }

    /// A live snapshot after its send, `behind` when the subscription is dropping (this frame
    /// may have been the one dropped). A drawing snapshot is kept either way (if it was dropped,
    /// the resume only sends a redundant hide). A hide forgets the target only if it was queued:
    /// a dropped hide keeps it, so the resume's replay hides it when it is no longer live (final
    /// review of 2930037 P2: forgetting it first left the client a stale cursor).
    fn note_sent(&mut self, snapshot: &AgentCursorSnapshot, behind: bool) {
        if !(behind && hides(snapshot)) {
            self.note(snapshot);
        }
    }

    /// Part of a replay burst: a hiding snapshot for each target drawn but no longer live (its
    /// own hiding snapshot may have been dropped over the cap, and the relay forgets a target
    /// once it has hidden), then the latest snapshot of each live target. The hide repeats the
    /// last drawn snapshot one sequence later, hidden and without a point.
    fn replay(&mut self, tx: &Tx, sub: &str, id: &ThreadId, live: Vec<AgentCursorSnapshot>) {
        let mut gone: Vec<AgentCursorSnapshot> = std::mem::take(&mut self.0)
            .into_values()
            .filter(|drawn| {
                !live
                    .iter()
                    .any(|s| s.identity.target_id == drawn.identity.target_id)
            })
            .collect();
        gone.sort_by(|a, b| a.identity.target_id.cmp(&b.identity.target_id));
        for mut snapshot in gone {
            snapshot.phase = AgentCursorPhase::Hidden;
            snapshot.point = None;
            snapshot.needs_you = None;
            snapshot.identity.sequence = snapshot.identity.sequence.saturating_add(1);
            send(
                tx,
                HostFrame::AgentCursor {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    snapshot,
                },
            );
        }
        for snapshot in live {
            self.note(&snapshot);
            send(
                tx,
                HostFrame::AgentCursor {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    snapshot,
                },
            );
        }
    }
}

/// Adaptive coalescing window for `ContentStreamKind::WidgetHtml` deltas (100–150ms band).
pub const WIDGET_COALESCE_EVERY: Duration = Duration::from_millis(120);
/// Adaptive byte threshold for `ContentStreamKind::WidgetHtml` deltas (8 KiB).
pub const WIDGET_COALESCE_BYTES: usize = 8 * 1024;
/// Flag appended once when a live `WidgetHtml` stream exceeds `WIDGET_STREAM_MAX_BYTES`.
pub const WIDGET_TRUNCATED_MARKER: &str = "[widget truncated at 256 KiB]";

/// How long and how much text deltas are held before they go out together.
#[derive(Clone, Copy)]
struct Coalesce {
    every: Duration,
    bytes: usize,
}

/// Text a thread subscription has sent per streaming item, and appends not yet sent: deltas are
/// coalesced per item (flushed on a short timer, at a size, and before any other frame, so the
/// client sees them in order), and each item keeps its UTF-16 length as it grows. A
/// `command_output` item keeps only its tail, as the host does; a subscriber that falls more than
/// [goat2_contracts::limits::COMMAND_OUTPUT_BEHIND_UTF16] units behind on one gets the tail again
/// (a `replace` append) instead of the appends (v1 CommandOutputHub.ts). A `widget_html` item uses
/// adaptive 120ms / 8 KiB coalescing and caps its live buffer at `WIDGET_STREAM_MAX_BYTES` (256 KiB).
#[derive(Default)]
struct Streams {
    texts: HashMap<ItemId, Stream>,
    /// A live line newer than the subscription's replay came (set after the flush that precedes
    /// it). Lines reach the feed in seq order, so every delta taken after it was sent after the
    /// replay's read, while its stream was live: a stream of such text that ended since ended
    /// with a line newer than the replay, which follows on the feed (the host ends a stream
    /// before it appends that line), so its text may go out first. Until then a flush sends only
    /// streams the host still has live ([WsHost::live_streams]): a delta queued before the
    /// replay's read may belong to a stream that ended in the replayed range.
    past_replay: bool,
    /// Items with unsent text, in the order their first unsent delta came.
    pending: Vec<ItemId>,
    pending_bytes: usize,
    pending_widget_bytes: usize,
}
struct Stream {
    /// The host's stream id ([crate::api::StreamingItem::stream]).
    stream: u64,
    kind: goat2_contracts::ContentStreamKind,
    /// The stream from `base` on (a `command_output` item: its tail; a `widget_html` item: capped at 256 KiB).
    text: String,
    /// UTF-16 code units of the whole stream (wire offsets count those).
    units: u64,
    /// UTF-16 units dropped before `text`.
    base: u64,
    /// Offset and text of the deltas not sent yet.
    unsent: Option<(u64, String)>,
    /// Send the tail as a replace append at the next flush instead of `unsent`.
    replace: bool,
    /// True once a `widget_html` stream hit `WIDGET_STREAM_MAX_BYTES` and emitted its truncation flag.
    widget_truncated: bool,
}
impl Stream {
    fn is_widget(&self) -> bool {
        self.kind == goat2_contracts::ContentStreamKind::WidgetHtml
    }

    /// Cut a `command_output` tail back to the limit once it passed the limit plus the slack.
    fn keep_tail(&mut self) {
        if self.kind == goat2_contracts::ContentStreamKind::CommandOutput {
            let max = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
            if self.units - self.base > max + crate::util::command_tail_slack() {
                self.base +=
                    crate::util::keep_utf16_tail(&mut self.text, self.units - self.base, max);
            }
        }
    }

    /// What a replace sends: at most the limit's tail, with its base.
    fn sendable(&self) -> (u64, &str) {
        if self.kind != goat2_contracts::ContentStreamKind::CommandOutput {
            return (self.base, &self.text);
        }
        let max = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
        let (cut, dropped) = crate::util::utf16_tail(&self.text, self.units - self.base, max);
        (self.base + dropped, &self.text[cut..])
    }
}

fn cap_widget_text(text: &str) -> (String, bool) {
    let cap = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
    if text.len() <= cap {
        return (text.to_owned(), false);
    }
    let mut end = cap.saturating_sub(WIDGET_TRUNCATED_MARKER.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + WIDGET_TRUNCATED_MARKER.len());
    out.push_str(&text[..end]);
    out.push_str(WIDGET_TRUNCATED_MARKER);
    (out, true)
}

impl Streams {
    fn has_pending_non_widget(&self) -> bool {
        self.pending
            .iter()
            .any(|id| self.texts.get(id).is_some_and(|s| !s.is_widget()))
    }

    fn has_pending_widget(&self) -> bool {
        self.pending
            .iter()
            .any(|id| self.texts.get(id).is_some_and(Stream::is_widget))
    }

    /// The item's stream if the host still has it live; an ended one is forgotten.
    fn live(&mut self, host: &dyn WsHost, id: &ThreadId, item_id: &ItemId) -> Option<&Stream> {
        let stream = self.texts.get(item_id)?.stream;
        if host.live_streams(id, &[stream]).contains(&stream) {
            self.texts.get(item_id)
        } else {
            self.forget(item_id);
            None
        }
    }

    /// Drop an item's stream and its unsent text.
    fn forget(&mut self, item_id: &ItemId) {
        if let Some(stream) = self.texts.remove(item_id) {
            let is_widget = stream.is_widget();
            if let Some((_, unsent)) = stream.unsent {
                if is_widget {
                    self.pending_widget_bytes =
                        self.pending_widget_bytes.saturating_sub(unsent.len());
                } else {
                    self.pending_bytes = self.pending_bytes.saturating_sub(unsent.len());
                }
            }
            self.pending.retain(|id| id != item_id);
        }
    }

    /// The captured snapshot, only the streams still live now ([WsHost::live_streams]): a stream
    /// that ended since it was captured (its ending line may be in the replay just sent) is
    /// never sent as text still being written.
    fn load(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        sub: &str,
        id: &ThreadId,
        items: Vec<StreamingItem>,
    ) {
        let ids: Vec<u64> = items.iter().map(|item| item.stream).collect();
        let live = host.live_streams(id, &ids);
        for item in items.into_iter().filter(|item| live.contains(&item.stream)) {
            let raw_units = utf16_len(&item.text);
            let (text, widget_truncated) =
                if item.stream_kind == goat2_contracts::ContentStreamKind::WidgetHtml {
                    cap_widget_text(&item.text)
                } else {
                    (item.text, false)
                };
            send(
                tx,
                HostFrame::TextAppend {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    item_id: item.item_id.clone(),
                    offset: item.base,
                    stream_kind: wire_kind(item.stream_kind),
                    text: text.clone(),
                    replace: true,
                },
            );
            let units = item.base + raw_units;
            self.texts.insert(
                item.item_id,
                Stream {
                    stream: item.stream,
                    kind: item.stream_kind,
                    text,
                    units,
                    base: item.base,
                    unsent: None,
                    replace: false,
                    widget_truncated,
                },
            );
        }
    }

    /// Takes a delta: false when it neither continues nor repeats the item's text.
    fn append(
        &mut self,
        item_id: ItemId,
        stream_id: u64,
        offset: u64,
        kind: goat2_contracts::ContentStreamKind,
        text: String,
    ) -> bool {
        // Another stream under the same item id (an earlier one ended): start over with it.
        if self
            .texts
            .get(&item_id)
            .is_some_and(|stream| stream.stream != stream_id)
        {
            self.forget(&item_id);
        }
        let stream = self.texts.entry(item_id.clone()).or_insert_with(|| Stream {
            stream: stream_id,
            kind,
            text: String::new(),
            units: 0,
            base: 0,
            unsent: None,
            replace: false,
            widget_truncated: false,
        });
        if offset == stream.units {
            let units = utf16_len(&text);
            if stream.is_widget() {
                stream.units += units;
                if stream.widget_truncated {
                    return true;
                }
                let cap = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
                if stream.text.len() + text.len() > cap {
                    let max_content = cap.saturating_sub(WIDGET_TRUNCATED_MARKER.len());
                    stream.widget_truncated = true;
                    if stream.text.len() <= max_content {
                        let mut cut = text.len().min(max_content - stream.text.len());
                        while cut > 0 && !text.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        let mut emitted =
                            String::with_capacity(cut + WIDGET_TRUNCATED_MARKER.len());
                        emitted.push_str(&text[..cut]);
                        emitted.push_str(WIDGET_TRUNCATED_MARKER);
                        let wire_offset = utf16_len(&stream.text);
                        stream.text.push_str(&emitted);
                        if !stream.replace && stream.unsent.is_none() {
                            self.pending.push(item_id);
                        }
                        if !stream.replace {
                            self.pending_widget_bytes += emitted.len();
                            match &mut stream.unsent {
                                Some((_, unsent)) => unsent.push_str(&emitted),
                                None => stream.unsent = Some((wire_offset, emitted)),
                            }
                        }
                    } else {
                        let mut cut = max_content.min(stream.text.len());
                        while cut > 0 && !stream.text.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        stream.text.truncate(cut);
                        stream.text.push_str(WIDGET_TRUNCATED_MARKER);
                        if let Some((_, dropped)) = stream.unsent.take() {
                            self.pending_widget_bytes =
                                self.pending_widget_bytes.saturating_sub(dropped.len());
                        }
                        if !stream.replace {
                            self.pending.push(item_id);
                        }
                        stream.replace = true;
                    }
                    return true;
                }
                let wire_offset = utf16_len(&stream.text);
                stream.text.push_str(&text);
                if !stream.replace && stream.unsent.is_none() {
                    self.pending.push(item_id);
                }
                if !stream.replace {
                    self.pending_widget_bytes += text.len();
                    match &mut stream.unsent {
                        Some((_, unsent)) => unsent.push_str(&text),
                        None => stream.unsent = Some((wire_offset, text)),
                    }
                }
                return true;
            }
            stream.text.push_str(&text);
            stream.units += units;
            stream.keep_tail();
            if !stream.replace && stream.unsent.is_none() {
                self.pending.push(item_id);
            }
            if stream.replace {
                // The tail goes out whole at the next flush.
            } else {
                self.pending_bytes += text.len();
                match &mut stream.unsent {
                    Some((_, unsent)) => unsent.push_str(&text),
                    None => stream.unsent = Some((offset, text)),
                }
                let behind = stream
                    .unsent
                    .as_ref()
                    .map_or(0, |(at, _)| stream.units - at);
                if stream.kind == goat2_contracts::ContentStreamKind::CommandOutput
                    && behind > goat2_contracts::limits::COMMAND_OUTPUT_BEHIND_UTF16 as u64
                {
                    if let Some((_, dropped)) = stream.unsent.take() {
                        self.pending_bytes = self.pending_bytes.saturating_sub(dropped.len());
                    }
                    stream.replace = true;
                }
            }
            true
        } else if offset < stream.base {
            // Older than the kept tail: already sent or dropped, if it ends within the stream;
            // the part that overlaps the kept tail must match it.
            let end = offset + utf16_len(&text);
            if end > stream.units {
                return false;
            }
            if end <= stream.base {
                return true;
            }
            let skip = stream.base - offset;
            let Some(overlap) = utf16_suffix(&text, skip) else {
                return false;
            };
            text_matches_at(&stream.text, 0, overlap)
        } else {
            // Already included in the snapshot.
            offset < stream.units
                && (stream.widget_truncated
                    || text_matches_at(&stream.text, offset - stream.base, &text))
        }
    }

    fn flush(&mut self, host: &dyn WsHost, tx: &Tx, full: &Tx, sub: &str, id: &ThreadId) {
        self.flush_matching(host, tx, full, sub, id, |_| true);
    }

    fn flush_non_widget(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        full: &Tx,
        sub: &str,
        id: &ThreadId,
    ) {
        self.flush_matching(host, tx, full, sub, id, |s| !s.is_widget());
    }

    fn flush_widget(&mut self, host: &dyn WsHost, tx: &Tx, full: &Tx, sub: &str, id: &ThreadId) {
        self.flush_matching(host, tx, full, sub, id, Stream::is_widget);
    }

    /// `full` is the subscription's whole-burst sender: an item whose unsent text is larger
    /// than one piece goes out through it (like a snapshot; that text is in memory anyway) while
    /// the queue is under half the cap, so a single large delta never resets a client that keeps
    /// up. Over half the cap it goes through the capped sender like any frame, and a client that
    /// stopped reading gets the normal reset (review round 4 P1: large deltas grew the queue
    /// without bound). A replace sends the item's tail, its first piece marked `replace`.
    ///
    /// Until [Streams::past_replay], only streams still live now are sent ([WsHost::live_streams],
    /// one lookup per flush, no frame sent while the host's lock is held): the others are
    /// forgotten with their unsent text, whatever was queued before the subscription's replay.
    fn flush_matching(
        &mut self,
        host: &dyn WsHost,
        tx: &Tx,
        full: &Tx,
        sub: &str,
        id: &ThreadId,
        mut include: impl FnMut(&Stream) -> bool,
    ) {
        let mut to_flush = Vec::new();
        let mut remaining = Vec::new();
        for item_id in std::mem::take(&mut self.pending) {
            if self.texts.get(&item_id).is_some_and(&mut include) {
                to_flush.push(item_id);
            } else if self.texts.contains_key(&item_id) {
                remaining.push(item_id);
            }
        }
        self.pending = remaining;
        if to_flush.is_empty() {
            return;
        }
        let mut burst = false;
        let ids: Vec<u64> = to_flush
            .iter()
            .filter_map(|item_id| self.texts.get(item_id).map(|stream| stream.stream))
            .collect();
        let live = if self.past_replay {
            ids.iter().copied().collect()
        } else if ids.is_empty() {
            HashSet::new()
        } else {
            host.live_streams(id, &ids)
        };
        for item_id in to_flush {
            if self
                .texts
                .get(&item_id)
                .is_some_and(|stream| !live.contains(&stream.stream))
            {
                if let Some(removed) = self.texts.remove(&item_id)
                    && let Some((_, ref unsent)) = removed.unsent
                {
                    if removed.is_widget() {
                        self.pending_widget_bytes =
                            self.pending_widget_bytes.saturating_sub(unsent.len());
                    } else {
                        self.pending_bytes = self.pending_bytes.saturating_sub(unsent.len());
                    }
                }
                continue;
            }
            let Some(stream) = self.texts.get_mut(&item_id) else {
                continue;
            };
            let is_widget = stream.is_widget();
            let (mut offset, text, mut replace) = if std::mem::take(&mut stream.replace) {
                let (base, text) = stream.sendable();
                (base, text.to_owned(), true)
            } else if let Some((offset, text)) = stream.unsent.take() {
                if is_widget {
                    self.pending_widget_bytes =
                        self.pending_widget_bytes.saturating_sub(text.len());
                } else {
                    self.pending_bytes = self.pending_bytes.saturating_sub(text.len());
                }
                (offset, text, false)
            } else {
                continue;
            };
            // In pieces of at most FLUSH_PIECE_BYTES, so no frame is huge.
            let large = text.len() > FLUSH_PIECE_BYTES && !tx.behind() && tx.has_burst_room();
            burst |= large;
            let out = if large { full } else { tx };
            for piece in pieces(&text, FLUSH_PIECE_BYTES) {
                send(
                    out,
                    HostFrame::TextAppend {
                        machine: None,
                        sub_id: sub.into(),
                        thread_id: id.clone(),
                        item_id: item_id.clone(),
                        offset,
                        stream_kind: wire_kind(stream.kind),
                        text: piece.to_owned(),
                        replace: std::mem::take(&mut replace),
                    },
                );
                offset += utf16_len(piece);
            }
            if replace {
                // An empty tail (the host dropped it): still tell the client where it starts.
                send(
                    out,
                    HostFrame::TextAppend {
                        machine: None,
                        sub_id: sub.into(),
                        thread_id: id.clone(),
                        item_id: item_id.clone(),
                        offset,
                        stream_kind: wire_kind(stream.kind),
                        text: String::new(),
                        replace: true,
                    },
                );
            }
        }
        if burst {
            tx.burst_done();
        }
    }
}

/// Largest text_append piece a flush sends.
const FLUSH_PIECE_BYTES: usize = 16 * 1024;

/// `text` cut at char boundaries into pieces of at most `max` bytes (a char longer than
/// `max` stays whole).
fn pieces(text: &str, max: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let mut cut = max;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut == 0 {
            cut = rest.chars().next().map_or(rest.len(), char::len_utf8);
        }
        out.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// `text` without its first `skip` UTF-16 units, if that falls between characters.
fn utf16_suffix(text: &str, skip: u64) -> Option<&str> {
    let mut units = 0u64;
    for (at, c) in text.char_indices() {
        if units == skip {
            return Some(&text[at..]);
        }
        if units > skip {
            return None;
        }
        units += c.len_utf16() as u64;
    }
    (units == skip).then_some("")
}

fn utf16_len(text: &str) -> u64 {
    text.encode_utf16().count() as u64
}

fn wire_kind(
    kind: goat2_contracts::ContentStreamKind,
) -> Option<goat2_contracts::ContentStreamKind> {
    (kind != goat2_contracts::ContentStreamKind::AssistantText).then_some(kind)
}

// Offsets on the wire count UTF-16 code units; an already snapshotted chunk is suppressed.
fn text_matches_at(buffer: &str, offset: u64, text: &str) -> bool {
    let units: Vec<u16> = buffer.encode_utf16().collect();
    let chunk: Vec<u16> = text.encode_utf16().collect();
    let Ok(start) = usize::try_from(offset) else {
        return false;
    };
    units
        .get(start..)
        .is_some_and(|tail| tail.starts_with(&chunk))
}

#[cfg(test)]
mod tests {
    mod remote_cards {
        include!("remote_cards_tests.rs");
    }
    mod peer_router {
        include!("peer_tests.rs");
    }
    mod phones_feed {
        include!("phones_feed_tests.rs");
    }
    mod push_budget {
        include!("push_tests.rs");
    }
    use super::*;

    fn test_selection() -> goat2_contracts::ModelSelection {
        goat2_contracts::ModelSelection {
            instance_id: "codex".into(),
            model: "m".into(),
            options: None,
        }
    }
    use crate::{
        api::{
            BotProfile, Command, CommandReply, CommandValue, Reason, StreamingItem, command_error,
        },
        store::LaneAStore,
    };
    use async_trait::async_trait;
    use goat2_contracts::{
        EngineConfig, FollowUpMode, LogEvent, ThreadCard, ThreadChanged, ThreadCreated, ThreadKind,
    };
    use tokio::net::TcpStream;
    use tokio_tungstenite::{
        MaybeTlsStream, WebSocketStream, tungstenite::Message as ClientMessage,
    };
    type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
    type OnWatch = std::sync::Mutex<Option<Box<dyn FnOnce(&Fake) + Send>>>;
    struct Fake {
        store: Arc<LaneAStore>,
        cards: broadcast::Sender<CardUpdate>,
        /// What [WsHost::bots] answers (none unless a test sets them).
        bot_list: std::sync::Mutex<Vec<BotProfile>>,
        /// What [WsHost::bot_work_rows] answers per bot.
        work_rows: std::sync::Mutex<HashMap<BotId, Vec<goat2_contracts::BotWorkRow>>>,
        /// What [WsHost::serves_bot_work_ledger] answers.
        serves_work: std::sync::atomic::AtomicBool,
        serves_stall_stop: std::sync::atomic::AtomicBool,
        test_host_status: std::sync::Mutex<Option<crate::api::HostStatusValue>>,
        lines: broadcast::Sender<ThreadLive>,
        inject_line: std::sync::atomic::AtomicBool,
        stalled_ms: std::sync::atomic::AtomicU64,
        terminals: Option<Arc<crate::terminal::TerminalService>>,
        cursor: Arc<crate::cursor::CursorHub>,
        /// Calls of [WsHost::cards_caught_up].
        caught_up: std::sync::atomic::AtomicUsize,
        caught_up_signal: tokio::sync::Notify,
        /// The providers list; refresh_providers publishes on it and answers at once.
        providers: tokio::sync::watch::Sender<crate::providers::ProviderList>,
        /// What [WsHost::running_items] answers, in order; [WsHost::item_is_running] checks it.
        running: std::sync::Mutex<Vec<Arc<TurnItem>>>,
        /// Streams [WsHost::live_streams] answers as ended (every other one is live).
        ended_streams: std::sync::Mutex<HashSet<u64>>,
        /// Run once right after [WsHost::watch_thread] subscribes (before the replay reads).
        on_watch: OnWatch,
        /// What [WsHost::remote_cards] answers (R-D).
        remote: std::sync::Mutex<Option<Arc<RemoteCards>>>,
        /// The inbox list; served by [WsHost::watch_inbox] only while `serves_inbox` is set.
        inbox: tokio::sync::watch::Sender<crate::core::inbox_feed::InboxState>,
        serves_inbox: std::sync::atomic::AtomicBool,
        /// This fake host's own overflow trigger (never shared with another test's host).
        overflow: Arc<OverflowTrigger>,
        /// The attention log, its newest sequence and the newest sequence a page returned; served by
        /// [WsHost::watch_attention] only while `serves_attention` is set.
        attention: std::sync::Mutex<Vec<goat2_contracts::ChannelAttentionEvent>>,
        attention_seq: tokio::sync::watch::Sender<u64>,
        attention_served: std::sync::atomic::AtomicU64,
        serves_attention: std::sync::atomic::AtomicBool,
        /// [WsHost::attention_after] fails (an unreadable event store in the real host).
        attention_fails: std::sync::atomic::AtomicBool,
        /// Lost ranges (inclusive) the store recorded, oldest first, as P2-E's store keeps them,
        /// and how many pages were read.
        attention_lost: std::sync::Mutex<Vec<(u64, u64)>>,
        attention_reads: std::sync::atomic::AtomicUsize,
        /// Non-zero: stop_thread answers a thread id of this many bytes starting with
        /// [ANSWER_MARK] (C5-28 frame cap tests); zero: "t".
        answer_bytes: std::sync::atomic::AtomicUsize,
        /// What [WsHost::store] answers instead of `store` while set.
        store_override: std::sync::Mutex<Option<Arc<dyn ThreadStore>>>,
        /// The desktop tab relay (P3-S).
        screen_relay: Arc<crate::screen::relay::TabRelay>,
        /// Optional browser live-view frames hub for queue/control unit tests.
        browser_preview_frames:
            std::sync::Mutex<Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>>>,
        /// What [WsHost::search_index] answers (P5-S `search_threads`).
        search: std::sync::Mutex<Option<Arc<crate::search::SearchIndex>>>,
        /// Optional fleet snapshot for `subscribe_fleet` / `subscribe_fleet_summary` tests.
        fleet_snapshot: std::sync::Mutex<Option<Result<goat2_contracts::FleetSnapshot, String>>>,
        /// What [WsHost::fleet_usage] answers (lane goat2_p6_fleet_usage); None: not served.
        fleet_usage:
            std::sync::Mutex<Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>>>,
        host_status_tick: tokio::sync::watch::Sender<u64>,
        /// What [WsHost::read_refreshed_since] answers from: (thread, newest cardSeq at the mark).
        read_refreshed: std::sync::Mutex<Vec<(ThreadId, u64)>>,
        /// What [WsHost::lan_connections_status] answers, and the watch that wakes host_status on its changes.
        lan_connections: std::sync::Mutex<Option<goat2_contracts::LanConnectionsStatus>>,
        lan_tick: tokio::sync::watch::Sender<u64>,
    }
    /// The start of the large answers the fake host gives, so a test can tell content in a log.
    const ANSWER_MARK: &str = "ANSWER-CONTENT-";
    #[async_trait]
    impl WsHost for Fake {
        fn host_status(&self) -> Option<crate::api::HostStatusValue> {
            self.test_host_status.lock().unwrap().clone()
        }
        fn serves_bot_stall_stop(&self) -> bool {
            self.serves_stall_stop
                .load(std::sync::atomic::Ordering::SeqCst)
        }
        fn read_refreshed_since(&self, card_seq: u64) -> Vec<ThreadId> {
            self.read_refreshed
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, head)| *head >= card_seq)
                .map(|(id, _)| id.clone())
                .collect()
        }
        fn search_index(&self) -> Option<Arc<crate::search::SearchIndex>> {
            self.search.lock().unwrap().clone()
        }
        fn remote_cards(&self) -> Option<Arc<RemoteCards>> {
            self.remote.lock().unwrap().clone()
        }
        fn overflow_trigger(&self) -> Option<Arc<OverflowTrigger>> {
            Some(self.overflow.clone())
        }
        fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
            Some(self.screen_relay.clone())
        }
        fn browser_preview_frames(
            &self,
        ) -> Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>> {
            self.browser_preview_frames.lock().unwrap().clone()
        }
        fn this_machine(&self) -> Option<MachineRef> {
            serde_json::from_value(json!({"nodeId": "this-host", "name": "This host"})).ok()
        }
        async fn query_usage(&self, _: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
            Some(crate::providers::usage_ledger::empty_wire_snapshot())
        }
        fn cards_caught_up(&self) {
            self.caught_up
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.caught_up_signal.notify_one();
        }
        fn watch_cursor(
            &self,
            thread_id: &ThreadId,
        ) -> (
            Vec<goat2_contracts::AgentCursorSnapshot>,
            mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
        ) {
            self.cursor.subscribe(thread_id)
        }
        fn ui_token(&self) -> String {
            "secret".into()
        }
        fn store(&self) -> Arc<dyn ThreadStore> {
            match self.store_override.lock().unwrap().clone() {
                Some(store) => store,
                None => self.store.clone(),
            }
        }
        fn bots(&self) -> Vec<BotProfile> {
            self.bot_list.lock().unwrap().clone()
        }
        fn serves_bot_work_ledger(&self) -> bool {
            self.serves_work.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn bot_work_rows(&self, bot_id: &BotId) -> Vec<goat2_contracts::BotWorkRow> {
            self.work_rows
                .lock()
                .unwrap()
                .get(bot_id)
                .cloned()
                .unwrap_or_default()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.cards.subscribe()
        }
        fn live_streams(&self, _: &ThreadId, streams: &[u64]) -> HashSet<u64> {
            let ended = self.ended_streams.lock().unwrap();
            streams
                .iter()
                .copied()
                .filter(|s| !ended.contains(s))
                .collect()
        }
        fn watch_thread(
            &self,
            _: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            let rx = self.lines.subscribe();
            let hook = self.on_watch.lock().unwrap().take();
            if let Some(hook) = hook {
                hook(self);
            }
            if self
                .inject_line
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                let line = self
                    .store
                    .read_after(&ThreadId::from("t"), 0)
                    .unwrap()
                    .pop()
                    .unwrap();
                self.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
            }
            (
                rx,
                vec![StreamingItem {
                    item_id: ItemId::from("item"),
                    stream: 1,
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    base: 0,
                    text: "hello".into(),
                }],
            )
        }
        fn running_items(&self, _: &ThreadId) -> Vec<Arc<TurnItem>> {
            self.running.lock().unwrap().clone()
        }
        fn item_is_running(&self, _: &ThreadId, item: &Arc<TurnItem>) -> bool {
            self.running.lock().unwrap().iter().any(|r| r.id == item.id)
        }
        fn stalled_ms_since(&self, _: Instant) -> u64 {
            self.stalled_ms.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
            self.terminals.clone()
        }
        fn watch_providers(&self) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
            self.providers.subscribe()
        }
        fn watch_host_status(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
            self.fleet_snapshot
                .lock()
                .unwrap()
                .is_some()
                .then(|| self.host_status_tick.subscribe())
        }
        fn lan_connections_status(&self) -> Option<goat2_contracts::LanConnectionsStatus> {
            self.lan_connections.lock().unwrap().clone()
        }
        fn watch_lan_connections(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
            Some(self.lan_tick.subscribe())
        }
        fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
            self.fleet_snapshot.lock().unwrap().clone()
        }
        fn fleet_usage(&self) -> Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>> {
            self.fleet_usage.lock().unwrap().clone()
        }
        fn serves_fleet_usage(&self) -> bool {
            self.fleet_usage.lock().unwrap().is_some()
        }
        fn watch_inbox(
            &self,
        ) -> Option<tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>> {
            self.serves_inbox
                .load(std::sync::atomic::Ordering::SeqCst)
                .then(|| self.inbox.subscribe())
        }
        fn watch_attention(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
            self.serves_attention
                .load(std::sync::atomic::Ordering::SeqCst)
                .then(|| self.attention_seq.subscribe())
        }
        fn attention_after(
            &self,
            sequence: u64,
        ) -> Result<crate::api::AttentionPage, crate::bot::alerts::AlertsError> {
            if self
                .attention_fails
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err(crate::bot::alerts::AlertsError::Read);
            }
            // As P2-E's store builds a page (alerts::page_of): the next lost range is the gap when
            // nothing deliverable lies before it; then the kept events after it, up to the
            // following range. Otherwise the kept events up to the next range, gap next time.
            let events = self.attention.lock().unwrap();
            let ranges = self.attention_lost.lock().unwrap();
            self.attention_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let next = ranges.iter().find(|r| r.1 > sequence).copied();
            let gap_next = next.filter(|&(start, _)| {
                start <= sequence + 1
                    || !events
                        .iter()
                        .any(|e| e.sequence > sequence && e.sequence < start)
            });
            let (gap, from, until) = match (gap_next, next) {
                (Some((start, end)), _) => {
                    let after = ranges.iter().find(|r| r.0 > end).map(|r| r.0);
                    (
                        Some(goat2_contracts::AttentionGap {
                            from: start.max(sequence + 1),
                            to: end,
                        }),
                        end,
                        after,
                    )
                }
                (None, Some((start, _))) => (None, sequence, Some(start)),
                (None, None) => (None, sequence, None),
            };
            let page: Vec<_> = events
                .iter()
                .filter(|e| e.sequence > from && until.is_none_or(|u| e.sequence < u))
                .take(crate::bot::alerts::PAGE_SIZE)
                .cloned()
                .collect();
            if let Some(last) = page.last() {
                self.attention_served
                    .fetch_max(last.sequence, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(crate::api::AttentionPage { gap, events: page })
        }
        async fn command(&self, command: Command) -> CommandReply {
            if matches!(command, Command::RenameThread { .. }) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            match command {
                Command::StopThread { .. } => {
                    let bytes = self.answer_bytes.load(std::sync::atomic::Ordering::SeqCst);
                    let thread_id = if bytes == 0 {
                        "t".to_owned()
                    } else {
                        format!(
                            "{ANSWER_MARK}{}",
                            "x".repeat(bytes.saturating_sub(ANSWER_MARK.len()))
                        )
                    };
                    Ok(CommandValue {
                        thread_id: Some(ThreadId::new(thread_id)),
                        ..Default::default()
                    })
                }
                Command::RefreshProviders { .. } => {
                    // Only the first refresh changes the list; later ones find it unchanged
                    // and must still put a providers frame before their answer.
                    self.providers.send_if_modified(|list| {
                        let first = list.is_none();
                        list.get_or_insert_with(Vec::new);
                        first
                    });
                    Ok(CommandValue::default())
                }
                _ => Err(command_error(Reason::NotAllowed, "refused")),
            }
        }
    }
    fn created() -> ThreadCreated {
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "test".into(),
            project_id: None,
            bot_id: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: test_selection(),
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        }
    }
    // pen-lan-off slice 2b review r1: a change of connections on this network alone (a lease, Pen's report) sends a
    // new host_status; it is part of the value the loop compares.
    #[tokio::test]
    async fn host_status_sends_a_lan_connections_change_on_its_own_watch() {
        let (_dir, host, url) = setup().await;
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/host_frame/host_status.json"
        ))
        .unwrap();
        *host.test_host_status.lock().unwrap() = Some(crate::api::HostStatusValue {
            pressure: serde_json::from_value(fixture["pressure"].clone()).unwrap(),
            disk: serde_json::from_value(fixture["disk"].clone()).unwrap(),
            admission: serde_json::from_value(fixture["admission"].clone()).unwrap(),
            screen_relay_ready: false,
            provider_routes: Vec::new(),
            git_text_generation: false,
            folders_not_responding: Vec::new(),
        });
        let lan = |leased: bool| goat2_contracts::LanConnectionsStatus {
            enabled: leased,
            setting: Some(false),
            leased,
            reason: None,
            relay_only: false,
            direct: Some("off".into()),
            direct_error: None,
        };
        *host.lan_connections.lock().unwrap() = Some(lan(false));
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
            machines: Vec::new(),
            alerts: Vec::new(),
            relay: None,
        }));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type": "subscribe_host_status", "subId": "s"}),
        )
        .await;
        let first = read_until(&mut ws, |f| f["type"] == "host_status").await;
        assert_eq!(first["lanConnections"]["enabled"], false, "{first}");
        *host.lan_connections.lock().unwrap() = Some(lan(true));
        host.lan_tick.send_modify(|n| *n += 1);
        let next = read_until(&mut ws, |f| f["type"] == "host_status").await;
        assert_eq!(next["lanConnections"]["leased"], true, "{next}");
    }

    #[tokio::test]
    async fn host_status_announces_stall_stop_only_when_the_handler_serves_it() {
        let (_dir, host, url) = setup().await;
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/host_frame/host_status.json"
        ))
        .unwrap();
        *host.test_host_status.lock().unwrap() = Some(crate::api::HostStatusValue {
            pressure: serde_json::from_value(fixture["pressure"].clone()).unwrap(),
            disk: serde_json::from_value(fixture["disk"].clone()).unwrap(),
            admission: serde_json::from_value(fixture["admission"].clone()).unwrap(),
            screen_relay_ready: false,
            provider_routes: Vec::new(),
            git_text_generation: false,
            folders_not_responding: Vec::new(),
        });
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
            machines: Vec::new(),
            alerts: Vec::new(),
            relay: None,
        }));
        for enabled in [false, true] {
            host.serves_stall_stop
                .store(enabled, std::sync::atomic::Ordering::SeqCst);
            let mut ws = connect(&url).await;
            write(
                &mut ws,
                json!({"type": "subscribe_host_status", "subId": "s"}),
            )
            .await;
            let status = read_until(&mut ws, |f| f["type"] == "host_status").await;
            assert_eq!(
                status
                    .get("botStallStop")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                enabled
            );
        }
    }

    async fn setup() -> (tempfile::TempDir, Arc<Fake>, String) {
        setup_with(None).await
    }
    async fn setup_with(
        terminals: Option<Arc<crate::terminal::TerminalService>>,
    ) -> (tempfile::TempDir, Arc<Fake>, String) {
        setup_with_pause(terminals, None).await
    }
    async fn setup_with_pause(
        terminals: Option<Arc<crate::terminal::TerminalService>>,
        pause: Option<Arc<WriterPause>>,
    ) -> (tempfile::TempDir, Arc<Fake>, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        store.create(&ThreadId::from("t"), created()).unwrap();
        let (cards, _) = broadcast::channel(256);
        let (lines, _) = broadcast::channel(256);
        let host = Arc::new(Fake {
            store,
            cards,
            bot_list: Default::default(),
            work_rows: Default::default(),
            serves_work: std::sync::atomic::AtomicBool::new(false),
            serves_stall_stop: std::sync::atomic::AtomicBool::new(false),
            test_host_status: Default::default(),
            lines,
            inject_line: std::sync::atomic::AtomicBool::new(false),
            stalled_ms: std::sync::atomic::AtomicU64::new(0),
            terminals,
            cursor: crate::cursor::CursorHub::new(),
            caught_up: std::sync::atomic::AtomicUsize::new(0),
            caught_up_signal: tokio::sync::Notify::new(),
            providers: tokio::sync::watch::channel(None).0,
            running: Default::default(),
            ended_streams: Default::default(),
            on_watch: Default::default(),
            remote: Default::default(),
            read_refreshed: Default::default(),
            overflow: Default::default(),
            inbox: tokio::sync::watch::channel(Ok(Arc::default())).0,
            serves_inbox: std::sync::atomic::AtomicBool::new(false),
            attention: Default::default(),
            attention_seq: tokio::sync::watch::channel(0).0,
            attention_served: std::sync::atomic::AtomicU64::new(0),
            serves_attention: std::sync::atomic::AtomicBool::new(false),
            attention_fails: std::sync::atomic::AtomicBool::new(false),
            attention_lost: Default::default(),
            attention_reads: Default::default(),
            answer_bytes: std::sync::atomic::AtomicUsize::new(0),
            store_override: std::sync::Mutex::new(None),
            search: Default::default(),
            fleet_snapshot: std::sync::Mutex::new(None),
            fleet_usage: std::sync::Mutex::new(None),
            host_status_tick: tokio::sync::watch::channel(0).0,
            lan_connections: std::sync::Mutex::new(None),
            lan_tick: tokio::sync::watch::channel(0).0,
            screen_relay: Arc::new(crate::screen::relay::TabRelay::with_credential(
                crate::screen::relay::new_credential(),
            )),
            browser_preview_frames: std::sync::Mutex::new(None),
        });
        tokio::spawn(host.cursor.clone().run());
        let listener = super::test_listener();
        let addr = listener.local_addr().unwrap();
        let router = router_paused(host.clone(), WsOptions::default(), pause);
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (dir, host, format!("ws://{addr}/ws"))
    }
    async fn connect(url: &str) -> Socket {
        tokio_tungstenite::connect_async(format!("{url}?token=secret"))
            .await
            .unwrap()
            .0
    }
    /// [connect] with a 4 KB receive buffer: the socket buffers then hold little of what the host
    /// sends a client that stops reading, so a few hundred KB of frames fill the host's queue (a
    /// card frame is under 1 KB; autotuned loopback buffers take several MB).
    async fn connect_slow_reader(url: &str) -> Socket {
        let addr: std::net::SocketAddr = url
            .trim_start_matches("ws://")
            .trim_end_matches("/ws")
            .parse()
            .unwrap();
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(4096).unwrap();
        let stream = socket.connect(addr).await.unwrap();
        tokio_tungstenite::client_async(
            format!("{url}?token=secret"),
            MaybeTlsStream::Plain(stream),
        )
        .await
        .unwrap()
        .0
    }
    async fn write(ws: &mut Socket, value: Value) {
        ws.send(ClientMessage::Text(value.to_string().into()))
            .await
            .unwrap();
    }
    /// The next frame other than the host's heartbeat, which is answered and skipped
    /// ([super::test_ping]).
    async fn read(ws: &mut Socket) -> Value {
        loop {
            let frame = read_with_pings(ws).await;
            if !test_ping::answered_ping(ws, &frame).await {
                return frame;
            }
        }
    }
    /// The next frame, pings included, for the tests of the heartbeat itself.
    async fn read_with_pings(ws: &mut Socket) -> Value {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(msg.to_text().unwrap()).unwrap()
    }
    /// The next frame before `deadline`, else a panic with `stalled()`'s account: one deadline for
    /// a whole phase whose time grows with its frames, where read's 2 s per frame would fire while
    /// a loaded machine has the host serialize thousands of frames before the first goes out.
    /// Pings are answered and skipped as in [read].
    async fn read_by(
        ws: &mut Socket,
        deadline: tokio::time::Instant,
        stalled: impl FnOnce() -> String,
    ) -> Value {
        loop {
            let Ok(msg) = tokio::time::timeout_at(deadline, ws.next()).await else {
                panic!("{}", stalled());
            };
            let msg = msg.unwrap().unwrap();
            let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if !test_ping::answered_ping(ws, &frame).await {
                return frame;
            }
        }
    }
    #[tokio::test]
    async fn auth_commands_bad_frame_and_page() {
        let (_dir, _host, url) = setup().await;
        let err = tokio_tungstenite::connect_async(format!("{url}?token=bad"))
            .await
            .unwrap_err();
        assert!(
            matches!(err,tokio_tungstenite::tungstenite::Error::Http(ref r) if r.status()==401)
        );
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"stop_thread","reqId":"1","clientRequestId":"one","threadId":"t"}),
        )
        .await;
        assert_eq!(
            read(&mut ws).await,
            json!({"type":"command_result","reqId":"1","ok":true,"value":{"threadId":"t"}})
        );
        write(
            &mut ws,
            json!({"type":"resume_queue","reqId":"2","clientRequestId":"two","threadId":"t"}),
        )
        .await;
        let refused = read(&mut ws).await;
        assert_eq!(refused["error"]["code"], "permission_denied");
        assert_eq!(refused["error"]["reason"], "not_allowed");
        write(&mut ws, json!({"type":"garbage"})).await;
        assert_eq!(read(&mut ws).await["code"], "bad_frame");
        // A malformed frame's error never quotes its input: serde would echo a credentials value.
        let secret = "SECRET_SENTINEL_ws";
        for frame in [
            json!({"type":"provider_auth_respond","reqId":"s","clientRequestId":"s","instanceId":"codex",
                "flowId":"f","interactionId":"i","response":{"type":"credentials","values":secret}}),
            json!({"type":"provider_auth_respond","reqId":"s","clientRequestId":"s","instanceId":"codex",
                "flowId":"f","interactionId":"i","response":{"type":"terminal","data":secret,"size":secret}}),
            json!({"type":"send_input","reqId":"s","clientRequestId":"s","threadId":7,"text":secret,"mode":secret}),
        ] {
            write(&mut ws, frame).await;
            let reply = read(&mut ws).await;
            assert_eq!(reply["code"], "bad_frame");
            assert!(!reply.to_string().contains(secret), "{reply}");
        }
        // A send whose only fault is its mode is that command's invalid_params (the sender hears
        // back on its reqId), never quoting the mode (P0 2026-12-03, mode "queue").
        for mode in [json!(secret), json!("queue"), json!(7)] {
            write(
                &mut ws,
                json!({"type":"send_input","reqId":"m","clientRequestId":"m","threadId":"t","text":secret,"mode":mode}),
            )
            .await;
            let reply = read(&mut ws).await;
            assert_eq!(reply["type"], "command_result", "{reply}");
            assert_eq!(reply["reqId"], "m", "{reply}");
            assert_eq!(reply["error"]["code"], "invalid_request", "{reply}");
            assert_eq!(reply["error"]["reason"], "invalid_params", "{reply}");
            assert!(!reply.to_string().contains(secret), "{reply}");
            assert!(!reply.to_string().contains("queue"), "{reply}");
        }
        ws.send(ClientMessage::Text(
            format!("{{\"values\":\"{secret}").into(),
        ))
        .await
        .unwrap();
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame");
        assert!(!reply.to_string().contains(secret), "{reply}");
        write(
            &mut ws,
            json!({"type":"read_page","reqId":"3","threadId":"t","before":10,"limit":1}),
        )
        .await;
        let page = read(&mut ws).await;
        assert_eq!(page["type"], "page");
        assert_eq!(page["lines"].as_array().unwrap().len(), 1);
        assert_eq!(page["hasMore"], false);
    }
    #[tokio::test]
    async fn oversized_request_id_gets_small_non_echoing_error() {
        let (_dir, _host, url) = setup().await;
        let mut ws = connect(&url).await;
        let id = "x".repeat(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES - 128);
        write(
            &mut ws,
            json!({"type":"update_settings","reqId":id,"clientRequestId":"c"}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame");
        assert!(reply.get("reqId").is_none());
        assert!(reply.to_string().len() < 256);
    }
    #[tokio::test]
    async fn bad_frame_preserves_valid_req_id_and_sub_id() {
        let (_dir, _host, url) = setup().await;
        let mut ws = connect(&url).await;
        // Unknown future frame type with reqId echoes reqId so callers fail fast instead of hanging.
        write(
            &mut ws,
            json!({"type":"future_client_frame","reqId":"req-future-1","clientRequestId":"c"}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame", "{reply}");
        assert_eq!(reply["reqId"], "req-future-1", "{reply}");
        assert!(reply.get("subId").is_none(), "{reply}");

        // Unknown future subscription frame echoes subId.
        write(
            &mut ws,
            json!({"type":"subscribe_future_feed","subId":"sub-future-1"}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame", "{reply}");
        assert_eq!(reply["subId"], "sub-future-1", "{reply}");
        assert!(reply.get("reqId").is_none(), "{reply}");

        // Known closed frame with an additive unknown field echoes reqId (and subId if present).
        write(
            &mut ws,
            json!({"type":"list_refs","reqId":"req-additive-1","subId":"sub-both-1","cwd":"/tmp","futureField":true}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame", "{reply}");
        assert_eq!(reply["reqId"], "req-additive-1", "{reply}");
        assert_eq!(reply["subId"], "sub-both-1", "{reply}");

        // Oversized subId is never echoed back.
        let big_sub = "s".repeat(300);
        write(
            &mut ws,
            json!({"type":"subscribe_future_feed","subId":big_sub}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame", "{reply}");
        assert!(reply.get("subId").is_none(), "{reply}");
        assert!(reply.to_string().len() < 256, "{reply}");
    }
    #[tokio::test]
    async fn search_threads_answers_from_the_index_outside_the_command_path() {
        let (dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        // No index on this host: not_available.
        write(
            &mut ws,
            json!({"type":"search_threads","reqId":"s1","clientRequestId":"k1","query":"test"}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(
            (
                reply["reqId"].as_str(),
                reply["ok"].as_bool(),
                reply["error"]["reason"].as_str()
            ),
            (Some("s1"), Some(false), Some("not_available")),
            "{reply}"
        );
        let index = crate::search::SearchIndex::open(dir.path()).unwrap();
        index.rebuild(&*host.store).unwrap();
        *host.search.lock().unwrap() = Some(index);
        write(
            &mut ws,
            json!({"type":"search_threads","reqId":"s2","clientRequestId":"k1","query":" test ","limit":10}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(
            (
                reply["type"].as_str(),
                reply["reqId"].as_str(),
                reply["ok"].as_bool()
            ),
            (Some("command_result"), Some("s2"), Some(true)),
            "{reply}"
        );
        let found = &reply["value"]["searchThreads"];
        assert_eq!(found["matches"][0]["threadId"], "t", "{reply}");
        assert_eq!(found["matches"][0]["source"], "title", "{reply}");
        assert_eq!(found["matches"][0]["snippet"], "test", "{reply}");
        assert_eq!(
            (
                found["total"].as_u64(),
                found["hasMore"].as_bool(),
                found["indexComplete"].as_bool()
            ),
            (Some(1), Some(false), Some(true)),
            "{reply}"
        );
        assert!(found["nextOffset"].is_null(), "{reply}");
        // Another query under its own key (the real host reserves keys, tests/search_threads.rs).
        write(
            &mut ws,
            json!({"type":"search_threads","reqId":"s3","clientRequestId":"k2","query":"nothing like it"}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["value"]["searchThreads"]["total"], 0, "{reply}");
        // v1 query bounds (2..=200 UTF-16 units once trimmed), limit 1..=50 and null options are
        // the frame's own (serde): a bad frame, never a search.
        for frame in [
            json!({"type":"search_threads","reqId":"b1","clientRequestId":"k","query":" a "}),
            json!({"type":"search_threads","reqId":"b2","clientRequestId":"k","query":"x".repeat(201)}),
            json!({"type":"search_threads","reqId":"b3","clientRequestId":"k","query":"test","limit":51}),
            json!({"type":"search_threads","reqId":"b4","clientRequestId":"k","query":"test","limit":0}),
            json!({"type":"search_threads","reqId":"b5","clientRequestId":"k","query":"test","limit":null}),
        ] {
            write(&mut ws, frame.clone()).await;
            let reply = read(&mut ws).await;
            assert_eq!(reply["type"], "error", "{frame} -> {reply}");
        }
    }
    #[tokio::test]
    async fn list_refs_answers_the_folders_refs_or_is_repo_false() {
        let (dir, _host, url) = setup().await;
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@goat.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-q",
                "-m",
                "one",
            ],
            &["branch", "dev"],
        ] {
            let status = goat2_host_testkit::git()
                .args(args)
                .current_dir(&repo)
                .env("GIT_CONFIG_GLOBAL", repo.join(".no-global"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env_remove("GIT_DIR")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }
        let mut ws = connect(&url).await;
        let cwd = repo.to_string_lossy().into_owned();
        write(
            &mut ws,
            json!({"type":"list_refs","reqId":"l1","clientRequestId":"k1","cwd":cwd}),
        )
        .await;
        let reply = read(&mut ws).await;
        assert_eq!(
            (
                reply["type"].as_str(),
                reply["reqId"].as_str(),
                reply["ok"].as_bool()
            ),
            (Some("command_result"), Some("l1"), Some(true)),
            "{reply}"
        );
        let list = &reply["value"]["listRefs"];
        assert_eq!(list["isRepo"], true);
        assert_eq!(list["hasPrimaryRemote"], false);
        assert_eq!(list["isAtRepositoryRoot"], true);
        let names: Vec<_> = list["refs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["main", "dev"]);
        assert_eq!(list["refs"][0]["current"], true);
        assert_eq!(
            (list["totalCount"].as_u64(), list["nextCursor"].is_null()),
            (Some(2), true)
        );
        // Same clientRequestId, different arguments: a read is answered afresh, never replayed or refused.
        write(&mut ws, json!({"type":"list_refs","reqId":"l2","clientRequestId":"k1","cwd":cwd,"limit":1,"refKind":"local"})).await;
        let page = read(&mut ws).await;
        assert_eq!(
            page["value"]["listRefs"]["refs"].as_array().unwrap().len(),
            1,
            "{page}"
        );
        assert_eq!(page["value"]["listRefs"]["nextCursor"], 1);
        let plain = dir.path().join("missing").to_string_lossy().into_owned();
        write(
            &mut ws,
            json!({"type":"list_refs","reqId":"l3","clientRequestId":"k3","cwd":plain}),
        )
        .await;
        assert_eq!(
            read(&mut ws).await,
            json!({"type":"command_result","reqId":"l3","ok":true,"value":{"listRefs":{"refs":[],"isRepo":false,"hasPrimaryRemote":false,"nextCursor":null,"totalCount":0}}})
        );
        write(
            &mut ws,
            json!({"type":"list_refs","reqId":"l4","clientRequestId":"k4","cwd":"relative/repo"}),
        )
        .await;
        let refused = read(&mut ws).await;
        assert_eq!(
            (refused["ok"].as_bool(), refused["error"]["reason"].as_str()),
            (Some(false), Some("invalid_request")),
            "{refused}"
        );
        write(
            &mut ws,
            json!({"type":"list_refs","reqId":"l5","clientRequestId":"k5","cwd":cwd,"limit":0}),
        )
        .await;
        let bad = read(&mut ws).await;
        assert_eq!(
            (bad["code"].as_str(), bad["message"].as_str()),
            (Some("bad_frame"), Some("not a valid list_refs frame")),
            "{bad}"
        );
    }
    /// S5 review R1 P1: a cards answer (a new subscription, or one answered again after a lag or
    /// an overflow) carries each bot's work rows, so a missed bot_work_changed comes back.
    #[tokio::test]
    async fn a_cards_answer_carries_the_bots_work_rows() {
        let (_dir, host, url) = setup().await;
        let bot = BotProfile {
            bot_id: "b".into(),
            name: "Ops".into(),
            purpose: "test".into(),
            face: goat2_contracts::BotFace {
                shape: "round".into(),
                color: "blue".into(),
                goat: false,
            },
            role: goat2_contracts::BotRole::Member,
            session_thread_id: "t".into(),
            default_model_selection: test_selection(),
            approved_fallbacks: Vec::new(),
            instructions: None,
            archived_at: None,
            exclude_shared_memory: false,
            capabilities: None,
            trust_origin: Default::default(),
            tools: None,
        };
        let idle = BotProfile {
            bot_id: "c".into(),
            session_thread_id: "t2".into(),
            ..bot.clone()
        };
        host.bot_list.lock().unwrap().extend([bot, idle]);
        host.serves_work
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let row: goat2_contracts::BotWorkRow = serde_json::from_value(json!({
            "workKey": "deploy", "threadId": "w1", "title": "Deploy",
            "state": "waiting_for_you", "since": "2027-01-15T08:00:00.000Z"
        }))
        .unwrap();
        host.work_rows
            .lock()
            .unwrap()
            .insert(BotId::new("b"), vec![row]);
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        let mut frames = Vec::new();
        loop {
            let frame = read(&mut ws).await;
            let done = frame["type"] == "cards_caught_up";
            frames.push(frame);
            if done {
                break;
            }
        }
        let work = frames
            .iter()
            .find(|f| f["type"] == "bot_work_changed" && f["botId"] == "b")
            .unwrap_or_else(|| panic!("no bot_work_changed in {frames:?}"));
        assert_eq!(work["rows"][0]["state"], "waiting_for_you");
        // A bot with no rows gets its empty list, clearing rows a lagged client still shows.
        let idle = frames
            .iter()
            .find(|f| f["type"] == "bot_work_changed" && f["botId"] == "c")
            .unwrap_or_else(|| panic!("no empty bot_work_changed in {frames:?}"));
        assert_eq!(idle["rows"], json!([]));
    }
    #[tokio::test]
    async fn cards_initial_live_and_epoch_reset() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_cards","subId":"c","after":{"epoch":"old","cardSeq":0}}),
        )
        .await;
        assert_eq!(read(&mut ws).await["reason"], "epoch_changed");
        assert_eq!(read(&mut ws).await["type"], "card_changed");
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        let result = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some("next".into()),
                    ..Default::default()
                }))],
            )
            .unwrap();
        host.cards
            .send(CardUpdate::Changed(Arc::new(result.card)))
            .unwrap();
        assert_eq!(read(&mut ws).await["card"]["title"], "next");
        let bot = BotProfile {
            tools: None,
            bot_id: "b".into(),
            name: "bot".into(),
            purpose: "test".into(),
            face: goat2_contracts::BotFace {
                shape: "round".into(),
                color: "blue".into(),
                goat: false,
            },
            role: goat2_contracts::BotRole::Member,
            session_thread_id: "t".into(),
            default_model_selection: test_selection(),
            instructions: None,
            archived_at: None,
            exclude_shared_memory: false,
            capabilities: None,
            trust_origin: Default::default(),
            approved_fallbacks: Vec::new(),
        };
        host.cards
            .send(CardUpdate::BotChanged(Arc::new(bot)))
            .unwrap();
        assert_eq!(read(&mut ws).await["bot"]["botId"], "b");
        host.cards
            .send(CardUpdate::BotRemoved { bot_id: "b".into() })
            .unwrap();
        assert_eq!(read(&mut ws).await["botId"], "b");
        let card_seq = host.store.cards_after(None).cursor.card_seq + 1;
        host.store.delete(&ThreadId::from("t")).unwrap();
        host.cards
            .send(CardUpdate::Removed {
                thread_id: "t".into(),
                card_seq,
            })
            .unwrap();
        assert_eq!(read(&mut ws).await["type"], "card_removed");
        // Reconnecting with a cursor from before the deletion resets instead of a delta.
        let mut again = connect(&url).await;
        write(
            &mut again,
            json!({"type":"subscribe_cards","subId":"c2","after":{"epoch":host.store.index_epoch(),"cardSeq":1}}),
        )
        .await;
        let reset = read(&mut again).await;
        assert_eq!(reset["type"], "cards_reset");
        // The store's reason for a cursor older than a deletion (lane A DESIGN.md cursor table).
        assert_eq!(reset["reason"], "thread_missing");
    }
    /// The host's card relay missed cards across a deletion (core::card_forward): a live
    /// subscription answers its client's cursor again, as after an overflow. That cursor is from
    /// before the deletion, so the store answers cards_reset with its reason and every card; a
    /// second relay reset, with nothing missed past the new cursor, sends no cards_reset.
    #[tokio::test]
    async fn a_relay_reset_answers_the_client_cursor_again() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        assert_eq!(read(&mut ws).await["type"], "card_changed");
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        // Changes the relay missed: no live frame reaches the subscription for them.
        host.store
            .create(&ThreadId::from("gone"), created())
            .unwrap();
        host.store.delete(&ThreadId::from("gone")).unwrap();
        host.cards
            .send(CardUpdate::Reset(ResetReason::ThreadMissing))
            .unwrap();
        let reset = read(&mut ws).await;
        assert_eq!(
            (reset["type"].as_str(), reset["reason"].as_str()),
            (Some("cards_reset"), Some("thread_missing")),
            "{reset}"
        );
        assert_eq!(read(&mut ws).await["card"]["id"], "t");
        let caught_up = read(&mut ws).await;
        assert_eq!(caught_up["type"], "cards_caught_up");
        assert_eq!(card_cursor(&caught_up), host.store.cards_after(None).cursor);
        host.cards
            .send(CardUpdate::Reset(ResetReason::ThreadMissing))
            .unwrap();
        let again = read(&mut ws).await;
        assert_eq!(again["type"], "cards_caught_up", "{again}");
        assert_eq!(card_cursor(&again), host.store.cards_after(None).cursor);
    }
    /// A live card the store answer already covered arrives after it (the card relay runs behind
    /// the store): a thread the answer showed deleted is not brought back after cards_caught_up.
    #[tokio::test]
    async fn a_late_card_of_a_thread_the_answer_showed_deleted_is_not_sent() {
        let (_dir, host, url) = setup().await;
        let gone = host
            .store
            .create(&ThreadId::from("gone"), created())
            .unwrap();
        host.store.delete(&ThreadId::from("gone")).unwrap();
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        assert_eq!(read(&mut ws).await["card"]["id"], "t");
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        // The relay hands on the deleted thread's last card only now, then a real change.
        host.cards
            .send(CardUpdate::Changed(Arc::new(gone.card)))
            .unwrap();
        let next = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some("next".into()),
                    ..Default::default()
                }))],
            )
            .unwrap();
        host.cards
            .send(CardUpdate::Changed(Arc::new(next.card)))
            .unwrap();
        let v = read(&mut ws).await;
        assert_eq!(
            (v["type"].as_str(), v["card"]["id"].as_str()),
            (Some("card_changed"), Some("t")),
            "{v}"
        );
    }

    /// P5-S: background work held back from start-up (the search backfill) starts only once the
    /// socket writer has written a cards subscription's first frames (every card, then
    /// `cards_caught_up`); queueing them is not enough.
    #[tokio::test]
    async fn cards_caught_up_is_signalled_after_the_first_cards_frames() {
        use std::sync::atomic::Ordering::SeqCst;
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        assert_eq!(host.caught_up.load(SeqCst), 0);
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        assert_eq!(read(&mut ws).await["type"], "card_changed");
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        tokio::time::timeout(Duration::from_secs(2), host.caught_up_signal.notified())
            .await
            .expect("signalled once the frames were written");
        assert_eq!(host.caught_up.load(SeqCst), 1);
    }

    /// Lane D, Part 1 demo criterion 2: cards are published after the store append, outside any
    /// lock, so thread X's card can reach a subscription after thread Y's newer one. X's card
    /// still goes out; only an older card of the same thread is dropped.
    #[tokio::test]
    async fn a_card_published_after_another_threads_newer_card_still_goes_out() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        let first = read(&mut ws).await;
        assert_eq!(first["type"], "card_changed");
        let base: ThreadCard = serde_json::from_value(first["card"].clone()).unwrap();
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        let card = |id: &str, seq: u64, title: &str| {
            let mut c = base.clone();
            c.id = ThreadId::from(id);
            c.card_seq = seq;
            c.title = title.into();
            CardUpdate::Changed(Arc::new(c))
        };
        // Y's card 60 overtakes X's card 50.
        host.cards.send(card("y", 60, "y queued")).unwrap();
        host.cards.send(card("x", 50, "x queued")).unwrap();
        let got = read(&mut ws).await;
        assert_eq!(
            (got["card"]["id"].clone(), got["card"]["cardSeq"].clone()),
            (json!("y"), json!(60))
        );
        let got = read(&mut ws).await;
        assert_eq!(got["card"]["title"], "x queued", "{got}");
        // An older card of the same thread is still dropped.
        host.cards.send(card("x", 45, "x stale")).unwrap();
        host.cards.send(card("x", 51, "x running")).unwrap();
        assert_eq!(read(&mut ws).await["card"]["title"], "x running");
        // A removal follows the same per-thread rule.
        host.cards
            .send(CardUpdate::Removed {
                thread_id: "y".into(),
                card_seq: 61,
            })
            .unwrap();
        host.cards.send(card("y", 59, "y stale")).unwrap();
        host.cards.send(card("x", 52, "x done")).unwrap();
        assert_eq!(read(&mut ws).await["type"], "card_removed");
        assert_eq!(read(&mut ws).await["card"]["title"], "x done");
    }

    #[test]
    fn cards_seen_judges_each_thread_by_its_own_last_card() {
        let x = ThreadId::from("x");
        let y = ThreadId::from("y");
        let mut seen = CardsSeen::from_cursor(10);
        assert!(!seen.fresh(&x, 9), "in the client's cache at its cursor");
        assert!(seen.fresh(&y, 60));
        assert!(
            seen.fresh(&x, 50),
            "another thread's newer card does not hide it"
        );
        assert!(!seen.fresh(&x, 50));
        assert!(!seen.fresh(&x, 45));
    }

    #[tokio::test]
    async fn browser_owners_replay_and_stream_on_thread_subscription() {
        use goat2_contracts::screen_relay::{
            ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
        };
        let (_dir, host, url) = setup().await;
        let relay = &host.screen_relay;
        relay.set_environment("env".into());
        let seq = relay.attach(
            ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
            Arc::new(|_, _| true),
        );
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab = goat2_contracts::screen_relay::ScreenTabRef {
            thread_id: ThreadId::new("env:t"),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab").unwrap(),
            generation: 1,
        };
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent)
        ));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread", "subId":"s", "threadId":"t"}),
        )
        .await;
        loop {
            if read(&mut ws).await["type"] == "thread_caught_up" {
                break;
            }
        }
        assert_eq!(read(&mut ws).await["text"], "hello");
        let replay = tokio::time::timeout(Duration::from_secs(1), read(&mut ws))
            .await
            .unwrap_or_default();
        assert_eq!(replay["type"], "browser_tab_owner");
        assert_eq!(replay["owner"], "agent");
        let owner_marker = read(&mut ws).await;
        assert_eq!(owner_marker["type"], "browser_tab_owners_caught_up");
        assert_eq!(owner_marker["ownerEpoch"], relay.owner_epoch());
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Human)
        ));
        let live = read(&mut ws).await;
        assert_eq!(live["owner"], "person");
        assert!(live["sequence"].as_u64().unwrap() > replay["sequence"].as_u64().unwrap());
        relay.detach(seq);
        assert_eq!(read(&mut ws).await["owner"], "unknown");
    }

    #[tokio::test]
    async fn owner_broadcast_lag_replays_owners_and_keeps_thread_stream_live() {
        use goat2_contracts::screen_relay::{
            ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
        };
        let (_dir, host, _url) = setup().await;
        let relay = &host.screen_relay;
        relay.set_environment("env".into());
        let seq = relay.attach(
            ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
            Arc::new(|_, _| true),
        );
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab = goat2_contracts::screen_relay::ScreenTabRef {
            thread_id: ThreadId::new("env:t"),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab").unwrap(),
            generation: 1,
        };
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent)
        ));
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let tx = Tx::new(sender, 64 << 20).for_subscription();
        let (_resync, resync_rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(thread(
            host.clone(),
            tx,
            "s".into(),
            ThreadId::new("t"),
            None,
            TailBudget::from_subscribe(None, None, None),
            false,
            false,
            resync_rx,
            Coalesce {
                every: Duration::from_millis(50),
                bytes: 1024,
            },
            true,
        ));
        loop {
            let item = receiver
                .recv()
                .await
                .expect("initial subscription remains open");
            let value: Value = serde_json::from_str(&item.into_text()).unwrap();
            if value["type"] == "browser_tab_owners_caught_up" {
                break;
            }
        }
        // This current-thread test does not yield during the burst: it deterministically exceeds
        // the relay broadcast's 4096-entry capacity before the subscription can receive.
        for _ in 0..4097 {
            assert!(relay.event_with_controller(
                seq,
                &key,
                &tab,
                &ScreenTabEventKind::State,
                None,
                Some(&ScreenTabController::Human)
            ));
        }
        let mut caught_up = false;
        let mut replay = false;
        let mut fenced = false;
        loop {
            let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
                .await
                .expect("recovery must answer")
                .expect("thread subscription survives owner lag");
            let value: Value = serde_json::from_str(&item.into_text()).unwrap();
            if value["code"] == "owner_stream_lagged" {
                fenced = true;
            }
            if value["type"] == "thread_caught_up" || value["type"] == "browser_tab_owner" {
                assert!(fenced, "fence precedes replay");
            }
            caught_up |= value["type"] == "thread_caught_up";
            replay |= value["type"] == "browser_tab_owner" && value["owner"] == "person";
            if value["type"] == "browser_tab_owners_caught_up" {
                break;
            }
        }
        assert!(
            fenced && caught_up && replay,
            "recovery fences, then replays thread and current owner"
        );
        let line = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::default())],
            )
            .unwrap()
            .lines
            .remove(0);
        host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("later live line must arrive")
            .expect("subscription remains live");
        let value: Value = serde_json::from_str(&item.into_text()).unwrap();
        assert_eq!(value["type"], "thread_event");
        assert_eq!(value["line"]["seq"], 2);
        handle.abort();
    }

    #[tokio::test]
    async fn dropped_owner_under_queue_pressure_fences_then_resumes_thread() {
        use goat2_contracts::screen_relay::{
            ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
        };
        let (_dir, host, _url) = setup().await;
        let relay = &host.screen_relay;
        relay.set_environment("env".into());
        let seq = relay.attach(
            ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
            Arc::new(|_, _| true),
        );
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab = goat2_contracts::screen_relay::ScreenTabRef {
            thread_id: ThreadId::new("env:t"),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab").unwrap(),
            generation: 1,
        };
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent)
        ));
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let tx = Tx::new(sender, 64 << 20).for_subscription();
        let pressure = tx.clone();
        let (_resync, resync_rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(thread(
            host.clone(),
            tx,
            "s".into(),
            ThreadId::new("t"),
            None,
            TailBudget::from_subscribe(None, None, None),
            false,
            false,
            resync_rx,
            Coalesce {
                every: Duration::from_millis(50),
                bytes: 1024,
            },
            true,
        ));
        loop {
            let item = receiver
                .recv()
                .await
                .expect("initial subscription remains open");
            let value: Value = serde_json::from_str(&item.into_text()).unwrap();
            if value["type"] == "browser_tab_owners_caught_up" {
                break;
            }
        }
        pressure.queued.store(128 << 20, Ordering::SeqCst);
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Human)
        ));
        let fence = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("fence must arrive")
            .expect("subscription remains open");
        let fence: Value = serde_json::from_str(&fence.into_text()).unwrap();
        assert_eq!(fence["code"], "owner_stream_lagged");
        // The real socket writer accounts for draining; release the artificial pressure.
        pressure.queued.store(0, Ordering::SeqCst);
        let mut replay = false;
        loop {
            let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
                .await
                .expect("replay must arrive")
                .expect("subscription remains open");
            let value: Value = serde_json::from_str(&item.into_text()).unwrap();
            replay |= value["type"] == "browser_tab_owner" && value["owner"] == "person";
            if value["type"] == "browser_tab_owners_caught_up" {
                break;
            }
        }
        assert!(
            replay,
            "the dropped owner comes back from the relay snapshot"
        );
        let line = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::default())],
            )
            .unwrap()
            .lines
            .remove(0);
        host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("later live line must arrive")
            .expect("subscription remains live");
        let value: Value = serde_json::from_str(&item.into_text()).unwrap();
        assert_eq!(value["type"], "thread_event");
        handle.abort();
    }

    #[tokio::test]
    async fn non_local_thread_subscription_does_not_send_browser_owners() {
        use goat2_contracts::screen_relay::{
            ScreenRelayEpoch, ScreenRelayThreadKey, ScreenTabController, ScreenTabEventKind,
        };
        let (_dir, host, _url) = setup().await;
        let relay = &host.screen_relay;
        relay.set_environment("env".into());
        let seq = relay.attach(
            ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
            Arc::new(|_, _| true),
        );
        let key = ScreenRelayThreadKey::new("env:t").unwrap();
        let tab = goat2_contracts::screen_relay::ScreenTabRef {
            thread_id: ThreadId::new("env:t"),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab").unwrap(),
            generation: 1,
        };
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent)
        ));
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let tx = Tx::new(sender, 1 << 20).for_subscription();
        let (_resync, resync_rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(thread(
            host.clone(),
            tx,
            "s".into(),
            ThreadId::new("t"),
            None,
            TailBudget::from_subscribe(None, None, None),
            false,
            false,
            resync_rx,
            Coalesce {
                every: Duration::from_millis(50),
                bytes: 1024,
            },
            false,
        ));
        let mut seen_caught_up = false;
        loop {
            let outgoing = receiver.recv().await.unwrap();
            let frame: serde_json::Value = serde_json::from_str(&outgoing.into_text()).unwrap();
            assert_ne!(frame["type"], "browser_tab_owner");
            assert_ne!(frame["type"], "browser_tab_owners_caught_up");
            seen_caught_up |= frame["type"] == "thread_caught_up";
            if seen_caught_up && frame["text"] == "hello" {
                break;
            }
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), receiver.recv())
                .await
                .is_err()
        );
        relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Human),
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), receiver.recv())
                .await
                .is_err()
        );
        handle.abort();
    }

    #[tokio::test]
    async fn agent_cursor_replays_after_caught_up_then_streams_coalesced_until_the_end() {
        use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
        let (_dir, host, url) = setup().await;
        let phases = host.cursor.phases();
        let target = ScreenTargetRef {
            thread_id: ThreadId::from("t"),
            id: "tab".into(),
            kind: ScreenTargetKind::Tab,
            environment_id: "env".into(),
            run_id: "run".into(),
            turn_id: "turn".into(),
            generation: 1,
        };
        let point = |fx| goat2_contracts::AgentCursorPoint { fx, fy: 0.5 };
        let _call = phases.track(&target, 1.into());
        phases.pointed(&target, point(0.25), false);
        tokio::time::sleep(Duration::from_millis(100)).await; // the held move goes out
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        loop {
            if read(&mut ws).await["type"] == "thread_caught_up" {
                break;
            }
        }
        assert_eq!(read(&mut ws).await["text"], "hello");
        // The replay: the live target's latest snapshot, with its point.
        let replay = read(&mut ws).await;
        assert_eq!(replay["type"], "agent_cursor");
        assert_eq!(
            (replay["subId"].as_str(), replay["threadId"].as_str()),
            (Some("s"), Some("t"))
        );
        assert_eq!(replay["snapshot"]["phase"], "moving");
        assert_eq!(replay["snapshot"]["point"]["fx"], 0.25);
        // Live: a burst of moves arrives coalesced, the last point last.
        for i in 0..10 {
            phases.pointed(&target, point(0.5 + i as f64 / 100.0), false);
        }
        let mut last = read(&mut ws).await;
        while last["snapshot"]["point"]["fx"] != 0.59 {
            last = read(&mut ws).await;
        }
        assert_eq!(last["type"], "agent_cursor");
        // A thread reset replays the thread; the live cursor comes back in that burst.
        let epoch = host.store.thread_epoch(&ThreadId::from("t")).unwrap();
        host.lines
            .send(ThreadLive::Reset {
                epoch,
                reason: ResetReason::TooFarBehind,
            })
            .unwrap();
        assert_eq!(read(&mut ws).await["type"], "thread_reset");
        loop {
            if read(&mut ws).await["type"] == "thread_caught_up" {
                break;
            }
        }
        assert_eq!(read(&mut ws).await["text"], "hello");
        let again_after_reset = read(&mut ws).await;
        assert_eq!(again_after_reset["type"], "agent_cursor");
        assert_eq!(again_after_reset["snapshot"]["point"]["fx"], 0.59);
        // The end: a final hidden snapshot, so a reconnect draws nothing stale.
        phases.ended(&target, CursorHideReason::Ended);
        let end = read(&mut ws).await;
        assert_eq!(end["snapshot"]["phase"], "hidden");
        let mut again = connect(&url).await;
        write(
            &mut again,
            json!({"type":"subscribe_thread","subId":"s2","threadId":"t"}),
        )
        .await;
        loop {
            if read(&mut again).await["type"] == "thread_caught_up" {
                break;
            }
        }
        assert_eq!(read(&mut again).await["text"], "hello");
        assert!(
            tokio::time::timeout(Duration::from_millis(150), again.next())
                .await
                .is_err(),
            "no stale cursor replayed"
        );
    }
    #[tokio::test]
    async fn thread_replay_cursors_stream_resync_and_page() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        let epoch = host.store.thread_epoch(&id).unwrap();
        for _ in 0..3 {
            host.store
                .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
                .unwrap();
        }
        let mut ws = connect(&url).await;
        write(&mut ws,json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":2}})).await;
        assert_eq!(read(&mut ws).await["line"]["seq"], 3);
        assert_eq!(read(&mut ws).await["line"]["seq"], 4);
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
        assert_eq!(read(&mut ws).await["text"], "hello");
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5,
                text: "!".into(),
            })
            .unwrap();
        assert_eq!(read(&mut ws).await["offset"], 5);
        write(
            &mut ws,
            json!({"type":"resync_item","subId":"s","itemId":"item"}),
        )
        .await;
        assert_eq!(read(&mut ws).await["text"], "hello!");
        write(
            &mut ws,
            json!({"type":"read_page","reqId":"p","threadId":"t","before":5,"limit":2}),
        )
        .await;
        assert_eq!(read(&mut ws).await["hasMore"], true);
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"missing","threadId":"missing"}),
        )
        .await;
        assert_eq!(read(&mut ws).await["reason"], "thread_missing");
        for (sub, cursor, reason) in [
            ("old", json!({"epoch":"old","seq":1}), "epoch_changed"),
            ("invalid", json!({"epoch":epoch,"seq":99}), "invalid_cursor"),
        ] {
            write(
                &mut ws,
                json!({"type":"subscribe_thread","subId":sub,"threadId":"t","after":cursor}),
            )
            .await;
            assert_eq!(read(&mut ws).await["reason"], reason);
            for _ in 0..4 {
                assert_eq!(read(&mut ws).await["type"], "thread_event");
            }
            assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
            let _ = read(&mut ws).await;
        }
        write(&mut ws,json!({"type":"subscribe_thread","subId":"equal","threadId":"t","after":{"epoch":epoch,"seq":4}})).await;
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
        let _ = read(&mut ws).await;
    }
    #[tokio::test]
    async fn too_far_behind_resets() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        let epoch = host.store.thread_epoch(&id).unwrap();
        host.store
            .append(
                &id,
                (0..129)
                    .map(|_| LogEvent::ThreadChanged(Box::default()))
                    .collect(),
            )
            .unwrap();
        let mut ws = connect(&url).await;
        write(&mut ws,json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":1}})).await;
        assert_eq!(read(&mut ws).await["reason"], "too_far_behind");
    }
    /// A store whose first read after `trigger` appends `then` right after reading: a run finishing (and its
    /// checkpoint landing) in the middle of a resume replay.
    struct Racing {
        inner: Arc<LaneAStore>,
        trigger: u64,
        then: std::sync::Mutex<Option<Vec<LogEvent>>>,
        /// Epochs to answer first, in order (a recreate seen between reads), then the real one.
        epochs: std::sync::Mutex<Vec<Epoch>>,
        /// What the next read_page answers instead of the store, once (a page the real store
        /// cannot hold: one line over the host frame cap).
        page: std::sync::Mutex<Option<(Vec<LogLine>, bool)>>,
    }

    impl crate::store::ThreadStore for Racing {
        fn index_epoch(&self) -> Epoch {
            self.inner.index_epoch()
        }
        fn create(
            &self,
            id: &ThreadId,
            c: ThreadCreated,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.create(id, c)
        }
        fn append(
            &self,
            id: &ThreadId,
            e: Vec<LogEvent>,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.append(id, e)
        }
        fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
            self.inner.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
            self.inner.fold(id)
        }
        fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
            self.inner.cards()
        }
        fn cards_after(&self, a: Option<&goat2_contracts::CardCursor>) -> crate::store::CardsAfter {
            self.inner.cards_after(a)
        }
        fn subscribe_cards(
            &self,
            a: Option<&goat2_contracts::CardCursor>,
        ) -> (
            crate::store::CardsAfter,
            std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
        ) {
            self.inner.subscribe_cards(a)
        }
        fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
            self.inner.delete(id)
        }
        fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
            let mut queued = self.epochs.lock().unwrap();
            if queued.is_empty() {
                self.inner.thread_epoch(id)
            } else {
                Some(queued.remove(0))
            }
        }
        fn last_seq(&self, id: &ThreadId) -> Option<u64> {
            self.inner.last_seq(id)
        }
        fn read_after(&self, id: &ThreadId, after: u64) -> crate::store::StoreResult<Vec<LogLine>> {
            let lines = self.inner.read_after(id, after)?;
            if after == self.trigger
                && let Some(events) = self.then.lock().unwrap().take()
            {
                self.inner.append(id, events)?;
            }
            Ok(lines)
        }
        fn read_page(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<LogLine>, bool)> {
            if let Some(page) = self.page.lock().unwrap().take() {
                return Ok(page);
            }
            self.inner.read_page(id, before, limit)
        }
        fn read_blob(
            &self,
            id: &ThreadId,
            b: &goat2_contracts::BlobRef,
        ) -> crate::store::StoreResult<Vec<u8>> {
            self.inner.read_blob(id, b)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> crate::store::StoreResult<Option<u64>> {
            self.inner.latest_checkpoint_seq(id)
        }
        fn latest_run_started(
            &self,
            id: &ThreadId,
        ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
            self.inner.latest_run_started(id)
        }
        fn flush(&self) -> crate::store::StoreResult<()> {
            self.inner.flush()
        }
    }

    /// Review P2: a run that finishes during a resume replay writes a checkpoint past the
    /// replay's end; the history still folds from a checkpoint inside the replay's range.
    #[test]
    fn a_run_finishing_during_a_resume_keeps_the_native_history() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let id = ThreadId::from("t");
        store.create(&id, created()).unwrap();
        let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
        let agent = |run: &str, sub: &str| {
            ev(json!({"type": "item.completed", "runId": run, "item": {
                "id": format!("item-{sub}"), "threadId": "t", "runId": run, "providerThreadId": null,
                "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
                "ordinal": 1, "status": "completed", "title": null,
                "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
                "updatedAt": "2026-11-30T00:00:00Z",
                "type": "subagent", "subagentId": sub, "origin": "provider_native",
                "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
                "prompt": "p", "result": null,
            }, "engineLocator": {"turnId": "turn-1", "itemId": format!("item-{sub}")}}))
        };
        let run = |n: &str, input: &str| {
            vec![
                ev(
                    json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"}, "mode": "followup",
                    "text": "x", "attachments": [], "clientRequestId": format!("cr-{input}"), "startsRun": false}),
                ),
                ev(
                    json!({"type": "run.started", "runId": n, "inputIds": [input], "generation": 1,
                    "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
                ),
            ]
        };
        let mut events = run("r1", "i1");
        events.push(agent("r1", "earlier"));
        events.push(ev(
            json!({"type": "run.finished", "runId": "r1", "outcome": "completed"}),
        ));
        events.extend(run("r2", "i2"));
        events.push(agent("r2", "running"));
        store.append(&id, events).unwrap();
        let cursor = ThreadCursor {
            epoch: store.thread_epoch(&id).unwrap(),
            seq: store.last_seq(&id).unwrap(),
        };
        let racing = Racing {
            inner: store.clone(),
            trigger: cursor.seq,
            then: std::sync::Mutex::new(Some(vec![ev(
                json!({"type": "run.finished", "runId": "r2", "outcome": "completed"}),
            )])),
            epochs: std::sync::Mutex::new(Vec::new()),
            page: std::sync::Mutex::new(None),
        };
        let replay = super::replay(
            &racing,
            &id,
            Some(cursor),
            None,
            super::TailBudget::default(),
        )
        .unwrap();
        let mut subs: Vec<String> = replay
            .native
            .agents
            .iter()
            .map(|a| a.subagent_id.clone())
            .collect();
        subs.sort();
        assert_eq!(subs, ["earlier", "running"]);
        assert_eq!(replay.native.from, Some(1));
    }

    /// Review P3: an epoch that moved between the reads (a recreate under the same id) makes
    /// the replay read again, so it answers one thread's state, never a mix.
    #[test]
    fn an_epoch_moving_during_the_replay_reads_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let id = ThreadId::from("t");
        store.create(&id, created()).unwrap();
        let real = store.thread_epoch(&id).unwrap();
        let racing = Racing {
            inner: store.clone(),
            trigger: u64::MAX,
            then: std::sync::Mutex::new(None),
            // The first read sees an old epoch; the check after it sees the real one.
            epochs: std::sync::Mutex::new(vec![Epoch::new("old")]),
            page: std::sync::Mutex::new(None),
        };
        let replay = super::replay(&racing, &id, None, None, super::TailBudget::default()).unwrap();
        assert_eq!(
            replay.epoch, real,
            "read again with the thread's current epoch"
        );
    }

    /// G28: reopening a finished thread shows its latest turns. The run-end checkpoint and late
    /// items after it are not enough: the fresh replay starts at the checkpoint before the latest
    /// ten turns' inputs (queued ones too), taking turns before the latest only within 1 MiB
    /// (v1 TimelineHistoryControl.tsx:4-20, threadHistoryPaging.ts:16-21 @ 916b5ccc1b2).
    #[tokio::test]
    async fn a_reopened_finished_thread_replays_its_latest_turns() {
        let (_dir, host, url) = setup().await;
        let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
        let input = |id: &str| {
            ev(
                json!({"type": "input.accepted", "inputId": id, "from": {"kind": "user"},
                "mode": "followup", "text": format!("question {id}"), "attachments": [],
                "clientRequestId": format!("cr-{id}"), "startsRun": false}),
            )
        };
        let started = |run: &str, inputs: &[&str]| {
            ev(
                json!({"type": "run.started", "runId": run, "inputIds": inputs, "generation": 1,
                "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
            )
        };
        let finished =
            |run: &str| ev(json!({"type": "run.finished", "runId": run, "outcome": "completed"}));
        let item = |run: &str, item_id: &str| {
            ev(json!({"type": "item.completed", "runId": run, "item": {
                "id": item_id, "threadId": "t", "runId": run, "providerThreadId": null,
                "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
                "ordinal": 1, "status": "completed", "title": null,
                "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
                "updatedAt": "2026-11-30T00:00:00Z",
                "type": "subagent", "subagentId": item_id, "origin": "provider_native",
                "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
                "prompt": "task", "result": null,
            }, "engineLocator": {"turnId": "turn-1", "itemId": item_id}}))
        };
        // The replayed lines of a fresh subscribe, up to thread_caught_up.
        let fresh = |thread: &'static str| {
            let url = url.clone();
            async move {
                let mut ws = connect(&url).await;
                write(
                    &mut ws,
                    json!({"type":"subscribe_thread","subId":"s","threadId":thread}),
                )
                .await;
                let mut lines = Vec::new();
                loop {
                    let v = read(&mut ws).await;
                    match v["type"].as_str() {
                        Some("thread_event") => lines.push(v["line"].clone()),
                        Some("thread_caught_up") => break lines,
                        _ => {}
                    }
                }
            }
        };
        let kinds = |lines: &[serde_json::Value]| {
            lines
                .iter()
                .map(|l| {
                    let k = l["type"].as_str().unwrap().to_owned();
                    match l["inputId"].as_str().or(l["runId"].as_str()) {
                        Some(of) if k != "checkpoint" => format!("{k}:{of}"),
                        _ => k,
                    }
                })
                .collect::<Vec<_>>()
        };
        let turn = |thread: &ThreadId, n: usize, items: Vec<LogEvent>| {
            let (i, r) = (format!("i{n}"), format!("r{n}"));
            let mut events = vec![input(&i), started(&r, &[i.as_str()])];
            events.extend(items);
            events.push(finished(&r));
            host.store.append(thread, events).unwrap();
        };
        let first_input = |shown: &[String]| {
            shown
                .iter()
                .find(|k| k.starts_with("input.accepted:"))
                .cloned()
                .unwrap_or_default()
        };
        // Short history: two turns open whole, from the log's start.
        let simple = ThreadId::from("t");
        for n in 1..=2 {
            turn(&simple, n, vec![item(&format!("r{n}"), &format!("a{n}"))]);
        }
        let shown = kinds(&fresh("t").await);
        assert_eq!(
            shown.first().map(String::as_str),
            Some("thread.created"),
            "{shown:?}"
        );
        assert_eq!(first_input(&shown), "input.accepted:i1");
        // Eleven turns and late items of the last after its checkpoint: the replay opens with
        // the latest ten (v1's 10 turns), from the checkpoint before the second, then the late
        // items.
        let long = ThreadId::from("l");
        host.store.create(&long, created()).unwrap();
        for n in 1..=11 {
            turn(&long, n, vec![item(&format!("r{n}"), &format!("a{n}"))]);
        }
        host.store
            .append(&long, vec![item("r11", "late-1"), item("r11", "late-2")])
            .unwrap();
        let shown = kinds(&fresh("l").await);
        assert_eq!(
            shown[..3].to_vec(),
            vec!["checkpoint", "input.accepted:i2", "run.started:r2"],
            "{shown:?}"
        );
        assert!(
            !shown.contains(&"input.accepted:i1".to_owned()),
            "{shown:?}"
        );
        assert_eq!(
            shown[shown.len() - 3..].to_vec(),
            vec!["checkpoint", "item.completed:r11", "item.completed:r11"],
            "the late items after the last checkpoint"
        );
        // The oldest of the ten took an input queued during the run before it: the replay
        // reaches back to the checkpoint before that input, so its question shows.
        let queued = ThreadId::from("q");
        host.store.create(&queued, created()).unwrap();
        turn(&queued, 0, vec![]);
        host.store
            .append(
                &queued,
                vec![
                    input("i1"),
                    started("r1", &["i1"]),
                    input("i2"),
                    finished("r1"),
                ],
            )
            .unwrap();
        host.store
            .append(&queued, vec![started("r2", &["i2"]), finished("r2")])
            .unwrap();
        for n in 3..=11 {
            turn(&queued, n, vec![]);
        }
        let shown = kinds(&fresh("q").await);
        assert_eq!(
            shown.first().map(String::as_str),
            Some("checkpoint"),
            "{shown:?}"
        );
        assert_eq!(first_input(&shown), "input.accepted:i1");
        assert!(shown.contains(&"input.accepted:i2".to_owned()), "{shown:?}");
        assert!(
            !shown.contains(&"input.accepted:i0".to_owned()),
            "{shown:?}"
        );
        // Older turns only while they fit 1 MiB (v1 threadHistoryPaging.ts:21): two turns of
        // ~600 KB each before a small latest one open with the latest and one of them.
        let big = ThreadId::from("b");
        host.store.create(&big, created()).unwrap();
        let heavy = |run: &str| {
            (0..15)
                .map(|k| {
                    ev(json!({"type": "item.completed", "runId": run, "item": {
                        "id": format!("{run}-{k}"), "threadId": "b", "runId": run,
                        "providerThreadId": null, "providerTurnId": "turn-1",
                        "nativeItemRef": null, "parentItemId": null, "ordinal": k,
                        "status": "completed", "title": null, "startedAt": null,
                        "completedAt": "2026-11-30T00:00:00Z",
                        "updatedAt": "2026-11-30T00:00:00Z",
                        "type": "subagent", "subagentId": format!("{run}-{k}"),
                        "origin": "provider_native", "driver": "codex",
                        "providerInstanceId": "codex", "childThreadId": null,
                        "prompt": "w".repeat(40 * 1024), "result": null,
                    }, "engineLocator": {"turnId": "turn-1", "itemId": format!("{run}-{k}")}}))
                })
                .collect::<Vec<_>>()
        };
        turn(&big, 1, heavy("r1"));
        turn(&big, 2, heavy("r2"));
        turn(&big, 3, vec![]);
        let shown = kinds(&fresh("b").await);
        assert_eq!(
            shown.first().map(String::as_str),
            Some("checkpoint"),
            "{shown:?}"
        );
        assert_eq!(first_input(&shown), "input.accepted:i2");
    }

    /// Track 1: single-pass replay + compact mobile tail + batched replay frames on a 250-turn
    /// thread and on a huge single latest turn (400 KiB across 200 items).
    #[tokio::test]
    async fn single_pass_compact_and_batched_replay_on_250_turns_and_huge_latest_turn() {
        struct CountingStore {
            inner: Arc<LaneAStore>,
            page_sized: AtomicUsize,
            page_cursor: AtomicUsize,
            read_after: AtomicUsize,
            latest_checkpoint: AtomicUsize,
        }
        impl CountingStore {
            fn reset_counts(&self) {
                self.page_sized.store(0, Ordering::SeqCst);
                self.page_cursor.store(0, Ordering::SeqCst);
                self.read_after.store(0, Ordering::SeqCst);
                self.latest_checkpoint.store(0, Ordering::SeqCst);
            }
        }
        impl ThreadStore for CountingStore {
            fn index_epoch(&self) -> Epoch {
                self.inner.index_epoch()
            }
            fn create(
                &self,
                id: &ThreadId,
                created: goat2_contracts::ThreadCreated,
            ) -> crate::store::StoreResult<crate::store::Appended> {
                self.inner.create(id, created)
            }
            fn append(
                &self,
                id: &ThreadId,
                events: Vec<LogEvent>,
            ) -> crate::store::StoreResult<crate::store::Appended> {
                self.inner.append(id, events)
            }
            fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
                self.inner.card(id)
            }
            fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
                self.inner.fold(id)
            }
            fn card_and_fold(
                &self,
                id: &ThreadId,
            ) -> Option<(goat2_contracts::ThreadCard, goat2_contracts::Fold)> {
                self.inner.card_and_fold(id)
            }
            fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
                self.inner.cards()
            }
            fn cards_after(&self, after: Option<&CardCursor>) -> crate::store::CardsAfter {
                self.inner.cards_after(after)
            }
            fn subscribe_cards(
                &self,
                after: Option<&CardCursor>,
            ) -> (
                crate::store::CardsAfter,
                std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
            ) {
                self.inner.subscribe_cards(after)
            }
            fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
                self.inner.delete(id)
            }
            fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
                self.inner.thread_epoch(id)
            }
            fn last_seq(&self, id: &ThreadId) -> Option<u64> {
                self.inner.last_seq(id)
            }
            fn read_after(
                &self,
                id: &ThreadId,
                after: u64,
            ) -> crate::store::StoreResult<Vec<LogLine>> {
                self.read_after.fetch_add(1, Ordering::SeqCst);
                self.inner.read_after(id, after)
            }
            fn read_page(
                &self,
                id: &ThreadId,
                before: u64,
                limit: usize,
            ) -> crate::store::StoreResult<(Vec<LogLine>, bool)> {
                self.inner.read_page(id, before, limit)
            }
            fn read_page_cursor(
                &self,
                id: &ThreadId,
                before: u64,
                limit: usize,
            ) -> crate::store::StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
                self.page_cursor.fetch_add(1, Ordering::SeqCst);
                self.inner.read_page_cursor(id, before, limit)
            }
            fn read_page_sized(
                &self,
                id: &ThreadId,
                before: u64,
                limit: usize,
            ) -> crate::store::StoreResult<(Vec<(LogLine, usize)>, bool, Option<u64>)> {
                self.page_sized.fetch_add(1, Ordering::SeqCst);
                self.inner.read_page_sized(id, before, limit)
            }
            fn read_blob(
                &self,
                id: &ThreadId,
                blob: &goat2_contracts::BlobRef,
            ) -> crate::store::StoreResult<Vec<u8>> {
                self.inner.read_blob(id, blob)
            }
            fn latest_checkpoint_seq(
                &self,
                id: &ThreadId,
            ) -> crate::store::StoreResult<Option<u64>> {
                self.latest_checkpoint.fetch_add(1, Ordering::SeqCst);
                self.inner.latest_checkpoint_seq(id)
            }
            fn latest_run_started(
                &self,
                id: &ThreadId,
            ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
                self.inner.latest_run_started(id)
            }
            fn flush(&self) -> crate::store::StoreResult<()> {
                self.inner.flush()
            }
        }

        let (_dir, host, url) = setup().await;
        let unsynced_dir = tempfile::tempdir().unwrap();
        let raw_store = Arc::new(LaneAStore::open_unsynced(unsynced_dir.path()).unwrap().0);
        let counting = Arc::new(CountingStore {
            inner: raw_store.clone(),
            page_sized: AtomicUsize::new(0),
            page_cursor: AtomicUsize::new(0),
            read_after: AtomicUsize::new(0),
            latest_checkpoint: AtomicUsize::new(0),
        });
        *host.store_override.lock().unwrap() = Some(counting.clone());

        let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
        let make_input = |id: &str, text: String| {
            ev(
                json!({"type": "input.accepted", "inputId": id, "from": {"kind": "user"},
                "mode": "followup", "text": text, "attachments": [],
                "clientRequestId": format!("cr-{id}"), "startsRun": false}),
            )
        };
        let make_started = |run: &str, input_id: &str| {
            ev(
                json!({"type": "run.started", "runId": run, "inputIds": [input_id], "generation": 1,
                "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
            )
        };
        let make_finished =
            |run: &str| ev(json!({"type": "run.finished", "runId": run, "outcome": "completed"}));
        let make_assistant = |thread: &str, run: &str, item_id: &str, ord: u32, text: String| {
            ev(json!({"type": "item.completed", "runId": run, "item": {
                "id": item_id, "threadId": thread, "runId": run, "providerThreadId": null,
                "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
                "ordinal": ord, "status": "completed", "title": null,
                "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
                "updatedAt": "2026-11-30T00:00:00Z",
                "type": "assistant_message", "messageId": item_id, "text": text, "streaming": false,
            }}))
        };

        // Build a 250-turn thread (~5 lines/turn + 1 checkpoint/turn = ~1,500 lines, ~500+ KiB).
        let long_id = ThreadId::from("t250");
        raw_store.create(&long_id, created()).unwrap();
        for n in 1..=250usize {
            let inp = format!("i{n}");
            let run = format!("r{n}");
            raw_store
                .append(
                    &long_id,
                    vec![
                        make_input(&inp, format!("question {n}: {}", "q".repeat(120))),
                        make_started(&run, &inp),
                        make_assistant(
                            "t250",
                            &run,
                            &format!("m{n}_a"),
                            1,
                            format!("answer {n}: {}", "a".repeat(2000)),
                        ),
                        make_assistant(
                            "t250",
                            &run,
                            &format!("m{n}_b"),
                            2,
                            format!("details {n}: {}", "d".repeat(2000)),
                        ),
                        make_finished(&run),
                    ],
                )
                .unwrap();
        }
        let long_head = raw_store.last_seq(&long_id).unwrap();

        struct SubOutcome {
            reset_reason: Option<String>,
            event_frames: usize,
            batch_frames: usize,
            batch_sizes: Vec<(usize, usize)>,
            lines: Vec<Value>,
            wire_bytes: usize,
            cursor: Value,
            caught_up: Value,
        }
        let subscribe = |frame: Value| {
            let url = url.clone();
            async move {
                let mut ws = connect(&url).await;
                write(&mut ws, frame).await;
                let mut reset_reason = None;
                let mut event_frames = 0usize;
                let mut batch_frames = 0usize;
                let mut batch_sizes = Vec::new();
                let mut lines = Vec::new();
                let mut wire_bytes = 0usize;
                let caught_up = loop {
                    let raw = tokio::time::timeout(Duration::from_secs(5), ws.next())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap()
                        .into_text()
                        .unwrap();
                    wire_bytes += raw.len();
                    let v: Value = serde_json::from_str(&raw).unwrap();
                    match v["type"].as_str() {
                        Some("ping") => continue,
                        Some("thread_reset") => {
                            reset_reason = v["reason"].as_str().map(str::to_owned);
                        }
                        Some("thread_event") => {
                            event_frames += 1;
                            lines.push(v["line"].clone());
                        }
                        Some("thread_event_batch") => {
                            batch_frames += 1;
                            let arr = v["lines"].as_array().unwrap();
                            let raw_sum: usize = arr
                                .iter()
                                .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
                                .sum();
                            batch_sizes.push((arr.len(), raw_sum));
                            lines.extend(arr.iter().cloned());
                        }
                        Some("thread_caught_up") => break v,
                        other => panic!("unexpected frame {other:?}: {v}"),
                    }
                };
                let cursor = caught_up["cursor"].clone();
                SubOutcome {
                    reset_reason,
                    event_frames,
                    batch_frames,
                    batch_sizes,
                    lines,
                    wire_bytes,
                    cursor,
                    caught_up,
                }
            }
        };

        // 1. Desktop subscribe (default): 10 turns, single backward pass, individual thread_event frames.
        counting.reset_counts();
        let desktop = subscribe(json!({
            "type": "subscribe_thread", "subId": "d1", "threadId": "t250", "after": null
        }))
        .await;
        assert_eq!(desktop.batch_frames, 0);
        assert_eq!(desktop.event_frames, desktop.lines.len());
        assert_eq!(desktop.cursor["seq"], long_head);
        assert_eq!(
            counting.page_sized.load(Ordering::SeqCst),
            1,
            "desktop fresh replay must complete in 1 page read"
        );
        assert_eq!(counting.latest_checkpoint.load(Ordering::SeqCst), 0);
        assert_eq!(counting.read_after.load(Ordering::SeqCst), 0);
        assert_eq!(counting.page_cursor.load(Ordering::SeqCst), 0);
        let desktop_runs = desktop
            .lines
            .iter()
            .filter(|l| l["type"] == "run.started")
            .count();
        assert_eq!(desktop_runs, 10);

        // 2. Desktop subscribe with acceptBatches: true -> chunked frames, identical lines.
        counting.reset_counts();
        let desktop_batched = subscribe(json!({
            "type": "subscribe_thread", "subId": "d2", "threadId": "t250", "after": null,
            "acceptBatches": true
        }))
        .await;
        assert_eq!(desktop_batched.event_frames, 0);
        assert!(desktop_batched.batch_frames >= 1);
        assert!(desktop_batched.batch_frames < desktop.event_frames);
        for &(count, bytes) in &desktop_batched.batch_sizes {
            assert!((1..=limits::REPLAY_BATCH_MAX_EVENTS).contains(&count));
            if count > 1 {
                assert!(
                    bytes <= limits::REPLAY_BATCH_MAX_BYTES,
                    "batch bytes {bytes}"
                );
            }
        }
        assert_eq!(desktop_batched.lines, desktop.lines);
        assert_eq!(counting.page_sized.load(Ordering::SeqCst), 1);

        // 3. Mobile compact subscribe (unbatched vs batched): <= 3 turns, <= 128 KiB, 1 page read.
        counting.reset_counts();
        let compact_unbatched = subscribe(json!({
            "type": "subscribe_thread", "subId": "m1", "threadId": "t250", "after": null,
            "compactWindow": true, "acceptBatches": false
        }))
        .await;
        assert_eq!(compact_unbatched.batch_frames, 0);
        assert_eq!(
            compact_unbatched.event_frames,
            compact_unbatched.lines.len()
        );
        assert_eq!(compact_unbatched.cursor["seq"], long_head);
        assert_eq!(counting.page_sized.load(Ordering::SeqCst), 1);
        assert_eq!(counting.latest_checkpoint.load(Ordering::SeqCst), 0);
        assert_eq!(counting.read_after.load(Ordering::SeqCst), 0);
        let compact_runs = compact_unbatched
            .lines
            .iter()
            .filter(|l| l["type"] == "run.started")
            .count();
        assert_eq!(compact_runs, 3);
        let compact_raw_bytes: usize = compact_unbatched
            .lines
            .iter()
            .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
            .sum();
        assert!(
            compact_raw_bytes <= limits::COMPACT_REPLAY_MAX_BYTES,
            "compact raw bytes {compact_raw_bytes}"
        );
        assert!(compact_unbatched.wire_bytes < desktop.wire_bytes);

        counting.reset_counts();
        let compact_batched = subscribe(json!({
            "type": "subscribe_thread", "subId": "m2", "threadId": "t250", "after": null,
            "compactWindow": true, "acceptBatches": true
        }))
        .await;
        assert_eq!(compact_batched.event_frames, 0);
        assert!(compact_batched.batch_frames >= 1);
        assert_eq!(compact_batched.lines, compact_unbatched.lines);
        assert_eq!(counting.page_sized.load(Ordering::SeqCst), 1);

        // 4. Custom maxTurns override & clamping (0 -> 1, 5 -> 5).
        let clamped_zero = subscribe(json!({
            "type": "subscribe_thread", "subId": "c0", "threadId": "t250", "after": null,
            "compactWindow": true, "maxTurns": 0
        }))
        .await;
        assert_eq!(
            clamped_zero
                .lines
                .iter()
                .filter(|l| l["type"] == "run.started")
                .count(),
            1
        );
        let five_turns = subscribe(json!({
            "type": "subscribe_thread", "subId": "c5", "threadId": "t250", "after": null,
            "compactWindow": true, "maxTurns": 5
        }))
        .await;
        assert_eq!(
            five_turns
                .lines
                .iter()
                .filter(|l| l["type"] == "run.started")
                .count(),
            5
        );

        // 5. Cursor resume too far behind (seq 1 on 250-turn thread): stops early + resets.
        counting.reset_counts();
        let stale_epoch = raw_store.thread_epoch(&long_id).unwrap();
        let too_far = subscribe(json!({
            "type": "subscribe_thread", "subId": "r1", "threadId": "t250",
            "after": {"epoch": stale_epoch, "seq": 1},
            "compactWindow": true, "acceptBatches": true
        }))
        .await;
        assert_eq!(too_far.reset_reason.as_deref(), Some("too_far_behind"));
        assert_eq!(too_far.lines, compact_batched.lines);
        assert!(
            counting.page_sized.load(Ordering::SeqCst) <= 2,
            "too_far_behind should read at most 1 page for bounded check + 1 for fresh tail, got {}",
            counting.page_sized.load(Ordering::SeqCst)
        );
        assert_eq!(counting.read_after.load(Ordering::SeqCst), 0);

        // 6. Huge single latest turn (~400 KiB across 200 items): compact bounds strictly to <= 128 KiB
        //    and ReadPage scroll-back fetches the rest seamlessly!
        let huge_id = ThreadId::from("huge_turn");
        raw_store.create(&huge_id, created()).unwrap();
        let mut huge_events = vec![
            make_input("hi1", "big turn".into()),
            make_started("hr1", "hi1"),
        ];
        for k in 0..200u32 {
            huge_events.push(make_assistant(
                "huge_turn",
                "hr1",
                &format!("hi_{k}"),
                k,
                "x".repeat(1800),
            ));
        }
        huge_events.push(make_finished("hr1"));
        raw_store.append(&huge_id, huge_events).unwrap();
        let huge_head = raw_store.last_seq(&huge_id).unwrap();

        let huge_desktop = subscribe(json!({
            "type": "subscribe_thread", "subId": "hd", "threadId": "huge_turn", "after": null
        }))
        .await;
        let huge_desktop_bytes: usize = huge_desktop
            .lines
            .iter()
            .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
            .sum();
        assert!(
            huge_desktop_bytes > 350 * 1024,
            "desktop keeps latest turn whole ({huge_desktop_bytes} bytes)"
        );

        let huge_compact = subscribe(json!({
            "type": "subscribe_thread", "subId": "hc", "threadId": "huge_turn", "after": null,
            "compactWindow": true, "acceptBatches": true
        }))
        .await;
        let huge_compact_bytes: usize = huge_compact
            .lines
            .iter()
            .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
            .sum();
        assert!(!huge_compact.lines.is_empty());
        assert!(
            huge_compact_bytes <= limits::COMPACT_REPLAY_MAX_BYTES,
            "compact replay exceeded 128 KiB on huge latest turn: {huge_compact_bytes}"
        );
        assert_eq!(huge_compact.cursor["seq"], huge_head);
        let first_replayed_seq = huge_compact.lines[0]["seq"].as_u64().unwrap();
        assert!(first_replayed_seq > 1);

        // Scroll back via ReadPage from first_replayed_seq to verify all earlier lines are reachable.
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({
                "type": "read_page", "reqId": "pg1", "threadId": "huge_turn",
                "before": first_replayed_seq, "limit": 250
            }),
        )
        .await;
        let page = read(&mut ws).await;
        assert_eq!(page["type"], "page");
        let older_lines = page["lines"].as_array().unwrap();
        assert!(!older_lines.is_empty());
        assert_eq!(
            older_lines.last().unwrap()["seq"].as_u64().unwrap(),
            first_replayed_seq - 1
        );

        // 7. Single newest line > maxBytes (20 KiB line with maxBytes = 4096): compact still admits
        //    >= 1 line so cursor never deadlocks.
        let giant_id = ThreadId::from("giant_line");
        raw_store.create(&giant_id, created()).unwrap();
        raw_store
            .append(&giant_id, vec![make_input("g1", "z".repeat(20 * 1024))])
            .unwrap();
        let giant_head = raw_store.last_seq(&giant_id).unwrap();
        let giant_compact = subscribe(json!({
            "type": "subscribe_thread", "subId": "gc", "threadId": "giant_line", "after": null,
            "compactWindow": true, "maxBytes": 4096, "acceptBatches": true
        }))
        .await;
        assert_eq!(giant_compact.lines.len(), 1);
        assert_eq!(giant_compact.lines[0]["seq"], giant_head);
        assert_eq!(giant_compact.cursor["seq"], giant_head);
        // Finished 250-turn compact replay includes a checkpoint, so card/fold stay omitted.
        assert!(compact_batched.caught_up.get("card").is_none());
        assert!(compact_batched.caught_up.get("fold").is_none());

        // 8. Running ~400 KiB turn with request.opened before the 128 KiB compact window:
        //    replay stays <= 128 KiB and thread_caught_up carries card + fold so the phone keeps
        //    thread metadata, active run status, and pre-window pending requests.
        let running_id = ThreadId::from("running_huge_turn");
        raw_store.create(&running_id, created()).unwrap();
        let mut running_events = vec![
            make_input("ri1", "long running turn".into()),
            make_started("run-live", "ri1"),
            LogEvent::RequestOpened(goat2_contracts::RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                code_cell_approval: None,
                request_id: "req-early".into(),
                run_id: Some("run-live".into()),
                item_id: Some("item-req-early".into()),
                kind: goat2_contracts::RequestKind::Approval,
                summary: "Approve deploy".into(),
                context: Some("Production rollout".into()),
                options: None,
                item: None,
                origin: None,
                opened_at: Some("2026-12-01T00:00:01Z".into()),
                expires_at: None,
                secret: None,
                computer_use_app: None,
                recommended: None,
                handoff: None,
            }),
        ];
        for k in 0..200u32 {
            running_events.push(make_assistant(
                "running_huge_turn",
                "run-live",
                &format!("ri_{k}"),
                k,
                "r".repeat(1800),
            ));
        }
        raw_store.append(&running_id, running_events).unwrap();
        let running_head = raw_store.last_seq(&running_id).unwrap();

        let running_compact = subscribe(json!({
            "type": "subscribe_thread", "subId": "rc", "threadId": "running_huge_turn", "after": null,
            "compactWindow": true, "acceptBatches": true
        }))
        .await;
        let running_compact_bytes: usize = running_compact
            .lines
            .iter()
            .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
            .sum();
        assert!(
            running_compact_bytes <= limits::COMPACT_REPLAY_MAX_BYTES,
            "running compact replay exceeded 128 KiB: {running_compact_bytes}"
        );
        assert_eq!(running_compact.cursor["seq"], running_head);
        assert!(
            !running_compact
                .lines
                .iter()
                .any(|l| l["type"] == "checkpoint" || l["type"] == "thread.created")
        );
        assert_eq!(running_compact.caught_up["card"]["title"], "test");
        assert_eq!(running_compact.caught_up["card"]["engine"]["cwd"], "/tmp");
        assert_eq!(running_compact.caught_up["fold"]["activeRunId"], "run-live");
        let open_reqs = running_compact.caught_up["fold"]["openRequests"]
            .as_array()
            .expect("openRequests on caught_up.fold");
        assert_eq!(open_reqs.len(), 1);
        assert_eq!(open_reqs[0]["requestId"], "req-early");

        println!(
            "TRACK1_METRICS 250_turns: desktop_lines={} desktop_frames={} desktop_wire_bytes={} desktop_batched_frames={} compact_lines={} compact_frames={} compact_batched_frames={} compact_wire_bytes={} compact_batched_wire_bytes={} | huge_turn: desktop_lines={} desktop_bytes={} compact_lines={} compact_bytes={} compact_batches={}",
            desktop.lines.len(),
            desktop.event_frames,
            desktop.wire_bytes,
            desktop_batched.batch_frames,
            compact_unbatched.lines.len(),
            compact_unbatched.event_frames,
            compact_batched.batch_frames,
            compact_unbatched.wire_bytes,
            compact_batched.wire_bytes,
            huge_desktop.lines.len(),
            huge_desktop_bytes,
            huge_compact.lines.len(),
            huge_compact_bytes,
            huge_compact.batch_frames,
        );
    }

    /// The native agent history rides on thread_caught_up from the fold the snapshot stands for:
    /// an agent finished before the latest checkpoint (whose line the replay does not resend)
    /// is still listed, on a fresh subscribe and on a resume from a cursor (lane C C5-8).
    #[tokio::test]
    async fn thread_caught_up_carries_native_agents_from_before_the_checkpoint() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
        let item = |run: &str, item_id: &str, sub: &str| {
            ev(json!({"type": "item.completed", "runId": run, "item": {
                "id": item_id, "threadId": "t", "runId": run, "providerThreadId": null,
                "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
                "ordinal": 1, "status": "completed", "title": format!("title {sub}"),
                "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
                "updatedAt": "2026-11-30T00:00:00Z",
                "type": "subagent", "subagentId": sub, "origin": "provider_native",
                "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
                "prompt": format!("task {sub}"), "result": null,
            }, "engineLocator": {"turnId": "turn-1", "itemId": item_id}}))
        };
        let run = |n: &str, input: &str| {
            vec![
                ev(
                    json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"}, "mode": "followup",
                    "text": "x", "attachments": [], "clientRequestId": format!("cr-{input}"), "startsRun": false}),
                ),
                ev(
                    json!({"type": "run.started", "runId": n, "inputIds": [input], "generation": 1,
                    "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
                ),
            ]
        };
        // No checkpoint yet (one run in progress): the fold starts at thread.created.
        let mut only = run("r0", "i0");
        only.push(item("r0", "a0", "first-run"));
        host.store.append(&id, only).unwrap();
        let mut early = connect(&url).await;
        write(
            &mut early,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        let none_yet = loop {
            let v = read(&mut early).await;
            if v["type"] == "thread_caught_up" {
                break v;
            }
        };
        assert_eq!(
            (
                none_yet["nativeAgents"][0]["subagentId"].clone(),
                none_yet["nativeAgentsFrom"].clone()
            ),
            (json!("first-run"), json!(1))
        );
        host.store
            .append(
                &id,
                vec![ev(
                    json!({"type": "run.finished", "runId": "r0", "outcome": "completed"}),
                )],
            )
            .unwrap();
        let mut first = run("r1", "i1");
        first.push(item("r1", "a1", "before-checkpoint"));
        first.push(ev(
            json!({"type": "run.finished", "runId": "r1", "outcome": "completed"}),
        ));
        host.store.append(&id, first).unwrap();
        // Ten more finished turns, so a fresh replay (the latest ten turns, G28) starts past r1's
        // checkpoint and does not resend the agent finished before it.
        for n in 0..10 {
            let (r, i) = (format!("f{n}"), format!("fi{n}"));
            let mut filler = run(&r, &i);
            filler.push(ev(
                json!({"type": "run.finished", "runId": r, "outcome": "completed"}),
            ));
            host.store.append(&id, filler).unwrap();
        }
        let mut second = run("r2", "i2");
        second.push(item("r2", "a2", "after-checkpoint"));
        host.store.append(&id, second).unwrap();
        let caught_up = |v: &serde_json::Value| {
            let mut subs: Vec<String> = v["nativeAgents"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|a| a["subagentId"].as_str().unwrap().to_owned())
                .collect();
            subs.sort();
            (subs, v["nativeAgentsFrom"].clone())
        };
        let expected = (
            vec![
                "after-checkpoint".to_owned(),
                "before-checkpoint".to_owned(),
                "first-run".to_owned(),
            ],
            json!(1),
        );
        // Fresh subscribe: the replay starts at the checkpoint (seq of r1's finish + 1).
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        let mut seqs = Vec::new();
        let done = loop {
            let v = read(&mut ws).await;
            if v["type"] == "thread_caught_up" {
                break v;
            }
            if let Some(seq) = v["line"]["seq"].as_u64() {
                seqs.push(seq);
            }
        };
        assert!(
            seqs.first().is_some_and(|s| *s > 1),
            "replayed from the checkpoint: {seqs:?}"
        );
        assert_eq!(caught_up(&done), expected);
        // Resume from that cursor: nothing to replay, same history.
        let cursor = done["cursor"].clone();
        let mut again = connect(&url).await;
        write(
            &mut again,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":cursor}),
        )
        .await;
        let resumed = loop {
            let v = read(&mut again).await;
            if v["type"] == "thread_caught_up" {
                break v;
            }
        };
        assert_eq!(caught_up(&resumed), expected);
    }

    #[tokio::test]
    async fn replay_deduplicates_buffered_live_lines_and_none_replays() {
        let (_dir, host, url) = setup().await;
        host.inject_line
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        assert_eq!(read(&mut ws).await["line"]["seq"], 1);
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
        assert_eq!(read(&mut ws).await["offset"], 0);
        let result = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::default())],
            )
            .unwrap();
        host.lines
            .send(ThreadLive::Line(Arc::new(result.lines[0].clone())))
            .unwrap();
        assert_eq!(read(&mut ws).await["line"]["seq"], 2);
    }
    /// Perf review r5 P3: a live log line larger than the room left always went through the
    /// capped sender, dropped, and forced a reset and a replay on a client that keeps up.
    #[tokio::test]
    async fn a_large_live_line_reaches_a_client_that_keeps_up_without_a_reset() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 16 * 1024,
            ..WsOptions::default()
        })
        .await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        let result = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                    context_records: Vec::new(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    input_id: goat2_contracts::InputId::new("in_large"),
                    from: goat2_contracts::InputSource::User,
                    kind: None,
                    source: None,
                    request_hash: None,
                    mode: goat2_contracts::InputMode::Followup,
                    text: "w".repeat(40 * 1024),
                    attachments: Vec::new(),
                    client_request_id: "large".into(),
                    starts_run: false,
                    model_override: None,
                })],
            )
            .unwrap();
        let seq = result.lines[0].seq;
        assert!(serde_json::to_string(&result.lines[0]).unwrap().len() > 32 * 1024);
        host.lines
            .send(ThreadLive::Line(Arc::new(result.lines[0].clone())))
            .unwrap();
        loop {
            let v = read(&mut ws).await;
            assert_ne!(v["type"], "thread_reset", "no reset for one large line");
            if v["type"] == "thread_event" && v["line"]["seq"] == seq {
                break;
            }
        }
    }

    /// Perf review r5 P3: each resync answer queued the whole item outside the cap, so a client
    /// that kept asking without reading grew the queue without bound. Past the room for an
    /// answer the subscription resumes (its burst carries the item's snapshot), never resets.
    #[tokio::test]
    async fn repeated_resync_requests_without_reading_resume_instead_of_queueing() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        })
        .await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        let big = "r".repeat(20 * 1024);
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5,
                text: big.clone(),
            })
            .unwrap();
        let mut got = 0;
        while got < big.len() {
            let v = read(&mut ws).await;
            if v["type"] == "text_append" {
                got += v["text"].as_str().unwrap().len();
            }
        }
        // The client stops reading and asks for the item 300 times (about 6 MB of answers).
        for _ in 0..300 {
            write(
                &mut ws,
                json!({"type":"resync_item","subId":"s","itemId":"item"}),
            )
            .await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut bytes = 0usize;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let raw = msg.to_text().unwrap();
            bytes += raw.len();
            let v: Value = serde_json::from_str(raw).unwrap();
            assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
            if v["type"] == "thread_caught_up" {
                break;
            }
        }
        assert!(
            bytes < 2 * 1024 * 1024,
            "{bytes} bytes for 300 resync answers"
        );
        // The resume's burst carries the item's snapshot (offset 0), the answer to the request.
        let snapshot = read(&mut ws).await;
        assert_eq!(
            (snapshot["type"].as_str(), snapshot["offset"].as_u64()),
            (Some("text_append"), Some(0))
        );
    }

    #[test]
    fn utf16_snapshot_deduplication() {
        assert!(text_matches_at("A😀B", 1, "😀"));
        assert!(!text_matches_at("A😀B", 1, "X"));
        assert!(!text_matches_at("A😀B", 4, "C"));
    }
    #[tokio::test]
    async fn slow_command_does_not_block_subscriptions() {
        let (_dir, _host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"rename_thread","reqId":"slow","clientRequestId":"slow-key","threadId":"t","title":"x"}),
        )
        .await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        assert_eq!(read(&mut ws).await["type"], "card_changed");
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        assert_eq!(read(&mut ws).await["reqId"], "slow");
    }
    #[tokio::test]
    async fn ping_timeout_excludes_host_stall() {
        let (_dir, host, _url) = setup().await;
        host.stalled_ms
            .store(1000, std::sync::atomic::Ordering::SeqCst);
        let listener = super::test_listener();
        let addr = listener.local_addr().unwrap();
        let app = router_with(
            host.clone(),
            WsOptions {
                ping_interval: Duration::from_millis(30),
                ..WsOptions::default()
            },
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut ws = connect(&format!("ws://{addr}/ws")).await;
        for _ in 0..4 {
            assert_eq!(read_with_pings(&mut ws).await["type"], "ping");
        }
        host.stalled_ms
            .store(0, std::sync::atomic::Ordering::SeqCst);
        let message = tokio::time::timeout(Duration::from_secs(1), ws.next())
            .await
            .unwrap();
        assert!(
            message.is_none()
                || matches!(message, Some(Err(_)))
                || matches!(message, Some(Ok(ClientMessage::Close(_))))
        );
    }
    #[tokio::test]
    async fn checkpoint_is_first_replayed_line() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
        // The store writes a checkpoint after every run.finished (seq 6 here).
        let run: goat2_contracts::RunId = "run_1".into();
        host.store
            .append(
                &id,
                vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                })],
            )
            .unwrap();
        host.store
            .append(
                &id,
                vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                    stopped_by: None,
                    run_id: run,
                    outcome: goat2_contracts::RunOutcome::Completed,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                })],
            )
            .unwrap();
        // The replay starts at the checkpoint before the latest ten turns (G28): run_1's, once
        // ten more runs have finished after it.
        let checkpoint = host.store.latest_checkpoint_seq(&id).unwrap().unwrap();
        for n in 2..=11 {
            let run: goat2_contracts::RunId = format!("run_{n}").into();
            host.store
                .append(
                    &id,
                    vec![
                        LogEvent::RunStarted(goat2_contracts::RunStarted {
                            run_id: run.clone(),
                            input_ids: vec![],
                            generation: 1,
                            engine_ref: None,
                        }),
                        LogEvent::RunFinished(goat2_contracts::RunFinished {
                            stopped_by: None,
                            run_id: run,
                            outcome: goat2_contracts::RunOutcome::Completed,
                            reason: None,
                            token_usage: None,
                            model_unavailable: None,
                        }),
                    ],
                )
                .unwrap();
        }
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
        let head = host.store.last_seq(&id).unwrap();
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        let first = read(&mut ws).await;
        assert_eq!(first["line"]["seq"], checkpoint);
        assert_eq!(first["line"]["type"], "checkpoint");
        let mut seq = checkpoint;
        loop {
            let v = read(&mut ws).await;
            if v["type"] == "thread_caught_up" {
                // The rule that chose this start rides along, so a client drops lines it kept
                // under another (G28).
                assert_eq!(v["replayRule"], json!(super::REPLAY_RULE), "{v}");
                assert_eq!(super::REPLAY_RULE, 2);
                break;
            }
            seq += 1;
            assert_eq!(v["line"]["seq"], seq, "every line after it, in order");
        }
        assert_eq!(seq, head);
    }
    #[tokio::test]
    async fn bearer_header_authorizes_upgrade() {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let (_dir, _host, url) = setup().await;
        let mut request = url.into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Authorization", "Bearer secret".parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        assert_eq!(read(&mut ws).await["type"], "card_changed");
    }

    /// The next frame matching `want` (pings and other frames in between are skipped).
    /// The workspace tests wait on the OS watcher and on blocking-pool work, which a loaded
    /// `cargo test --workspace` can slow past read's 2 s per frame: one 15 s deadline for the whole wait.
    #[cfg(target_os = "linux")]
    async fn read_ws_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
        let end = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut seen = Vec::new();
        loop {
            // Checked before each read: frames that are always ready cannot keep it past the deadline.
            let left = end.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                panic!("no expected workspace frame within 15 s; frames seen: {seen:?}");
            }
            let Ok(msg) = tokio::time::timeout(left, ws.next()).await else {
                panic!("no expected workspace frame within 15 s; frames seen: {seen:?}");
            };
            let msg = msg.unwrap().unwrap();
            let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if want(&frame) {
                return frame;
            }
            seen.push(frame);
        }
    }

    fn live_run_started(run: &str) -> LogEvent {
        LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: run.into(),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        })
    }
    /// Run A ends with a cut-off item (its item.completed then run.finished), as the host
    /// writes them.
    fn live_run_end(store: &LaneAStore, run: &str, cut: Option<&str>) -> Vec<LogLine> {
        let id = ThreadId::from("t");
        let mut events = Vec::new();
        if let Some(item_id) = cut {
            let mut item =
                crate::engine::fake::assistant_item(&id, &ItemId::from(item_id), "turn", "x");
            item.run_id = Some(run.into());
            item.status = goat2_contracts::TurnItemStatus::Interrupted;
            events.push(LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: run.into(),
                    item,
                    engine_locator: None,
                    blob: None,
                },
            )));
        }
        events.push(LogEvent::RunFinished(goat2_contracts::RunFinished {
            stopped_by: None,
            run_id: run.into(),
            outcome: goat2_contracts::RunOutcome::Interrupted,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        }));
        store.append(&id, events).unwrap().lines
    }
    /// Frames until one matches, waiting up to 10 s for each: these tests write the store (with
    /// fsync) inside the subscribe, which a loaded machine can slow past [read]'s 2 s. Pings are
    /// answered as in [read].
    async fn read_until_slow(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .expect("a frame within 10 s")
                .unwrap()
                .unwrap();
            let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if !test_ping::answered_ping(ws, &v).await && want(&v) {
                return v;
            }
        }
    }
    /// A later line through the live feed; returns the next frame the client gets.
    async fn next_after_a_line(host: &Fake, ws: &mut Socket) -> Value {
        let lines = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::default())],
            )
            .unwrap()
            .lines;
        for line in lines {
            host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        }
        read(ws).await
    }
    /// Run A's delta (past the coalescing size: it flushes as soon as it is taken) reaches the
    /// live feed after the subscribe; A then ends (its stream leaves the live set, its cut item,
    /// run.finished, the checkpoint) and run B starts, all before the replay reads. The full
    /// replay holds both runs. The queued delta's stream is not live: it is never sent.
    #[tokio::test]
    async fn a_queued_delta_of_a_stream_that_ended_before_the_replay_is_never_sent() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        host.store
            .append(&id, vec![live_run_started("run_1")])
            .unwrap();
        host.ended_streams.lock().unwrap().insert(1);
        *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
            host.lines
                .send(ThreadLive::Text {
                    item_id: ItemId::from("a1"),
                    stream: 7,
                    offset: 0,
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    text: "x".repeat(5_000),
                })
                .unwrap();
            host.ended_streams.lock().unwrap().insert(7);
            let mut lines = live_run_end(&host.store, "run_1", Some("a1"));
            lines.extend(
                host.store
                    .append(&ThreadId::from("t"), vec![live_run_started("run_2")])
                    .unwrap()
                    .lines,
            );
            host.lines
                .send(ThreadLive::TextDone {
                    item_id: ItemId::from("a1"),
                })
                .unwrap();
            for line in lines {
                host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
            }
        }));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        // The replay opens with both runs (G28: up to ten turns), from the log's start; the first
        // frame is a log line, never the queued delta.
        let first = read_until_slow(&mut ws, |_| true).await;
        assert_eq!(first["line"]["type"], "thread.created", "{first}");
        read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
        let after = next_after_a_line(&host, &mut ws).await;
        assert_eq!(after["line"]["type"], "thread.changed", "{after}");
    }
    /// The same for a command's output: no item.completed is ever written for it, the run's end
    /// ends it. Its queued delta is not sent either.
    #[tokio::test]
    async fn a_queued_command_output_delta_of_an_ended_run_is_never_sent() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        host.store
            .append(&id, vec![live_run_started("run_1")])
            .unwrap();
        host.ended_streams.lock().unwrap().insert(1);
        *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
            host.lines
                .send(ThreadLive::Text {
                    item_id: ItemId::from("cmd"),
                    stream: 8,
                    offset: 0,
                    stream_kind: goat2_contracts::ContentStreamKind::CommandOutput,
                    text: "y".repeat(5_000),
                })
                .unwrap();
            host.ended_streams.lock().unwrap().insert(8);
            let lines = live_run_end(&host.store, "run_1", None);
            host.lines
                .send(ThreadLive::TextDone {
                    item_id: ItemId::from("cmd"),
                })
                .unwrap();
            for line in lines {
                host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
            }
        }));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
        let after = next_after_a_line(&host, &mut ws).await;
        assert_eq!(after["line"]["type"], "thread.changed", "{after}");
    }
    /// A captured snapshot whose stream ended before it is sent is not sent.
    #[tokio::test]
    async fn a_snapshot_of_a_stream_that_ended_is_never_sent() {
        let (_dir, host, url) = setup().await;
        host.ended_streams.lock().unwrap().insert(1);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
        let after = next_after_a_line(&host, &mut ws).await;
        assert_eq!(after["line"]["type"], "thread.changed", "{after}");
    }
    /// resync_item for an item whose stream ended (its TextDone still queued): no text.
    #[tokio::test]
    async fn a_resync_of_a_stream_that_ended_sends_no_text() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
        assert_eq!(read(&mut ws).await["text"], "hello");
        host.ended_streams.lock().unwrap().insert(1);
        write(
            &mut ws,
            json!({"type":"resync_item","subId":"s","itemId":"item"}),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after = next_after_a_line(&host, &mut ws).await;
        assert_eq!(after["line"]["type"], "thread.changed", "{after}");
    }
    /// Guards: a stream still live is sent after the replay, and once the subscription is past
    /// its replay, a stream that ends in order flushes its last text before its ending line.
    #[tokio::test]
    async fn live_streams_and_streams_ending_in_order_are_still_sent() {
        let (_dir, host, url) = setup().await;
        host.ended_streams.lock().unwrap().insert(1);
        *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
            host.lines
                .send(ThreadLive::Text {
                    item_id: ItemId::from("live"),
                    stream: 9,
                    offset: 0,
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    text: "still going".into(),
                })
                .unwrap();
        }));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
        let live = next_after_a_line(&host, &mut ws).await;
        assert_eq!(
            (live["type"].as_str(), live["text"].as_str()),
            (Some("text_append"), Some("still going")),
            "{live}"
        );
        assert_eq!(read(&mut ws).await["line"]["type"], "thread.changed");
        // Past the replay: a quick item streams and ends (its stream leaves the live set and its
        // TextDone comes before its item.completed, as the host orders them).
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("quick"),
                stream: 10,
                offset: 0,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: "done fast".into(),
            })
            .unwrap();
        host.ended_streams.lock().unwrap().insert(10);
        host.lines
            .send(ThreadLive::TextDone {
                item_id: ItemId::from("quick"),
            })
            .unwrap();
        let quick = next_after_a_line(&host, &mut ws).await;
        assert_eq!(
            (quick["type"].as_str(), quick["text"].as_str()),
            (Some("text_append"), Some("done fast")),
            "{quick}"
        );
    }

    async fn read_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
        loop {
            let frame = read(ws).await;
            if want(&frame) {
                return frame;
            }
        }
    }

    /// Lane P3-F, final review probe on 7f53ed3: an open folder reached through a symbolic link that is
    /// pointed elsewhere is watched at its new target.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_follows_a_retargeted_folder_link() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::os::unix::fs::symlink(root.join("a"), root.join("link")).unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link"]}),
        )
        .await;
        let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(watching["directories"], json!(["", "link"]));
        std::fs::remove_file(root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("b"), root.join("link")).unwrap();
        // A re-resolve can land while the link is missing (a "not watched" frame) before the new one.
        let rearmed = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_watching" && f["directories"] == json!(["link"])
        })
        .await;
        assert_eq!(
            rearmed["directories"],
            json!(["link"]),
            "watched again at its new target"
        );
        std::fs::write(root.join("b/new.rs"), "x").unwrap();
        // The root's own (late) event for the new link can share the frame: ["", "link"].
        read_ws_until(&mut ws, |f| names_link(f, "workspace_changed")).await;
    }

    /// A frame of `kind` naming the open folder "link" (other folders may share it).
    #[cfg(target_os = "linux")]
    fn names_link(frame: &Value, kind: &str) -> bool {
        frame["type"] == kind
            && frame["directories"]
                .as_array()
                .is_some_and(|dirs| dirs.contains(&json!("link")))
    }

    /// The workspace tests share the process's files service and count its watches.
    static WORKSPACE_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Final review on 892d781: a spelling new to the set, for a folder already watched under another
    /// one, is still reported as watched, so the client reads it under that name.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_reports_a_new_spelling_of_a_watched_folder() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","src"]}),
        )
        .await;
        read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","src","src/"]}),
        )
        .await;
        let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(watching["directories"], json!(["src/"]), "{watching}");
    }

    /// Final reviews on 1125d60, 01a614c and a13fa2c: a folder asked for as "link/" (and again as a
    /// detour out of the workspace and back) is stored as "link"; the retry tick (running here because
    /// the folder is a link) must not report the healthy watch as failed, and every frame names the
    /// folder as the client asked for it, under each spelling.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_keeps_a_folder_asked_for_under_another_spelling() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(root.join("plain")).unwrap();
        std::os::unix::fs::symlink(root.join("plain"), root.join("link")).unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        let detour = format!("../{}/link", root.file_name().unwrap().to_str().unwrap());
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link/",detour]}),
        )
        .await;
        let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert!(watching.get("failed").is_none(), "{watching}");
        let mut named: Vec<String> =
            serde_json::from_value(watching["directories"].clone()).unwrap();
        named.sort();
        let mut expected = vec![String::new(), "link/".to_owned(), detour.clone()];
        expected.sort();
        assert_eq!(named, expected, "watched under the names asked for");
        // Several retry ticks (LOST_RETRY is 200 ms under test).
        let end = tokio::time::Instant::now() + Duration::from_millis(1500);
        while let Ok(Some(msg)) = tokio::time::timeout_at(end, ws.next()).await {
            let frame: Value = serde_json::from_str(msg.unwrap().to_text().unwrap()).unwrap();
            assert!(
                frame.get("failed").is_none(),
                "a healthy folder reported failed: {frame}"
            );
        }
        std::fs::write(root.join("plain/new.rs"), "x").unwrap();
        let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
        let dirs = changed["directories"].as_array().unwrap();
        assert!(
            dirs.contains(&json!("link/"))
                && dirs.contains(&json!(detour))
                && !dirs.contains(&json!("link")),
            "{changed}"
        );
    }

    /// Lane P3-F, final review probe on 7e3b065: an open folder link whose target goes through a second link
    /// in an unopened folder; retargeting that second link moves the watch.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_follows_a_chained_folder_link() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::create_dir_all(root.join("hidden")).unwrap();
        std::os::unix::fs::symlink(root.join("a"), root.join("hidden/inner")).unwrap();
        std::os::unix::fs::symlink(root.join("hidden/inner"), root.join("link")).unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link"]}),
        )
        .await;
        read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        std::fs::remove_file(root.join("hidden/inner")).unwrap();
        std::os::unix::fs::symlink(root.join("b"), root.join("hidden/inner")).unwrap();
        let moved = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_watching" && f["directories"] == json!(["link"])
        })
        .await;
        assert!(moved.get("failed").is_none(), "{moved}");
        std::fs::write(root.join("b/new.rs"), "x").unwrap();
        read_ws_until(&mut ws, |f| names_link(f, "workspace_changed")).await;
    }

    /// Lane P3-F, final review probe on 62103b2: the workspace moved away by a rename of an unwatched folder
    /// above it and gone for a while: the tab is warned, then the workspace is watched again when it is back.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_warns_while_the_root_is_gone_and_recovers() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(base.join("top/ws")).unwrap();
        let cwd = base.join("top/ws").to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
        )
        .await;
        read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        std::fs::rename(base.join("top"), base.join("away")).unwrap();
        let warned = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_watching" && f["failed"] == json!([""])
        })
        .await;
        assert_eq!(warned["directories"], json!([]));
        std::fs::create_dir_all(base.join("top/ws")).unwrap();
        let back = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_watching" && f.get("failed").is_none()
        })
        .await;
        assert!(back["directories"].as_array().is_some(), "{back}");
        std::fs::write(base.join("top/ws/new.rs"), "x").unwrap();
        let changed = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_changed" && f["directories"] == json!([""])
        })
        .await;
        assert_eq!(changed["directories"], json!([""]));
    }

    /// Lane P3-F, final review probe on a5123e6: the workspace's link removed for longer than a retry tick
    /// and made again pointing elsewhere: the tab is warned meanwhile and the new target is watched.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_follows_a_root_link_removed_then_made_again() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(base.join("a")).unwrap();
        std::fs::create_dir_all(base.join("b")).unwrap();
        std::os::unix::fs::symlink(base.join("a"), base.join("ws")).unwrap();
        let cwd = base.join("ws").to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
        )
        .await;
        read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        std::fs::remove_file(base.join("ws")).unwrap();
        let warned = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_watching" && f["failed"] == json!([""])
        })
        .await;
        assert_eq!(warned["directories"], json!([]));
        std::os::unix::fs::symlink(base.join("b"), base.join("ws")).unwrap();
        let back = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_watching" && f["directories"] == json!([""])
        })
        .await;
        assert!(
            back.get("failed").is_none(),
            "nothing left unwatched: {back}"
        );
        std::fs::write(base.join("b/new.rs"), "x").unwrap();
        let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
        assert_eq!(changed["directories"], json!([""]));
    }

    /// Lane P3-F, final review probe on b4a9754: when one of two missing folders comes back, the host still
    /// names the other, so the tab keeps its "Live updates stopped" warning.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_keeps_naming_folders_still_missing() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","x","y"]}),
        )
        .await;
        let first = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(first["failed"], json!(["x", "y"]));
        std::fs::create_dir_all(root.join("x")).unwrap();
        let back = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_watching" && f["directories"] == json!(["x"])
        })
        .await;
        assert_eq!(back["failed"], json!(["y"]), "y is still not watched");
    }

    /// Lane P3-F, final review probe on 65311fc: a workspace opened through a symbolic link follows the link
    /// when it is pointed elsewhere.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_follows_a_retargeted_root_link() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(base.join("a")).unwrap();
        std::fs::create_dir_all(base.join("b")).unwrap();
        std::os::unix::fs::symlink(base.join("a"), base.join("ws")).unwrap();
        let cwd = base.join("ws").to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
        )
        .await;
        read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        std::fs::remove_file(base.join("ws")).unwrap();
        std::os::unix::fs::symlink(base.join("b"), base.join("ws")).unwrap();
        // A retry that lands between the unlink and the new link reports the root missing first
        // (failed [""]); the frame that counts is the one watching the new target (R-L2: 1 in 10
        // under load took the interim frame).
        let rearmed = read_ws_until(&mut ws, |f| {
            f["type"] == "workspace_watching" && f["directories"] == json!([""])
        })
        .await;
        assert!(
            rearmed.get("failed").is_none(),
            "watched at the new target: {rearmed}"
        );
        std::fs::write(base.join("b/new.rs"), "x").unwrap();
        let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
        assert_eq!(changed["directories"], json!([""]));
    }

    /// Lane P3-F, final review probe on 2d18c07: a workspace made after the tab subscribed is watched once
    /// it exists (retried every LOST_RETRY while missing).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_watch_starts_when_a_missing_root_appears() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(work.path()).unwrap();
        let root = base.join("later");
        let cwd = root.to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
        )
        .await;
        let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(watching["failed"], json!([""]));
        std::fs::create_dir_all(&root).unwrap();
        let started = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(
            started["directories"],
            json!([""]),
            "watched once it exists"
        );
        std::fs::write(root.join("new.rs"), "x").unwrap();
        let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
        assert_eq!(changed["directories"], json!([""]));
    }

    /// Lane P3-F slice 3: a read answers afresh for a reused clientRequestId (never replayed); a host
    /// without an asset service refuses asset URLs (saves and minting through the real host:
    /// tests/workspace_files.rs).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_file_frames_read_afresh_and_mint_asset_urls() {
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::write(root.join("a.txt"), "one").unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        let result =
            |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;
        write(&mut ws, json!({"type":"workspace_read_file","reqId":"r1","clientRequestId":"k1","cwd":cwd,"relativePath":"a.txt"})).await;
        let first = read_ws_until(&mut ws, result("r1")).await;
        assert_eq!(
            first["value"]["workspaceFile"]["contents"], "one",
            "{first}"
        );
        std::fs::write(root.join("a.txt"), "two").unwrap();
        write(&mut ws, json!({"type":"workspace_read_file","reqId":"r2","clientRequestId":"k1","cwd":cwd,"relativePath":"a.txt"})).await;
        let second = read_ws_until(&mut ws, result("r2")).await;
        assert_eq!(
            second["value"]["workspaceFile"]["contents"], "two",
            "{second}"
        );
        assert!(second["value"].get("deduped").is_none());
        write(&mut ws, json!({"type":"workspace_read_file","reqId":"r3","clientRequestId":"k3","cwd":cwd,"relativePath":"../x"})).await;
        let outside = read_ws_until(&mut ws, result("r3")).await;
        assert_eq!(
            outside["error"]["reason"], "workspace_path_outside_root",
            "{outside}"
        );
        // This test host has no asset service: refused, never replayed (the real host mints one,
        // tests/workspace_files.rs).
        write(&mut ws, json!({"type":"workspace_asset_url","reqId":"u1","clientRequestId":"k5","cwd":cwd,"relativePath":"a.txt"})).await;
        let asset = read_ws_until(&mut ws, result("u1")).await;
        assert_eq!(asset["error"]["reason"], "not_available", "{asset}");
        // The tree's git colours: a read, answered afresh for the same key (here: not a work tree, so
        // no entries, then one after git init). The key's reservation is the real host's
        // (tests/workspace_files.rs).
        write(
            &mut ws,
            json!({"type":"workspace_git_status","reqId":"g1","clientRequestId":"k6","cwd":cwd}),
        )
        .await;
        let plain = read_ws_until(&mut ws, result("g1")).await;
        assert_eq!(
            plain["value"]["workspaceGitStatus"],
            json!({"entries": [], "truncated": false}),
            "{plain}"
        );
        let init = goat2_host_testkit::git()
            .args(["init", "-q"])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(init.success());
        // Hermetic: the machine's global excludes must not hide a.txt (lane G 2026-11-30).
        std::fs::write(root.join(".git/no-global-excludes"), b"").unwrap();
        let config = goat2_host_testkit::git()
            .args(["config", "core.excludesFile"])
            .arg(root.join(".git/no-global-excludes"))
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(config.success());
        write(
            &mut ws,
            json!({"type":"workspace_git_status","reqId":"g2","clientRequestId":"k6","cwd":cwd}),
        )
        .await;
        let repo = read_ws_until(&mut ws, result("g2")).await;
        assert_eq!(
            repo["value"]["workspaceGitStatus"]["entries"],
            json!([{"path": "a.txt", "status": "untracked"}]),
            "{repo}"
        );
    }

    /// Lane P3-F: list a folder, watch it, hear a change, and drop the watch on unsubscribe.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_frames_list_watch_change_and_unwatch() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "x").unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        let (_dir, host, url) = setup_with(None).await;
        let files = host.files();
        let base = files.hub.watch_count();
        let mut ws = connect(&url).await;
        let result =
            |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;

        write(&mut ws, json!({"type":"workspace_list_entries","reqId":"l1","clientRequestId":"k1","cwd":cwd,"directoryPath":"src"})).await;
        let listed = read_ws_until(&mut ws, result("l1")).await;
        assert_eq!(listed["ok"], true, "{listed}");
        assert_eq!(
            listed["value"]["workspaceListing"]["entries"],
            json!([{"path":"src/a.rs","kind":"file"}])
        );
        write(&mut ws, json!({"type":"workspace_list_entries","reqId":"l2","clientRequestId":"k2","cwd":cwd,"directoryPath":"../.."})).await;
        let refused = read_ws_until(&mut ws, result("l2")).await;
        assert_eq!(
            refused["error"]["reason"], "directory_list_failed",
            "{refused}"
        );

        write(&mut ws, json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":["","src","nope"]})).await;
        let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(watching["directories"], json!(["", "src"]));
        assert_eq!(watching["failed"], json!(["nope"]));
        assert_eq!(files.hub.watch_count(), base + 2);
        std::fs::write(root.join("src/b.rs"), "x").unwrap();
        let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
        assert_eq!(changed["directories"], json!(["src"]), "{changed}");
        // Closing a folder: the same subId with a smaller set.
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":[""]}),
        )
        .await;
        let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(watching["directories"], json!([]));
        assert_eq!(files.hub.watch_count(), base + 1);
        write(&mut ws, json!({"type":"unsubscribe","subId":"w1"})).await;
        for _ in 0..50 {
            if files.hub.watch_count() == base {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            files.hub.watch_count(),
            base,
            "unsubscribe drops every watch"
        );
        // A subId reused right after unsubscribe starts a new subscription.
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":["src"]}),
        )
        .await;
        let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(watching["directories"], json!(["src"]));
        write(&mut ws, json!({"type":"unsubscribe","subId":"w1"})).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn local_thread_guard_refuses_remote_terminal_before_start() {
        use crate::terminal::fake_core::FakeCore;
        let core = FakeCore::start(vec![]).await;
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            crate::terminal::TerminalConfig {
                data_dir: "/Users/test/.goat2-dev".into(),
                socket: core.socket.clone(),
                hc_program: None,
                history_lines: 5_000,
                history_bytes: 1 << 20,
            },
        ));
        let (_dir, _host, url) = setup_with(Some(terminals)).await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"terminal_open","reqId":"remote","clientRequestId":"remote","threadId":"other-machine","cwd":"/tmp","cols":80,"rows":24})).await;
        let refused = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == "remote"
        })
        .await;
        assert_eq!(refused["error"]["reason"], "thread_not_found");
        assert!(core.run_envs().is_empty());
        write(&mut ws, json!({"type":"terminal_open","reqId":"local","clientRequestId":"local","threadId":"t","cwd":"/tmp","cols":80,"rows":24})).await;
        let opened = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == "local"
        })
        .await;
        assert_eq!(opened["ok"], true, "{opened}");
        assert_eq!(core.run_envs().len(), 1);
    }

    #[tokio::test]
    async fn local_thread_guard_refuses_workspace_reads_before_touching_files() {
        let work = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("a.txt"), b"private").unwrap();
        let (_dir, _host, url) = setup_with(None).await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"workspace_read_file", "reqId":"r", "clientRequestId":"k",
            "cwd":work.path().to_str().unwrap(), "relativePath":"a.txt", "threadId":"unknown-thread"})).await;
        let result = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == "r"
        })
        .await;
        assert_eq!(result["error"]["reason"], "thread_not_found");
        assert!(result.get("value").is_none());
        assert_eq!(
            std::fs::read(work.path().join("a.txt")).unwrap(),
            b"private"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_frames_open_stream_type_list_and_close_and_refuse_foreign_terminals() {
        use crate::terminal::fake_core::{FakeCore, record};
        let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            crate::terminal::TerminalConfig {
                data_dir: "/Users/test/.goat2-dev".into(),
                socket: core.socket.clone(),
                hc_program: None,
                history_lines: 5_000,
                history_bytes: 1 << 20,
            },
        ));
        let (_dir, _host, url) = setup_with(Some(terminals)).await;
        let mut ws = connect(&url).await;
        let result =
            |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;

        write(&mut ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
        let opened = read_until(&mut ws, result("o1")).await;
        assert_eq!(opened["ok"], true, "{opened}");
        let terminal = opened["value"]["terminal"].clone();
        assert_eq!(
            terminal["cwd"], "/tmp",
            "the thread's folder is the default"
        );
        assert_eq!(terminal["threadId"], "t");
        let id = terminal["terminalId"].as_str().unwrap().to_string();

        write(
            &mut ws,
            json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
        )
        .await;
        let mut shown = String::new();
        while !shown.contains("PAINT") {
            let out = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
            assert!(out["cursor"]["epoch"].is_u64());
            shown.push_str(out["data"].as_str().unwrap());
        }
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
        )
        .await;
        let echo = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
        assert_eq!(echo["data"], "echo:ls\r");

        write(
            &mut ws,
            json!({"type":"terminal_list","reqId":"l1","clientRequestId":"k2","threadId":"t"}),
        )
        .await;
        let listed = read_until(&mut ws, result("l1")).await;
        assert_eq!(
            listed["value"]["terminals"].as_array().unwrap().len(),
            1,
            "{listed}"
        );

        // A person's own terminal: refused, and input to it is an error frame.
        write(
            &mut ws,
            json!({"type":"terminal_close","reqId":"c0","clientRequestId":"k3","terminalId":"t1"}),
        )
        .await;
        let refused = read_until(&mut ws, result("c0")).await;
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["error"]["reason"], "not_allowed");
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":"t1","data":"rm -rf /\r"}),
        )
        .await;
        let err = read_until(&mut ws, |f| f["type"] == "error").await;
        assert_eq!(err["code"], "terminal_error");

        // terminal_clear: refused for a person's own terminal, accepted for GOAT's with a reset view.
        write(
            &mut ws,
            json!({"type":"terminal_clear","reqId":"x0","clientRequestId":"k5","terminalId":"t1"}),
        )
        .await;
        let refused = read_until(&mut ws, result("x0")).await;
        assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
        write(
            &mut ws,
            json!({"type":"terminal_clear","reqId":"x1","clientRequestId":"k6","terminalId":id}),
        )
        .await;
        // The view's reset and the answer come in either order.
        let (mut accepted, mut reset) = (false, false);
        while !(accepted && reset) {
            let f = read_until(&mut ws, |f| {
                result("x1")(f) || f["type"] == "terminal_output"
            })
            .await;
            accepted |= f["value"]["accepted"] == true;
            reset |= f["reset"] == true && f["data"] == "";
        }

        write(
            &mut ws,
            json!({"type":"terminal_close","reqId":"c1","clientRequestId":"k4","terminalId":id}),
        )
        .await;
        let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(exited["reason"], "killed");
        assert_eq!(exited["subId"], "s1");
        assert!(
            core.log().iter().all(|l| l.split(' ').nth(1) != Some("t1")),
            "{:?}",
            core.log()
        );

        // terminal_restart: v1's grid bounds, then the same terminal under a new id.
        write(&mut ws, json!({"type":"terminal_open","reqId":"o2","clientRequestId":"k7","threadId":"t","cols":80,"rows":24})).await;
        let id = read_until(&mut ws, result("o2")).await["value"]["terminal"]["terminalId"].clone();
        write(&mut ws, json!({"type":"terminal_restart","reqId":"r0","clientRequestId":"k8","terminalId":id,"cols":0,"rows":24})).await;
        assert_eq!(
            read_until(&mut ws, result("r0")).await["error"]["reason"],
            "invalid_request"
        );
        write(&mut ws, json!({"type":"terminal_restart","reqId":"r1","clientRequestId":"k9","terminalId":id,"cols":100,"rows":30})).await;
        let restarted = read_until(&mut ws, result("r1")).await;
        let terminal = &restarted["value"]["terminal"];
        assert_ne!(terminal["terminalId"], id, "{restarted}");
        assert_eq!(
            (terminal["cwd"].clone(), terminal["cols"].clone()),
            (json!("/tmp"), json!(100))
        );
    }

    async fn open_and_watch(ws: &mut Socket) -> String {
        write(ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
        let opened = read_until(ws, |f| f["type"] == "command_result" && f["reqId"] == "o1").await;
        let id = opened["value"]["terminal"]["terminalId"]
            .as_str()
            .unwrap()
            .to_string();
        write(
            ws,
            json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
        )
        .await;
        let mut shown = String::new();
        while !shown.contains("PAINT") {
            shown.push_str(
                read_until(ws, |f| f["type"] == "terminal_output").await["data"]
                    .as_str()
                    .unwrap(),
            );
        }
        id
    }

    #[cfg(unix)]
    async fn terminal_setup() -> (
        crate::terminal::fake_core::FakeCore,
        tempfile::TempDir,
        String,
    ) {
        let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            crate::terminal::TerminalConfig {
                data_dir: "/Users/test/.goat2-dev".into(),
                socket: core.socket.clone(),
                hc_program: None,
                history_lines: 5_000,
                history_bytes: 1 << 20,
            },
        ));
        let (dir, _host, url) = setup_with(Some(terminals)).await;
        (core, dir, url)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_terminal_that_loses_goats_labels_ends_its_stream_with_not_owned() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.relabel(&id, json!({}));
        let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(exited["reason"], "not_owned");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_split_inside_a_character_arrives_whole() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.emit(&id, &[0xEA, 0xB0]);
        core.emit(&id, &[0x80, b'!']);
        let mut shown = String::new();
        while !shown.contains('!') {
            shown.push_str(
                read_until(&mut ws, |f| f["type"] == "terminal_output").await["data"]
                    .as_str()
                    .unwrap(),
            );
        }
        assert_eq!(shown, "가!");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_kept_terminal_reports_its_loss_once_then_follows_the_new_shell() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.refuse_attach(true);
        core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
        let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(exited["reason"], "signaled");
        // Several restart waits pass with nothing sent (the test build waits 300 ms each).
        let quiet = tokio::time::timeout(
            Duration::from_millis(1_200),
            read_until(&mut ws, |f| f["type"] != "ping"),
        )
        .await;
        assert!(
            quiet.is_err(),
            "nothing while the new shell starts: {quiet:?}"
        );
        core.refuse_attach(false);
        core.event("restarted", &id);
        let fresh = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
        assert_eq!(fresh["reset"], true, "{fresh}");
        assert!(fresh["data"].as_str().unwrap().contains("PAINT"));
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":id,"data":"pwd\r"}),
        )
        .await;
        let echo = read_until(&mut ws, |f| {
            f["type"] == "terminal_output" && f["data"] != ""
        })
        .await;
        assert_eq!(echo["data"], "echo:pwd\r");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_kept_terminal_the_core_gives_up_on_reports_its_final_reason() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.refuse_attach(true);
        core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
        assert_eq!(
            read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
            "signaled"
        );
        core.finish(&id, "exited", Some(0));
        let last = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(
            (last["reason"].clone(), last["exitCode"].clone()),
            (json!("exited"), json!(0))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn subscribe_with_a_zero_size_is_refused() {
        let (_core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_terminal","subId":"s9","terminalId":"t1","cols":0,"rows":24}),
        )
        .await;
        let err = read_until(&mut ws, |f| f["type"] == "error").await;
        assert_eq!(err["subId"], "s9");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn out_of_bounds_input_and_resize_are_refused_naming_only_the_terminal() {
        let (_core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        let secret = "hunter2-".repeat(8193); // 65,544 units, over v1's 65,536
        for (frame, problem) in [
            (
                json!({"type":"terminal_input","terminalId":id,"data":""}),
                "empty",
            ),
            (
                json!({"type":"terminal_input","terminalId":id,"data":secret}),
                "65536",
            ),
            (
                json!({"type":"terminal_resize","terminalId":id,"cols":1001,"rows":24}),
                "at most",
            ),
            (
                json!({"type":"terminal_resize","terminalId":id,"cols":80,"rows":501}),
                "at most",
            ),
            (
                json!({"type":"terminal_resize","terminalId":id,"cols":0,"rows":24}),
                "at least",
            ),
        ] {
            write(&mut ws, frame).await;
            let err = read_until(&mut ws, |f| f["type"] == "error").await;
            let message = err["message"].as_str().unwrap();
            assert!(message.starts_with(&format!("{id}: ")), "{message}");
            assert!(message.contains(problem), "{message}");
            assert!(!message.contains("hunter2"), "{message}");
            assert!(err.get("subId").is_none());
        }
        // Nothing refused reached the shell, and input still works afterwards.
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":id,"data":"pwd\r"}),
        )
        .await;
        let echo = read_until(&mut ws, |f| {
            f["type"] == "terminal_output" && f["data"] != ""
        })
        .await;
        assert_eq!(echo["data"], "echo:pwd\r");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_message_over_the_size_cap_closes_the_connection() {
        let (_core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let big = "x".repeat(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES + 1);
        let _ = ws.send(ClientMessage::Text(big.into())).await;
        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match ws.next().await {
                    None | Some(Err(_)) | Some(Ok(ClientMessage::Close(_))) => return,
                    Some(Ok(_)) => {}
                }
            }
        })
        .await;
        assert!(
            closed.is_ok(),
            "connection stayed open after an oversized message"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_takeover_while_the_shell_restarts_ends_with_not_owned_at_once() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.refuse_attach(true);
        core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
        assert_eq!(
            read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
            "signaled"
        );
        core.relabel(&id, json!({}));
        let last = tokio::time::timeout(
            Duration::from_millis(150),
            read_until(&mut ws, |f| {
                f["type"] == "terminal_exited" || f["type"] == "error"
            }),
        )
        .await
        .expect("before the next restart check (300 ms in tests)");
        assert_eq!(
            (last["type"].clone(), last["reason"].clone()),
            (json!("terminal_exited"), json!("not_owned"))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_core_finishing_a_restarting_terminal_reports_the_final_reason_at_once() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.refuse_attach(true);
        core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
        assert_eq!(
            read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
            "signaled"
        );
        core.finish(&id, "killed", None);
        core.event_with(
            "finished",
            &id,
            json!({"reason": "killed", "exit_code": null, "signal": null, "finished_ms": 1}),
        );
        let last = tokio::time::timeout(
            Duration::from_millis(150),
            read_until(&mut ws, |f| f["type"] == "terminal_exited"),
        )
        .await
        .expect("before the next restart check (300 ms in tests)");
        assert_eq!(last["reason"], "killed");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_repeated_terminal_open_says_deduped() {
        let (_core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        for (req, deduped) in [("o1", serde_json::Value::Null), ("o2", json!(true))] {
            write(&mut ws, json!({"type":"terminal_open","reqId":req,"clientRequestId":"same","threadId":"t","cols":80,"rows":24})).await;
            let reply = read_until(&mut ws, |f| {
                f["type"] == "command_result" && f["reqId"] == req
            })
            .await;
            assert_eq!(reply["value"]["deduped"], deduped, "{reply}");
        }
    }

    async fn setup_with_options(options: WsOptions) -> (tempfile::TempDir, Arc<Fake>, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        setup_on(dir, store, options).await
    }

    /// [setup_with_options] over a store the caller opened in `dir`.
    async fn setup_on(
        dir: tempfile::TempDir,
        store: Arc<LaneAStore>,
        options: WsOptions,
    ) -> (tempfile::TempDir, Arc<Fake>, String) {
        setup_served(dir, store, options, None).await
    }

    /// [setup] with every connection's socket writer under a test's [WriterPause].
    async fn setup_paused() -> (tempfile::TempDir, Arc<Fake>, String, Arc<WriterPause>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let pause = Arc::new(WriterPause::default());
        let (dir, host, url) =
            setup_served(dir, store, WsOptions::default(), Some(pause.clone())).await;
        (dir, host, url, pause)
    }

    async fn setup_served(
        dir: tempfile::TempDir,
        store: Arc<LaneAStore>,
        options: WsOptions,
        pause: Option<Arc<WriterPause>>,
    ) -> (tempfile::TempDir, Arc<Fake>, String) {
        store.create(&ThreadId::from("t"), created()).unwrap();
        let (cards, _) = broadcast::channel(256);
        let (lines, _) = broadcast::channel(256);
        let host = Arc::new(Fake {
            store,
            cards,
            bot_list: Default::default(),
            work_rows: Default::default(),
            serves_work: std::sync::atomic::AtomicBool::new(false),
            serves_stall_stop: std::sync::atomic::AtomicBool::new(false),
            test_host_status: Default::default(),
            lines,
            inject_line: std::sync::atomic::AtomicBool::new(false),
            stalled_ms: std::sync::atomic::AtomicU64::new(0),
            terminals: None,
            cursor: crate::cursor::CursorHub::new(),
            caught_up: std::sync::atomic::AtomicUsize::new(0),
            caught_up_signal: tokio::sync::Notify::new(),
            providers: tokio::sync::watch::channel(None).0,
            running: Default::default(),
            ended_streams: Default::default(),
            on_watch: Default::default(),
            remote: Default::default(),
            read_refreshed: Default::default(),
            overflow: Default::default(),
            inbox: tokio::sync::watch::channel(Ok(Arc::default())).0,
            serves_inbox: std::sync::atomic::AtomicBool::new(false),
            attention: Default::default(),
            attention_seq: tokio::sync::watch::channel(0).0,
            attention_served: std::sync::atomic::AtomicU64::new(0),
            serves_attention: std::sync::atomic::AtomicBool::new(false),
            attention_fails: std::sync::atomic::AtomicBool::new(false),
            attention_lost: Default::default(),
            attention_reads: Default::default(),
            answer_bytes: std::sync::atomic::AtomicUsize::new(0),
            store_override: std::sync::Mutex::new(None),
            search: Default::default(),
            fleet_snapshot: std::sync::Mutex::new(None),
            fleet_usage: std::sync::Mutex::new(None),
            host_status_tick: tokio::sync::watch::channel(0).0,
            lan_connections: std::sync::Mutex::new(None),
            lan_tick: tokio::sync::watch::channel(0).0,
            screen_relay: Arc::new(crate::screen::relay::TabRelay::with_credential(
                crate::screen::relay::new_credential(),
            )),
            browser_preview_frames: std::sync::Mutex::new(None),
        });
        tokio::spawn(host.cursor.clone().run());
        let listener = super::test_listener();
        let addr = listener.local_addr().unwrap();
        let router = router_paused(host.clone(), options, pause);
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (dir, host, format!("ws://{addr}/ws"))
    }

    /// Subscribes to thread "t" and reads up to the streaming snapshot ("hello").
    async fn subscribe_to_snapshot(ws: &mut Socket) {
        write(
            ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        loop {
            let v = read(ws).await;
            if v["type"] == "text_append" {
                assert_eq!(v["text"], "hello");
                return;
            }
        }
    }

    #[tokio::test]
    async fn text_deltas_are_coalesced_per_item_with_utf16_offsets() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        // 100 deltas of one emoji (2 UTF-16 units each), sent at once.
        for i in 0..100u64 {
            host.lines
                .send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::from("item"),
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    offset: 5 + 2 * i,
                    text: "😀".into(),
                })
                .unwrap();
        }
        let (mut text, mut frames, mut next) = (String::new(), 0, 5u64);
        while text.chars().count() < 100 {
            let v = read(&mut ws).await;
            assert_eq!(v["type"], "text_append");
            assert_eq!(v["offset"], next, "offsets continue in UTF-16 units");
            let chunk = v["text"].as_str().unwrap();
            next += chunk.encode_utf16().count() as u64;
            text.push_str(chunk);
            frames += 1;
        }
        assert_eq!(text, "😀".repeat(100));
        assert!(frames <= 5, "{frames} frames for 100 deltas");
    }

    #[tokio::test]
    async fn widget_html_uses_adaptive_120ms_8kib_coalescing_and_256kib_cap() {
        assert_eq!(WIDGET_COALESCE_EVERY, Duration::from_millis(120));
        assert_eq!(WIDGET_COALESCE_BYTES, 8 * 1024);

        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;

        // 1. Small widget_html deltas coalesce into a single frame on the 120ms tick.
        let kind = goat2_contracts::ContentStreamKind::WidgetHtml;
        let parts = ["<div class=\"card\">", "<span>Hello</span>", "</div>"];
        let mut off = 0u64;
        for part in parts {
            host.lines
                .send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::from("widget-1"),
                    stream_kind: kind,
                    offset: off,
                    text: part.into(),
                })
                .unwrap();
            off += part.encode_utf16().count() as u64;
        }
        let frame = read(&mut ws).await;
        assert_eq!(frame["type"], "text_append");
        assert_eq!(frame["itemId"], "widget-1");
        assert_eq!(frame["streamKind"], "widget_html");
        assert_eq!(frame["offset"], 0);
        assert_eq!(
            frame["text"],
            "<div class=\"card\"><span>Hello</span></div>"
        );

        // 2. Exceeding 256 KiB caps the live widget buffer with the truncation marker
        // and drops subsequent deltas without desyncing offsets.
        let cap = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
        let chunk = "x".repeat(64 * 1024);
        let mut w_off = 0u64;
        for _ in 0..5 {
            host.lines
                .send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::from("widget-big"),
                    stream_kind: kind,
                    offset: w_off,
                    text: chunk.clone(),
                })
                .unwrap();
            w_off += chunk.encode_utf16().count() as u64;
        }
        let mut received = String::new();
        while !received.contains(WIDGET_TRUNCATED_MARKER) {
            let v = read(&mut ws).await;
            assert_eq!(v["type"], "text_append");
            assert_eq!(v["itemId"], "widget-big");
            assert_eq!(v["streamKind"], "widget_html");
            if v["replace"] == true {
                received.clear();
            }
            received.push_str(v["text"].as_str().unwrap());
        }
        assert!(
            received.len() <= cap,
            "capped widget stream {} must be <= {cap}",
            received.len()
        );
        assert!(received.ends_with(WIDGET_TRUNCATED_MARKER));

        // 3. Requesting resync_item returns a replace:true snapshot still capped at 256 KiB.
        write(
            &mut ws,
            json!({"type": "resync_item", "subId": "s", "itemId": "widget-big"}),
        )
        .await;
        let snap = read(&mut ws).await;
        assert_eq!(snap["type"], "text_append");
        assert_eq!(snap["itemId"], "widget-big");
        assert_eq!(snap["streamKind"], "widget_html");
        assert_eq!(snap["replace"], true);
        let snap_text = snap["text"].as_str().unwrap();
        assert!(snap_text.len() <= cap);
        assert!(snap_text.ends_with(WIDGET_TRUNCATED_MARKER));
    }

    #[tokio::test]
    async fn widget_html_coalesces_fresh_burst_after_idle_gap() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;

        let kind = goat2_contracts::ContentStreamKind::WidgetHtml;
        for (item_id, body) in [
            ("widget-after-idle-1", "<p>Burst 1</p>"),
            ("widget-after-idle-2", "<p>Burst 2</p>"),
        ] {
            // Stay idle past one full 120ms coalescing interval before starting a fresh burst;
            // the first delta must re-arm the 120ms window instead of flushing on an expired tick.
            tokio::time::sleep(WIDGET_COALESCE_EVERY + Duration::from_millis(40)).await;
            let parts = ["<section>", body, "</section>"];
            let mut off = 0u64;
            for part in parts {
                host.lines
                    .send(ThreadLive::Text {
                        stream: 1,
                        item_id: ItemId::from(item_id),
                        stream_kind: kind,
                        offset: off,
                        text: part.into(),
                    })
                    .unwrap();
                off += part.encode_utf16().count() as u64;
            }
            let frame = read(&mut ws).await;
            assert_eq!(frame["type"], "text_append");
            assert_eq!(frame["itemId"], item_id);
            assert_eq!(frame["streamKind"], "widget_html");
            assert_eq!(frame["offset"], 0);
            assert_eq!(frame["text"], format!("<section>{body}</section>"));
        }
    }

    /// Item B (v1 CommandOutputHub.ts): the subscription snapshot is a replace append, and a
    /// subscriber more than COMMAND_OUTPUT_BEHIND_UTF16 behind on a command's output gets the
    /// command's tail (a replace from its base) instead of every append.
    #[tokio::test]
    async fn a_command_far_behind_gets_its_tail_as_a_replace() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        loop {
            let v = read(&mut ws).await;
            if v["type"] == "text_append" {
                assert_eq!(
                    (v["offset"].as_u64(), v["replace"].as_bool()),
                    (Some(0), Some(true))
                );
                break;
            }
        }
        let kind = goat2_contracts::ContentStreamKind::CommandOutput;
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("cmd"),
                stream_kind: kind,
                offset: 0,
                text: "start\n".into(),
            })
            .unwrap();
        let v = read(&mut ws).await;
        assert_eq!(
            (v["itemId"].as_str(), v["offset"].as_u64()),
            (Some("cmd"), Some(0))
        );
        assert_eq!(v.get("replace"), None, "an ordinary append");
        // One delta far larger than the far-behind threshold.
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("cmd"),
                stream_kind: kind,
                offset: 6,
                text: "y".repeat(100_000),
            })
            .unwrap();
        let tail = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
        let base = 100_006 - tail;
        let first = read(&mut ws).await;
        assert_eq!(first["replace"], true);
        assert_eq!(first["offset"].as_u64(), Some(base));
        let mut text = first["text"].as_str().unwrap().to_owned();
        let mut next = base + text.encode_utf16().count() as u64;
        while (text.len() as u64) < tail {
            let v = read(&mut ws).await;
            assert_eq!(v["type"], "text_append");
            assert_eq!(v.get("replace"), None);
            assert_eq!(v["offset"].as_u64(), Some(next));
            let chunk = v["text"].as_str().unwrap();
            next += chunk.encode_utf16().count() as u64;
            text.push_str(chunk);
        }
        assert_eq!(text, "y".repeat(tail as usize), "exactly the tail");
        // Appends continue from the whole stream's length.
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("cmd"),
                stream_kind: kind,
                offset: 100_006,
                text: "end".into(),
            })
            .unwrap();
        let v = read(&mut ws).await;
        assert_eq!(
            (v["offset"].as_u64(), v["text"].as_str()),
            (Some(100_006), Some("end"))
        );
        assert_eq!(v.get("replace"), None);
        // resync_item answers with the tail from its base (base > 0), sliced to the limit.
        write(
            &mut ws,
            json!({"type":"resync_item","subId":"s","itemId":"cmd"}),
        )
        .await;
        let resync_base = 100_009 - tail;
        let first = read(&mut ws).await;
        assert_eq!(first["replace"], true);
        assert_eq!(first["offset"].as_u64(), Some(resync_base));
        let mut text = first["text"].as_str().unwrap().to_owned();
        while (text.encode_utf16().count() as u64) < tail {
            let v = read(&mut ws).await;
            assert_eq!(v.get("replace"), None);
            text.push_str(v["text"].as_str().unwrap());
        }
        assert!(text.ends_with("yend") && text.encode_utf16().count() as u64 == tail);
        // A repeated old delta whose overlap with the kept tail differs is a divergence: the
        // subscription resumes, which resends the host's snapshot as replace appends (this
        // fake's snapshot holds only "item").
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("cmd"),
                stream_kind: kind,
                // Starts below the subscription's kept tail (cut at the large delta, base
                // 100_006 - tail) and overlaps it by two units.
                offset: 100_006 - tail - 2,
                text: "zzzz".into(),
            })
            .unwrap();
        let resumed = loop {
            let v = read(&mut ws).await;
            if v["type"] == "text_append" {
                break v;
            }
        };
        assert_eq!(resumed["replace"], true, "{resumed}");
    }

    #[tokio::test]
    async fn a_client_that_stops_reading_resumes_instead_of_an_unbounded_queue() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        })
        .await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        // The client stops reading while about 8 MB of text streams.
        let chunk = "y".repeat(4096);
        for i in 0..2000u64 {
            host.lines
                .send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::from("item"),
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    offset: 5 + i * 4096,
                    text: chunk.clone(),
                })
                .unwrap();
            if i % 16 == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        // Reading again: the subscription resumes from the client's last line instead of
        // delivering everything queued, and without a thread_reset (PRD perf.md #14 invariant 6).
        let mut bytes = 0usize;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let raw = msg.to_text().unwrap();
            bytes += raw.len();
            let v: Value = serde_json::from_str(raw).unwrap();
            assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
            if v["type"] == "thread_caught_up" {
                break;
            }
        }
        assert!(
            bytes < 2 * 1024 * 1024,
            "{bytes} bytes delivered for 8 MB of deltas"
        );
        // The connection itself still answers.
        write(
            &mut ws,
            json!({"type":"read_page","reqId":"p","threadId":"t","before":2,"limit":1}),
        )
        .await;
        loop {
            let v = read(&mut ws).await;
            if v["reqId"] == "p" {
                break;
            }
        }
    }

    #[tokio::test]
    async fn a_replay_larger_than_the_cap_still_catches_up() {
        // A thread whose replay alone is over the queue cap: the reset's replay goes out whole
        // instead of dropping its own frames and resetting forever.
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 4 * 1024,
            ..WsOptions::default()
        })
        .await;
        let id = ThreadId::from("t");
        for _ in 0..400 {
            host.store
                .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
                .unwrap();
        }
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        let (mut resets, mut events) = (0, 0);
        // Bounded: on the old behaviour this loops on resets and never catches up.
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let v = read(&mut ws).await;
                match v["type"].as_str() {
                    Some("thread_reset") => resets += 1,
                    Some("thread_event") => events += 1,
                    Some("thread_caught_up") => break,
                    _ => {}
                }
            }
        })
        .await
        .expect("caught up");
        assert_eq!(resets, 0);
        assert!(events >= 400, "{events} lines replayed");
    }

    #[tokio::test]
    async fn live_frames_after_a_replay_larger_than_the_cap_do_not_reset_it() {
        // The replay is far over the cap and the thread keeps streaming: the first live frames
        // after it must not count the unread replay against the cap (review: 47 resets in 5 s).
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 32 * 1024,
            ..WsOptions::default()
        })
        .await;
        let id = ThreadId::from("t");
        for _ in 0..1000 {
            host.store
                .append(
                    &id,
                    vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                        title: Some("t".repeat(150)),
                        ..Default::default()
                    }))],
                )
                .unwrap();
        }
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        let producer = {
            let host = host.clone();
            tokio::spawn(async move {
                for i in 0..600u64 {
                    // A new item each time (offset 0): the fake host's snapshot never holds it.
                    let _ = host.lines.send(ThreadLive::Text {
                        stream: 1,
                        item_id: ItemId::new(format!("live{i}")),
                        stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                        offset: 0,
                        text: "z".into(),
                    });
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            })
        };
        let (mut resets, mut caught_up) = (0, 0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            let Ok(Some(Ok(msg))) =
                tokio::time::timeout(Duration::from_millis(500), ws.next()).await
            else {
                continue;
            };
            let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            match v["type"].as_str() {
                Some("thread_reset") => resets += 1,
                Some("thread_caught_up") => caught_up += 1,
                _ => {}
            }
        }
        producer.abort();
        assert_eq!((resets, caught_up), (0, 1));
    }

    /// Jun's Dev report ("The host did not send its provider list for the refresh."): the web
    /// port reads the refresh answer as "the refreshed list is here". The fake publishes the list
    /// and answers at once; on this single-threaded runtime the command task would send its answer
    /// before the subscription task runs, unless the answer waits for every providers subscription
    /// to send the current list first (each subscription's task is the only sender of its frames,
    /// so a list never arrives after a newer one: item 3 review r2 P1).
    #[tokio::test]
    async fn a_refresh_answer_comes_after_the_refreshed_list() {
        let (_dir, _host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_providers","subId":"p"})).await;
        for round in 0..3 {
            let req = format!("rf{round}");
            write(
                &mut ws,
                json!({"type":"refresh_providers","reqId":req,"clientRequestId":req}),
            )
            .await;
            let mut before = Vec::new();
            let answer = loop {
                let v = read(&mut ws).await;
                if v["type"] == "command_result" && v["reqId"] == req {
                    break v;
                }
                before.push(v);
            };
            assert_eq!(answer["ok"], true, "{answer}");
            assert!(
                before.iter().any(|f| f["type"] == "providers"
                    && f["subId"] == "p"
                    && f["providers"] == json!([])),
                "round {round}: no providers frame before the answer: {before:?}"
            );
        }
    }

    /// Review round 4 P1: deltas larger than a flush piece went out as bursts without any
    /// bound, so a client that stopped reading queued everything (41 MB at a 64 KB cap).
    #[tokio::test]
    async fn a_client_that_stops_reading_large_deltas_resumes_too() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        })
        .await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        let chunk = "y".repeat(20 * 1024);
        for i in 0..400u64 {
            host.lines
                .send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::from("item"),
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    offset: 5 + i * 20 * 1024,
                    text: chunk.clone(),
                })
                .unwrap();
            // Past the 25 ms coalescing window, so every flush is one large item.
            if i % 4 == 0 {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        }
        let mut bytes = 0usize;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let raw = msg.to_text().unwrap();
            bytes += raw.len();
            let v: Value = serde_json::from_str(raw).unwrap();
            assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
            if v["type"] == "thread_caught_up" {
                break;
            }
        }
        assert!(
            bytes < 2 * 1024 * 1024,
            "{bytes} bytes delivered for 8 MB of large deltas"
        );
    }

    fn test_bot(bot_id: &str, instructions: Option<String>) -> BotProfile {
        BotProfile {
            tools: None,
            bot_id: bot_id.into(),
            name: "bot".into(),
            purpose: "test".into(),
            face: goat2_contracts::BotFace {
                shape: "round".into(),
                color: "blue".into(),
                goat: false,
            },
            role: goat2_contracts::BotRole::Member,
            session_thread_id: "t".into(),
            default_model_selection: test_selection(),
            instructions,
            archived_at: None,
            exclude_shared_memory: false,
            capabilities: None,
            trust_origin: Default::default(),
            approved_fallbacks: Vec::new(),
        }
    }

    fn retitle(host: &Fake, id: &str, title: &str) -> goat2_contracts::ThreadCard {
        retitle_in(&host.store, id, title)
    }

    /// [retitle] on the store alone, for fixture threads.
    fn retitle_in(store: &LaneAStore, id: &str, title: &str) -> goat2_contracts::ThreadCard {
        store
            .append(
                &ThreadId::from(id),
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some(title.into()),
                    ..Default::default()
                }))],
            )
            .unwrap()
            .card
    }

    fn card_cursor(frame: &Value) -> CardCursor {
        assert_eq!(frame["type"], "cards_caught_up");
        serde_json::from_value(frame["cursor"].clone()).unwrap()
    }

    /// PRD perf.md #14 invariant 6: a cards client the queue cap cut off resumes from its cursor
    /// (the last cards_caught_up it was sent): no cards_reset, only the cards changed since that
    /// cursor, bot_removed for a bot it may still show, then a new cards_caught_up.
    #[tokio::test]
    async fn a_slow_cards_client_resumes_from_its_cursor_without_a_reset() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        })
        .await;
        for i in 0..5 {
            host.store
                .create(&ThreadId::new(format!("a{i}")), created())
                .unwrap();
        }
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        let cursor = card_cursor(&read_until(&mut ws, |v| v["type"] == "cards_caught_up").await);
        // The client stops reading while about 8 MB of bot changes go by (the fake host lists no
        // bots, so this bot is gone when the client is answered again).
        let big = "b".repeat(4096);
        for i in 0..2000u64 {
            let bot = test_bot("flood", Some(big.clone()));
            host.cards
                .send(CardUpdate::BotChanged(Arc::new(bot)))
                .unwrap();
            if i % 16 == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        // Two cards change while it is cut off.
        for id in ["t", "a1"] {
            let card = retitle(&host, id, "changed");
            host.cards
                .send(CardUpdate::Changed(Arc::new(card)))
                .unwrap();
        }
        let end = host.store.cards_after(None).cursor;
        let mut frames = Vec::new();
        let resumed = loop {
            let v = read(&mut ws).await;
            if v["type"] == "cards_caught_up" && card_cursor(&v).card_seq == end.card_seq {
                break card_cursor(&v);
            }
            frames.push(v);
        };
        assert_eq!(resumed.epoch, cursor.epoch);
        assert!(
            frames.iter().all(|v| v["type"] != "cards_reset"),
            "no cards_reset for an overflow"
        );
        let mut changed: Vec<(String, u64)> = frames
            .iter()
            .filter(|v| v["type"] == "card_changed")
            .map(|v| {
                let card: goat2_contracts::ThreadCard =
                    serde_json::from_value(v["card"].clone()).unwrap();
                (card.id.to_string(), card.card_seq)
            })
            .collect();
        changed.sort();
        changed.dedup_by(|a, b| a.0 == b.0);
        assert_eq!(
            changed
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["a1", "t"],
            "only the cards changed since the cursor; untouched cards stay out"
        );
        assert!(changed.iter().all(|(_, seq)| *seq > cursor.card_seq));
        assert!(
            frames
                .iter()
                .any(|v| v["type"] == "bot_removed" && v["botId"] == "flood"),
            "a bot the client may still show and the host no longer has is removed"
        );
    }

    /// A client cut off from the host reconnects with its cursor: only the cards changed since
    /// then, no cards_reset. Its cursor came from a cold subscribe right after a deletion, so
    /// the cursor must cover that deletion (the store keeps no tombstones and resets any cursor
    /// from before one).
    #[tokio::test]
    async fn a_cards_client_that_reconnects_with_its_cursor_gets_only_the_changes_since() {
        let (_dir, host, url) = setup().await;
        for i in 0..3 {
            host.store
                .create(&ThreadId::new(format!("a{i}")), created())
                .unwrap();
        }
        host.store
            .create(&ThreadId::from("gone"), created())
            .unwrap();
        host.store.delete(&ThreadId::from("gone")).unwrap();
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        let cursor = card_cursor(&read_until(&mut ws, |v| v["type"] == "cards_caught_up").await);
        drop(ws);
        let card = retitle(&host, "a1", "changed");
        let mut again = connect(&url).await;
        write(
            &mut again,
            json!({"type":"subscribe_cards","subId":"c2","after":cursor}),
        )
        .await;
        let changed = read(&mut again).await;
        assert_eq!(
            (changed["type"].as_str(), changed["card"]["id"].as_str()),
            (Some("card_changed"), Some("a1")),
            "{}",
            changed["type"]
        );
        let resumed = card_cursor(&read(&mut again).await);
        assert_eq!(resumed, host.store.cards_after(None).cursor);
        assert_eq!(resumed.card_seq, card.card_seq);
    }

    /// A read mark serves `unread` again at the same cardSeq: a cards client that was away then
    /// (another machine's card link, the phone) gets that card again when it resumes from its
    /// cursor, though no card moved past the cursor; a client whose cursor is past the mark does not.
    #[tokio::test]
    async fn a_cards_client_resuming_after_a_read_mark_gets_that_card_again() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        let cursor = card_cursor(&read_until(&mut ws, |v| v["type"] == "cards_caught_up").await);
        drop(ws);
        // The mark happens while the client is away; no card changes.
        let head = host.store.cards_after(None).cursor.card_seq;
        host.read_refreshed
            .lock()
            .unwrap()
            .push((ThreadId::from("t"), head));
        let mut again = connect(&url).await;
        write(
            &mut again,
            json!({"type":"subscribe_cards","subId":"c2","after":cursor}),
        )
        .await;
        let changed = read(&mut again).await;
        assert_eq!(
            (changed["type"].as_str(), changed["card"]["id"].as_str()),
            (Some("card_changed"), Some("t")),
            "{changed}"
        );
        assert_eq!(read(&mut again).await["type"], "cards_caught_up");
        // A mark made before this client's cursor is not sent again.
        host.read_refreshed.lock().unwrap().clear();
        host.read_refreshed
            .lock()
            .unwrap()
            .push((ThreadId::from("t"), head.saturating_sub(1)));
        let mut later = connect(&url).await;
        write(
            &mut later,
            json!({"type":"subscribe_cards","subId":"c3","after":cursor}),
        )
        .await;
        assert_eq!(read(&mut later).await["type"], "cards_caught_up");
    }

    /// PRD perf.md #14 invariant 6 for a thread stream: a client the queue cap cut off resumes
    /// from the last line it was sent. No thread_reset, every line exactly once and in order, then
    /// the streaming snapshot again and a hide for an agent cursor whose own hiding snapshot was
    /// dropped with the overflow (without a thread_reset the client keeps what it drew).
    #[tokio::test]
    async fn a_slow_thread_client_resumes_from_its_last_line_without_a_reset() {
        use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        })
        .await;
        let phases = host.cursor.phases();
        let target = ScreenTargetRef {
            thread_id: ThreadId::from("t"),
            id: "tab".into(),
            kind: ScreenTargetKind::Tab,
            environment_id: "env".into(),
            run_id: "run".into(),
            turn_id: "turn".into(),
            generation: 1,
        };
        let _call = phases.track(&target, 1.into());
        phases.pointed(
            &target,
            goat2_contracts::AgentCursorPoint { fx: 0.25, fy: 0.5 },
            false,
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        let drawn = read(&mut ws).await;
        assert_eq!(
            (drawn["type"].as_str(), drawn["snapshot"]["phase"].as_str()),
            (Some("agent_cursor"), Some("moving"))
        );
        let id = ThreadId::from("t");
        let start = host.store.last_seq(&id).unwrap();
        let append_line = || {
            let result = host
                .store
                .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
                .unwrap();
            let _ = host
                .lines
                .send(ThreadLive::Line(Arc::new(result.lines[0].clone())));
            result.lines[0].seq
        };
        // The client stops reading while about 8 MB of text and 48 lines go by. A new item each
        // time (offset 0): the fake host's snapshot never holds it, so no delta diverges from it.
        let chunk = "y".repeat(4096);
        for i in 0..2000u64 {
            let _ = host.lines.send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::new(format!("live{i}")),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 0,
                text: chunk.clone(),
            });
            if i % 41 == 40 {
                append_line();
            }
            if i % 16 == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        // The last line and the cursor's end come after the overflow and drop with it.
        let last_seq = append_line();
        phases.ended(&target, CursorHideReason::Ended);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (mut seqs, mut bytes) = (Vec::new(), 0usize);
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let raw = msg.to_text().unwrap();
            bytes += raw.len();
            let v: Value = serde_json::from_str(raw).unwrap();
            assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
            if v["type"] == "thread_event" {
                seqs.push(v["line"]["seq"].as_u64().unwrap());
            }
            if v["type"] == "thread_caught_up" && v["cursor"]["seq"] == last_seq {
                break;
            }
        }
        assert_eq!(
            seqs,
            ((start + 1)..=last_seq).collect::<Vec<_>>(),
            "every line once, in order: the replay starts after the last line sent"
        );
        assert!(bytes < 2 * 1024 * 1024, "{bytes} bytes delivered");
        // The rest of the resume's burst: the streaming item's snapshot, then the hide.
        let snapshot = read(&mut ws).await;
        assert_eq!(
            (snapshot["type"].as_str(), snapshot["offset"].as_u64()),
            (Some("text_append"), Some(0))
        );
        let hide = read(&mut ws).await;
        assert_eq!(hide["type"], "agent_cursor");
        assert_eq!(hide["snapshot"]["phase"], "hidden");
        assert_eq!(hide["snapshot"]["identity"]["targetId"], "tab");
        assert!(hide["snapshot"]["point"].is_null());
    }

    /// Final review of 2930037 P2: the live cursor arm forgot a drawn target before sending its
    /// hide, so a hide dropped over the cap (the subscription's first dropped frame) was never
    /// sent again: the resume's replay had no drawn target to hide and the relay had forgotten
    /// it, and the client kept a stale cursor. The queue is filled past the cap with frames that
    /// are never dropped (the connection's own error replies), so the hide is the frame that drops.
    #[tokio::test]
    async fn a_cursor_hide_dropped_over_the_cap_is_sent_again_on_resume() {
        use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 16 * 1024,
            ..WsOptions::default()
        })
        .await;
        let phases = host.cursor.phases();
        let target = ScreenTargetRef {
            thread_id: ThreadId::from("t"),
            id: "tab".into(),
            kind: ScreenTargetKind::Tab,
            environment_id: "env".into(),
            run_id: "run".into(),
            turn_id: "turn".into(),
            generation: 1,
        };
        let _call = phases.track(&target, 1.into());
        phases.pointed(
            &target,
            goat2_contracts::AgentCursorPoint { fx: 0.25, fy: 0.5 },
            false,
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut ws = connect_slow_reader(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        let drawn = read(&mut ws).await;
        assert_eq!(
            (drawn["type"].as_str(), drawn["snapshot"]["phase"].as_str()),
            (Some("agent_cursor"), Some("moving"))
        );
        // The client stops reading while 20,000 bad frames queue about 2 MB of error replies,
        // past the socket buffers and the 16 KB cap; the connection's own sender never drops.
        for _ in 0..20_000 {
            write(&mut ws, json!({"type":"no_such_frame"})).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        // The hide is the subscription's next frame: over the cap, it drops.
        phases.ended(&target, CursorHideReason::Ended);
        tokio::time::sleep(Duration::from_millis(200)).await;
        // Reading again: the error replies, then the resume's burst (thread_caught_up, the
        // streaming snapshot, the agent cursors), which must hide the tab.
        let mut resumed = false;
        loop {
            let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(10), ws.next()).await
            else {
                panic!("no hidden snapshot for the tab (resumed: {resumed})");
            };
            let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
            if v["type"] == "thread_caught_up" {
                resumed = true;
            }
            if v["type"] == "agent_cursor" {
                assert!(resumed, "the hide went out live: it was not dropped ({v})");
                if v["snapshot"]["phase"] == "hidden" {
                    assert_eq!(v["snapshot"]["identity"]["targetId"], "tab");
                    break;
                }
            }
        }
    }

    /// A running command item of thread "t" (the item_started fixture's shape).
    fn running_item(id: &str) -> Arc<TurnItem> {
        Arc::new(
            serde_json::from_value(json!({
                "completedAt": null, "id": id, "nativeItemRef": null, "ordinal": 1,
                "parentItemId": null, "providerThreadId": null, "providerTurnId": null,
                "runId": "run-1", "startedAt": "2026-11-29T10:00:00Z", "status": "running",
                "threadId": "t", "title": null, "updatedAt": "2026-11-29T10:00:00Z",
                "type": "command_execution", "input": format!("run {id}")
            }))
            .unwrap(),
        )
    }

    /// P3-R running tool rows across an overflow (PRD perf.md #14 invariant 6): the resume's burst
    /// sends item_started for each item still running when it is sent, where a fresh subscription
    /// gets them (after thread_caught_up and the streaming snapshot). An item that completed while
    /// the client was away is not started again; one that started meanwhile (its live
    /// item_started was the frame dropped over the cap) is. Its thread_caught_up carries the native
    /// agent history of the fold as of the resumed cursor (lane C C5-8): an agent finished before
    /// the subscription and one logged while the client was away.
    #[tokio::test]
    async fn running_items_are_sent_again_on_resume_but_not_completed_ones() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 16 * 1024,
            ..WsOptions::default()
        })
        .await;
        let id = ThreadId::from("t");
        let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
        let agent = |sub: &str| {
            ev(json!({"type": "item.completed", "runId": "r1", "item": {
                "id": format!("item-{sub}"), "threadId": "t", "runId": "r1",
                "providerThreadId": null, "providerTurnId": "turn-1", "nativeItemRef": null,
                "parentItemId": null, "ordinal": 1, "status": "completed", "title": null,
                "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
                "updatedAt": "2026-11-30T00:00:00Z", "type": "subagent", "subagentId": sub,
                "origin": "provider_native", "driver": "codex", "providerInstanceId": "codex",
                "childThreadId": null, "prompt": "p", "result": null,
            }, "engineLocator": {"turnId": "turn-1", "itemId": format!("item-{sub}")}}))
        };
        host.store
            .append(
                &id,
                vec![
                    ev(
                        json!({"type": "input.accepted", "inputId": "i1", "from": {"kind": "user"},
                        "mode": "followup", "text": "x", "attachments": [],
                        "clientRequestId": "cr-i1", "startsRun": false}),
                    ),
                    ev(
                        json!({"type": "run.started", "runId": "r1", "inputIds": ["i1"],
                        "generation": 1, "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
                    ),
                    agent("before"),
                ],
            )
            .unwrap();
        let (a, b, c) = (running_item("a"), running_item("b"), running_item("c"));
        *host.running.lock().unwrap() = vec![a.clone(), b.clone()];
        let mut ws = connect_slow_reader(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        for want in ["a", "b"] {
            let v = read(&mut ws).await;
            assert_eq!(
                (v["type"].as_str(), v["item"]["id"].as_str()),
                (Some("item_started"), Some(want)),
                "{v}"
            );
        }
        // The client stops reading while 20,000 bad frames queue about 2 MB of error replies,
        // past the socket buffers and the 16 KB cap; the connection's own sender never drops.
        for _ in 0..20_000 {
            write(&mut ws, json!({"type":"no_such_frame"})).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        // Meanwhile another native agent finishes (logged, its live line never sent), b completes
        // and c starts; c's live item_started is the subscription's next frame: over the cap, it
        // drops.
        let away = host.store.append(&id, vec![agent("away")]).unwrap();
        *host.running.lock().unwrap() = vec![a.clone(), c.clone()];
        host.lines.send(ThreadLive::ItemStarted(c.clone())).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let (mut caught_up, mut snapshot, mut started) = (None, false, Vec::new());
        loop {
            let wait = if started.len() < 2 { 10_000 } else { 500 };
            let Ok(Some(Ok(msg))) =
                tokio::time::timeout(Duration::from_millis(wait), ws.next()).await
            else {
                break;
            };
            let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            match v["type"].as_str() {
                Some("thread_reset") => panic!("an overflow resets nothing: {v}"),
                Some("thread_caught_up") => caught_up = Some(v),
                Some("text_append") if caught_up.is_some() && v["offset"] == 0 => snapshot = true,
                Some("item_started") => {
                    assert!(
                        caught_up.is_some() && snapshot,
                        "item_started before the resume's caught_up and snapshot (the live \
                         frame was not dropped?): {v}"
                    );
                    started.push(v["item"]["id"].as_str().unwrap().to_owned());
                }
                _ => {}
            }
        }
        let caught_up = caught_up.expect("no resume");
        assert_eq!(
            started,
            ["a", "c"],
            "the items running at the resume, once each"
        );
        assert_eq!(
            caught_up["cursor"]["seq"],
            away.lines.last().unwrap().seq,
            "{caught_up}"
        );
        let mut agents: Vec<&str> = caught_up["nativeAgents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["subagentId"].as_str().unwrap())
            .collect();
        agents.sort();
        assert_eq!(agents, ["away", "before"], "{caught_up}");
        assert_eq!(caught_up["nativeAgentsFrom"], 1, "{caught_up}");
    }

    /// Review round 4 P2: the burst allowance was per subscription but the queue is per
    /// connection, so one subscription's unread replay made the other's live frames drop and
    /// reset, and that reset's replay did the same back.
    #[tokio::test]
    async fn two_subscriptions_with_large_replays_do_not_reset_each_other() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 32 * 1024,
            ..WsOptions::default()
        })
        .await;
        let id = ThreadId::from("t");
        for _ in 0..1000 {
            host.store
                .append(
                    &id,
                    vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                        title: Some("t".repeat(150)),
                        ..Default::default()
                    }))],
                )
                .unwrap();
        }
        let mut ws = connect(&url).await;
        for sub in ["a", "b"] {
            write(
                &mut ws,
                json!({"type":"subscribe_thread","subId":sub,"threadId":"t"}),
            )
            .await;
        }
        let producer = {
            let host = host.clone();
            tokio::spawn(async move {
                for i in 0..600u64 {
                    let _ = host.lines.send(ThreadLive::Text {
                        stream: 1,
                        item_id: ItemId::new(format!("live{i}")),
                        stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                        offset: 0,
                        text: "z".into(),
                    });
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            })
        };
        let (mut resets, mut caught_up) = (0, 0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            let Ok(Some(Ok(msg))) =
                tokio::time::timeout(Duration::from_millis(500), ws.next()).await
            else {
                continue;
            };
            let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            match v["type"].as_str() {
                Some("thread_reset") => resets += 1,
                Some("thread_caught_up") => caught_up += 1,
                _ => {}
            }
        }
        producer.abort();
        assert_eq!((resets, caught_up), (0, 2));
    }

    #[test]
    fn pieces_cut_at_char_boundaries() {
        let text = "ab😀cd😀".repeat(3);
        let parts = pieces(&text, 5);
        assert_eq!(parts.concat(), text);
        assert!(parts.iter().all(|p| p.len() <= 5));
        assert_eq!(pieces("😀", 2), vec!["😀"]);
        assert!(pieces("", 4).is_empty());
    }

    #[tokio::test]
    async fn a_live_delta_larger_than_the_cap_arrives_in_pieces_without_a_reset() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 32 * 1024,
            ..WsOptions::default()
        })
        .await;
        let mut ws = connect(&url).await;
        subscribe_to_snapshot(&mut ws).await;
        let big = "é".repeat(50 * 1024);
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("big"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 0,
                text: big.clone(),
            })
            .unwrap();
        let (mut got, mut frames, mut next) = (String::new(), 0, 0u64);
        while got.len() < big.len() {
            let v = read(&mut ws).await;
            assert_ne!(v["type"], "thread_reset", "no reset");
            if v["type"] != "text_append" || v["itemId"] != "big" {
                continue;
            }
            assert_eq!(v["offset"], next);
            let chunk = v["text"].as_str().unwrap();
            next += chunk.encode_utf16().count() as u64;
            got.push_str(chunk);
            frames += 1;
        }
        assert_eq!(got, big);
        assert!(frames > 1, "sent in pieces");
    }

    // v1 Manager.ts:2699-2707: a write to an exited session returns quietly; an unknown one fails, and so does
    // one to a session a person closed (v1 closeSession deletes it, Manager.ts:1912; S13 follow-up 1: the host
    // removes a closed terminal from the core).
    #[cfg(unix)]
    #[tokio::test]
    async fn typing_into_an_ended_terminal_is_ignored_but_an_unknown_terminal_is_refused() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.finish(&id, "exited", Some(0));
        core.close_streams(&id, json!({"reason": "exited", "exit_code": 0}));
        let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(exited["reason"], "exited");
        for frame in [
            json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
            json!({"type":"terminal_resize","terminalId":id,"cols":100,"rows":30}),
            // One queue serves the connection in order: this refusal comes after the two above.
            json!({"type":"terminal_input","terminalId":"t999","data":"x"}),
        ] {
            write(&mut ws, frame).await;
        }
        let err = read_until(&mut ws, |f| f["type"] == "error").await;
        assert_eq!(err["code"], "terminal_error");
        assert_eq!(err["message"], "t999: terminal t999 is not attached");

        write(
            &mut ws,
            json!({"type":"terminal_close","reqId":"c1","clientRequestId":"k4","terminalId":id}),
        )
        .await;
        let closed = read_until(&mut ws, |f| f["reqId"] == "c1").await;
        assert_eq!(closed["ok"], true, "{closed}");
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
        )
        .await;
        let err = read_until(&mut ws, |f| f["type"] == "error").await;
        assert_eq!(
            err["message"],
            format!("{id}: terminal {id} is not attached")
        );
        assert!(
            !core
                .log()
                .iter()
                .any(|l| l.starts_with(&format!("input {id} ls"))),
            "{:?}",
            core.log()
        );
    }

    // v1 Manager.ts:1401-1413 (assertValidCwd, run first by every open, :2162) and its messages
    // (contracts terminal.ts:415-417, 426-428).
    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_open_refuses_a_missing_folder_or_a_file_with_v1s_message() {
        let (core, dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let missing = dir.path().join("gone").display().to_string();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        let file = file.display().to_string();
        for (req, cwd, message) in [
            (
                "o1",
                &missing,
                format!(
                    "Terminal folder does not exist: {missing}. Restore the folder at this path before retrying."
                ),
            ),
            (
                "o2",
                &file,
                format!("Terminal cwd is not a directory: {file}"),
            ),
        ] {
            write(&mut ws, json!({"type":"terminal_open","reqId":req,"clientRequestId":req,"threadId":"t","cwd":cwd,"cols":80,"rows":24})).await;
            let reply = read_until(&mut ws, |f| {
                f["type"] == "command_result" && f["reqId"] == req
            })
            .await;
            assert_eq!(reply["ok"], false, "{reply}");
            assert_eq!(reply["error"]["reason"], "invalid_request", "{reply}");
            assert_eq!(reply["error"]["message"], message, "{reply}");
        }
        assert!(
            !core.log().iter().any(|l| l.starts_with("run")),
            "{:?}",
            core.log()
        );
        let folder = dir.path().display().to_string();
        write(&mut ws, json!({"type":"terminal_open","reqId":"o3","clientRequestId":"o3","threadId":"t","cwd":folder,"cols":80,"rows":24})).await;
        let opened = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == "o3"
        })
        .await;
        assert_eq!(opened["value"]["terminal"]["cwd"], folder, "{opened}");
    }

    // v1 projectScriptRuntimeEnv (packages/shared/src/projectScripts.ts:96-108, legacy names
    // legacyT3Names.ts) on every drawer terminal (useThreadTerminalActions.ts:110): the host derives
    // it from the thread's workspace, so a terminal_open carries no environment.
    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_open_sets_v1s_project_env_from_the_threads_workspace() {
        let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            crate::terminal::TerminalConfig {
                data_dir: "/Users/test/.goat2-dev".into(),
                socket: core.socket.clone(),
                hc_program: None,
                history_lines: 5_000,
                history_bytes: 1 << 20,
            },
        ));
        let (dir, host, url) = setup_with(Some(terminals)).await;
        let root = dir.path().display().to_string();
        let worktree = dir.path().join("wt");
        std::fs::create_dir(&worktree).unwrap();
        let worktree = worktree.display().to_string();
        for (id, mode, worktree_path) in [
            (
                "w",
                goat2_contracts::ThreadEnvMode::Worktree,
                Some(worktree.clone()),
            ),
            ("l", goat2_contracts::ThreadEnvMode::Local, None),
        ] {
            let mut thread = created();
            thread.engine.cwd = worktree_path.clone().unwrap_or_else(|| root.clone());
            thread.workspace = Some(goat2_contracts::ThreadWorkspace {
                mode,
                root: root.clone(),
                worktree_path,
                branch: None,
                base_ref: None,
                managed: false,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            });
            host.store.create(&ThreadId::from(id), thread).unwrap();
        }
        let mut ws = connect(&url).await;
        let mut ids = Vec::new();
        for thread in ["w", "l", "t"] {
            write(&mut ws, json!({"type":"terminal_open","reqId":thread,"clientRequestId":thread,"threadId":thread,"cols":80,"rows":24})).await;
            let opened = read_until(&mut ws, |f| {
                f["type"] == "command_result" && f["reqId"] == thread
            })
            .await;
            assert_eq!(opened["ok"], true, "{opened}");
            ids.push(opened["value"]["terminal"]["terminalId"].clone());
        }
        // terminal_restart runs the terminal again with its thread's environment, as terminal_open.
        write(&mut ws, json!({"type":"terminal_restart","reqId":"r","clientRequestId":"r","terminalId":ids[0],"cols":80,"rows":24})).await;
        let restarted = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == "r"
        })
        .await;
        assert_eq!(restarted["ok"], true, "{restarted}");
        let home = std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from);
        let default_wt_dir = std::path::Path::new("/Users/test/.goat2-dev").join("worktrees");
        let worktree_scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
            home.as_deref(),
            &default_wt_dir,
            std::path::Path::new(&worktree),
        )
        .unwrap()
        .to_string_lossy()
        .into_owned();
        let root_scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
            home.as_deref(),
            &default_wt_dir,
            std::path::Path::new(&root),
        )
        .unwrap()
        .to_string_lossy()
        .into_owned();
        let worktree_env = json!({
            "GOAT_PROJECT_ROOT": root,
            "GOAT_SCRATCH": worktree_scratch,
            "GOAT_WORKTREE_PATH": worktree,
            "T3CODE_PROJECT_ROOT": root,
            "T3CODE_WORKTREE_PATH": worktree,
        });
        assert_eq!(
            core.run_envs(),
            vec![
                worktree_env.clone(),
                json!({
                    "GOAT_PROJECT_ROOT": root,
                    "GOAT_SCRATCH": root_scratch,
                    "T3CODE_PROJECT_ROOT": root,
                }),
                json!({}),
                worktree_env,
            ],
            "worktree thread, local project thread, thread without a workspace, restarted worktree terminal"
        );
    }

    fn decision(id: &str, context: &str) -> goat2_contracts::DecisionItem {
        goat2_contracts::DecisionItem {
            machine: None,
            id: id.into(),
            source: goat2_contracts::DecisionSource::Decision,
            kind: Some(goat2_contracts::RequestKind::Decision),
            bot_id: None,
            counted: true,
            dock: None,
            from: goat2_contracts::DecisionFrom::default(),
            title: format!("{id}?"),
            context: context.into(),
            options: Vec::new(),
            recommended: None,
            expires_at: None,
            status: goat2_contracts::DecisionStatus::Open,
            answer: None,
            answered_by: None,
            answered_by_label: None,
            created_at: "2026-11-30T00:00:00Z".into(),
            updated_at: "2026-11-30T00:00:00Z".into(),
            human_required: false,
            routed_to: Some(goat2_contracts::DecisionRoute::Person),
            escalation: None,
            pending: None,
            truncated: false,
        }
    }

    fn inbox_ids(frame: &Value) -> Vec<String> {
        frame["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Frames until the answer to a stop_thread sent now, after giving the inbox task time to
    /// send anything it would: the inbox frames among them.
    async fn inbox_frames_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
        tokio::time::sleep(Duration::from_millis(100)).await;
        write(
            ws,
            json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
        )
        .await;
        let mut inbox = Vec::new();
        loop {
            let v = read(ws).await;
            if v["type"] == "command_result" && v["reqId"] == req {
                return inbox;
            }
            if v["type"] == "inbox" {
                inbox.push(v);
            }
        }
    }

    /// subscribe_inbox (docs/structure/71 I-1): the current list at once, one frame per published
    /// change, nothing for a list equal to the one sent, one subscription per subId (a repeat
    /// replaces it) and nothing after unsubscribe.
    #[tokio::test]
    async fn inbox_sends_the_list_then_each_change_once_per_subscription() {
        let (_dir, host, url) = setup().await;
        host.serves_inbox
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
        let first = read(&mut ws).await;
        assert_eq!(
            (&first["type"], &first["subId"]),
            (&json!("inbox"), &json!("in"))
        );
        assert_eq!(inbox_ids(&first), ["d1"]);
        let parsed: HostFrame = serde_json::from_value(first.clone()).unwrap();
        assert!(
            matches!(parsed, HostFrame::Inbox { ref items, .. } if items.len() == 1),
            "{first}"
        );

        let _ = host.inbox.send_replace(Ok(Arc::new(
            vec![decision("d2", ""), decision("d1", "")].into(),
        )));
        let changed = read(&mut ws).await;
        assert_eq!(inbox_ids(&changed), ["d2", "d1"]);
        assert!(
            inbox_frames_before_a_command(&mut ws, "q1")
                .await
                .is_empty()
        );

        // An equal list (a new value with the same items) sends nothing.
        let _ = host.inbox.send_replace(Ok(Arc::new(
            vec![decision("d2", ""), decision("d1", "")].into(),
        )));
        assert!(
            inbox_frames_before_a_command(&mut ws, "q2")
                .await
                .is_empty(),
            "an unchanged list was sent again"
        );

        // A second subscribe_inbox with the same subId replaces the first: one current list,
        // then one frame per change.
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
        let again = read(&mut ws).await;
        assert_eq!(inbox_ids(&again), ["d2", "d1"]);
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d2", "")].into())));
        let frames = inbox_frames_before_a_command(&mut ws, "q3").await;
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(inbox_ids(&frames[0]), ["d2"]);

        write(&mut ws, json!({"type":"unsubscribe","subId":"in"})).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = host.inbox.send_replace(Ok(Arc::new(Vec::new().into())));
        assert!(
            inbox_frames_before_a_command(&mut ws, "q4")
                .await
                .is_empty(),
            "an inbox frame after unsubscribe"
        );
    }

    /// A host that serves no inbox (watch_inbox None) refuses subscribe_inbox with its subId, as
    /// before the feed; subscribe_attention stays refused (lane P2-E's slice 5).
    #[tokio::test]
    async fn inbox_without_a_feed_is_refused_with_its_sub_id() {
        let (_dir, _host, url) = setup().await;
        let mut ws = connect(&url).await;
        for (frame, sub) in [
            (json!({"type":"subscribe_inbox","subId":"in"}), "in"),
            (json!({"type":"subscribe_attention","subId":"att"}), "att"),
        ] {
            write(&mut ws, frame).await;
            let err = read(&mut ws).await;
            assert_eq!(err["type"], "error", "{err}");
            assert_eq!(err["code"], "not_available", "{err}");
            assert_eq!(err["subId"], sub, "{err}");
        }
    }

    /// A client that stops reading while the inbox changes 300 times gets the newest list once
    /// it reads again, never the backlog: each frame is a whole list, so the feed waits for the
    /// queue to drain and skips the lists published meanwhile.
    #[tokio::test]
    async fn a_slow_inbox_client_gets_the_latest_list_not_a_backlog() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        })
        .await;
        host.serves_inbox
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect_slow_reader(&url).await;
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
        assert!(inbox_ids(&read(&mut ws).await).is_empty());
        // About 16 KB per list, 4.8 MB in all while the client does not read.
        let pad = "x".repeat(16 * 1024);
        const VERSIONS: usize = 300;
        for v in 0..VERSIONS {
            let _ = host.inbox.send_replace(Ok(Arc::new(
                vec![decision(&format!("v{v:03}"), &pad)].into(),
            )));
            // Time for the subscription task to see each list: without its drain wait it would
            // queue every one.
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let last = format!("v{:03}", VERSIONS - 1);
        let mut seen = Vec::new();
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .expect("the newest list never arrived")
                .unwrap()
                .unwrap();
            let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if frame["type"] != "inbox" {
                continue;
            }
            let ids = inbox_ids(&frame);
            assert_eq!(ids.len(), 1, "{ids:?}");
            seen.push(ids[0].clone());
            if ids[0] == last {
                break;
            }
        }
        assert!(
            seen.windows(2).all(|w| w[0] < w[1]),
            "lists out of order: {seen:?}"
        );
        assert!(
            seen.len() < VERSIONS / 4,
            "{} of {VERSIONS} lists were queued for a client that did not read",
            seen.len()
        );
        assert!(inbox_frames_before_a_command(&mut ws, "q").await.is_empty());
    }

    /// Lane E decision (until lane C's chunked inbox contract): a list whose frame is larger than
    /// a WebSocket message is never sent and never cut; the subscription is told once with
    /// not_available, and the next list that fits goes out as usual.
    #[tokio::test]
    async fn an_inbox_too_large_for_one_frame_is_refused_not_sent() {
        let (_dir, host, url) = setup().await;
        host.serves_inbox
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
        assert!(inbox_ids(&read(&mut ws).await).is_empty());
        // 600 items of 16 KB: about 9.6 MB, over the 8 MiB message cap.
        let pad = "x".repeat(16 * 1024);
        let huge: Vec<_> = (0..600).map(|n| decision(&format!("h{n}"), &pad)).collect();
        let _ = host.inbox.send_replace(Ok(Arc::new(huge.clone().into())));
        let refused = read(&mut ws).await;
        assert_eq!(
            refused["type"],
            "error",
            "{}",
            &refused.to_string()[..200.min(refused.to_string().len())]
        );
        assert_eq!(refused["subId"], "in");
        assert_eq!(refused["code"], "not_available");
        assert_eq!(
            refused["message"],
            "the inbox is too large to send in one frame"
        );
        // Still too large (another change): no second refusal, no frame.
        let mut bigger = huge;
        bigger.push(decision("h600", &pad));
        let _ = host.inbox.send_replace(Ok(Arc::new(bigger.into())));
        let frames = inbox_frames_before_a_command(&mut ws, "q1").await;
        assert!(frames.is_empty(), "{} inbox frames", frames.len());
        // A list that fits goes out again.
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("small", "")].into())));
        let back = read(&mut ws).await;
        assert_eq!(back["type"], "inbox");
        assert_eq!(inbox_ids(&back), ["small"]);
    }

    /// `subscribe_inbox` merges remote peer items from `RemoteCards` with accurate `machine`
    /// attribution, refreshes live on peer card changes, drops items when a peer goes unreachable
    /// or leaves without blocking local inbox delivery, and suppresses duplicate frames on
    /// non-inbox remote card churn (B-F08).
    #[tokio::test]
    async fn subscribe_inbox_merges_remote_peers_live_and_degrades_gracefully_when_offline() {
        let (_dir, host, url) = setup().await;
        host.serves_inbox
            .store(true, std::sync::atomic::Ordering::SeqCst);

        // Seed one local inbox item.
        let mut local_item = decision("decision:t:local-1", "Local approval");
        local_item.created_at = "2026-12-06T10:00:00Z".into();
        local_item.updated_at = "2026-12-06T10:00:00Z".into();
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![local_item.clone()].into())));

        // Attach a remote peer hub with one reachable peer and one offline peer.
        let hub = RemoteCards::new(std::num::NonZeroUsize::new(1000).unwrap());
        *host.remote.lock().unwrap() = Some(hub.clone());

        let peer_a: MachineRef =
            serde_json::from_value(json!({"nodeId": "node-alpha", "name": "Alpha"})).unwrap();
        let peer_b: MachineRef =
            serde_json::from_value(json!({"nodeId": "node-beta", "name": "Beta"})).unwrap();

        let card_json =
            include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");
        let make_card = |id: &str, title: &str, seq: u64| -> ThreadCard {
            let mut c: ThreadCard = serde_json::from_str(card_json).unwrap();
            c.id = ThreadId::new(id);
            c.title = title.into();
            c.card_seq = seq;
            c.updated_at = "2026-12-06T09:00:00Z".into();
            c.needs_you = None;
            c.needs_you_at = None;
            c.parent = None;
            c.bot_id = None;
            c
        };

        let mut feed_a = hub.attach(peer_a.clone()).unwrap();
        let mut card_a = make_card("thr-alpha-1", "Alpha Thread", 1);
        card_a.needs_you = Some(goat2_contracts::NeedsYou {
            kind: goat2_contracts::RequestKind::Approval,
            summary: "Run remote migration".into(),
        });
        card_a.needs_you_at = Some("2026-12-06T12:00:00Z".into());
        feed_a.apply(|p| {
            let mut out = p.changed(card_a.clone());
            out.extend(p.caught_up(Epoch::new("ep-a"), 1));
            (out, ())
        });

        // Peer B starts offline/unreachable — must NOT block or break initial SubscribeInbox.
        let mut feed_b = hub.attach(peer_b.clone()).unwrap();
        let mut card_b = make_card("thr-beta-1", "Beta Thread", 1);
        card_b.needs_you = Some(goat2_contracts::NeedsYou {
            kind: goat2_contracts::RequestKind::Handoff,
            summary: "Take over Beta browser".into(),
        });
        card_b.needs_you_at = Some("2026-12-06T13:00:00Z".into());
        feed_b.apply(|p| {
            let mut out = p.changed(card_b.clone());
            out.extend(p.caught_up(Epoch::new("ep-b"), 1));
            (out, ())
        });
        feed_b.set_reachable(false);

        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;

        let first = read(&mut ws).await;
        assert_eq!(first["type"], "inbox", "{first}");
        let items = first["items"].as_array().unwrap();
        assert_eq!(items.len(), 2, "expected remote alpha + local: {first}");
        assert_eq!(items[0]["machine"]["nodeId"], "node-alpha");
        assert_eq!(items[0]["machine"]["name"], "Alpha");
        assert_eq!(items[0]["title"], "Run remote migration");
        assert_eq!(items[0]["kind"], "approval");
        assert_eq!(items[0]["humanRequired"], true);
        assert_eq!(items[0]["counted"], true);
        assert_eq!(items[0]["routedTo"], "person");
        assert_eq!(items[0]["truncated"], true);
        assert!(items[1].get("machine").is_none());
        assert_eq!(items[1]["id"], "decision:t:local-1");

        // Non-inbox remote card churn (no needs_you) must NOT push a redundant inbox frame.
        let idle_a = make_card("thr-alpha-idle", "Alpha Idle", 2);
        feed_a.apply(|p| (p.changed(idle_a), ()));
        assert!(
            inbox_frames_before_a_command(&mut ws, "idle-check")
                .await
                .is_empty(),
            "unrelated remote card update must not emit duplicate inbox frame"
        );

        // Bringing Peer B online pushes a live inbox update including Beta's handoff.
        feed_b.set_reachable(true);
        let second = read(&mut ws).await;
        assert_eq!(second["type"], "inbox", "{second}");
        let items2 = second["items"].as_array().unwrap();
        assert_eq!(items2.len(), 3, "{second}");
        assert_eq!(items2[0]["machine"]["nodeId"], "node-beta");
        assert_eq!(items2[0]["kind"], "handoff");

        // Peer A resolves its open ask live -> disappears from SubscribeInbox immediately.
        let mut resolved_a = card_a;
        resolved_a.card_seq = 3;
        resolved_a.needs_you = None;
        resolved_a.needs_you_at = None;
        feed_a.apply(|p| (p.changed(resolved_a), ()));
        let third = read(&mut ws).await;
        assert_eq!(third["type"], "inbox", "{third}");
        let items3 = third["items"].as_array().unwrap();
        assert_eq!(items3.len(), 2, "{third}");
        assert_eq!(items3[0]["machine"]["nodeId"], "node-beta");
        assert!(items3[1].get("machine").is_none());

        // Peer B leaves the mesh -> local inbox stays intact and continues delivering updates.
        drop(feed_b);
        let fourth = read(&mut ws).await;
        assert_eq!(fourth["type"], "inbox", "{fourth}");
        let items4 = fourth["items"].as_array().unwrap();
        assert_eq!(items4.len(), 1, "{fourth}");
        assert!(items4[0].get("machine").is_none());
        assert_eq!(items4[0]["id"], "decision:t:local-1");
    }

    /// C5-20: `subscribe_inbox` with `acceptParts: true` splits snapshots exceeding 1 MiB into
    /// back-to-back `part` frames at `INBOX_PART_MAX_BYTES`, preserves exact item order across
    /// snapshots with distinct `snapshotId`s, and never cuts a single oversized item.
    #[tokio::test]
    async fn subscribe_inbox_with_accept_parts_chunks_large_snapshots_at_one_mib() {
        // One deadline per phase, never per frame: a loaded machine serializes the whole
        // snapshot before its first part goes out.
        const PHASE: Duration = Duration::from_secs(30);
        let (_dir, host, url) = setup().await;
        host.serves_inbox
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
        )
        .await;
        let phase = tokio::time::Instant::now() + PHASE;
        let first = read_by(&mut ws, phase, || "no first list".into()).await;
        assert_eq!(first["type"], "inbox");
        assert!(first.get("part").is_none());
        assert!(inbox_ids(&first).is_empty());

        // 1. 600 items of 16 KB (~9.6 MB, over the 8 MiB single-frame limit) chunked at 1 MiB.
        let pad = "x".repeat(16 * 1024);
        let huge: Vec<_> = (0..600).map(|n| decision(&format!("h{n}"), &pad)).collect();
        let _ = host.inbox.send_replace(Ok(Arc::new(huge.into())));

        let mut parts = Vec::new();
        let phase = tokio::time::Instant::now() + PHASE;
        loop {
            let frame = read_by(&mut ws, phase, || {
                "the 600-item snapshot did not finish".into()
            })
            .await;
            assert_eq!(frame["type"], "inbox", "{frame}");
            assert_eq!(frame["subId"], "in");
            let last = frame["part"]["last"].as_bool().expect("part.last");
            parts.push(frame);
            if last {
                break;
            }
        }
        assert!(parts.len() >= 9, "expected >= 9 parts, got {}", parts.len());
        let snap1 = parts[0]["part"]["snapshotId"].as_str().unwrap().to_owned();
        let mut collected = Vec::new();
        for (idx, frame) in parts.iter().enumerate() {
            assert_eq!(frame["part"]["snapshotId"], snap1);
            assert_eq!(frame["part"]["index"].as_u64(), Some(idx as u64));
            assert_eq!(
                frame["part"]["last"].as_bool(),
                Some(idx + 1 == parts.len())
            );
            let items_bytes = serde_json::to_string(&frame["items"]).unwrap().len();
            assert!(
                items_bytes <= limits::INBOX_PART_MAX_BYTES,
                "part {idx} items exceeded 1 MiB: {items_bytes}"
            );
            let ids = inbox_ids(frame);
            assert!(!ids.is_empty(), "non-empty list must not emit empty part");
            collected.extend(ids);
        }
        let expected: Vec<String> = (0..600).map(|n| format!("h{n}")).collect();
        assert_eq!(collected, expected);

        // 2. A single item larger than 1 MiB travels alone in its own part (never cut), with a
        // fresh snapshotId never reused from snapshot 1.
        let giant_pad = "z".repeat(limits::INBOX_PART_MAX_BYTES + 1024);
        let _ = host.inbox.send_replace(Ok(Arc::new(
            vec![
                decision("before", "a"),
                decision("giant", &giant_pad),
                decision("after", "b"),
            ]
            .into(),
        )));
        let mut giant_parts = Vec::new();
        let phase = tokio::time::Instant::now() + PHASE;
        loop {
            let frame = read_by(&mut ws, phase, || {
                "the giant-item snapshot did not finish".into()
            })
            .await;
            assert_eq!(frame["type"], "inbox");
            let last = frame["part"]["last"].as_bool().expect("part.last");
            giant_parts.push(frame);
            if last {
                break;
            }
        }
        assert_eq!(giant_parts.len(), 3);
        let snap2 = giant_parts[0]["part"]["snapshotId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(snap1, snap2, "snapshotId must never repeat");
        assert_eq!(inbox_ids(&giant_parts[0]), ["before"]);
        assert_eq!(inbox_ids(&giant_parts[1]), ["giant"]);
        assert_eq!(inbox_ids(&giant_parts[2]), ["after"]);

        // 3. A part over the host frame cap ends the snapshot and the subscription (C5-28 rule 4):
        // an_inbox_part_over_the_cap_ends_the_snapshot_and_the_subscription.
    }

    /// An inbox frame joined from shared items JSON ([inbox_frame]) is the frame serde writes,
    /// whole or as a part, with and without C5-31 `unreadable`, for ids that hold quotes,
    /// backslashes, the `"items":[]` key itself and control characters.
    #[test]
    fn an_inbox_frame_joined_from_shared_items_is_the_serialized_frame() {
        let items = vec![decision("d1", ""), decision("d2", "\"items\":[]\\")];
        let shared: Arc<str> = serde_json::to_string(&items).unwrap().into();
        let part = goat2_contracts::InboxPart {
            snapshot_id: "s-1".into(),
            index: 2,
            last: true,
        };
        for sub_id in ["in", "\"items\":[]", "a\\", "x\"y", "\u{fc}\u{1}\n", ""] {
            let damaged =
                crate::core::inbox_feed::unreadable_of(vec![ThreadId::new(r#"t"items":[]"#)]);
            for (part, unreadable) in [
                (None, None),
                (Some(part.clone()), None),
                (None, damaged.clone()),
                (Some(part.clone()), damaged),
            ] {
                let expected = serde_json::to_string(&HostFrame::Inbox {
                    sub_id: sub_id.into(),
                    items: items.clone(),
                    part: part.clone(),
                    unreadable: unreadable.clone(),
                })
                .unwrap();
                let frame = inbox_frame(sub_id, part, unreadable, &shared).expect("an inbox frame");
                assert!(matches!(frame.body, Body::Inbox { .. }));
                assert_eq!(frame.len(), expected.len());
                assert_eq!(frame.into_text(), expected, "subId {sub_id:?}");
            }
        }
    }

    /// Eight subscriptions (half with acceptParts) to a 3 MB inbox, each on its own connection
    /// queue that nobody reads: the list is serialized once, every queued frame shares that one
    /// copy of its items, and the bytes held stay at one list plus its parts however many
    /// subscriptions there are; the frames still read as the list in order.
    #[tokio::test]
    async fn many_subscriptions_to_a_large_inbox_share_one_copy_of_it() {
        const SUBSCRIPTIONS: usize = 8;
        let pad = "x".repeat(16 * 1024);
        let items: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
        let list_bytes = serde_json::to_string(&items).unwrap().len();
        assert!(
            list_bytes > 3 * limits::INBOX_PART_MAX_BYTES && list_bytes < INBOX_FRAME_MAX_BYTES
        );
        let (feed, _) = tokio::sync::watch::channel(Ok(Arc::new(items.into())));
        let wires = Arc::new(InboxWires::default());
        let mut queues = Vec::new();
        let mut tasks = Vec::new();
        for n in 0..SUBSCRIPTIONS {
            let (raw, rx) = mpsc::unbounded_channel();
            let tx = Tx::new(raw, 64 << 20).for_subscription();
            let sub = inbox(
                feed.subscribe(),
                tx,
                format!("s{n}"),
                n % 2 == 0,
                wires.clone(),
            );
            tasks.push(tokio::spawn(sub));
            queues.push(rx);
        }
        // (items JSON pointer, bytes) of every frame by its place in the snapshot, and the bytes
        // each frame holds of its own (ids and part fields).
        let mut shared: HashMap<(bool, usize), (*const u8, usize)> = HashMap::new();
        let (mut own_bytes, mut wire_bytes) = (0, 0);
        for (n, rx) in queues.iter_mut().enumerate() {
            let parts = n % 2 == 0;
            let mut ids = Vec::new();
            for index in 0.. {
                let out = tokio::time::timeout(Duration::from_secs(30), rx.recv())
                    .await
                    .expect("a frame")
                    .expect("open");
                let Body::Inbox { head, items, tail } = &out.body else {
                    panic!("subscription {n} queued its own copy of the list: {out:?}");
                };
                let at = shared
                    .entry((parts, index))
                    .or_insert((items.as_ptr(), items.len()));
                assert_eq!(
                    *at,
                    (items.as_ptr(), items.len()),
                    "subscription {n}, frame {index}"
                );
                own_bytes += head.len() + tail.len();
                wire_bytes += out.len();
                let frame: Value = serde_json::from_str(&out.into_text()).unwrap();
                assert_eq!(frame["subId"], format!("s{n}"));
                ids.extend(inbox_ids(&frame));
                if !parts || frame["part"]["last"] == true {
                    assert_eq!(parts, frame.get("part").is_some(), "{n}");
                    break;
                }
            }
            let expected: Vec<String> = (0..200).map(|n| format!("h{n}")).collect();
            assert_eq!(ids, expected, "subscription {n}");
        }
        assert_eq!(
            wires.built.load(Ordering::SeqCst),
            1,
            "the list is serialized once"
        );
        assert!(
            shared.len() > 3,
            "the parts subscriptions got parts: {}",
            shared.len()
        );
        let held = shared.values().map(|(_, bytes)| bytes).sum::<usize>() + own_bytes;
        assert!(wire_bytes >= SUBSCRIPTIONS * list_bytes);
        assert!(
            held <= 2 * list_bytes + 64 * 1024,
            "{held} bytes held for {SUBSCRIPTIONS} subscriptions to a {list_bytes}-byte list"
        );
        for task in tasks {
            task.abort();
        }
    }

    /// Until this router's connections have queued more than `bytes` in all; then that total.
    async fn queued_past(pause: &WriterPause, bytes: u64) -> u64 {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let queued = pause.queued();
            if queued > bytes {
                return queued;
            }
            assert!(Instant::now() < deadline, "nothing was queued");
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    /// With the socket writer held, `subscribe` (its subId "s") queues frames, then the same
    /// frame replaces it and the new subscription queues its own; the writer resumes. The frames
    /// of "s" up to the answer of a command sent after that.
    async fn frames_of_a_replaced_subscription(
        ws: &mut Socket,
        pause: &WriterPause,
        subscribe: Value,
    ) -> Vec<Value> {
        pause.hold(true);
        let before = pause.queued();
        write(ws, subscribe.clone()).await;
        let first = queued_past(pause, before).await;
        write(ws, subscribe).await;
        queued_past(pause, first).await;
        pause.hold(false);
        write(
            ws,
            json!({"type":"stop_thread","reqId":"q","clientRequestId":"q","threadId":"t"}),
        )
        .await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut frames = Vec::new();
        loop {
            let v = read_by(ws, deadline, || format!("no answer after {frames:?}")).await;
            if v["type"] == "command_result" && v["reqId"] == "q" {
                return frames;
            }
            if v["subId"] == "s" {
                frames.push(v);
            }
        }
    }

    fn types(frames: &[Value]) -> Vec<&str> {
        frames.iter().map(|f| f["type"].as_str().unwrap()).collect()
    }

    /// The frames of subscription "in" up to the answer of a command sent now.
    async fn frames_of_in_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
        write(
            ws,
            json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
        )
        .await;
        let mut frames = Vec::new();
        loop {
            let v = read(ws).await;
            if v["type"] == "command_result" && v["reqId"] == req {
                return frames;
            }
            if v["subId"] == "in" {
                frames.push(v);
            }
        }
    }

    /// C5-30: a failed inbox read is one store_error for the subscription, which stays open; a
    /// failure that changes kind in the same episode sends nothing more; the next list read goes
    /// out; a later failure is a new episode with its own store_error.
    #[tokio::test]
    async fn an_unreadable_inbox_is_one_store_error_and_the_subscription_stays_open() {
        use crate::bot::decisions::InboxError;
        use crate::core::inbox_feed::InboxReadFailed;
        let (_dir, host, url) = setup().await;
        host.serves_inbox.store(true, Ordering::SeqCst);
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
        assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);

        let _ = host
            .inbox
            .send_replace(Err(InboxReadFailed::Read(InboxError::Log)));
        let failed = read(&mut ws).await;
        assert_eq!(
            (&failed["type"], &failed["subId"], &failed["code"]),
            (&json!("error"), &json!("in"), &json!("store_error")),
            "{failed}"
        );
        let _ = host
            .inbox
            .send_replace(Err(InboxReadFailed::Read(InboxError::Fold)));
        let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
        assert!(
            frames_of_in_before_a_command(&mut ws, "q1")
                .await
                .is_empty()
        );

        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d2", "")].into())));
        let frames = frames_of_in_before_a_command(&mut ws, "q2").await;
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(inbox_ids(&frames[0]), ["d2"]);

        let _ = host
            .inbox
            .send_replace(Err(InboxReadFailed::Read(InboxError::Log)));
        let frames = frames_of_in_before_a_command(&mut ws, "q3").await;
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(frames[0]["code"], "store_error");
    }

    /// C5-31: the threads a list leaves out ride on every whole list; absent when every thread
    /// was read.
    #[tokio::test]
    async fn inbox_unreadable_rides_on_the_whole_list_and_is_absent_when_every_thread_reads() {
        let (_dir, host, url) = setup().await;
        host.serves_inbox.store(true, Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
        assert!(read(&mut ws).await.get("unreadable").is_none());
        let damaged =
            crate::core::inbox_feed::unreadable_of(vec![ThreadId::new("b"), ThreadId::new("a")]);
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(crate::core::inbox_feed::InboxList {
                items: vec![decision("d1", "")],
                unreadable: damaged,
            })));
        let frame = read(&mut ws).await;
        assert_eq!(inbox_ids(&frame), ["d1"]);
        assert_eq!(
            frame["unreadable"],
            json!({"threadIds":["a","b"],"total":2})
        );
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
        let frame = read(&mut ws).await;
        assert_eq!(inbox_ids(&frame), ["d1"]);
        assert!(frame.get("unreadable").is_none(), "{frame}");
    }

    /// C5-31 with C5-20: a split snapshot carries unreadable on its last part only.
    #[tokio::test]
    async fn inbox_unreadable_rides_only_on_the_last_part() {
        const PHASE: Duration = Duration::from_secs(30);
        let (_dir, host, url) = setup().await;
        host.serves_inbox.store(true, Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
        )
        .await;
        let phase = tokio::time::Instant::now() + PHASE;
        read_by(&mut ws, phase, || "no first list".into()).await;
        let pad = "x".repeat(16 * 1024);
        let items: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(crate::core::inbox_feed::InboxList {
                items,
                unreadable: crate::core::inbox_feed::unreadable_of(vec![ThreadId::new("a")]),
            })));
        let phase = tokio::time::Instant::now() + PHASE;
        let mut parts = Vec::new();
        loop {
            let frame = read_by(&mut ws, phase, || "the snapshot did not finish".into()).await;
            let last = frame["part"]["last"].as_bool().expect("a part");
            parts.push(frame);
            if last {
                break;
            }
        }
        assert!(parts.len() > 1, "split into parts");
        let (last, rest) = parts.split_last().unwrap();
        assert_eq!(last["unreadable"], json!({"threadIds":["a"],"total":1}));
        assert!(rest.iter().all(|p| p.get("unreadable").is_none()));
    }

    /// C5-30 (lane F clears its "couldn't refresh" state on it): after a failure, the list read
    /// next is sent even when it equals the one sent before the failure.
    #[tokio::test]
    async fn a_recovered_list_equal_to_the_last_one_is_sent_again() {
        use crate::core::inbox_feed::InboxReadFailed;
        let (_dir, host, url) = setup().await;
        host.serves_inbox.store(true, Ordering::SeqCst);
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
        assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);
        let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
        assert_eq!(read(&mut ws).await["code"], "store_error");
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
        let frames = frames_of_in_before_a_command(&mut ws, "q1").await;
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(inbox_ids(&frames[0]), ["d1"]);
    }

    /// The same for a list sent in parts: the recovered list goes out again whole, as a new
    /// snapshot.
    #[tokio::test]
    async fn a_recovered_split_list_equal_to_the_last_one_is_sent_again_as_a_new_snapshot() {
        use crate::core::inbox_feed::InboxReadFailed;
        const PHASE: Duration = Duration::from_secs(30);
        let (_dir, host, url) = setup().await;
        host.serves_inbox.store(true, Ordering::SeqCst);
        let pad = "x".repeat(16 * 1024);
        let list: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
        let _ = host.inbox.send_replace(Ok(Arc::new(list.clone().into())));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
        )
        .await;
        async fn snapshot(ws: &mut Socket) -> (String, Vec<String>) {
            let phase = tokio::time::Instant::now() + PHASE;
            let mut ids = Vec::new();
            loop {
                let frame = read_by(ws, phase, || "the snapshot did not finish".into()).await;
                let id = frame["part"]["snapshotId"]
                    .as_str()
                    .expect("a part")
                    .to_owned();
                ids.extend(inbox_ids(&frame));
                if frame["part"]["last"] == true {
                    return (id, ids);
                }
            }
        }
        let (first, ids) = snapshot(&mut ws).await;
        assert_eq!(ids.len(), 200);
        let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
        assert_eq!(read(&mut ws).await["code"], "store_error");
        let _ = host.inbox.send_replace(Ok(Arc::new(list.into())));
        let (again, ids_again) = snapshot(&mut ws).await;
        assert_ne!(first, again, "a new snapshot");
        assert_eq!(ids_again, ids);
    }

    /// A snapshot's wire form lives only while a subscription holds it: once the subscription
    /// has moved on to a newer list, and once it has ended, the earlier wire is freed without
    /// waiting for another lookup.
    #[tokio::test]
    async fn a_snapshots_wire_is_freed_once_no_subscription_holds_it() {
        let a: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("a", "")].into());
        let (feed, _) = tokio::sync::watch::channel(Ok(a.clone()));
        let wires = Arc::new(InboxWires::default());
        let (raw, mut rx) = mpsc::unbounded_channel();
        let tx = Tx::new(raw, 1 << 20).for_subscription();
        let task = tokio::spawn(inbox(
            feed.subscribe(),
            tx,
            "in".into(),
            false,
            wires.clone(),
        ));
        let next = |rx: &mut mpsc::UnboundedReceiver<Outgoing>| {
            let frame = rx.try_recv().map(|out| out.into_text());
            frame.ok()
        };
        async fn freed(wire: &std::sync::Weak<InboxWireCell>) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while wire.strong_count() > 0 {
                assert!(Instant::now() < deadline, "the wire was kept");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while next(&mut rx).is_none() {
            assert!(Instant::now() < deadline, "no first list");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let wire_a = Arc::downgrade(&wires.wire(&a).expect("a's wire"));
        drop(a);
        let b: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("b", "")].into());
        let _ = feed.send_replace(Ok(b.clone()));
        freed(&wire_a).await;
        let wire_b = Arc::downgrade(&wires.wire(&b).expect("b's wire"));
        task.abort();
        let _ = task.await;
        freed(&wire_b).await;
    }

    /// A client that subscribes while the inbox cannot be read gets store_error, never an empty
    /// list, then the list once it is read.
    #[tokio::test]
    async fn a_subscriber_during_a_failure_gets_store_error_then_the_list() {
        use crate::core::inbox_feed::InboxReadFailed;
        let (_dir, host, url) = setup().await;
        host.serves_inbox.store(true, Ordering::SeqCst);
        let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
        let frames = frames_of_in_before_a_command(&mut ws, "q1").await;
        assert_eq!(types(&frames), ["error"], "{frames:?}");
        assert_eq!(frames[0]["code"], "store_error");
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
        assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);
    }

    /// A replaced inbox subscription's queued list is never written: one list for "s".
    #[tokio::test]
    async fn a_replaced_inbox_subscription_sends_nothing_it_had_queued() {
        let (_dir, host, url, pause) = setup_paused().await;
        host.serves_inbox.store(true, Ordering::SeqCst);
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
        let mut ws = connect(&url).await;
        let frames = frames_of_a_replaced_subscription(
            &mut ws,
            &pause,
            json!({"type":"subscribe_inbox","subId":"s"}),
        )
        .await;
        assert_eq!(types(&frames), ["inbox"], "{frames:?}");
    }

    /// A replaced cards subscription's queued answer is never written: one answer for "s".
    #[tokio::test]
    async fn a_replaced_cards_subscription_sends_nothing_it_had_queued() {
        let (_dir, _host, url, pause) = setup_paused().await;
        let mut ws = connect(&url).await;
        let frames = frames_of_a_replaced_subscription(
            &mut ws,
            &pause,
            json!({"type":"subscribe_cards","subId":"s"}),
        )
        .await;
        assert_eq!(
            types(&frames),
            ["card_changed", "cards_caught_up"],
            "{frames:?}"
        );
    }

    /// A replaced attention subscription's queued page is never written: one page for "s".
    #[tokio::test]
    async fn a_replaced_attention_subscription_sends_nothing_it_had_queued() {
        let (_dir, host, url, pause) = setup_paused().await;
        host.serves_attention.store(true, Ordering::SeqCst);
        add_attention(&host, 1, 3, "");
        let mut ws = connect(&url).await;
        let frames = frames_of_a_replaced_subscription(
            &mut ws,
            &pause,
            json!({"type":"subscribe_attention","subId":"s"}),
        )
        .await;
        assert_eq!(types(&frames), ["attention"], "{frames:?}");
        assert_eq!(sequences(&frames[0]), [1, 2, 3]);
    }

    /// A replaced thread subscription's queued frames are never written: the frames of "s" are
    /// one subscription's, its opening frame once.
    #[tokio::test]
    async fn a_replaced_thread_subscription_sends_nothing_it_had_queued() {
        let (_dir, _host, url, pause) = setup_paused().await;
        let mut ws = connect(&url).await;
        let frames = frames_of_a_replaced_subscription(
            &mut ws,
            &pause,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        let opening = frames.first().expect("the subscription's frames")["type"].clone();
        let openings = frames.iter().filter(|f| f["type"] == opening).count();
        assert_eq!(openings, 1, "{:?}", types(&frames));
    }

    /// Until a held writer counts more than `frames` on its terminal and workspace channels.
    async fn side_past(pause: &WriterPause, frames: usize) -> usize {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let held = pause.side();
            if held > frames {
                return held;
            }
            assert!(Instant::now() < deadline, "nothing was held");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    /// The frames of "s" until `done` says every barrier frame arrived. Each outgoing channel
    /// keeps its own order but the writer interleaves them, so a test sends one barrier through
    /// each channel whose frames it checks.
    async fn frames_of_s_until(
        ws: &mut Socket,
        mut done: impl FnMut(&Value) -> bool,
    ) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut frames = Vec::new();
        loop {
            let v = read_by(ws, deadline, || format!("no barrier after {frames:?}")).await;
            let last = done(&v);
            if v["subId"] == "s" {
                frames.push(v);
            }
            if last {
                return frames;
            }
        }
    }

    /// A replaced terminal subscription's queued output (on the connection's terminal channel) is
    /// never written: the terminal's first screen reaches "s" once, from the new subscription.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_replaced_terminal_subscription_sends_nothing_it_had_queued() {
        use crate::terminal::fake_core::{FakeCore, record};
        let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            crate::terminal::TerminalConfig {
                data_dir: "/Users/test/.goat2-dev".into(),
                socket: core.socket.clone(),
                hc_program: None,
                history_lines: 5_000,
                history_bytes: 1 << 20,
            },
        ));
        let pause = Arc::new(WriterPause::default());
        let (_dir, _host, url) = setup_with_pause(Some(terminals), Some(pause.clone())).await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
        let opened = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == "o1"
        })
        .await;
        let id = opened["value"]["terminal"]["terminalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let subscribe =
            json!({"type":"subscribe_terminal","subId":"s","terminalId":id,"cols":80,"rows":24});
        pause.hold(true);
        write(&mut ws, subscribe.clone()).await;
        let first = side_past(&pause, 0).await;
        write(&mut ws, subscribe).await;
        side_past(&pause, first).await;
        pause.hold(false);
        // The barrier on the terminal channel: a third view, subscribed after both, whose first
        // screen comes after everything the two had queued.
        write(
            &mut ws,
            json!({"type":"subscribe_terminal","subId":"z","terminalId":id,"cols":80,"rows":24}),
        )
        .await;
        let mut barrier = String::new();
        let frames = frames_of_s_until(&mut ws, |v| {
            if v["subId"] == "z" && v["type"] == "terminal_output" {
                barrier.push_str(v["data"].as_str().unwrap());
            }
            barrier.contains("PAINT")
        })
        .await;
        let shown: String = frames
            .iter()
            .filter(|f| f["type"] == "terminal_output")
            .map(|f| f["data"].as_str().unwrap())
            .collect();
        assert_eq!(shown.matches("PAINT").count(), 1, "{frames:?}");
    }

    /// A workspace subscription whose subId a cards subscription takes over (another feed):
    /// the workspace frame it had queued (on the connection's workspace channel) is never
    /// written, and "s" gets the cards answer alone.
    #[tokio::test]
    async fn a_workspace_subscription_taken_over_by_another_feed_sends_nothing_it_had_queued() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let cwd = std::fs::canonicalize(work.path()).unwrap();
        let cwd = cwd.to_str().unwrap().to_owned();
        let pause = Arc::new(WriterPause::default());
        let (_dir, _host, url) = setup_with_pause(None, Some(pause.clone())).await;
        let mut ws = connect(&url).await;
        pause.hold(true);
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":[""]}),
        )
        .await;
        side_past(&pause, 0).await;
        let before = pause.queued();
        write(&mut ws, json!({"type":"subscribe_cards","subId":"s"})).await;
        queued_past(&pause, before).await;
        pause.hold(false);
        // One barrier per channel: a command answer on the main queue (after the cards answer),
        // and a terminal command's answer on the terminal/workspace channel (this host has no
        // terminals, so it is refused there, after the workspace frame).
        write(
            &mut ws,
            json!({"type":"stop_thread","reqId":"q","clientRequestId":"q","threadId":"t"}),
        )
        .await;
        write(
            &mut ws,
            json!({"type":"terminal_list","reqId":"b","clientRequestId":"b","threadId":"t"}),
        )
        .await;
        let mut answered = HashSet::new();
        let frames = frames_of_s_until(&mut ws, |v| {
            if v["type"] == "command_result" {
                answered.insert(v["reqId"].as_str().unwrap_or_default().to_owned());
            }
            answered.contains("q") && answered.contains("b")
        })
        .await;
        assert_eq!(
            types(&frames),
            ["card_changed", "cards_caught_up"],
            "{frames:?}"
        );
    }

    /// A repeated subscribe_workspace with the same subId is the same subscription with a new
    /// folder set (contract: "Sending it again with the same subId replaces the set"), and the host
    /// confirms only the folders new to the set. So the frames it queued for the first set are
    /// still owed: the client gets the first set's confirmation, then the added folder's.
    #[tokio::test]
    async fn a_repeated_workspace_subscribe_keeps_the_frames_it_owes() {
        let _serial = WORKSPACE_TESTS.lock().await;
        let work = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(work.path()).unwrap();
        std::fs::create_dir_all(root.join("x")).unwrap();
        let cwd = root.to_str().unwrap().to_owned();
        let pause = Arc::new(WriterPause::default());
        let (_dir, _host, url) = setup_with_pause(None, Some(pause.clone())).await;
        let mut ws = connect(&url).await;
        pause.hold(true);
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":[""]}),
        )
        .await;
        let first = side_past(&pause, 0).await;
        write(
            &mut ws,
            json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":["","x"]}),
        )
        .await;
        side_past(&pause, first).await;
        pause.hold(false);
        let mut confirmed: Vec<Value> = Vec::new();
        let frames = frames_of_s_until(&mut ws, |v| {
            if v["subId"] == "s" && v["type"] == "workspace_watching" {
                confirmed.push(v["directories"].clone());
            }
            confirmed.len() == 2
        })
        .await;
        assert_eq!(confirmed, [json!([""]), json!(["x"])], "{frames:?}");
    }

    /// An unsubscribed subscription's queued frames are never written either.
    #[tokio::test]
    async fn an_unsubscribed_subscription_sends_nothing_it_had_queued() {
        let (_dir, host, url, pause) = setup_paused().await;
        host.serves_inbox.store(true, Ordering::SeqCst);
        let mut ws = connect(&url).await;
        pause.hold(true);
        let before = pause.queued();
        write(&mut ws, json!({"type":"subscribe_inbox","subId":"s"})).await;
        let subscribed = queued_past(&pause, before).await;
        write(&mut ws, json!({"type":"unsubscribe","subId":"s"})).await;
        // The unsubscribe is read while the writer is held: a command's answer is queued after it.
        write(
            &mut ws,
            json!({"type":"stop_thread","reqId":"q0","clientRequestId":"q0","threadId":"t"}),
        )
        .await;
        queued_past(&pause, subscribed).await;
        pause.hold(false);
        let frames = inbox_frames_before_a_command(&mut ws, "q1").await;
        assert!(frames.is_empty(), "{frames:?}");
    }

    /// [InboxWires] keeps a snapshot's wire only while something holds the snapshot.
    #[test]
    fn an_inbox_wire_is_released_with_its_snapshot() {
        let wires = InboxWires::default();
        let first: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("d1", "")].into());
        let wire = wires.wire(&first).expect("a wire");
        assert!(Arc::ptr_eq(
            &wire,
            &wires.wire(&first).expect("the same wire")
        ));
        drop(first);
        let second: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("d2", "")].into());
        wires.wire(&second).expect("a wire");
        assert_eq!(
            wires.wires.lock().unwrap().len(),
            1,
            "the first snapshot's entry is gone"
        );
        assert_eq!(wires.built.load(Ordering::SeqCst), 2);
    }

    thread_local! {
        /// Over-cap warnings [over_cap_refusal] logged on this thread: the check of "it was
        /// logged" that does not depend on tracing's callsite interest cache.
        pub(super) static OVER_CAP_WARNINGS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// Warnings logged on this thread while the guard lives (a tokio test runs the host's tasks
    /// on its own thread).
    ///
    /// tracing-core caches each callsite's interest process-wide. While one dispatcher is
    /// registered it takes a shortcut: a callsite first hit on another thread (another test, no
    /// subscriber there) asks only that thread's default, caches `never`, and this capture then
    /// never sees the event (tracing-core 0.1.36 `callsite.rs`, `Dispatchers::rebuilder` /
    /// `has_just_one`). [interest_keeper] keeps two more dispatchers registered, so every
    /// rebuild asks all live dispatchers, this capture included.
    #[derive(Clone, Default)]
    struct WarnLog(Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for WarnLog {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl WarnLog {
        fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
            interest_keeper();
            let log = Self::default();
            let writer = log.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .with_max_level(tracing::Level::WARN)
                .finish();
            (log, tracing::subscriber::set_default(subscriber))
        }
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    /// Dispatchers registered for the whole test process and enabled for nothing (see [WarnLog]):
    /// with them tracing-core never takes its one-dispatcher shortcut, also between two captures
    /// (`goat2_host_testkit::keep_tracing_callsites_live`, shared with the other crates' captures).
    fn interest_keeper() {
        goat2_host_testkit::keep_tracing_callsites_live();
    }

    /// The over-cap warning of a command answer (reqId "big") reaches the capture with its type,
    /// size and ids, never its content; asserted on this thread's counter first.
    fn assert_an_over_cap_answer_is_logged_without_its_content(log: &WarnLog) {
        let warnings = OVER_CAP_WARNINGS.with(std::cell::Cell::get);
        let bytes = limits::HOST_FRAME_MAX_BYTES + 1;
        let id_bytes = bytes - stop_answer_overhead("big");
        let value = CommandValue {
            thread_id: Some(ThreadId::new(format!(
                "{ANSWER_MARK}{}",
                "x".repeat(id_bytes - ANSWER_MARK.len())
            ))),
            ..Default::default()
        };
        let text = serde_json::to_string(&HostFrame::command_ok("big", value)).unwrap();
        assert_eq!(text.len(), bytes);
        let sent: Value = serde_json::from_str(&within_frame_cap(text)).unwrap();
        assert_eq!(sent["error"]["reason"], "payload_too_large", "{sent}");
        assert_eq!(
            OVER_CAP_WARNINGS.with(std::cell::Cell::get),
            warnings + 1,
            "the refusal logs one warning"
        );
        let log = log.text();
        assert!(
            log.contains("frame_type=command_result")
                && log.contains(&format!("bytes={bytes}"))
                && log.contains("req_id=Some(\"big\")"),
            "{log}"
        );
        assert!(
            !log.contains(ANSWER_MARK) && !log.contains("xxxxxxxx"),
            "the log holds frame content: {}",
            &log[..log.len().min(500)]
        );
    }

    #[test]
    fn subagent_detail_frame_at_and_over_the_backstop() {
        let fixture = include_str!(
            "../../../goat2-contracts/tests/fixtures/host_frame/command_result_subagent_activity.json"
        );
        let mut frame: HostFrame = serde_json::from_str(fixture).unwrap();
        let HostFrame::CommandResult {
            value: Some(ref mut value),
            ..
        } = frame
        else {
            panic!()
        };
        let item = value.turn_item.as_mut().unwrap();
        let goat2_contracts::TurnItemBody::Subagent {
            prompt, progress, ..
        } = &mut item.body
        else {
            panic!()
        };
        *prompt = String::new();
        *progress = Some(String::new());
        let base = serde_json::to_string(&frame).unwrap().len();
        let HostFrame::CommandResult {
            value: Some(ref mut value),
            ..
        } = frame
        else {
            panic!()
        };
        let goat2_contracts::TurnItemBody::Subagent { prompt, .. } =
            &mut value.turn_item.as_mut().unwrap().body
        else {
            panic!()
        };
        *prompt = "x".repeat(limits::HOST_FRAME_MAX_BYTES - base);
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES);
        assert_eq!(within_frame_cap(text.clone()), text);
        let HostFrame::CommandResult {
            value: Some(ref mut value),
            ..
        } = frame
        else {
            panic!()
        };
        let goat2_contracts::TurnItemBody::Subagent { progress, .. } =
            &mut value.turn_item.as_mut().unwrap().body
        else {
            panic!()
        };
        progress.as_mut().unwrap().push('x');
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES + 1);
        let refused: Value = serde_json::from_str(&within_frame_cap(text)).unwrap();
        assert_eq!(refused["error"]["reason"], "payload_too_large");
        assert!(refused.get("value").is_none());
    }

    /// The fixed refusal of a subscription's frame over the host frame cap (C5-28).
    fn over_cap_error(sub: &str) -> Value {
        json!({"type":"error","subId":sub,"code":"payload_too_large","message":FRAME_TOO_LARGE})
    }

    /// Bytes of a stop_thread answer to `req` around its thread id (the fake host's
    /// [Fake::answer_bytes] sets the id's length).
    fn stop_answer_overhead(req: &str) -> usize {
        let value = CommandValue {
            thread_id: Some(ThreadId::new("")),
            ..Default::default()
        };
        serde_json::to_string(&HostFrame::command_ok(req, value))
            .unwrap()
            .len()
    }

    /// Frames for `sub` until the answer to a stop_thread sent now, after giving the host time to
    /// send anything it would.
    async fn frames_for_before_a_command(ws: &mut Socket, sub: &str, req: &str) -> Vec<Value> {
        tokio::time::sleep(Duration::from_millis(100)).await;
        write(
            ws,
            json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
        )
        .await;
        let mut frames = Vec::new();
        loop {
            let v = read(ws).await;
            if v["type"] == "command_result" && v["reqId"] == req {
                return frames;
            }
            if v["subId"] == sub {
                frames.push(v);
            }
        }
    }

    /// C5-28 rules 2 and 3: a subscription frame over the host frame cap (here one card) is never
    /// sent, cut or whole; the subscription gets payload_too_large for its subId and its next
    /// frame goes out. Default options: the queue cap equals the frame cap, so the refusal must
    /// come before the queue's overflow drop, and the over-cap update is not in the store, so a
    /// recovery from the cursor would never tell the client (review r1 P1).
    #[tokio::test]
    async fn a_subscription_frame_over_the_cap_is_refused_and_the_subscription_goes_on() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        read_until(&mut ws, |v| v["type"] == "cards_caught_up").await;
        let mut huge = retitle(&host, "t", "first");
        huge.title = "x".repeat(limits::HOST_FRAME_MAX_BYTES);
        host.cards
            .send(CardUpdate::Changed(Arc::new(huge)))
            .unwrap();
        let wanted = |v: &Value| v["type"] == "error" || v["type"] == "card_changed";
        assert_eq!(read_until_slow(&mut ws, wanted).await, over_cap_error("c"));
        let next = retitle(&host, "t", "second");
        host.cards
            .send(CardUpdate::Changed(Arc::new(next)))
            .unwrap();
        let frame = read_until_slow(&mut ws, wanted).await;
        assert_eq!(
            (&frame["type"], &frame["subId"], &frame["card"]["title"]),
            (&json!("card_changed"), &json!("c"), &json!("second"))
        );
    }

    /// C5-28: a command answer over the cap becomes command_result resource_exhausted /
    /// payload_too_large for the same reqId, and the connection goes on.
    #[tokio::test]
    async fn a_command_answer_over_the_cap_gets_payload_too_large() {
        let (_dir, host, url) = setup().await;
        let bytes = limits::HOST_FRAME_MAX_BYTES + 1;
        host.answer_bytes.store(
            bytes - stop_answer_overhead("big"),
            std::sync::atomic::Ordering::SeqCst,
        );
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"stop_thread","reqId":"big","clientRequestId":"big","threadId":"t"}),
        )
        .await;
        assert_eq!(
            read_until_slow(&mut ws, |v| v["reqId"] == "big").await,
            json!({"type":"command_result","reqId":"big","ok":false,"error":{
                "code":"resource_exhausted","reason":"payload_too_large",
                "message":ANSWER_TOO_LARGE,"retryable":false}})
        );
        host.answer_bytes
            .store(0, std::sync::atomic::Ordering::SeqCst);
        write(
            &mut ws,
            json!({"type":"stop_thread","reqId":"small","clientRequestId":"small","threadId":"t"}),
        )
        .await;
        let small = read_until(&mut ws, |v| v["reqId"] == "small").await;
        assert_eq!(small["ok"], true, "{small}");
    }

    /// C5-28: the refusal's warning names the frame type, its size and its ids, never the
    /// content. A direct call on this thread, so the capture does not depend on which task logs.
    #[test]
    fn an_over_cap_frame_is_logged_without_its_content() {
        let (log, _guard) = WarnLog::capture();
        assert_an_over_cap_answer_is_logged_without_its_content(&log);
    }

    /// The flake behind the test above (lane G, goat2 03e13d051347): the capture is the only
    /// dispatcher and another thread, with no subscriber, hits the warning's callsite first.
    /// Without [interest_keeper] tracing caches `never` for it and the capture stays empty.
    /// Deterministic only in a process where nothing hit the callsite yet:
    /// `cargo test -p goat2-host --lib -- --exact ws::tests::the_over_cap_warning_is_captured_after_another_thread_registers_it`.
    #[test]
    fn the_over_cap_warning_is_captured_after_another_thread_registers_it() {
        let (log, _guard) = WarnLog::capture();
        std::thread::spawn(|| {
            over_cap_refusal(Some("command_result"), 0, None, Some("elsewhere".into()));
        })
        .join()
        .unwrap();
        assert_an_over_cap_answer_is_logged_without_its_content(&log);
    }

    /// C5-28: a frame exactly at the cap goes out whole.
    #[tokio::test]
    async fn a_frame_exactly_at_the_cap_goes_out() {
        let (_dir, host, url) = setup().await;
        let id_bytes = limits::HOST_FRAME_MAX_BYTES - stop_answer_overhead("at");
        host.answer_bytes
            .store(id_bytes, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"stop_thread","reqId":"at","clientRequestId":"at","threadId":"t"}),
        )
        .await;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .expect("the answer within 10 s")
                .unwrap()
                .unwrap();
            let text = msg.to_text().unwrap();
            let v: Value = serde_json::from_str(text).unwrap();
            if v["reqId"] == "at" {
                assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES);
                assert_eq!(v["ok"], true);
                assert_eq!(v["value"]["threadId"].as_str().unwrap().len(), id_bytes);
                break;
            }
        }
    }

    /// C5-28: a request answered by its own frame (read_page's page) whose first line alone is
    /// over the cap is never cut: the request gets an error with its reqId (payload_too_large),
    /// which settles the client's waiter, and the connection goes on.
    #[tokio::test]
    async fn a_read_page_answer_over_the_cap_is_an_error_with_its_req_id() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        let mut line = host.store.read_after(&id, 0).unwrap().remove(0);
        line.event = LogEvent::ThreadChanged(Box::new(ThreadChanged {
            title: Some("x".repeat(limits::HOST_FRAME_MAX_BYTES)),
            ..Default::default()
        }));
        *host.store_override.lock().unwrap() = Some(Arc::new(Racing {
            inner: host.store.clone(),
            trigger: u64::MAX,
            then: std::sync::Mutex::new(None),
            epochs: std::sync::Mutex::new(Vec::new()),
            page: std::sync::Mutex::new(Some((vec![line], false))),
        }));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"read_page","reqId":"p","threadId":"t","before":100,"limit":10}),
        )
        .await;
        assert_eq!(
            read_until_slow(&mut ws, |v| v["reqId"] == "p").await,
            json!({"type":"error","reqId":"p","code":"payload_too_large","message":ANSWER_TOO_LARGE})
        );
        write(
            &mut ws,
            json!({"type":"read_page","reqId":"p2","threadId":"t","before":100,"limit":10}),
        )
        .await;
        let page = read_until(&mut ws, |v| v["reqId"] == "p2").await;
        assert_eq!(page["type"], "page", "{page}");
        assert_eq!(page["lines"].as_array().unwrap().len(), 1, "{page}");
    }

    /// C5-28 rule 4 with C5-20: an inbox part over the cap is never sent and never skipped. The
    /// parts before it go out, then the payload_too_large error for the subId, then nothing more
    /// on that subId: its task has ended (it holds no inbox receiver any more), so no later part
    /// and no later list can come; a new subscription gets the list.
    #[tokio::test]
    async fn an_inbox_part_over_the_cap_ends_the_snapshot_and_the_subscription() {
        let (_dir, host, url) = setup().await;
        host.serves_inbox
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
        )
        .await;
        assert!(inbox_ids(&read(&mut ws).await).is_empty());
        let pad = "q".repeat(limits::HOST_FRAME_MAX_BYTES);
        let _ = host.inbox.send_replace(Ok(Arc::new(
            vec![
                decision("before", "a"),
                decision("over_cap", &pad),
                decision("after", "b"),
            ]
            .into(),
        )));
        let part0 = read_until_slow(&mut ws, |v| v["subId"] == "in").await;
        assert_eq!(part0["type"], "inbox", "{part0}");
        assert_eq!(part0["part"]["index"], 0, "{part0}");
        assert_eq!(part0["part"]["last"], false, "{part0}");
        assert_eq!(inbox_ids(&part0), ["before"]);
        assert_eq!(
            read_until_slow(&mut ws, |v| v["subId"] == "in").await,
            over_cap_error("in")
        );
        // The subscription's task ended: it dropped its receiver (bounded wait, 10 s).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while host.inbox.receiver_count() > 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the inbox subscription still runs after its refusal"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("later", "")].into())));
        let rest = frames_for_before_a_command(&mut ws, "in", "q").await;
        assert!(rest.is_empty(), "frames after the refusal: {rest:?}");
        write(
            &mut ws,
            json!({"type":"subscribe_inbox","subId":"in2","acceptParts":true}),
        )
        .await;
        let again = read_until(&mut ws, |v| v["subId"] == "in2").await;
        assert_eq!(inbox_ids(&again), ["later"]);
    }

    fn attention_event(sequence: u64, pad: &str) -> goat2_contracts::ChannelAttentionEvent {
        goat2_contracts::ChannelAttentionEvent {
            bot_id: "bot".into(),
            thread_id: ThreadId::from("t"),
            request_id: None,
            request: None,
            event_id: format!("t:1:finished:{sequence}"),
            sequence,
            kind: goat2_contracts::ChannelAttentionKind::Finished,
            generation: 1,
            occurred_at: "2026-11-30T00:00:00Z".into(),
            bot_name: format!("GOAT{pad}"),
        }
    }

    /// Adds events `from..=to` to the fake's attention log and wakes the feed.
    fn add_attention(host: &Fake, from: u64, to: u64, pad: &str) {
        let mut events = host.attention.lock().unwrap();
        events.extend((from..=to).map(|s| attention_event(s, pad)));
        host.attention_seq.send_replace(to);
    }

    fn sequences(frame: &Value) -> Vec<u64> {
        frame["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["sequence"].as_u64().unwrap())
            .collect()
    }

    /// Attention frames until the answer to a stop_thread sent now (after giving the feed time
    /// to send what it would).
    async fn attention_frames_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
        tokio::time::sleep(Duration::from_millis(100)).await;
        write(
            ws,
            json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
        )
        .await;
        let mut frames = Vec::new();
        loop {
            let v = read(ws).await;
            if v["type"] == "command_result" && v["reqId"] == req {
                return frames;
            }
            if v["type"] == "attention" || v["subId"] == "att" {
                frames.push(v);
            }
        }
    }

    /// subscribe_attention (docs/structure/71 I-2): every stored event in pages, oldest first; from
    /// afterSequence when given; then each new event once; nothing for a wake without new
    /// events; a second subscribe with the same subId replaces the first; nothing after
    /// unsubscribe.
    #[tokio::test]
    async fn attention_pages_then_live_events_without_repeats() {
        let (_dir, host, url) = setup().await;
        host.serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 1, 120, "");
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
        let pages: Vec<Vec<u64>> = [
            read(&mut ws).await,
            read(&mut ws).await,
            read(&mut ws).await,
        ]
        .iter()
        .inspect(|f| {
            assert_eq!(
                (&f["type"], &f["subId"]),
                (&json!("attention"), &json!("att"))
            )
        })
        .map(sequences)
        .collect();
        assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), [50, 50, 20]);
        assert_eq!(pages.concat(), (1..=120).collect::<Vec<u64>>());
        assert!(
            attention_frames_before_a_command(&mut ws, "q1")
                .await
                .is_empty()
        );

        add_attention(&host, 121, 121, "");
        assert_eq!(sequences(&read(&mut ws).await), [121]);
        // A wake with nothing new sends nothing.
        host.attention_seq.send_replace(121);
        assert!(
            attention_frames_before_a_command(&mut ws, "q2")
                .await
                .is_empty()
        );

        // From afterSequence, on a second subscription id.
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":"att2","afterSequence":110}),
        )
        .await;
        let from = read(&mut ws).await;
        assert_eq!(from["subId"], "att2");
        assert_eq!(sequences(&from), (111..=121).collect::<Vec<u64>>());
        write(&mut ws, json!({"type":"unsubscribe","subId":"att2"})).await;

        // Replacing "att" (after 121): the old one ends, the new one sends each event once.
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":"att","afterSequence":121}),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        add_attention(&host, 122, 122, "");
        let frames = attention_frames_before_a_command(&mut ws, "q3").await;
        assert_eq!(
            frames.iter().map(sequences).collect::<Vec<_>>(),
            [vec![122]]
        );

        write(&mut ws, json!({"type":"unsubscribe","subId":"att"})).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        add_attention(&host, 123, 123, "");
        assert!(
            attention_frames_before_a_command(&mut ws, "q4")
                .await
                .is_empty()
        );
    }

    /// A host that serves no attention feed (watch_attention None) refuses with the subId.
    #[tokio::test]
    async fn attention_without_a_feed_is_refused_with_its_sub_id() {
        let (_dir, _host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":"att","afterSequence":3}),
        )
        .await;
        let err = read(&mut ws).await;
        assert_eq!(err["type"], "error", "{err}");
        assert_eq!(err["code"], "not_available", "{err}");
        assert_eq!(err["subId"], "att", "{err}");
    }

    /// A client that stops reading while 2,000 events (about 1 KB each) are written: the feed
    /// stops reading pages once the queue is half full (no backlog), and once the client reads
    /// again it gets every event exactly once, in order, resuming after the last one it was sent.
    #[tokio::test]
    async fn a_slow_attention_client_catches_up_without_gaps_or_repeats() {
        let (_dir, host, url) = setup_with_options(WsOptions {
            queue_cap_bytes: 64 * 1024,
            ..WsOptions::default()
        })
        .await;
        host.serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect_slow_reader(&url).await;
        write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
        let pad = "x".repeat(1000);
        const EVENTS: u64 = 2000;
        for s in (1..=EVENTS).step_by(10) {
            add_attention(&host, s, s + 9, &pad);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let served = host
            .attention_served
            .load(std::sync::atomic::Ordering::SeqCst);
        assert!(
            served < EVENTS / 2,
            "events up to {served} of {EVENTS} were read for a client that does not read"
        );
        let mut seen = Vec::new();
        while seen.last() != Some(&EVENTS) {
            let frame = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .expect("the feed never caught up")
                .unwrap()
                .unwrap();
            let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if frame["type"] == "attention" {
                seen.extend(sequences(&frame));
            }
        }
        assert_eq!(seen, (1..=EVENTS).collect::<Vec<u64>>());
    }

    /// Attention review r1 P2: a page read that fails (a panic in the store read) ends the
    /// subscription with a store_error for its subId instead of leaving it silent; the
    /// connection goes on.
    #[tokio::test]
    async fn a_failed_attention_read_ends_the_subscription_with_an_error() {
        let (_dir, host, url) = setup().await;
        host.serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 1, 3, "");
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
        assert_eq!(sequences(&read(&mut ws).await), [1, 2, 3]);
        host.attention_fails
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 4, 4, "");
        let err = read(&mut ws).await;
        assert_eq!(err["type"], "error", "{err}");
        assert_eq!(err["subId"], "att", "{err}");
        assert_eq!(err["code"], "store_error", "{err}");
        host.attention_fails
            .store(false, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 5, 5, "");
        assert!(
            attention_frames_before_a_command(&mut ws, "q")
                .await
                .is_empty()
        );
    }

    /// C5-22: events the host pruned before a subscription got them arrive as `gap {from, to}`
    /// on the next frame, measured from the client's position (its afterSequence, 0 included, or
    /// the last sent event): once for a live subscription that fell behind, for a cursor below
    /// the retention floor, and with no events when every later event aged out; never without a
    /// position, never when nothing was lost.
    #[tokio::test]
    async fn attention_gaps_report_pruned_events() {
        let (_dir, host, url) = setup().await;
        host.serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 1, 3, "");
        let mut ws = connect(&url).await;
        let gap_of = |frame: &Value| -> Option<(u64, u64)> {
            frame
                .get("gap")
                .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
        };
        // No afterSequence: every kept event, no gap.
        write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
        let first = read(&mut ws).await;
        assert_eq!((sequences(&first), gap_of(&first)), (vec![1, 2, 3], None));
        // Nothing pruned: contiguous events, no gap.
        add_attention(&host, 4, 4, "");
        let next = read(&mut ws).await;
        assert_eq!((sequences(&next), gap_of(&next)), (vec![4], None));
        // 5..=9 pruned (retention drops the oldest first, so 1..=9 go) before this live
        // subscription got them: exactly one gap, then the kept events, then contiguous events
        // without a gap.
        add_attention(&host, 5, 12, "");
        host.attention.lock().unwrap().retain(|e| e.sequence >= 10);
        host.attention_lost.lock().unwrap().push((1, 9));
        host.attention_seq.send_replace(12);
        let frames = attention_frames_before_a_command(&mut ws, "q1").await;
        let gaps: Vec<_> = frames.iter().filter_map(gap_of).collect();
        assert_eq!(gaps, [(5, 9)], "{frames:?}");
        let sent: Vec<u64> = frames.iter().flat_map(sequences).collect();
        assert_eq!(sent, [10, 11, 12]);
        add_attention(&host, 13, 13, "");
        let next = read(&mut ws).await;
        assert_eq!((sequences(&next), gap_of(&next)), (vec![13], None));
        // Sequences skipped without pruning (a block lost to a failed append or a restart: 14
        // and 15 were never events) are no gap: the store's oldest kept is the measure.
        add_attention(&host, 16, 16, "");
        let next = read(&mut ws).await;
        assert_eq!((sequences(&next), gap_of(&next)), (vec![16], None));
        // An explicit cursor below the retention floor (0 included) gets a gap to the oldest kept.
        host.attention.lock().unwrap().retain(|e| e.sequence >= 10);
        for (sub, after) in [("two", 2u64), ("zero", 0)] {
            write(
                &mut ws,
                json!({"type":"subscribe_attention","subId":sub,"afterSequence":after}),
            )
            .await;
            let frame = read(&mut ws).await;
            assert_eq!(frame["subId"], sub);
            assert_eq!(
                (sequences(&frame), gap_of(&frame)),
                (vec![10, 11, 12, 13, 16], Some((after + 1, 9)))
            );
        }
        // Every event after the cursor aged out: a gap with no events (up to the newest sequence
        // ever handed out), and nothing more until a new event.
        host.attention.lock().unwrap().clear();
        host.attention_lost.lock().unwrap().push((10, 16));
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":"aged","afterSequence":12}),
        )
        .await;
        let aged = read(&mut ws).await;
        assert_eq!(aged["subId"], "aged");
        assert_eq!((sequences(&aged), gap_of(&aged)), (vec![], Some((13, 16))));
        // Without a cursor an emptied store sends nothing at all.
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":"none"}),
        )
        .await;
        let quiet = attention_frames_before_a_command(&mut ws, "q2").await;
        assert!(
            !quiet
                .iter()
                .any(|f| f["subId"] == "none" || f["subId"] == "aged"),
            "{quiet:?}"
        );
    }

    /// C5-20: a snapshot in parts is never abandoned: a list published while one is on its way
    /// comes after that snapshot's last part, with no other inbox frame of the subscription in
    /// between. One deadline per phase (no per-frame timeout).
    #[tokio::test]
    async fn an_inbox_snapshot_in_parts_is_finished_before_the_next_list() {
        const PHASE: Duration = Duration::from_secs(30);
        let (_dir, host, url) = setup().await;
        host.serves_inbox
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
        )
        .await;
        let phase = tokio::time::Instant::now() + PHASE;
        let first = read_by(&mut ws, phase, || "no first list".into()).await;
        assert!(inbox_ids(&first).is_empty());
        let pad = "x".repeat(16 * 1024);
        let _ = host.inbox.send_replace(Ok(Arc::new(
            (0..300)
                .map(|n| decision(&format!("a{n:03}"), &pad))
                .collect::<Vec<_>>()
                .into(),
        )));
        let phase = tokio::time::Instant::now() + PHASE;
        let part0 = read_by(&mut ws, phase, || "no first part".into()).await;
        assert_eq!(part0["part"]["index"], 0, "{}", part0["part"]);
        assert_eq!(part0["part"]["last"], false);
        let snapshot = part0["part"]["snapshotId"].clone();
        // B is published while A's other parts are on their way.
        let _ = host
            .inbox
            .send_replace(Ok(Arc::new(vec![decision("b", "")].into())));
        let mut a_ids = inbox_ids(&part0);
        let mut next = 1;
        loop {
            let frame = read_by(&mut ws, phase, || "A never finished".into()).await;
            assert_eq!(frame["type"], "inbox", "{frame}");
            assert_eq!(frame["part"]["snapshotId"], snapshot, "A was interrupted");
            assert_eq!(frame["part"]["index"], next, "A's parts out of order");
            a_ids.extend(inbox_ids(&frame));
            next += 1;
            if frame["part"]["last"] == true {
                break;
            }
        }
        assert_eq!(a_ids.len(), 300);
        let b = read_by(&mut ws, phase, || "B never came".into()).await;
        assert_eq!(b["type"], "inbox", "{b}");
        assert_ne!(b["part"]["snapshotId"], snapshot);
        assert_eq!(inbox_ids(&b), ["b"]);
    }

    /// Lane E decision on C5-22: a gap covers only lost events (removed by retention or dropped
    /// from the store's queue), never numbers a lost reservation block skipped. A client at 1
    /// whose event 1 aged out while a restart skipped 2..=128 gets no gap, then event 129; a
    /// client at 1 whose event 2 was dropped from the queue gets gap {2, 2}, then event 3.
    #[tokio::test]
    async fn attention_gaps_follow_lost_events_not_skipped_numbers() {
        let gap_of = |frame: &Value| -> Option<(u64, u64)> {
            frame
                .get("gap")
                .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
        };
        let (_dir, host, url) = setup().await;
        host.serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 1, 1, "");
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":"skip"}),
        )
        .await;
        assert_eq!(sequences(&read(&mut ws).await), [1]);
        // A restart skipped 2..=128 (never events); event 1 aged out; 129 is kept.
        host.attention.lock().unwrap().clear();
        host.attention_lost.lock().unwrap().push((1, 1));
        add_attention(&host, 129, 129, "");
        let next = read(&mut ws).await;
        assert_eq!((sequences(&next), gap_of(&next)), (vec![129], None));

        let (_dir2, host2, url2) = setup().await;
        host2
            .serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host2, 1, 3, "");
        // Event 2 was dropped from the store's queue.
        host2.attention.lock().unwrap().retain(|e| e.sequence != 2);
        host2.attention_lost.lock().unwrap().push((2, 2));
        let mut ws2 = connect(&url2).await;
        write(
            &mut ws2,
            json!({"type":"subscribe_attention","subId":"drop","afterSequence":1}),
        )
        .await;
        let frame = read(&mut ws2).await;
        assert_eq!((sequences(&frame), gap_of(&frame)), (vec![3], Some((2, 2))));
    }

    /// Review r1 (C5-22): a loss inside what would be one page is reported where it is (the page
    /// stops before it: events 1, then gap {2, 2} with 3), and a drop after skipped numbers is a
    /// gap only for the dropped number (1, then 129 with no gap for the skipped 2..=128, then gap
    /// {130, 130} with 131).
    #[tokio::test]
    async fn attention_gaps_sit_where_events_were_lost() {
        let gap_of = |frame: &Value| -> Option<(u64, u64)> {
            frame
                .get("gap")
                .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
        };
        let (_dir, host, url) = setup().await;
        host.serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 1, 3, "");
        host.attention.lock().unwrap().retain(|e| e.sequence != 2);
        host.attention_lost.lock().unwrap().push((2, 2));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":"in","afterSequence":0}),
        )
        .await;
        let first = read(&mut ws).await;
        assert_eq!((sequences(&first), gap_of(&first)), (vec![1], None));
        let second = read(&mut ws).await;
        assert_eq!(
            (sequences(&second), gap_of(&second)),
            (vec![3], Some((2, 2)))
        );

        let (_dir2, host2, url2) = setup().await;
        host2
            .serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host2, 1, 1, "");
        add_attention(&host2, 129, 131, "");
        host2
            .attention
            .lock()
            .unwrap()
            .retain(|e| e.sequence != 130);
        host2.attention_lost.lock().unwrap().push((130, 130));
        let mut ws2 = connect(&url2).await;
        write(
            &mut ws2,
            json!({"type":"subscribe_attention","subId":"skip","afterSequence":1}),
        )
        .await;
        let first = read(&mut ws2).await;
        assert_eq!((sequences(&first), gap_of(&first)), (vec![129], None));
        let second = read(&mut ws2).await;
        assert_eq!(
            (sequences(&second), gap_of(&second)),
            (vec![131], Some((130, 130)))
        );
    }

    /// P2-E's page_after (goat2 020a96eccc0): the next lost range is the gap even when only
    /// never-used numbers lie between (position 5, range 1001..=1002, kept 1003: gap (1001, 1002)
    /// with [1003]); a page can be a gap with no events, and the feed moves past it (ranges
    /// 2..=3 and 10..=11, kept 12: gap (2, 3) alone, then gap (10, 11) with [12], each page
    /// read once).
    #[tokio::test]
    async fn attention_gap_only_pages_move_the_position() {
        let gap_of = |frame: &Value| -> Option<(u64, u64)> {
            frame
                .get("gap")
                .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
        };
        let (_dir, host, url) = setup().await;
        host.serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 1003, 1003, "");
        host.attention_lost.lock().unwrap().push((1001, 1002));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":"far","afterSequence":5}),
        )
        .await;
        let far = read(&mut ws).await;
        assert_eq!(
            (sequences(&far), gap_of(&far)),
            (vec![1003], Some((1001, 1002)))
        );

        let (_dir2, host2, url2) = setup().await;
        host2
            .serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host2, 12, 12, "");
        host2
            .attention_lost
            .lock()
            .unwrap()
            .extend([(2, 3), (10, 11)]);
        let mut ws2 = connect(&url2).await;
        write(
            &mut ws2,
            json!({"type":"subscribe_attention","subId":"two","afterSequence":1}),
        )
        .await;
        let frames = attention_frames_before_a_command(&mut ws2, "q").await;
        let seen: Vec<_> = frames.iter().map(|f| (sequences(f), gap_of(f))).collect();
        assert_eq!(
            seen,
            [(vec![], Some((2, 3))), (vec![12], Some((10, 11)))],
            "{frames:?}"
        );
        // Positions 1, 3 and 11 are each read once (the last read finds nothing new).
        assert_eq!(
            host2
                .attention_reads
                .load(std::sync::atomic::Ordering::SeqCst),
            3
        );
    }

    /// Review (C5-22): a subscription without afterSequence drops the store's gap but still
    /// moves past it: lost 1, skipped 2..=128, lost 129, kept 130 -> one frame [130], no gap
    /// (the gap-only first page is skipped, never repeated).
    #[tokio::test]
    async fn attention_without_a_cursor_moves_past_a_gap_only_page() {
        let (_dir, host, url) = setup().await;
        host.serves_attention
            .store(true, std::sync::atomic::Ordering::SeqCst);
        add_attention(&host, 130, 130, "");
        host.attention_lost
            .lock()
            .unwrap()
            .extend([(1, 1), (129, 129)]);
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_attention","subId":"all"})).await;
        let frames = attention_frames_before_a_command(&mut ws, "q").await;
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(sequences(&frames[0]), [130]);
        assert!(frames[0].get("gap").is_none(), "{}", frames[0]);
    }

    #[tokio::test]
    async fn browser_owner_metadata_is_never_forwarded() {
        let (_dir, host, url) = setup().await;
        host.screen_relay.set_environment("env".into());
        let credential = host.screen_relay.credential_for_host_json().to_owned();
        let mut desktop = connect(&url).await;
        write(&mut desktop, json!({"type":"desktop_screen_attach","reqId":"a","version":2,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":credential})).await;
        assert_eq!(
            read_until(&mut desktop, |f| f["type"] == "command_result").await["ok"],
            true
        );
        let mut subscriber = connect(&url).await;
        write(
            &mut subscriber,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        read_until(&mut subscriber, |f| {
            f["type"] == "browser_tab_owners_caught_up"
        })
        .await;
        for (controller, owner) in [("agent", "agent"), ("human", "person"), ("none", "unknown")] {
            write(&mut desktop, json!({"type":"screen_tab_event", "threadKey":"env:t", "tabRef":{"threadId":"env:t", "tabId":"tab", "generation":1}, "kind":"state", "controller":controller, "title":"Example", "url":"https://example.test/"})).await;
            let received = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let message = subscriber.next().await.unwrap().unwrap();
                    let frame: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                    if frame["type"] == "browser_tab_owner" {
                        break frame;
                    }
                }
            })
            .await;
            assert!(
                received.is_ok(),
                "desktop owner event must reach the subscriber"
            );
            let received = received.unwrap();
            assert_eq!(received["owner"], owner);
            assert!(
                received.get("title").is_none(),
                "live owner must omit title"
            );
            assert!(received.get("url").is_none(), "live owner must omit URL");
        }
    }

    /// P3-S relay: desktop_screen_attach is answered from the raw frame, credential first and
    /// then version (a missing credential is not_authorized, never a parse error), and nothing of
    /// the frame is echoed. Replies count only from the attached connection, and a newer attach
    /// replaces the older one, whose request in flight ends without an answer.
    #[tokio::test]
    async fn the_desktop_screen_relay_attaches_with_its_credential_only() {
        use crate::screen::relay::{TabPort, TabSend};
        use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenTabOutcome, ScreenTabRequest};
        let (_dir, host, url) = setup().await;
        host.screen_relay.set_environment("env".into());
        let credential = host.screen_relay.credential_for_host_json().to_owned();
        let wrong = crate::screen::relay::new_credential();
        let epoch = "0123456789abcdef0123456789abcdef";
        let attach = |req: &str, version: Value, credential: Option<&str>| {
            let mut frame =
                json!({"type":"desktop_screen_attach","reqId":req,"version":version,"epoch":epoch});
            if let Some(c) = credential {
                frame["relayCredential"] = json!(c);
            }
            frame
        };
        async fn answer(ws: &mut Socket, frame: Value) -> Value {
            write(ws, frame).await;
            read_until(ws, |f| f["type"] == "command_result").await
        }
        let mut ws = connect(&url).await;
        for (req, version, sent, reason) in [
            ("a1", json!(2), None, "not_authorized"),
            ("a2", json!(7), Some(wrong.as_str()), "not_authorized"),
            (
                "a3",
                json!(1),
                Some(credential.as_str()),
                "version_unsupported",
            ),
        ] {
            let result = answer(&mut ws, attach(req, version, sent)).await;
            assert_eq!(result["reqId"], req);
            assert_eq!(result["ok"], false);
            assert_eq!(result["error"]["reason"], reason, "{result}");
            assert!(
                !result.to_string().contains(&credential) && !result.to_string().contains(&wrong)
            );
        }
        assert!(!host.screen_relay.is_attached());
        let result = answer(&mut ws, attach("a4", json!(2), Some(&credential))).await;
        assert_eq!(result["ok"], true, "{result}");
        assert!(!result.to_string().contains(&credential));

        let open = || ScreenTabRequest::Open {
            url: ScreenRelayUrl::new("http://localhost:3000").unwrap(),
        };
        let deadline = || tokio::time::Instant::now() + Duration::from_secs(5);
        let relay = host.screen_relay.clone();
        let sent =
            tokio::spawn(async move { relay.send(&ThreadId::from("t"), open(), deadline()).await });
        let request = read_until(&mut ws, |f| f["type"] == "screen_tab_request").await;
        assert_eq!(request["threadKey"], "env:t", "{request}");
        assert_eq!(request["request"]["op"], "open");
        let reply = json!({"type":"screen_tab_reply","id":request["id"],"outcome":{"kind":"ok"}});

        let mut other = connect(&url).await;
        write(&mut other, reply.clone()).await;
        let refused = read_until(&mut other, |f| f["type"] == "error").await;
        assert_eq!(refused["code"], "not_authorized");
        write(&mut ws, reply).await;
        assert!(matches!(
            sent.await.unwrap(),
            TabSend::Answered(ScreenTabOutcome::Ok { .. })
        ));

        let relay = host.screen_relay.clone();
        let pending =
            tokio::spawn(async move { relay.send(&ThreadId::from("t"), open(), deadline()).await });
        read_until(&mut ws, |f| f["type"] == "screen_tab_request").await;
        let result = answer(&mut other, attach("b1", json!(2), Some(&credential))).await;
        assert_eq!(result["ok"], true, "{result}");
        assert!(matches!(pending.await.unwrap(), TabSend::NoAnswer));
        drop(ws);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            host.screen_relay.is_attached(),
            "the replaced connection's close keeps the newer one"
        );
        drop(other);
        let deadline_end = tokio::time::Instant::now() + Duration::from_secs(5);
        while host.screen_relay.is_attached() {
            assert!(
                tokio::time::Instant::now() < deadline_end,
                "the closed attachment detaches"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Review r2 P1 (05a7a2cd): a relay request whose write is still stuck at its deadline (the
    /// desktop stopped reading) never completes late: the host drops the connection, and every
    /// request ends without an answer or unsent (none answered).
    #[tokio::test]
    async fn a_relay_write_stuck_past_its_deadline_drops_the_connection() {
        use crate::screen::relay::{TabPort, TabSend};
        use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenTabRequest};
        let (_dir, host, url) = setup().await;
        host.screen_relay.set_environment("env".into());
        let credential = host.screen_relay.credential_for_host_json().to_owned();
        let mut ws = connect_slow_reader(&url).await;
        write(
            &mut ws,
            json!({"type":"desktop_screen_attach","reqId":"a","version":2,
            "epoch":"0123456789abcdef0123456789abcdef","relayCredential":credential}),
        )
        .await;
        let attached = read_until(&mut ws, |f| f["type"] == "command_result").await;
        assert_eq!(attached["ok"], true, "{attached}");
        // From here the desktop reads nothing. Requests go out in waves until one write is stuck
        // past its deadline and the host drops the connection: a loaded machine may admit only a
        // few frames per wave, and those can all fit in the socket buffers (E2 flake, load 40),
        // so the test keeps adding bytes rather than assume the first burst fills every buffer.
        let long = format!("http://x.test/{}", "a".repeat(7_900));
        let gone_by = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut sends = Vec::new();
        while host.screen_relay.is_attached() {
            assert!(
                tokio::time::Instant::now() < gone_by,
                "the host drops a connection whose relay write outlived its deadline"
            );
            let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
            sends.extend((0..200).map(|_| {
                let relay = host.screen_relay.clone();
                let url = ScreenRelayUrl::new(long.clone()).unwrap();
                tokio::spawn(async move {
                    relay
                        .send(
                            &ThreadId::from("t"),
                            ScreenTabRequest::Open { url },
                            deadline,
                        )
                        .await
                })
            }));
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        // None is answered: unwritten (NotSent), written but unanswered (NoAnswer), or sent after
        // the drop to a host with no desktop attached (Unavailable, nothing sent).
        for send in sends {
            let ended = send.await.unwrap();
            assert!(
                matches!(
                    ended,
                    TabSend::NoAnswer | TabSend::NotSent | TabSend::Unavailable
                ),
                "{ended:?}"
            );
        }
        drop(ws);
    }

    fn test_fleet_machine(
        node_id: &str,
        name: &str,
        running: u32,
        attention: u32,
        cpu_percent: u32,
    ) -> goat2_contracts::FleetMachine {
        goat2_contracts::FleetMachine {
            status: goat2_contracts::MachineStatus {
                machine: MachineRef {
                    node_id: node_id.into(),
                    name: name.into(),
                },
                state: goat2_contracts::MachineState::Online,
                enabled: None,
                path: Some(goat2_contracts::MachinePath::Direct),
                direct_route: None,
                link: None,
                last_seen_at: Some("2026-12-01T12:00:00Z".into()),
                version: Some("0.9.0".into()),
            },
            sample: Some(goat2_contracts::HostSample {
                cpu_percent,
                memory_used_bytes: 1024 * 1024 * (cpu_percent as u64 + 1),
                memory_total_bytes: 16 * 1024 * 1024 * 1024,
                load_per_core: Some(0.5),
                disk: goat2_contracts::HostDiskPressure {
                    level: goat2_contracts::HostPressureLevel::Ok,
                    since: "2026-12-01T12:00:00Z".into(),
                    available_bytes: 100_000_000_000,
                    total_bytes: 200_000_000_000,
                },
                max_threads: Some(16),
                heavy_slots: 2,
                pressure: goat2_contracts::HostPressure {
                    level: goat2_contracts::HostPressureLevel::Ok,
                    hard_hold: None,
                    since: "2026-12-01T12:00:00Z".into(),
                    reasons: Vec::new(),
                    load_per_core: Some(0.5),
                    event_loop_delay_ms: Some(1),
                },
                admission: goat2_contracts::HostAdmission {
                    running,
                    waiting: attention,
                    waiting_thread_ids: Vec::new(),
                    max_runs: None,
                },
                folders_not_responding: Vec::new(),
            }),
            cached: None,
            work: Some(goat2_contracts::FleetMachineWork {
                running,
                attention,
                agents: if running > 0 {
                    vec![goat2_contracts::FleetAgentWork {
                        instance_id: "codex".into(),
                        running,
                        attention,
                    }]
                } else {
                    Vec::new()
                },
            }),
        }
    }

    #[test]
    fn project_fleet_summary_falls_back_to_sample_admission_and_omits_unknown_counts() {
        let mut m_b = test_fleet_machine("node-b", "Node B", 3, 2, 20);
        m_b.work = None; // exercises admission fallback (running + waiting)
        let mut m_c = test_fleet_machine("node-c", "Node C", 0, 0, 0);
        m_c.work = None;
        m_c.sample = None; // unknown counts stay None, never fabricated 0
        let m_a = test_fleet_machine("node-a", "Node A", 2, 1, 10);
        let snap = goat2_contracts::FleetSnapshot {
            machines: vec![m_c, m_b, m_a],
            alerts: Vec::new(),
            relay: None,
        };
        let (summaries, alerts) = super::project_fleet_summary(&snap);
        assert_eq!(alerts, 0);
        assert_eq!(summaries.len(), 3);
        assert_eq!(summaries[0].machine.node_id, "node-a");
        assert_eq!(summaries[0].running, Some(2));
        assert_eq!(summaries[0].waiting, Some(1));
        assert_eq!(summaries[0].threads, Some(3));
        assert_eq!(summaries[0].agents, Some(1));
        assert_eq!(summaries[1].machine.node_id, "node-b");
        assert_eq!(summaries[1].running, Some(3));
        assert_eq!(summaries[1].waiting, Some(2));
        assert_eq!(summaries[1].threads, Some(5));
        assert_eq!(summaries[1].agents, None);
        assert_eq!(summaries[2].machine.node_id, "node-c");
        assert_eq!(summaries[2].running, None);
        assert_eq!(summaries[2].waiting, None);
        assert_eq!(summaries[2].threads, None);
        assert_eq!(summaries[2].agents, None);
    }

    fn test_machine_usage(node: &str, used: f64) -> goat2_contracts::FleetMachineUsage {
        let usage: goat2_contracts::ProviderWireUsage = serde_json::from_value(json!({
            "providerInstanceId": "codex",
            "checkedAt": "2026-12-05T10:00:00Z",
            "windows": [{"id": "weekly", "kind": "weekly", "label": "Weekly", "usedPercent": used}],
            "accountKey": "acct1_209ea5a025a585fb35f58fc2277231cf",
            "accountLabel": "d\u{2022}\u{2022}\u{2022}@example.com"
        }))
        .unwrap();
        goat2_contracts::FleetMachineUsage {
            machine: MachineRef {
                node_id: node.into(),
                name: node.into(),
            },
            state: goat2_contracts::MachineState::Online,
            last_seen_at: None,
            providers: vec![goat2_contracts::FleetProviderUsage {
                instance_id: "codex".into(),
                driver: "codex".into(),
                display_name: None,
                usage,
            }],
        }
    }

    /// Lane goat2_p6_fleet_usage: a host that does not serve the feed refuses it.
    #[tokio::test]
    async fn subscribe_fleet_usage_is_refused_where_not_served() {
        let (_dir, host, url) = setup().await;
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
            machines: Vec::new(),
            alerts: Vec::new(),
            relay: None,
        }));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type": "subscribe_fleet_usage", "subId": "fu"}),
        )
        .await;
        let refused = read_until(&mut ws, |f| f["type"] == "error" && f["subId"] == "fu").await;
        assert_eq!(refused["code"], "not_available", "{refused}");
    }

    /// Lane goat2_p6_fleet_usage: 100 machines go out whole once; then a wake that changes no
    /// reading sends nothing, one machine's new reading sends that machine alone, and a machine
    /// whose readings went is removed.
    #[tokio::test]
    async fn subscribe_fleet_usage_100_machines_sends_only_changed_machines() {
        let (_dir, host, url) = setup().await;
        let fleet = |changed: Option<u32>, dropped: Option<u32>| {
            (0..100u32)
                .filter(|i| Some(*i) != dropped)
                .map(|i| {
                    let used = if Some(i) == changed { 90.0 } else { 10.0 };
                    test_machine_usage(&format!("node-{i:03}"), used)
                })
                .collect::<Vec<_>>()
        };
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
            machines: Vec::new(),
            alerts: Vec::new(),
            relay: None,
        }));
        *host.fleet_usage.lock().unwrap() = Some(Ok(fleet(None, None)));
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type": "subscribe_fleet_usage", "subId": "fu"}),
        )
        .await;
        let first = read_until(&mut ws, |f| {
            f["type"] == "fleet_usage" && f["subId"] == "fu"
        })
        .await;
        assert_eq!(first["seq"], 1);
        let machines = first["machines"].as_array().unwrap();
        assert_eq!(machines.len(), 100);
        assert_eq!(machines[0]["machine"]["nodeId"], "node-000");
        assert_eq!(
            machines[0]["providers"][0]["usage"]["accountKey"],
            "acct1_209ea5a025a585fb35f58fc2277231cf"
        );
        let whole_bytes = first.to_string().len();
        assert!(
            whole_bytes < 100 * 1024,
            "100 machines in {whole_bytes} bytes"
        );

        // Unchanged readings: wakes send nothing (the next delta is seq 2), also when every
        // machine was just read again (lastSeenAt moves on each 15 s status read; review r1 P1).
        host.host_status_tick.send_modify(|n| *n += 1);
        let mut seen_again = fleet(None, None);
        for machine in &mut seen_again {
            machine.last_seen_at = Some("2026-12-05T10:00:15Z".into());
        }
        *host.fleet_usage.lock().unwrap() = Some(Ok(seen_again));
        host.host_status_tick.send_modify(|n| *n += 1);
        tokio::time::sleep(Duration::from_millis(50)).await;

        *host.fleet_usage.lock().unwrap() = Some(Ok(fleet(Some(42), None)));
        host.host_status_tick.send_modify(|n| *n += 1);
        let delta = read_until(&mut ws, |f| {
            f["type"] == "fleet_usage_delta" && f["subId"] == "fu"
        })
        .await;
        assert_eq!(
            delta["seq"], 2,
            "unchanged wakes must send nothing: {delta}"
        );
        let updated = delta["updated"].as_array().unwrap();
        assert_eq!(updated.len(), 1, "{delta}");
        assert_eq!(updated[0]["machine"]["nodeId"], "node-042");
        assert!(delta.get("removed").is_none(), "{delta}");
        assert!(delta.to_string().len() < whole_bytes / 20, "{delta}");

        *host.fleet_usage.lock().unwrap() = Some(Ok(fleet(Some(42), Some(7))));
        host.host_status_tick.send_modify(|n| *n += 1);
        let removed = read_until(&mut ws, |f| {
            f["type"] == "fleet_usage_delta" && f["subId"] == "fu" && f["seq"] == 3
        })
        .await;
        assert_eq!(removed["removed"], json!(["node-007"]), "{removed}");
        assert!(removed.get("updated").is_none(), "{removed}");
        let parsed: HostFrame = serde_json::from_value(removed).unwrap();
        assert!(matches!(parsed, HostFrame::FleetUsageDelta { seq: 3, .. }));
    }

    #[tokio::test]
    async fn subscribe_fleet_summary_30_machines_delta_removal_and_zero_churn_on_telemetry() {
        let (_dir, host, url) = setup().await;
        // Seed 30 machines in reverse order to verify deterministic sorting by node_id.
        let mut machines: Vec<goat2_contracts::FleetMachine> = (0..30u32)
            .rev()
            .map(|i| {
                test_fleet_machine(
                    &format!("node-{i:02}"),
                    &format!("Machine {i:02}"),
                    i % 3,
                    0,
                    15,
                )
            })
            .collect();
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
            machines: machines.clone(),
            alerts: Vec::new(),
            relay: None,
        }));
        host.host_status_tick.send_modify(|n| *n += 1);

        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type": "subscribe_fleet_summary", "subId": "fs-30"}),
        )
        .await;

        // 1. Initial FleetSummary has all 30 machines sorted by node_id and seq == 1.
        let first = read_until(&mut ws, |f| {
            f["type"] == "fleet_summary" && f["subId"] == "fs-30"
        })
        .await;
        assert_eq!(first["seq"], 1, "{first}");
        assert_eq!(first["alertCount"], 0, "{first}");
        let arr = first["machines"].as_array().unwrap();
        assert_eq!(arr.len(), 30);
        assert_eq!(arr[0]["machine"]["nodeId"], "node-00");
        assert_eq!(arr[29]["machine"]["nodeId"], "node-29");
        let parsed: HostFrame =
            serde_json::from_value(first).expect("valid HostFrame::FleetSummary");
        assert!(matches!(parsed, HostFrame::FleetSummary { seq: 1, .. }));

        // 2. Telemetry-only and lastSeenAt-only ticks on all 30 machines -> 0 delta frames!
        for m in &mut machines {
            m.status.last_seen_at = Some("2026-12-01T12:00:15Z".into());
            if let Some(s) = m.sample.as_mut() {
                s.cpu_percent = 88;
                s.memory_used_bytes += 4096;
            }
        }
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
            machines: machines.clone(),
            alerts: Vec::new(),
            relay: None,
        }));
        host.host_status_tick.send_modify(|n| *n += 1);

        // Send a ping-like marker? Use an unsubscribe of a non-existent id or a command to flush,
        // or assert no frame arrives before the next real delta (and verify seq == 2 on next delta!).
        tokio::time::sleep(Duration::from_millis(50)).await;

        // 3. Mutate 1 machine (node-12) -> FleetDelta with seq == 2 and ONLY 1 updated entry (not 30!).
        let target = machines
            .iter_mut()
            .find(|m| m.status.machine.node_id == "node-12")
            .unwrap();
        target.work.as_mut().unwrap().running = 7;
        target.work.as_mut().unwrap().attention = 2;
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
            machines: machines.clone(),
            alerts: Vec::new(),
            relay: None,
        }));
        host.host_status_tick.send_modify(|n| *n += 1);

        let delta1 = read_until(&mut ws, |f| {
            f["type"] == "fleet_delta" && f["subId"] == "fs-30"
        })
        .await;
        assert_eq!(
            delta1["seq"], 2,
            "telemetry-only tick must NOT have bumped seq or emitted a frame: {delta1}"
        );
        let updated = delta1["updated"].as_array().unwrap();
        assert_eq!(
            updated.len(),
            1,
            "only 1 changed machine in delta: {delta1}"
        );
        assert_eq!(updated[0]["machine"]["nodeId"], "node-12");
        assert_eq!(updated[0]["running"], 7);
        assert_eq!(updated[0]["waiting"], 2);
        assert_eq!(updated[0]["threads"], 9);
        assert!(delta1.get("removed").is_none());
        assert!(delta1.get("alertCount").is_none());

        // 4. Remove 1 machine (node-05) and add 1 alert -> FleetDelta with seq == 3.
        machines.retain(|m| m.status.machine.node_id != "node-05");
        let alert = goat2_contracts::FleetAlert {
            kind: goat2_contracts::FleetAlertKind::Identity,
            tone: goat2_contracts::FleetAlertTone::Warning,
            machine: MachineRef {
                node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                name: "Unknown machine".into(),
            },
            key: "aaaaaaaaaaaaaaaaaaaaaaaaaa:identity".into(),
            label: "Unknown machine".into(),
            detail: "Refused".into(),
            action: None,
            lines: None,
            holder: None,
        };
        *host.fleet_snapshot.lock().unwrap() = Some(Ok(goat2_contracts::FleetSnapshot {
            machines: machines.clone(),
            alerts: vec![alert],
            relay: None,
        }));
        host.host_status_tick.send_modify(|n| *n += 1);

        let delta2 = read_until(&mut ws, |f| {
            f["type"] == "fleet_delta" && f["subId"] == "fs-30" && f["seq"] == 3
        })
        .await;
        assert!(delta2.get("updated").is_none(), "{delta2}");
        assert_eq!(delta2["removed"], json!(["node-05"]));
        assert_eq!(delta2["alertCount"], 1);
        let parsed_delta: HostFrame =
            serde_json::from_value(delta2).expect("valid HostFrame::FleetDelta");
        assert!(matches!(parsed_delta, HostFrame::FleetDelta { seq: 3, .. }));
    }

    /// H6: on the person's host a refusal from the thread's machine closes the relay's gate, so a
    /// picture still queued is replaced by the wipe and one mid-write is cancelled; a full
    /// subscription queue never swallows the slot's wakeup (the wipe would be lost with it).
    #[test]
    fn a_relayed_preview_refusal_replaces_the_queued_picture_and_closes_its_gate() {
        let (raw, mut rx) = mpsc::unbounded_channel();
        // A queue already over its cap: a dropping subscription sender would drop every frame.
        let tx = Tx::new(raw, 0).for_subscription();
        enqueue(&tx, Outgoing::text("x".repeat(16)));
        assert!(rx.try_recv().is_err(), "the subscription queue is full");
        let relay = PreviewRelay::new("pf-1".into(), ThreadId::new("t-1"));
        let picture = |seq| HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event: goat2_contracts::PreviewFrameEvent::Frame {
                seq,
                width: 100,
                height: 80,
                viewport_width: None,
                viewport_height: None,
                mime: goat2_contracts::PreviewFrameMime::ImageJpeg,
                data: "/9j/4AAQ".into(),
                captured_at: Some(1_000),
                age_ms: Some(2),
                cursor: None,
                cursor_state: None,
                window_id: None,
            },
        };
        let private = HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event: goat2_contracts::PreviewFrameEvent::Unavailable {
                reason: goat2_contracts::PreviewFrameNoPicture::Private,
            },
        };
        // Queued picture, then private before the writer gets to it: only the wipe is written.
        relay.put(&tx, picture(1));
        relay.put(&tx, private.clone());
        let Body::PreviewFrame { slot } = rx.try_recv().expect("one slot wakeup").body else {
            panic!("expected the preview slot");
        };
        assert!(rx.try_recv().is_err(), "one wakeup for the slot");
        let (text, cancel, _) = slot.take_admitted().expect("the wipe");
        assert!(text.contains(r#""reason":"private""#), "{text}");
        assert!(cancel.is_none());

        // A picture being written when the next refusal arrives: its gate closes.
        relay.put(&tx, picture(2));
        let Body::PreviewFrame { slot } = rx.try_recv().expect("slot wakeup").body else {
            panic!("expected the preview slot");
        };
        let (text, cancel, _) = slot.take_admitted().expect("the picture");
        assert!(text.contains(r#""type":"frame""#), "{text}");
        let Some(WriteCancel::PreviewGate(signal, expected)) = cancel else {
            panic!("a picture is written under the gate");
        };
        assert_eq!(signal.generation(), expected);
        relay.put(&tx, private);
        assert_ne!(
            signal.generation(),
            expected,
            "the in-flight picture's gate closed"
        );
    }

    #[test]
    fn ws_preview_frame_slot_drops_stale_jpeg_on_gate_generation_bump() {
        let signal = crate::cua::live_frames::LiveStateSignal::new();
        let slot = PreviewFrameSlot::new(signal.clone(), "pf-1".into(), ThreadId::new("t-1"));
        let gen0 = signal.generation();

        let frame1 = HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event: goat2_contracts::PreviewFrameEvent::Frame {
                seq: 1,
                width: 100,
                height: 80,
                viewport_width: None,
                viewport_height: None,
                mime: goat2_contracts::PreviewFrameMime::ImageJpeg,
                data: "/9j/4AAQ".into(),
                captured_at: Some(1_000),
                age_ms: Some(2),
                cursor: None,
                cursor_state: None,
                window_id: None,
            },
        };
        let frame2 = HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event: goat2_contracts::PreviewFrameEvent::Frame {
                seq: 2,
                width: 100,
                height: 80,
                viewport_width: None,
                viewport_height: None,
                mime: goat2_contracts::PreviewFrameMime::ImageJpeg,
                data: "/9j/4AAQ".into(),
                captured_at: Some(2_000),
                age_ms: Some(3),
                cursor: None,
                cursor_state: None,
                window_id: None,
            },
        };
        // First put schedules a wakeup; second put overwrites in place without another wakeup.
        assert!(slot.put(frame1, gen0, false));
        assert!(!slot.put(frame2, gen0, false));

        // Synchronous control-state bump (Pause / Private / Revoke) invalidates the queued JPEG
        // right before socket write, even before any Unavailable event replaces it.
        let gen1 = signal.bump();
        assert!(slot.take_admitted().is_none());

        // An Unavailable(Private) refusal is preserved against subsequent Paused/Stopped refusals
        // AND against slow-writer `Private -> fresh JPEG -> Stop` before the socket writes!
        let private_refusal = HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event: goat2_contracts::PreviewFrameEvent::Unavailable {
                reason: goat2_contracts::PreviewFrameNoPicture::Private,
            },
        };
        let fresh_jpeg = HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event: goat2_contracts::PreviewFrameEvent::Frame {
                seq: 3,
                width: 100,
                height: 80,
                viewport_width: None,
                viewport_height: None,
                mime: goat2_contracts::PreviewFrameMime::ImageJpeg,
                data: "/9j/4AAQ".into(),
                captured_at: Some(3_000),
                age_ms: Some(1),
                cursor: None,
                cursor_state: None,
                window_id: None,
            },
        };
        let stopped_refusal = HostFrame::PreviewFrame {
            sub_id: "pf-1".into(),
            thread_id: ThreadId::new("t-1"),
            event: goat2_contracts::PreviewFrameEvent::Unavailable {
                reason: goat2_contracts::PreviewFrameNoPicture::Stopped,
            },
        };

        // Case A: Private -> fresh JPEG -> Stop (generation bumps before Stopped even arrives):
        // slot drops the invalidated fresh JPEG and MUST still emit the undelivered Private wipe.
        assert!(slot.put(private_refusal.clone(), gen1, true));
        assert!(!slot.put(fresh_jpeg.clone(), gen1, false));
        let gen2 = signal.bump();
        let (text, cancel, commit) = slot.take_admitted().expect(
            "undelivered Private wipe must be emitted when replacement JPEG is invalidated",
        );
        assert!(cancel.is_none());
        assert!(text.contains("\"reason\":\"private\""), "{text}");
        // Do NOT confirm write yet: if Stopped now enters before confirm, Private is still preserved.
        assert!(slot.put(stopped_refusal.clone(), gen2, false));
        let (text2, cancel2, commit2) = slot
            .take_admitted()
            .expect("Private must stay preserved until written");
        assert!(cancel2.is_none());
        assert!(text2.contains("\"reason\":\"private\""), "{text2}");
        commit.expect("commit").confirm();
        commit2.expect("commit2").confirm();

        // Once the wipe is confirmed written, a subsequent Stopped refusal is delivered normally.
        assert!(slot.put(stopped_refusal, gen2, false));
        let (text3, _, _) = slot.take_admitted().expect("stopped after wipe confirmed");
        assert!(text3.contains("\"reason\":\"stopped\""), "{text3}");
    }

    #[tokio::test]
    async fn ws_preview_frame_write_cancels_when_gate_closes_mid_send() {
        use std::pin::Pin;
        use std::task::{Context, Poll};

        struct StalledSink {
            started: Arc<tokio::sync::Notify>,
            completed: Arc<std::sync::atomic::AtomicBool>,
        }

        impl futures_util::Sink<Message> for StalledSink {
            type Error = ();
            fn poll_ready(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), ()>> {
                self.started.notify_waiters();
                Poll::Pending
            }
            fn start_send(self: Pin<&mut Self>, _item: Message) -> Result<(), ()> {
                self.completed
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }
            fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), ()>> {
                Poll::Pending
            }
            fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), ()>> {
                Poll::Ready(Ok(()))
            }
        }

        // Drive through a real LiveFramesHub so we also verify helper-detected Private (no
        // control-provider change) bumps LiveStateSignal and cancels a stalled in-flight JPEG.
        struct HubProvider(Arc<crate::cua::live_frames::LiveStateSignal>);
        #[async_trait::async_trait]
        impl crate::cua::live_frames::LiveControlProvider for HubProvider {
            async fn snapshot(
                &self,
                watch: &crate::cua::live_frames::PreviewFrameWatch,
            ) -> crate::cua::live_frames::LiveControlSnapshot {
                crate::cua::live_frames::LiveControlSnapshot {
                    enabled: true,
                    frames_supported: true,
                    emergency_stopped: false,
                    session_locked: false,
                    paused: false,
                    secure_input_active: false,
                    private_mode_enabled: true,
                    approved_apps: Some(vec!["com.apple.Notes".into()]),
                    target: Some(crate::cua::live_frames::LiveTargetInfo {
                        thread_id: watch.thread_id.clone(),
                        pid: 500,
                        window_id: 77,
                        app_id: "com.apple.Notes".into(),
                        bundle_id: Some("com.apple.Notes".into()),
                        app_name: Some("Notes".into()),
                        window_title: Some("Draft".into()),
                        updated_at_ms: 1_000,
                    }),
                    run_active: true,
                }
            }
            fn state_signal(&self) -> Arc<crate::cua::live_frames::LiveStateSignal> {
                self.0.clone()
            }
        }

        struct InjectSource {
            sink: std::sync::Mutex<
                Option<
                    tokio::sync::mpsc::UnboundedSender<crate::cua::live_frames::HelperFrameMessage>,
                >,
            >,
            active: std::sync::Mutex<Option<(u64, String)>>,
            ready: tokio::sync::Notify,
        }
        #[async_trait::async_trait]
        impl crate::cua::live_frames::FrameCaptureSource for InjectSource {
            fn supports_frames(&self) -> bool {
                true
            }
            async fn set_targets(
                &self,
                frames_id: u64,
                targets: Vec<crate::cua::live_frames::CaptureTarget>,
                _private_mode: bool,
                sink: tokio::sync::mpsc::UnboundedSender<
                    crate::cua::live_frames::HelperFrameMessage,
                >,
            ) -> Result<(), String> {
                *self.sink.lock().unwrap() = Some(sink);
                if let Some(first) = targets.first() {
                    *self.active.lock().unwrap() = Some((frames_id, first.key.clone()));
                    self.ready.notify_waiters();
                }
                Ok(())
            }
            async fn stop(&self) {}
        }

        let signal = crate::cua::live_frames::LiveStateSignal::new();
        let source = Arc::new(InjectSource {
            sink: std::sync::Mutex::new(None),
            active: std::sync::Mutex::new(None),
            ready: tokio::sync::Notify::new(),
        });
        let hub = crate::cua::live_frames::LiveFramesHub::new(
            Arc::new(HubProvider(signal.clone())),
            source.clone(),
        );

        let watch = crate::cua::live_frames::PreviewFrameWatch {
            thread_id: ThreadId::new("t-1"),
            bundle_id: Some("com.apple.Notes".into()),
            target: Some("Notes".into()),
            ask: crate::cua::live_frames::ViewerAsk::clamped(Some(480), Some(500)),
        };
        let ready = source.ready.notified();
        tokio::pin!(ready);
        ready.as_mut().enable();
        let mut sub = hub.subscribe(watch);
        tokio::time::timeout(Duration::from_secs(2), ready)
            .await
            .expect("hub registered target");
        let (frames_id, key) = source
            .active
            .lock()
            .unwrap()
            .clone()
            .expect("active target");

        // Emit a valid JPEG through the hub.
        let jpeg_b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            [0xFFu8, 0xD8, 0xFF, 0xD9],
        );
        source
            .sink
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(crate::cua::live_frames::HelperFrameMessage::Frame {
                frames_id,
                key: key.clone(),
                width: 100,
                height: 80,
                data: jpeg_b64,
                captured_at: Some(1_000),
            })
            .unwrap();

        let (event, gate_gen, carry_private) =
            tokio::time::timeout(Duration::from_secs(2), sub.next_stamped())
                .await
                .expect("frame timeout")
                .expect("frame event");
        assert!(matches!(
            event,
            goat2_contracts::PreviewFrameEvent::Frame { .. }
        ));

        let slot = PreviewFrameSlot::new(sub.state_signal(), "pf-1".into(), ThreadId::new("t-1"));
        assert!(slot.put(
            HostFrame::PreviewFrame {
                sub_id: "pf-1".into(),
                thread_id: ThreadId::new("t-1"),
                event,
            },
            gate_gen,
            carry_private,
        ));
        let (text, cancel, _) = slot.take_admitted().expect("admitted frame");
        assert!(matches!(cancel, Some(WriteCancel::PreviewGate(_, g)) if g == gate_gen));

        let started = Arc::new(tokio::sync::Notify::new());
        let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut sink = StalledSink {
            started: started.clone(),
            completed: completed.clone(),
        };
        let send_started = started.notified();
        tokio::pin!(send_started);
        send_started.as_mut().enable();

        let writer =
            tokio::spawn(async move { write_frame_with_cancel(&mut sink, text, cancel).await });
        tokio::time::timeout(Duration::from_secs(2), send_started)
            .await
            .expect("sink poll_ready reached");

        // Inject helper-detected Private (e.g. live Private Browsing title in Frames.swift)
        // through the hub WITHOUT any engine/control change: hub MUST bump LiveStateSignal and
        // cancel the stalled in-flight JPEG write immediately!
        source
            .sink
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(crate::cua::live_frames::HelperFrameMessage::Unavailable {
                frames_id,
                key,
                reason: goat2_contracts::PreviewFrameNoPicture::Private,
            })
            .unwrap();

        let res = tokio::time::timeout(Duration::from_secs(2), writer)
            .await
            .expect("helper-detected Private must cancel stalled JPEG write immediately")
            .expect("writer join");
        assert!(
            res.is_err(),
            "stalled JPEG write must be abandoned on helper Private"
        );
        assert!(
            !completed.load(std::sync::atomic::Ordering::SeqCst),
            "stalled sink must never complete a revoked JPEG"
        );

        let (priv_ev, _, _) = tokio::time::timeout(Duration::from_secs(2), sub.next_stamped())
            .await
            .expect("private event timeout")
            .expect("private event");
        assert_eq!(
            priv_ev,
            goat2_contracts::PreviewFrameEvent::Unavailable {
                reason: goat2_contracts::PreviewFrameNoPicture::Private,
            }
        );
    }

    fn artifact_update(n: u32) -> goat2_host_ports::api::ArtifactUpdate {
        goat2_host_ports::api::ArtifactUpdate {
            artifact: goat2_contracts::ArtifactRecord {
                artifact_id: goat2_contracts::ArtifactId::new(format!("art_{n:032x}")),
                title: format!("Artifact {n} {}", "t".repeat(120)),
                kind: goat2_contracts::ArtifactKind::Html,
                status: goat2_contracts::ArtifactStatus::Active,
                project_id: None,
                thread_id: None,
                latest_version: 1,
                latest_version_id: goat2_contracts::ArtifactVersionId::new(format!(
                    "artv_{n:032x}"
                )),
                capabilities: Default::default(),
                origin: Default::default(),
                created_at_ms: u64::from(n),
                updated_at_ms: u64::from(n),
            },
            deleted: false,
        }
    }

    fn frames(rx: &mut mpsc::UnboundedReceiver<Outgoing>) -> Vec<serde_json::Value> {
        let mut out = Vec::new();
        while let Ok(frame) = rx.try_recv() {
            out.push(serde_json::from_str(&frame.into_text()).unwrap());
        }
        out
    }

    /// GOAT Artifacts P1-B: a stalled client's artifact frames stay under the queue cap, and once it
    /// reads its queue down it is told to re-list (`artifacts_resync`) instead of staying stale.
    #[tokio::test]
    async fn artifacts_feed_bounds_a_stalled_client_and_asks_it_to_resync() {
        let cap = 4_096usize;
        let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
        let tx = Tx::new(raw_tx, cap).for_subscription();
        let (updates, sub_rx) = tokio::sync::broadcast::channel(1_024);
        let feed = tokio::spawn(artifacts_feed(sub_rx, tx.clone(), "a".into()));
        for n in 0..200 {
            updates.send(artifact_update(n)).unwrap();
        }
        // The feed stops sending once a frame was dropped over the cap (bounded wait, no sleep race).
        let start = std::time::Instant::now();
        while !tx.behind() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the feed never fell behind"
            );
            tokio::task::yield_now().await;
        }
        assert!(
            tx.queued.load(Ordering::SeqCst) <= cap,
            "the queue stays bounded"
        );
        // The client reads its queue down: the feed asks it to resync and ends.
        let mut seen = frames(&mut rx);
        tx.queued.store(0, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(10), feed)
            .await
            .expect("the feed ends after asking for a resync")
            .unwrap();
        seen.extend(frames(&mut rx));
        let updated = seen
            .iter()
            .filter(|f| f["type"] == "artifact_updated")
            .count();
        assert!(updated > 0 && updated < 200, "{updated}");
        let last = seen.last().unwrap();
        assert_eq!(
            (
                last["type"].as_str(),
                last["code"].as_str(),
                last["subId"].as_str()
            ),
            (Some("error"), Some(ARTIFACTS_RESYNC), Some("a")),
            "{last}"
        );
    }

    /// A subscriber that lagged behind the host channel is told to resync, never skipped ahead silently.
    #[tokio::test]
    async fn artifacts_feed_asks_a_lagged_subscriber_to_resync() {
        let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
        let tx = Tx::new(raw_tx, 8 * 1024 * 1024).for_subscription();
        let (updates, sub_rx) = tokio::sync::broadcast::channel(4);
        for n in 0..10 {
            updates.send(artifact_update(n)).unwrap();
        }
        tokio::time::timeout(
            Duration::from_secs(10),
            artifacts_feed(sub_rx, tx, "a".into()),
        )
        .await
        .expect("the feed ends");
        let seen = frames(&mut rx);
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!(seen[0]["code"], ARTIFACTS_RESYNC);
        assert_eq!(seen[0]["subId"], "a");
    }

    #[test]
    fn bounded_git_progress_sink_caps_memory_for_noisy_hook_on_stalled_client() {
        let cap = 4_096usize;
        let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
        let tx = Tx::new(raw_tx, cap);
        let sink = make_bounded_git_progress_sink(
            tx.clone(),
            "req-noisy".to_owned(),
            "/repo".to_owned(),
            goat2_contracts::GitStackedAction::Commit,
            None,
        );

        // Simulate a noisy hook emitting 5,000 output lines to a completely stalled client.
        sink(goat2_contracts::GitActionProgressEvent::HookStarted {
            hook_name: "pre-commit".to_owned(),
        });
        for i in 0..5_000 {
            sink(goat2_contracts::GitActionProgressEvent::HookOutput {
                hook_name: Some("pre-commit".to_owned()),
                stream: goat2_contracts::GitActionProgressStream::Stderr,
                text: format!("noisy line {i:05} {}", "x".repeat(120)),
            });
        }
        // HookOutput must never grow the queue past half the cap.
        let queued_after_flood = tx.queued.load(Ordering::SeqCst);
        assert!(
            queued_after_flood <= cap / 2,
            "HookOutput exceeded half queue cap: {queued_after_flood} > {}",
            cap / 2
        );

        // Lifecycle frames still fit in the reserved upper half of `tx.cap`.
        sink(goat2_contracts::GitActionProgressEvent::HookFinished {
            hook_name: "pre-commit".to_owned(),
            exit_code: Some(0),
            duration_ms: Some(12),
        });
        assert!(tx.queued.load(Ordering::SeqCst) <= cap);

        let mut saw_started = false;
        let mut saw_finished = false;
        let mut output_frames = 0usize;
        while let Ok(frame) = rx.try_recv() {
            let v: serde_json::Value = serde_json::from_str(&frame.into_text()).unwrap();
            match v["event"]["kind"].as_str() {
                Some("hook_started") => saw_started = true,
                Some("hook_finished") => saw_finished = true,
                Some("hook_output") => output_frames += 1,
                _ => {}
            }
        }
        assert!(saw_started, "hook_started must be delivered");
        assert!(saw_finished, "hook_finished must survive hook_output flood");
        assert!(
            output_frames > 0 && output_frames < 50,
            "got {output_frames}"
        );
    }

    #[tokio::test]
    async fn live_view_control_queue_full_never_drops_explicit_release_or_unsubscribe() {
        use crate::screen::live_frames::{BrowserLiveFramePort, BrowserLiveFramesHub};
        use crate::screen::relay::TabSend;
        use goat2_contracts::screen_relay::{
            ScreenRelayTabId, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRequest,
        };
        use goat2_contracts::{LiveViewInputEvent, PreviewFrameSurface};

        struct BlockingInputPort {
            input_started: Arc<tokio::sync::Notify>,
            input_release: Arc<tokio::sync::Notify>,
            block_first_input: std::sync::atomic::AtomicBool,
            ops: std::sync::Mutex<Vec<String>>,
        }

        #[async_trait]
        impl BrowserLiveFramePort for BlockingInputPort {
            fn enabled(&self) -> bool {
                true
            }
            fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
                Some(format!("env:{}", thread_id.as_str()))
            }
            fn resolve_live_tab(
                &self,
                thread_id: &ThreadId,
                tab_id: Option<&str>,
            ) -> Option<ScreenTabRef> {
                Some(ScreenTabRef {
                    thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
                    tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
                    generation: 1,
                })
            }
            fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}
            async fn send_live_frame(
                &self,
                thread_id: &ThreadId,
                request: ScreenTabRequest,
                _deadline: tokio::time::Instant,
            ) -> TabSend {
                match request {
                    ScreenTabRequest::HumanTakeControl { .. } => {
                        self.ops
                            .lock()
                            .unwrap()
                            .push(format!("take:{}", thread_id.as_str()));
                        TabSend::Answered(ScreenTabOutcome::Ok {
                            tab_ref: None,
                            value: ScreenRelayValue::new(json!({
                                "viewportWidth": 800,
                                "viewportHeight": 600
                            })),
                            receipt: None,
                            truncated: false,
                        })
                    }
                    ScreenTabRequest::HumanReleaseControl { .. } => {
                        self.ops
                            .lock()
                            .unwrap()
                            .push(format!("release:{}", thread_id.as_str()));
                        TabSend::Answered(ScreenTabOutcome::Ok {
                            tab_ref: None,
                            value: ScreenRelayValue::new(json!({})),
                            receipt: None,
                            truncated: false,
                        })
                    }
                    ScreenTabRequest::HumanInput { .. } => {
                        self.ops
                            .lock()
                            .unwrap()
                            .push(format!("input:{}", thread_id.as_str()));
                        if self
                            .block_first_input
                            .swap(false, std::sync::atomic::Ordering::SeqCst)
                        {
                            self.input_started.notify_waiters();
                            self.input_release.notified().await;
                        }
                        TabSend::Answered(ScreenTabOutcome::Ok {
                            tab_ref: None,
                            value: ScreenRelayValue::new(json!({})),
                            receipt: None,
                            truncated: false,
                        })
                    }
                    _ => TabSend::Answered(ScreenTabOutcome::Refused {
                        reason:
                            goat2_contracts::screen_relay::ScreenTabRefusalReason::CaptureTimeout,
                        receipt: None,
                    }),
                }
            }
        }

        let input_started = Arc::new(tokio::sync::Notify::new());
        let input_release = Arc::new(tokio::sync::Notify::new());
        let port = Arc::new(BlockingInputPort {
            input_started: input_started.clone(),
            input_release: input_release.clone(),
            block_first_input: std::sync::atomic::AtomicBool::new(true),
            ops: std::sync::Mutex::new(Vec::new()),
        });
        let hub = BrowserLiveFramesHub::new(port.clone());

        let (_dir, host, _url) = setup().await;
        *host.browser_preview_frames.lock().unwrap() = Some(hub.clone());

        let (raw_tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
        let tx = Tx::new(raw_tx, 1024 * 1024);
        let conn_id = hub.alloc_control_conn_id();
        let conn_alive = Arc::new(AtomicBool::new(true));
        let queue = LiveViewControlQueue::spawn(host.clone(), tx, conn_id);

        let t1 = ThreadId::new("t-flood-1");
        let t2 = ThreadId::new("t-flood-2");
        let tab = ScreenRelayTabId::new("tab-1");

        // 1. Take control on t1 and wait for command_result ok.
        queue.enqueue_take(
            "take-1".into(),
            conn_alive.clone(),
            t1.clone(),
            PreviewFrameSurface::Browser,
            tab.clone(),
        );
        let take_reply = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("take reply timeout")
            .expect("take reply");
        let take_v: Value = serde_json::from_str(&take_reply.into_text()).unwrap();
        assert_eq!(take_v["reqId"], "take-1");
        assert_eq!(take_v["ok"], true);
        assert!(hub.is_human_takeover(&t1, "tab-1"));

        // 2. Start 1 slow input that blocks the worker task.
        let started_wait = input_started.notified();
        tokio::pin!(started_wait);
        queue.enqueue_input(
            "in-block".into(),
            t1.clone(),
            PreviewFrameSurface::Browser,
            tab.clone(),
            LiveViewInputEvent::Probe { x: 1, y: 1 },
        );
        tokio::time::timeout(Duration::from_secs(2), started_wait)
            .await
            .expect("worker did not enter blocking input");

        // 3. Saturate all 64 queue slots: 63 inputs on t1 + 1 queued Take on t2.
        for i in 0..(LIVE_VIEW_CONTROL_QUEUE_CAP - 1) {
            queue.enqueue_input(
                format!("in-flood-{i}"),
                t1.clone(),
                PreviewFrameSurface::Browser,
                tab.clone(),
                LiveViewInputEvent::Probe { x: 2, y: 2 },
            );
        }
        queue.enqueue_take(
            "take-t2-queued".into(),
            conn_alive.clone(),
            t2.clone(),
            PreviewFrameSurface::Browser,
            tab.clone(),
        );
        // Confirm queue is indeed full: an extra input returns "overloaded".
        queue.enqueue_input(
            "in-overflow".into(),
            t1.clone(),
            PreviewFrameSurface::Browser,
            tab.clone(),
            LiveViewInputEvent::Probe { x: 3, y: 3 },
        );
        let overflow_msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("overflow reply")
            .expect("overflow reply");
        let overflow_v: Value = serde_json::from_str(&overflow_msg.into_text()).unwrap();
        assert_eq!(overflow_v["reqId"], "in-overflow");
        assert_eq!(overflow_v["error"]["reason"], "overloaded");

        // 4. Explicit "Give back" on full queue MUST synchronously release t1 and reply ok (NEVER overloaded!).
        queue.enqueue_release(
            "rel-explicit".into(),
            t1.clone(),
            PreviewFrameSurface::Browser,
            tab.clone(),
        );
        assert!(
            !hub.is_human_takeover(&t1, "tab-1"),
            "explicit release on full queue must synchronously clear human_takeover"
        );
        let rel_msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("release reply")
            .expect("release reply");
        let rel_v: Value = serde_json::from_str(&rel_msg.into_text()).unwrap();
        assert_eq!(rel_v["reqId"], "rel-explicit");
        assert_eq!(
            rel_v["ok"], true,
            "release must never fail overloaded: {rel_v}"
        );
        assert_eq!(rel_v["value"]["liveViewControl"]["controller"], "agent");

        // 5. Peer Unsubscribe on t2 while Take for t2 is still sitting at the back of the full queue
        // MUST synchronously cancel that queued Take so it never acquires control when drained.
        let _ = queue.release_thread_now(&t2, PreviewFrameSurface::Browser, None);

        // Unblock the worker and drain all queued replies.
        input_release.notify_waiters();
        let mut saw_t2_cancelled = false;
        let mut t1_flood_errors = 0usize;
        tokio::time::timeout(Duration::from_secs(3), async {
            while !saw_t2_cancelled {
                let frame = rx.recv().await.expect("drained reply");
                let v: Value = serde_json::from_str(&frame.into_text()).unwrap();
                let req = v["reqId"].as_str().unwrap_or("");
                if req.starts_with("in-flood-") {
                    assert_eq!(v["ok"], false, "post-release queued input must fail: {v}");
                    assert_eq!(v["error"]["reason"], "not_in_control");
                    t1_flood_errors += 1;
                } else if req == "take-t2-queued" {
                    assert_eq!(v["ok"], false, "unsubscribed queued take must fail: {v}");
                    assert_eq!(v["error"]["reason"], "not_in_control");
                    saw_t2_cancelled = true;
                }
            }
        })
        .await
        .expect("queue drain timeout");

        assert_eq!(t1_flood_errors, LIVE_VIEW_CONTROL_QUEUE_CAP - 1);
        assert!(!hub.is_human_takeover(&t1, "tab-1"));
        assert!(!hub.is_human_takeover(&t2, "tab-1"));
        let ops = port.ops.lock().unwrap().clone();
        assert!(
            !ops.iter().any(|op| op == "take:t-flood-2"),
            "cancelled queued take on t2 must never touch the browser: {ops:?}"
        );
        assert!(
            ops.iter().any(|op| op == "release:t-flood-1"),
            "synchronous full-queue release must drain HumanReleaseControl: {ops:?}"
        );
    }
}

// Lane WC review R1: the storage cleanup feed never loses a run's end when the next run starts before
// it woke, and sends the report a run made before that run's end.
#[cfg(test)]
mod storage_cleanup_feed_tests {
    use super::*;
    use goat2_contracts::storage_cleanup::{StorageCleanupReport, StorageCleanupRun};
    use goat2_host_worktree::storage::StorageCleanup;

    fn run(id: &str, state: &str) -> StorageCleanupRun {
        serde_json::from_value(serde_json::json!({
            "runId": id, "number": u64::from(id.as_bytes()[0] - b'a' + 1), "state": state, "trigger": "manual",
            "startedAt": "2026-12-07T00:00:00.000Z", "checked": 0, "total": 0,
            "counts": {"removed": 0, "kept": 0, "failed": 0}
        }))
        .unwrap()
    }

    fn report(run: &str, started: &str) -> StorageCleanupReport {
        serde_json::from_value(serde_json::json!({
            "runId": run, "trigger": "manual", "startedAt": started, "finishedAt": started,
            "entries": [], "counts": {"removed": 0, "kept": 0, "failed": 0},
            "omittedCount": 0, "bytesFreed": 0
        }))
        .unwrap()
    }

    async fn next(receiver: &mut mpsc::UnboundedReceiver<Outgoing>) -> serde_json::Value {
        let item = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("a frame")
            .expect("open");
        serde_json::from_str(&item.into_text()).unwrap()
    }

    fn label(v: &serde_json::Value) -> String {
        match v["type"].as_str().unwrap() {
            "storage_cleanup_report" => {
                format!("report {}", v["report"]["runId"].as_str().unwrap_or("none"))
            }
            _ => format!(
                "run {} {}",
                v["run"]["runId"].as_str().unwrap(),
                v["run"]["state"].as_str().unwrap()
            ),
        }
    }

    #[tokio::test]
    async fn a_run_end_is_sent_before_the_next_run_and_after_its_report() {
        let cleanup = StorageCleanup::default();
        // A late subscriber: run a ended (after its report) and run b started before it subscribed.
        cleanup.publish_run(run("a", "running"));
        cleanup.publish(report("a", "2026-12-07T00:00:01.000Z"));
        cleanup.publish_run(run("a", "finished"));
        cleanup.publish_run(run("b", "running"));
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let tx = Tx::new(sender, 64 << 20).for_subscription();
        let task = tokio::spawn(storage_cleanup_feed(
            cleanup.watch(),
            Some(cleanup.watch_run()),
            tx,
            "s".into(),
        ));
        let mut got = Vec::new();
        for _ in 0..3 {
            got.push(label(&next(&mut receiver).await));
        }
        assert_eq!(got, ["report a", "run a finished", "run b running"]);
        // A slow subscriber: b ends (after its report) and c starts before the feed task runs again.
        cleanup.publish(report("b", "2026-12-07T00:00:02.000Z"));
        cleanup.publish_run(run("b", "finished"));
        cleanup.publish_run(run("c", "running"));
        let mut got = Vec::new();
        for _ in 0..3 {
            got.push(label(&next(&mut receiver).await));
        }
        assert_eq!(got, ["report b", "run b finished", "run c running"]);
        // Two runs end before a new subscriber comes: it gets the latest report (it names its run, so a
        // client pairs it with d only) and every kept end in order.
        cleanup.publish(report("c", "2026-12-07T00:00:03.000Z"));
        cleanup.publish_run(run("c", "finished"));
        cleanup.publish_run(run("d", "running"));
        cleanup.publish(report("d", "2026-12-07T00:00:04.000Z"));
        cleanup.publish_run(run("d", "finished"));
        let (sender, mut late) = mpsc::unbounded_channel();
        let tx = Tx::new(sender, 64 << 20).for_subscription();
        let late_task = tokio::spawn(storage_cleanup_feed(
            cleanup.watch(),
            Some(cleanup.watch_run()),
            tx,
            "s2".into(),
        ));
        let mut got = Vec::new();
        for _ in 0..5 {
            got.push(label(&next(&mut late).await));
        }
        assert_eq!(
            got,
            [
                "report d",
                "run a finished",
                "run b finished",
                "run c finished",
                "run d finished"
            ]
        );
        task.abort();
        late_task.abort();
    }
}
