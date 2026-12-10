//! Authenticated WebSocket subscriptions for the UI.

mod cards_answer;
mod cards_client;
mod cards_feed;
mod cards_remote;
mod feeds_fleet;
mod feeds_inbox;
mod feeds_status;
mod live_access;
mod live_view_control;
mod locate_thread;
mod notification_dismiss;
pub mod peer;
mod peer_open;
pub mod phone;
mod preview;
mod push;
pub mod remote_app;
mod remote_artifacts;
pub mod remote_panel;
mod remote_projects;
pub mod remote_settings;
mod remote_storage;
mod remote_thread;
mod replay;
mod storage_measure;
mod streams;
#[cfg(any(test, feature = "test-support"))]
pub mod test_ping;
mod thread_feed;
mod warm_thread;
use self::cards_answer::*;
use self::cards_client::*;
use self::cards_feed::*;
use self::cards_remote::*;
use self::feeds_fleet::*;
use self::feeds_inbox::*;
use self::feeds_status::*;
use self::live_view_control::*;
use self::preview::*;
use self::replay::*;
use self::streams::*;
pub use self::streams::{WIDGET_COALESCE_BYTES, WIDGET_COALESCE_EVERY, WIDGET_TRUNCATED_MARKER};
use self::thread_feed::*;
use goat2_host_ports::unshipped::Unshipped;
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
        DefaultBodyLimit, Json, Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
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
    /// `subscribe_cards.options`). On by default since the phone consumes it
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

/// Most live preview subscriptions (any surface) one connection may hold at once (Part 6A-4).
/// A browser viewer is at most 10 fps x 256 KiB (`BrowserViewerAsk::clamped`, limits.rs), so one
/// connection is bounded near 10 MiB/s even at the fastest pace.
pub(crate) const MAX_PREVIEW_SUBS_PER_CONNECTION: usize = 4;
/// Most live preview subscriptions across every connection of this host process.
pub(crate) const MAX_PREVIEW_SUBS_PER_HOST: usize = 16;
/// Error reason when a preview subscription would pass either viewer cap.
pub(crate) const PREVIEW_VIEWER_LIMIT: &str = "preview_viewer_limit";
pub(crate) const PREVIEW_CONNECTION_LIMIT_MESSAGE: &str =
    "this connection already watches the most live views it may; close one first";
pub(crate) const PREVIEW_HOST_LIMIT_MESSAGE: &str =
    "this computer already streams the most live views it may; close one first";

static LIVE_PREVIEW_SUBS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One host-wide preview viewer slot, released when dropped.
struct PreviewHostSlot(&'static std::sync::atomic::AtomicUsize);

impl PreviewHostSlot {
    fn acquire() -> Option<Self> {
        Self::acquire_from(&LIVE_PREVIEW_SUBS, MAX_PREVIEW_SUBS_PER_HOST)
    }

    fn acquire_from(counter: &'static std::sync::atomic::AtomicUsize, max: usize) -> Option<Self> {
        counter
            .fetch_update(
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |n| (n < max).then_some(n + 1),
            )
            .ok()
            .map(|_| Self(counter))
    }
}

impl Drop for PreviewHostSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Whether a connection holding `counts` may open one more preview subscription.
fn preview_connection_has_room(counts: &PreviewSubCounts) -> bool {
    counts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .sum::<usize>()
        < MAX_PREVIEW_SUBS_PER_CONNECTION
}

struct PreviewSubGuard {
    counts: PreviewSubCounts,
    queue: Arc<LiveViewControlQueue>,
    thread_id: ThreadId,
    surface: goat2_contracts::PreviewFrameSurface,
    _host_slot: PreviewHostSlot,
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
    /// The live surface a preview subscription watches.
    fn preview_surface(&self) -> Option<goat2_contracts::PreviewFrameSurface> {
        self._preview_guard.as_ref().map(|guard| guard.surface)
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
    // screen.app({ host }) reaches other machines through this host's Pen 2 dialer.
    remote_app::install(&host);
    Router::new()
        .route("/ws", get(upgrade))
        .route("/diagnostics", get(get_diagnostics))
        .route(
            "/diagnostics/problem-report",
            post(post_problem_report).layer(DefaultBodyLimit::max(
                crate::diagnostics::MAX_PROBLEM_REPORT_BODY_BYTES,
            )),
        )
        .route("/help/docs", get(get_help_docs))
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

fn check_ui_bearer(headers: &HeaderMap, expected: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .is_some_and(|s| util::token_eq(s, expected))
}

async fn post_problem_report(
    State(app): State<App>,
    headers: HeaderMap,
    Json(request): Json<crate::diagnostics::ProblemReportRequest>,
) -> Response {
    let expected = app.host.ui_token();
    if !check_ui_bearer(&headers, &expected) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Err(err) = request.validate() {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response();
    }
    match app.host.build_problem_report(request).await {
        Some(bundle) => axum::Json(bundle).into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn get_help_docs(State(app): State<App>, headers: HeaderMap) -> Response {
    let expected = app.host.ui_token();
    if !check_ui_bearer(&headers, &expected) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(serde_json::json!({
        "docs": goat2_host_ports::mcp::docs::USER_GUIDE_DOCS,
    }))
    .into_response()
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
        phone.is_none(),
    ));
    let preview_sub_counts: PreviewSubCounts = Arc::new(std::sync::Mutex::new(HashMap::new()));
    // A paired phone is a remote viewer: this host's remote live access governs its live views
    // (live_access.rs). A lowering clears its control tokens synchronously and drops previews of
    // surfaces it may no longer watch. The local UI is this machine's person: not fenced.
    let live_access_fence = phone.as_ref().and(app.host.live_access());
    let _live_access_listener = live_access_fence
        .as_ref()
        .map(|fence| fence.on_lowered(live_view_queue.surface_revoker()));
    let mut live_access_rx = live_access_fence.as_ref().map(|fence| fence.subscribe());
    // This connection's desktop tab relay attachment, once it attached with the relay credential.
    let mut relay_seq: Option<u64> = None;
    let mut subs: HashMap<String, Sub> = HashMap::new();
    // The notification_dismissed forwarder, started by this connection's first set_client_presence.
    let mut dismiss_forwarder: Option<Sub> = None;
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
    let mut remote_projects_conn = remote_projects::RemoteProjectsConn::default();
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
        // A lowering that landed while this task was busy is applied before anything else is
        // written (the select below is unbiased).
        if let Some(rx) = live_access_rx.as_mut()
            && rx.has_changed().unwrap_or(false)
        {
            let state = *rx.borrow_and_update();
            drop_unwatchable_previews(&mut subs, &tx, &state);
        }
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
                        // A person's Add project on another machine goes to that machine (lane RP), and another
                        // machine's project list is read there (ui_remote_panels.projects/1), never answered here.
                        if remote_projects::names_a_machine(&frame) {
                            let mut taken = Some(frame);
                            let Some(next) = with_authority(&mut || remote_projects::handle_ui_frame(taken.take()?, &app.host, &tx, &mut remote_projects_conn, &mut subs)) else { continue };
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
                                | ClientFrame::IssueWrite { .. }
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
                                | ClientFrame::PullRequestSetMilestone { .. }
                                | ClientFrame::PullRequestSetAssignees { .. }
                                | ClientFrame::PullRequestCapabilities { .. }
                                | ClientFrame::PullRequestReviewerCandidates { .. }
                                | ClientFrame::PullRequestLabelCandidates { .. }
                                | ClientFrame::PullRequestBaseCandidates { .. }
                                | ClientFrame::PullRequestMilestoneCandidates { .. }
                                | ClientFrame::PullRequestAssigneeCandidates { .. }
                                | ClientFrame::PullRequestCheckLog { .. }
                                | ClientFrame::IssueGet { .. }
                                | ClientFrame::IssueComments { .. }
                                | ClientFrame::IssueSearch { .. }
                                | ClientFrame::PullRequestWorkflowRuns { .. }
                                | ClientFrame::PullRequestDeployments { .. }
                                | ClientFrame::PullRequestTimeline { .. }
                                | ClientFrame::PullRequestViewedFiles { .. }
                                | ClientFrame::PullRequestDiff { .. }
                                | ClientFrame::PullRequestDiffFileContents { .. }
                                | ClientFrame::PullRequestLinkedThreads { .. }
                                | ClientFrame::LiveViewNavigate { .. }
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
                                    | ClientFrame::PullRequestMilestoneCandidates { .. }
                                    | ClientFrame::PullRequestAssigneeCandidates { .. }
                                    | ClientFrame::PullRequestCheckLog { .. }
                                    | ClientFrame::IssueGet { .. }
                                    | ClientFrame::IssueComments { .. }
                                    | ClientFrame::IssueSearch { .. }
                                    | ClientFrame::PullRequestWorkflowRuns { .. }
                                    | ClientFrame::PullRequestDeployments { .. }
                                | ClientFrame::PullRequestTimeline { .. }
                                | ClientFrame::PullRequestViewedFiles { .. }
                                    | ClientFrame::PullRequestDiff { .. }
                                    | ClientFrame::PullRequestDiffFileContents { .. }
                                    | ClientFrame::PullRequestLinkedThreads { .. }
                                    | ClientFrame::ThreadPullRequest { .. }
                            ) || matches!(&frame, ClientFrame::IssueWrite { input, .. } if !input.is_mutation()) {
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
                            ClientFrame::ScreenTabFavicon { thread_key, tab_id, origin, data_url } => {
                                match (app.host.screen_relay(), relay_seq) {
                                    (Some(relay), Some(_seq)) => { relay.record_tab_favicon(thread_key.as_str(), &tab_id, &origin, data_url.as_str()); }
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
                                let push = app.options.push.then(|| CardsPush { policy: push_policy.clone(), options: options.unwrap_or_default() });
                                let handle=tokio::spawn(async move { cards(host,tx,id,after,remote,push).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                            }
                            ClientFrame::SetPush { coalesce_ms } => {
                                if !app.options.push { error(&tx,None,None,"not_available","this host does not serve push/1"); }
                                else if !goat2_contracts::valid_coalesce_ms(coalesce_ms) { error(&tx,None,None,"bad_frame","coalesceMs must be 0 or 100..=2000"); }
                                else { push_policy.set(coalesce_ms); }
                            }
                            ClientFrame::SetClientPresence {
                                seq,
                                device_kind,
                                focused,
                                visible,
                                mode,
                                active_thread_ids,
                                selected_inbox_request_id,
                                voice_active,
                                banners_deliverable,
                            } => {
                                if dismiss_forwarder.is_none() && let Some(rx) = app.host.notification_dismissals() {
                                    let tx = tx.for_subscription(); let live = tx.live.clone();
                                    dismiss_forwarder = Some(Sub::new(tokio::spawn(notification_dismiss::forward(rx, tx)), None, live));
                                }
                                app.host.update_presence(
                                    conn_id,
                                    phone.is_some(),
                                    goat2_host_kit::presence_registry::PresenceUpdate {
                                        seq,
                                        device_kind,
                                        focused,
                                        visible,
                                        mode,
                                        active_thread_ids,
                                        selected_inbox_request_id,
                                        voice_active,
                                        banners_deliverable,
                                    },
                                );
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
                                // The host starts its inbox feed in restart recovery (P4-B), after the listener
                                // answers: a subscription made while recovery runs waits for the feed, and one made
                                // after a failed recovery is told why there is none.
                                let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let accept = accept_parts == Some(true); let wires=app.inbox_wires.clone();
                                let handle=tokio::spawn(async move {
                                    let feed = match host.watch_inbox() {
                                        Some(rx) => Ok(rx),
                                        None => {
                                            let recovered = host.wait_operational().await;
                                            host.watch_inbox().ok_or_else(|| recovered.err().unwrap_or_else(|| Unshipped::Feed.message().to_owned()))
                                        }
                                    };
                                    match feed {
                                        Ok(rx) => inbox_with_remote(rx,host.remote_cards(),tx,id,accept,wires).await,
                                        Err(why) => error(&tx.unbounded(),Some(id),None,"not_available",why),
                                    }
                                });
                                subs.insert(sub_id,Sub::new(handle,None,live));
                            }
                            ClientFrame::SubscribeAttention { sub_id, after_sequence } => {
                                subs.remove(&sub_id);
                                match app.host.watch_attention() {
                                    Some(rx) => { let host=app.host.clone(); let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone(); let handle=tokio::spawn(async move { attention(host,rx,tx,id,after_sequence).await }); subs.insert(sub_id,Sub::new(handle,None,live)); }
                                    None => error(&tx,Some(sub_id),None,"not_available",Unshipped::Feed.message()),
                                }
                            }
                            ClientFrame::SubscribeProjectClones { sub_id } => {
                                subs.remove(&sub_id);
                                let Some(mut rx)=app.host.watch_project_clones() else { error(&tx,Some(sub_id),None,"not_available",Unshipped::Feed.message()); continue; }; let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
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
                            ClientFrame::SubscribeProjects { sub_id, .. } => {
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
                                    None => error(&tx,Some(sub_id),None,"not_available",Unshipped::Feed.message()),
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
                                if phone.is_some()
                                    && let Err(denied) = live_access::admit(&*app.host, effective_surface, goat2_contracts::LiveAccessMode::View)
                                {
                                    error(&tx, Some(sub_id), None, denied.reason(), denied.message());
                                    continue;
                                }
                                let guard_tid = thread_id.clone();
                                if !preview_connection_has_room(&preview_sub_counts) {
                                    error(&tx, Some(sub_id), None, PREVIEW_VIEWER_LIMIT, PREVIEW_CONNECTION_LIMIT_MESSAGE);
                                    continue;
                                }
                                let Some(host_slot) = PreviewHostSlot::acquire() else {
                                    error(&tx, Some(sub_id), None, PREVIEW_VIEWER_LIMIT, PREVIEW_HOST_LIMIT_MESSAGE);
                                    continue;
                                };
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
                                        _host_slot: host_slot,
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
                                let ticket = if phone.is_some() {
                                    match live_access::admit(&*app.host, surface, goat2_contracts::LiveAccessMode::Control) {
                                        Ok(ticket) => ticket,
                                        Err(denied) => {
                                            send(&tx, HostFrame::command_err(req_id, live_access::denied_error(denied)));
                                            continue;
                                        }
                                    }
                                } else {
                                    None
                                };
                                live_view_queue.enqueue_take(
                                    req_id,
                                    ticket,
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
                                let ticket = if phone.is_some() {
                                    match live_access::admit(&*app.host, surface, goat2_contracts::LiveAccessMode::Control) {
                                        Ok(ticket) => ticket,
                                        Err(denied) => {
                                            send(&tx, HostFrame::command_err(req_id, live_access::denied_error(denied)));
                                            continue;
                                        }
                                    }
                                } else {
                                    None
                                };
                                live_view_queue.enqueue_input(
                                    req_id,
                                    ticket,
                                    thread_id,
                                    surface,
                                    tab_id,
                                    event,
                                );
                            }
                            ClientFrame::LiveViewNavigate {
                                req_id,
                                client_request_id: _,
                                thread_id,
                                machine: _,
                                tab_id,
                                url,
                                open_new_tab,
                            } => {
                                let ticket = if phone.is_some() {
                                    match live_access::admit(
                                        &*app.host,
                                        goat2_contracts::PreviewFrameSurface::Browser,
                                        goat2_contracts::LiveAccessMode::Control,
                                    ) {
                                        Ok(ticket) => ticket,
                                        Err(denied) => {
                                            send(
                                                &tx,
                                                HostFrame::command_err(
                                                    req_id,
                                                    live_access::denied_error(denied),
                                                ),
                                            );
                                            continue;
                                        }
                                    }
                                } else {
                                    None
                                };
                                live_view_queue.spawn_navigate(
                                    live_view_control::SpawnNavigateRequest {
                                        req_id,
                                        ticket,
                                        conn_alive: conn_alive.clone(),
                                        thread_id,
                                        tab_id,
                                        url,
                                        open_new_tab: open_new_tab.unwrap_or(false),
                                    },
                                );
                            }
                            ClientFrame::QueryUsage { req_id, refresh } => {
                                let host = app.host.clone();
                                let tx = tx.clone();
                                let refresh = refresh.unwrap_or(false);
                                tokio::spawn(async move {
                                    // The usage ledger starts once restart recovery ended (P4-B).
                                    let _ = host.wait_operational().await;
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
                                // The main bot is loaded by restart recovery (P4-B).
                                let host = app.host.clone();
                                let tx = tx.clone();
                                tokio::spawn(async move {
                                    let ready = host.wait_operational().await;
                                    let reply = match ready.map_err(|why| Box::new(crate::api::command_error(crate::api::Reason::NotAvailable, why))).and_then(|()| host.read_client_preferences()) {
                                        Ok(value) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue {
                                            onboarding_started_at: value.onboarding_started_at,
                                            onboarding_completed_at: value.onboarding_completed_at,
                                            default_model_selection: value.default_model_selection,
                                            main_bot_model_chosen_by_person: host.main_bot_model_chosen_by_person(),
                                            ..Default::default()
                                        }),
                                        Err(error) => HostFrame::command_err(req_id, *error),
                                    };
                                    send(&tx, reply);
                                });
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
                            ClientFrame::ReadAppearance { req_id, .. } => {
                                let reply = match app.host.watch_appearance() {
                                    Some(rx) => HostFrame::command_ok(
                                        req_id,
                                        goat2_contracts::CommandValue {
                                            appearance: Some(Box::new(rx.borrow().clone())),
                                            ..goat2_contracts::CommandValue::default()
                                        },
                                    ),
                                    None => HostFrame::command_err(
                                        req_id,
                                        crate::api::command_error(
                                            crate::api::Reason::NotAvailable,
                                            "appearance settings are not kept by this host",
                                        ),
                                    ),
                                };
                                send(&tx, reply);
                            }
                            ClientFrame::UpdateAppearance { req_id, theme_mode, theme_id, custom_themes, .. } => {
                                // One whole-file write, answered inline and in arrival order like
                                // keybindings_save; appearance_updated reaches every local window
                                // through the appearance watch above.
                                let patch = goat2_contracts::ClientAppearancePatch { theme_mode, theme_id, custom_themes };
                                let reply = match app.host.update_appearance(patch) {
                                    Ok(saved) => HostFrame::command_ok(
                                        req_id,
                                        goat2_contracts::CommandValue {
                                            appearance: Some(Box::new(saved)),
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
                                    None => error(&tx,Some(sub_id),None,"not_available",Unshipped::Feed.message()),
                                }
                            }
                            ClientFrame::SubscribeFleetSummary { sub_id } => {
                                subs.remove(&sub_id);
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let _obs=app.host.register_fleet_observer();
                                        let policy=push_policy.clone(); let handle=tokio::spawn(async move { let _obs=_obs; fleet_summary(host,rx,tx,id,policy).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available",Unshipped::Feed.message()),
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
                                    None => error(&tx,Some(sub_id),None,"not_available",Unshipped::Feed.message()),
                                }
                            }
                            ClientFrame::SubscribeArtifacts { sub_id, machine } => {
                                subs.remove(&sub_id);
                                if remote_thread::is_remote(app.host.as_ref(), machine.as_ref()) {
                                    let tx = tx.for_subscription(); let live = tx.live.clone();
                                    let host = app.host.clone(); let id = sub_id.clone();
                                    let machine = machine.expect("remote subscription has a machine");
                                    let handle = tokio::spawn(async move { remote_artifacts::forward(host, tx, machine, id).await });
                                    subs.insert(sub_id, Sub::new(handle, None, live));
                                    continue;
                                }
                                match app.host.watch_artifacts() {
                                    Some(rx) => {
                                        let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { artifacts_feed(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","artifacts are not turned on on this host"),
                                }
                            }
                            ClientFrame::SubscribeStorageCleanup { sub_id, .. } => {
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
                            ClientFrame::SubscribeMemory { sub_id, .. } => {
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
                                    None => error(&tx,Some(sub_id),None,"not_available",Unshipped::Feed.message()),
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
            state = live_access::changed(&mut live_access_rx) => {
                drop_unwatchable_previews(&mut subs, &tx, &state);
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

/// Ends a paired phone's previews of surfaces this host's remote live access no longer lets it watch.
fn drop_unwatchable_previews(
    subs: &mut HashMap<String, Sub>,
    tx: &Tx,
    state: &goat2_host_kit::live_access::LiveAccessState,
) {
    let gone = live_access::unwatchable(state);
    let ended: Vec<String> = subs
        .iter()
        .filter(|(_, sub)| sub.preview_surface().is_some_and(|s| gone.contains(&s)))
        .map(|(id, _)| id.clone())
        .collect();
    for id in ended {
        subs.remove(&id);
        error(
            tx,
            Some(id),
            None,
            "live_access_off",
            "This machine no longer shares this live view with other devices.",
        );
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
    let listed = |name: &str| {
        capabilities
            .as_ref()
            .is_some_and(|c| c.as_slice().iter().any(|cap| cap == name))
    };
    let guide = listed(crate::screen::relay::PERMISSION_GUIDE_CAPABILITY);
    // Track 6A-2: only a desktop that enforces the blocked browser hosts gets requests while the list is non-empty.
    let blocked_hosts = listed(crate::screen::relay::BLOCKED_HOSTS_CAPABILITY);
    *relay_seq = Some(relay.attach_with_caps(epoch, sink, guide, blocked_hosts));
}

// The per-host test-only overflow trigger lives in goat2-host-peer (PART_HOT Wave 0b).
pub use goat2_host_peer::overflow::OverflowTrigger;

#[cfg(test)]
mod problem_report_http_tests;
#[cfg(test)]
mod tests;

// Lane WC review R1: the storage cleanup feed never loses a run's end when the next run starts before
// it woke, and sends the report a run made before that run's end.
#[cfg(test)]
mod storage_cleanup_feed_tests;

#[cfg(test)]
mod preview_viewer_cap_tests {
    use super::*;

    #[test]
    fn host_preview_slots_stop_at_the_cap_and_free_on_drop() {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let held: Vec<_> = (0..3)
            .map(|_| PreviewHostSlot::acquire_from(&COUNTER, 3).expect("under the cap"))
            .collect();
        assert!(
            PreviewHostSlot::acquire_from(&COUNTER, 3).is_none(),
            "fourth viewer refused"
        );
        drop(held);
        assert_eq!(COUNTER.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(PreviewHostSlot::acquire_from(&COUNTER, 3).is_some());
    }

    #[test]
    fn connection_preview_room_counts_every_surface() {
        let counts: PreviewSubCounts = Arc::default();
        assert!(preview_connection_has_room(&counts));
        counts.lock().unwrap().insert(
            (
                ThreadId::new("t-1"),
                goat2_contracts::PreviewFrameSurface::Browser,
            ),
            MAX_PREVIEW_SUBS_PER_CONNECTION - 1,
        );
        assert!(preview_connection_has_room(&counts));
        counts.lock().unwrap().insert(
            (
                ThreadId::new("t-2"),
                goat2_contracts::PreviewFrameSurface::Desktop,
            ),
            1,
        );
        assert!(!preview_connection_has_room(&counts));
    }
}
