//! Authenticated WebSocket subscriptions for the UI.

mod board;
mod codec;
mod codex_hooks;
mod conn_support;
mod connection;
pub mod control_media;
pub mod control_proofs;
use self::conn_support::*;
mod fanout;
use self::fanout::*;
mod frames;
use self::frames::*;
mod outgoing;
mod transport_negotiation;
use self::connection::connection;
use self::outgoing::*;
mod cards_answer;
mod cards_client;
mod cards_feed;
mod cards_remote;
mod external_jobs;
mod feeds_fleet;
mod feeds_inbox;
mod feeds_status;
mod flow_marks;
mod lanes;
mod live_access;
mod live_view_control;
mod locate_thread;
mod notification_dismiss;
mod page_budget;
pub mod peer;
mod peer_open;
pub mod pen_delivery;
pub mod phone;
mod phones_feed;
mod preview;
mod project_pages;
mod project_pages_rollups;
mod prompt_suggestion;
mod push;
mod push_seal;
pub mod remote_app;
mod remote_artifacts;
mod remote_board;
pub mod remote_panel;
mod remote_projects;
pub mod remote_settings;
mod remote_storage;
mod remote_thread;
mod remote_thread_promote;
mod replay;
mod replay_batch;
mod replay_branch;
mod replay_fold;
mod replay_gap;
mod storage_compact;
mod storage_measure;
mod streams;
pub mod tcp_drain;
#[cfg(any(test, feature = "test-support"))]
pub mod test_ping;
mod thread_feed;
mod thread_groups;
mod warm_thread;
mod writer;
use self::cards_answer::*;
use self::cards_client::*;
use self::cards_feed::*;
use self::cards_remote::*;
use self::feeds_fleet::*;
use self::feeds_inbox::*;
use self::feeds_status::*;
use self::live_view_control::*;
pub(crate) use self::live_view_control::{
    admit_peer_browser_control, close_live_view_tab_for_peer,
};
use self::phones_feed::*;
use self::preview::*;
use self::replay::*;
pub use self::replay_fold::{THIN_ANSWER_CHARS, fold_settled_turns};
use self::streams::*;
pub use self::streams::{WIDGET_COALESCE_BYTES, WIDGET_COALESCE_EVERY, WIDGET_TRUNCATED_MARKER};
use self::thread_feed::*;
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
        ConnectInfo, DefaultBodyLimit, Json, Query, State, WebSocketUpgrade,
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

#[derive(Clone)]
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
    /// The host's phone alert feed (capability [goat2_contracts::PHONE_ALERTS_CAPABILITY]): paired phones that sent
    /// `set_client_presence` get each alert the doorbell let through as `phone_alert`. None: this router serves none.
    pub phone_alerts: Option<goat2_host_ports::push::phone_alerts::PhoneAlertHub>,
    /// Grant SchemaBinary frames and the S2 credit window to clients that offer them (Part 9 P9-1).
    /// Off by default until the phone's native bridge ships; \`GOAT2_SCHEMA_BINARY=1\` turns it on
    /// ([schema_binary_from_env]). Off, an offer gets an empty grant and binary frames close with 1003.
    pub schema_binary: bool,
    /// Grant `client_ws.zstd/1` per-frame zstd compression on Browser/Phone <-> Host JSON frames
    /// (Part 14 P14-3). On by default; `GOAT2_CLIENT_WS_ZSTD=0` turns it off
    /// ([client_ws_zstd_from_env]). Clients that never negotiate stay on plain text, and so does this
    /// computer's own window ([from_this_computer]).
    pub client_ws_zstd: bool,
    /// Size the S2 credit window to the path. On by default; `GOAT2_TERMINAL_ADAPTIVE_WINDOW=0` keeps it at
    /// 256 KiB. Only matters with [Self::schema_binary].
    pub terminal_adaptive_window: bool,
    /// What answers the person's thread group frames (`subscribe_thread_groups`, `orchestration_change`,
    /// P15-6); goat2-host sets it. None: this router serves neither.
    pub orchestration: Option<Arc<dyn crate::api::OrchestrationUi>>,
    /// Bytes a phone connection may have written that the phone has not confirmed reading (SN-H2a,
    /// flow_marks.rs); 0 turns the limit off. `GOAT2_PHONE_FLOW_LIMIT=0` does the same. This machine's own UI
    /// is never limited.
    pub phone_unanswered_max_bytes: u64,
    /// How long a phone at that limit may stay silent before the limit is dropped for the connection.
    pub phone_answer_wait: Duration,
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
            phone_alerts: None,
            schema_binary: schema_binary_from_env(
                std::env::var("GOAT2_SCHEMA_BINARY").ok().as_deref(),
            ),
            client_ws_zstd: client_ws_zstd_from_env(
                std::env::var("GOAT2_CLIENT_WS_ZSTD").ok().as_deref(),
            ),
            terminal_adaptive_window: on_unless_disabled(
                std::env::var("GOAT2_TERMINAL_ADAPTIVE_WINDOW")
                    .ok()
                    .as_deref(),
            ),
            orchestration: None,
            phone_unanswered_max_bytes: if on_unless_disabled(
                std::env::var("GOAT2_PHONE_FLOW_LIMIT").ok().as_deref(),
            ) {
                128 * 1024
            } else {
                0
            },
            phone_answer_wait: Duration::from_secs(30),
        }
    }
}
/// `GOAT2_CLIENT_WS_ZSTD`: `client_ws.zstd/1` is served unless the variable says `0`, `false` or `off`.
pub fn client_ws_zstd_from_env(value: Option<&str>) -> bool {
    on_unless_disabled(value)
}
fn on_unless_disabled(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
}
/// `GOAT2_SCHEMA_BINARY`: SchemaBinary is granted only when the variable says `1`, `true` or `on`.
pub fn schema_binary_from_env(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on"))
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
    /// Shared per-tick `Arc<FleetSnapshot>` cache across all `fleet` / `fleet_summary` subscribers.
    fleet_cache: Arc<FleetCache>,
    /// Set once the host's cold historical unread cache has been queued for background refresh,
    /// avoiding O(N) full-store scans on every subsequent resumed `subscribe_cards`.
    cold_unread_warmed: Arc<AtomicBool>,
    /// Single-use short-TTL ticket store for browser WebSocket upgrades (`?ticket=`).
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    /// Shared temporary web session registry for real-time Desktop UI alerts.
    temp_web_sessions: Option<Arc<goat2_host_mesh::temp_web_sessions::TemporaryWebSessions>>,
    account: Option<Arc<crate::account_http::SharedAccountCaches>>,
    /// Host-shared home-side OAuth loopback relay for remote provider sign-in.
    provider_oauth_relay: Arc<crate::provider_oauth_relay::ProviderOAuthRelay>,
    /// Tests only ([WriterPause]); None in a served router.
    pause: Option<Arc<WriterPause>>,
    /// The board live view (capability board_ws/1); None when the host serves no boards.
    board: Option<Arc<board::BoardHub>>,
    /// Holds the job store open for as long as the router serves.
    _external_jobs: Option<Arc<goat2_host_ports::external_jobs::ExternalJobStore>>,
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
    hidden: Option<project_pages::Hidden>,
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
            hidden: None,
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
    router_inner(host, options, None, None, None, None)
}
pub fn router_with_tickets(
    host: Arc<dyn WsHost>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
) -> Router {
    router_inner(host, WsOptions::default(), Some(tickets), None, None, None)
}
pub fn router_with_tickets_and_data_dir(
    host: Arc<dyn WsHost>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
    data_dir: std::path::PathBuf,
) -> Router {
    router_with_tickets_data_dir_and_orchestration(host, tickets, data_dir, None)
}
/// [router_with_tickets_and_data_dir] answering the person's thread group frames through `orchestration` (P15-6,
/// [WsOptions::orchestration]).
pub fn router_with_tickets_data_dir_and_orchestration(
    host: Arc<dyn WsHost>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
    data_dir: std::path::PathBuf,
    orchestration: Option<Arc<dyn crate::api::OrchestrationUi>>,
) -> Router {
    let sessions = crate::account_http::shared_temp_web_sessions_for_data_dir(&data_dir);
    let options = WsOptions {
        orchestration,
        ..WsOptions::default()
    };
    router_inner(
        host,
        options,
        Some(tickets),
        Some(sessions),
        Some(crate::account_http::SharedAccountCaches::for_data_dir(
            Some(&data_dir),
        )),
        None,
    )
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
    router_inner(host, options, None, None, None, pause)
}
fn router_inner(
    host: Arc<dyn WsHost>,
    options: WsOptions,
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    temp_web_sessions: Option<Arc<goat2_host_mesh::temp_web_sessions::TemporaryWebSessions>>,
    account: Option<Arc<crate::account_http::SharedAccountCaches>>,
    pause: Option<Arc<WriterPause>>,
) -> Router {
    // screen.app({ host }) reaches other machines through this host's Pen 2 dialer.
    remote_app::install(&host);
    // Opened with the router, so job threads on other machines are labeled from the first remote card.
    let external_jobs = options.orchestration.as_deref().and_then(|ui| {
        external_jobs::store(Some(ui))
            .inspect_err(|error| tracing::warn!(reason = %error.message, "external jobs are off"))
            .ok()
    });
    Router::new()
        .route("/ws", get(upgrade))
        .route(
            "/diagnostics",
            get(get_diagnostics).layer(axum::middleware::from_fn(crate::http_wire::snapshot)),
        )
        .route(
            "/diagnostics/problem-report",
            post(post_problem_report).layer(DefaultBodyLimit::max(
                crate::diagnostics::MAX_PROBLEM_REPORT_BODY_BYTES,
            )),
        )
        .route(
            "/help/docs",
            get(get_help_docs).layer(axum::middleware::from_fn(crate::http_wire::snapshot)),
        )
        .with_state(App {
            board: host.board().map(board::BoardHub::new),
            host,
            options,
            inbox_wires: Arc::default(),
            fleet_cache: Arc::default(),
            cold_unread_warmed: Arc::default(),
            locate_cache: Arc::default(),
            locate_slots: Arc::new(tokio::sync::Semaphore::new(8)),
            ws_tickets,
            temp_web_sessions,
            account,
            provider_oauth_relay: Arc::default(),
            pause,
            _external_jobs: external_jobs,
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
        probe_wsl: query.rescan_strays.unwrap_or(false),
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
fn phone_app(
    host: Arc<dyn WsHost>,
    options: WsOptions,
    inbox_wires: Arc<InboxWires>,
    fleet_cache: Arc<FleetCache>,
    cold_unread_warmed: Arc<AtomicBool>,
) -> App {
    App {
        _external_jobs: None,
        board: host.board().map(board::BoardHub::new),
        host,
        options,
        inbox_wires,
        fleet_cache,
        cold_unread_warmed,
        locate_cache: Arc::default(),
        locate_slots: Arc::new(tokio::sync::Semaphore::new(8)),
        ws_tickets: None,
        temp_web_sessions: None,
        account: None,
        pause: None,
        provider_oauth_relay: Arc::new(crate::provider_oauth_relay::ProviderOAuthRelay::new()),
    }
}

async fn upgrade(
    State(app): State<App>,
    Query(auth): Query<Auth>,
    peer: Option<axum::Extension<ConnectInfo<tcp_drain::UiPeer>>>,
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
    let sender = if from_this_computer(&headers) {
        crate::api::SealedSender::LocalWindow
    } else {
        crate::api::SealedSender::Browser
    };
    let probe = peer.and_then(|axum::Extension(ConnectInfo(peer))| peer.probe);
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| Box::pin(connection(socket, probe, app, None, sender)))
}

/// Whether a request names this computer itself and no proxy passed it on. The peer address says nothing, because a
/// proxy on this computer connects from loopback too. A tunnel that adds no header looks local.
fn from_this_computer(headers: &HeaderMap) -> bool {
    const PASSED_ON: [&str; 6] = [
        "forwarded",
        "via",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-proto",
        "x-real-ip",
    ];
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| crate::http_guard::parse_host_header(value).ok());
    let here = host.is_some_and(|(name, _)| {
        name.eq_ignore_ascii_case("localhost")
            || name
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    here && !PASSED_ON.iter().any(|name| headers.contains_key(*name))
}

#[cfg(test)]
#[test]
fn only_a_direct_request_to_loopback_is_from_this_computer() {
    let headers = |pairs: &[(&'static str, &str)]| {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, value.parse().unwrap());
        }
        map
    };
    for host in ["127.0.0.1:3873", "localhost:5173", "[::1]:3873"] {
        assert!(from_this_computer(&headers(&[("host", host)])), "{host}");
        let passed_on = headers(&[("host", host), ("x-forwarded-for", "100.64.0.2")]);
        assert!(!from_this_computer(&passed_on), "{host}");
    }
    for host in [
        "mac.tail1234.ts.net",
        "192.168.0.4:3873",
        "localhost.evil.example",
    ] {
        assert!(!from_this_computer(&headers(&[("host", host)])), "{host}");
    }
    assert!(!from_this_computer(&headers(&[])));
}
/// One frame on a connection's outgoing queue, with the subscription that queued it.
// `Tagged` lives in goat2-host-ports (PART_HOT Wave 2 W2-ports): the terminal and forge WebSocket handlers
// moved there send it.
pub(crate) use goat2_host_ports::ws::{Tagged, TerminalOutFrame};

// Shared with the card links of other machines ([goat2_host_peer::cards_zstd]).
pub use goat2_host_peer::client_compression;
const _: () = assert!(
    client_compression::ZSTD_WINDOW_LOG_MAX == goat2_mobile_transport::frame::ZSTD_WINDOW_LOG_MAX
);

// The per-host test-only overflow trigger lives in goat2-host-peer (PART_HOT Wave 0b).
pub use goat2_host_peer::overflow::OverflowTrigger;

#[cfg(test)]
mod problem_report_http_tests;
#[cfg(test)]
mod tests;

// Part 9 P9-1: SchemaBinary negotiation, the 1003 close and the S2 credit window on a real connection.
#[cfg(test)]
mod transport_tests;

// Perf-R8: shared fanout frames (byte identity, bounds) and the fanout benchmark.
#[cfg(test)]
mod fanout_tests;

// Lane WC review R1: the storage cleanup feed never loses a run's end when the next run starts before
// it woke, and sends the report a run made before that run's end.
#[cfg(test)]
mod storage_cleanup_feed_tests;

#[cfg(test)]
mod preview_viewer_cap_tests;
