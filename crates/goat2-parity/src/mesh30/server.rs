//! The mesh-30 fake host: goat2's WebSocket card feed over a synthetic 30-machine world, plus a
//! control and metrics endpoint for the runner (docs/parity/mesh-30.md).
//!
//! It exists only to measure the renderer. Its batching, cursor and epoch rules model PRD perf.md
//! #14; they are not the specification of goat2-host. Every frame is a goat2-contracts value
//! serialized with serde, as goat2-host sends it.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    AgentSurfaceErrorCode, CardCursor, ClientFrame, CommandError, Epoch, HostFrame, ThreadCard,
    ThreadId,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, mpsc};
use tokio::task::JoinHandle;

use super::batch::{BATCH_MS_RANGE, Batcher, ChurnSchedule};
use super::metrics::{
    CardChange, EventKind, Metrics, MetricsReport, WorldReport, now_ms, rfc3339_ms,
};
use super::world::{AnswerKind, SplitMix64, World, WorldConfig};

/// The refusal text for feeds the fake host does not serve (goat2-host's own wording).
pub const FEED_NOT_AVAILABLE: &str = "this feed is not available yet";
pub const NO_THREAD_LOGS: &str =
    "the mesh-30 fake host keeps no thread logs (it measures the card feed only)";
pub const NO_COMMANDS: &str = "the mesh-30 fake host runs no engine and serves no commands";

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub world: WorldConfig,
    pub churn_every: Duration,
    pub batch: Duration,
    pub churn_on: bool,
    pub port: u16,
    pub control_port: u16,
    pub token: Option<String>,
    /// Live (post-snapshot) bytes a connection may have queued before its cards subscriptions
    /// overflow: their queued frames are dropped and they are caught up in place.
    pub queue_cap_bytes: usize,
    pub ping_interval: Duration,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            world: WorldConfig::default(),
            churn_every: Duration::from_millis(1000),
            batch: Duration::from_millis(16),
            churn_on: true,
            port: 0,
            control_port: 0,
            token: None,
            queue_cap_bytes: 8 * 1024 * 1024,
            ping_interval: Duration::from_secs(goat2_contracts::limits::PING_INTERVAL_SECS),
        }
    }
}

impl HostConfig {
    pub fn validate(&self) -> Result<(), String> {
        let batch_ms = self.batch.as_millis() as u64;
        if !BATCH_MS_RANGE.contains(&batch_ms) {
            return Err(format!(
                "--batch-ms must be between {} and {} (PRD perf.md #14), got {batch_ms}",
                BATCH_MS_RANGE.start(),
                BATCH_MS_RANGE.end()
            ));
        }
        if self.churn_every.is_zero() {
            return Err("--churn-every-ms must be at least 1".into());
        }
        if self.world.machines == 0 || self.world.cards < self.world.machines {
            return Err("need at least one machine and one card per machine".into());
        }
        if self.world.churn_pct > 100 {
            return Err("--churn-pct must be at most 100".into());
        }
        Ok(())
    }
}

/// The ready line the host prints once every card is loaded and churn has started.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadyLine {
    pub ws_url: String,
    pub token: String,
    pub control_url: String,
    pub ready: bool,
    pub machines: usize,
    pub cards: usize,
    pub epoch: String,
}

/// One closed batch window: the latest value of every card changed in it.
#[derive(Debug)]
pub struct Batch {
    pub epoch: Epoch,
    pub cards: Vec<ThreadCard>,
}

struct Core {
    world: World,
    batcher: Batcher,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    /// Network drop: the socket goes away without a close frame.
    Drop,
    /// Send queue over its cap: every cards subscription of the connection drops its queue and is
    /// caught up in place from the last cursor it delivered (PRD perf.md #6, owner 2026-11-29).
    Overflow,
    /// The host rebuilt its index: connections end as on a restart.
    Epoch,
}

pub struct Shared {
    cfg: HostConfig,
    token: String,
    tickets: goat2_host_kit::auth::ws_ticket::WsTicketStore,
    guard: goat2_host_kit::http_guard::HttpGuard,
    core: Mutex<Core>,
    metrics: Mutex<Metrics>,
    batches: broadcast::Sender<Arc<Batch>>,
    conns: Mutex<HashMap<u64, mpsc::UnboundedSender<Control>>>,
    next_conn: AtomicU64,
    churn_on: AtomicBool,
    churn_wake: Notify,
    ready: AtomicBool,
    started_at: f64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn record(&self, conn: Option<u64>, kind: EventKind) {
        lock(&self.metrics).record(now_ms(), conn, kind);
    }

    pub fn metrics_report(&self) -> MetricsReport {
        let world = {
            let core = lock(&self.core);
            let w = &core.world;
            WorldReport {
                machines: w.config().machines,
                cards: w.cards().len(),
                projects: w.config().machines,
                needs_you_cards: w.needs_you_cards(),
                epoch: w.epoch().to_string(),
                epoch_changes: w.epoch_changes(),
                card_seq: w.card_seq(),
            }
        };
        let metrics = lock(&self.metrics);
        metrics.report(
            self.started_at,
            now_ms(),
            self.ready.load(Ordering::SeqCst),
            world,
        )
    }

    fn close_all(&self, control: Control, action: &str) -> usize {
        let conns = lock(&self.conns);
        let closed = if control == Control::Overflow {
            0
        } else {
            conns.len()
        };
        self.record(
            None,
            EventKind::Control {
                action: action.into(),
                closed,
            },
        );
        for tx in conns.values() {
            let _ = tx.send(control);
        }
        conns.len()
    }
}

pub struct Running {
    pub ready: ReadyLine,
    pub shared: Arc<Shared>,
    pub ws_addr: SocketAddr,
    pub control_addr: SocketAddr,
}

/// Bind both listeners, build the world, start churn, serve. Returns once the host is ready.
pub async fn start(cfg: HostConfig) -> std::io::Result<Running> {
    cfg.validate().map_err(std::io::Error::other)?;
    let ws_listener = tokio::net::TcpListener::bind(("127.0.0.1", cfg.port)).await?;
    let control_listener = tokio::net::TcpListener::bind(("127.0.0.1", cfg.control_port)).await?;
    let ws_addr = ws_listener.local_addr()?;
    let control_addr = control_listener.local_addr()?;
    let token = cfg.token.clone().unwrap_or_else(|| {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
            ^ u64::from(std::process::id()).rotate_left(32);
        SplitMix64::new(seed).uuid()
    });
    let world = World::new(cfg.world.clone(), &rfc3339_ms(now_ms()));
    let mut metrics = Metrics::default();
    metrics.churn.every_ms = cfg.churn_every.as_millis() as u64;
    metrics.churn.batch_ms = cfg.batch.as_millis() as u64;
    metrics.churn.cards_per_period = (0..cfg.world.machines)
        .map(|m| world.churn_per_tick(m))
        .sum();
    let epoch = world.epoch().to_string();
    let (batches, _) = broadcast::channel(4096);
    let mut guard_config =
        goat2_host_kit::http_guard::HttpGuardConfig::base(Some(ws_addr.port()), true);
    let web_port = std::env::var("GOAT2_WEB_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(5743);
    guard_config
        .allow_origin(&format!("http://localhost:{web_port}"))
        .expect("valid web origin");
    let guard = goat2_host_kit::http_guard::HttpGuard::new(guard_config);
    let tickets = goat2_host_kit::auth::ws_ticket::WsTicketStore::default();
    let shared = Arc::new(Shared {
        tickets: tickets.clone(),
        guard: guard.clone(),
        token: token.clone(),
        core: Mutex::new(Core {
            world,
            batcher: Batcher::new(cfg.batch),
        }),
        metrics: Mutex::new(metrics),
        batches,
        conns: Mutex::new(HashMap::new()),
        next_conn: AtomicU64::new(1),
        churn_on: AtomicBool::new(cfg.churn_on),
        churn_wake: Notify::new(),
        ready: AtomicBool::new(false),
        started_at: now_ms(),
        cfg,
    });
    // The starting churn state, so every phase knows whether churn was on when it began.
    shared.record(
        None,
        EventKind::Control {
            action: if shared.churn_on.load(Ordering::SeqCst) {
                "churn on"
            } else {
                "churn off"
            }
            .into(),
            closed: 0,
        },
    );
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(churn_loop(shared.clone(), started_tx));
    let _ = started_rx.await;
    let ws_app = Router::new()
        .route("/ws", get(ws_upgrade))
        .with_state(shared.clone())
        .merge(
            goat2_host_kit::auth::ws_ticket::router_with_guard(
                token.clone(),
                tickets,
                guard.clone(),
            )
            .layer(axum::middleware::from_fn_with_state(
                guard,
                goat2_host_kit::http_guard::middleware,
            )),
        );
    let control_app = control_router(shared.clone());
    tokio::spawn(async move {
        let _ = axum::serve(ws_listener, ws_app).await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(control_listener, control_app).await;
    });
    shared.ready.store(true, Ordering::SeqCst);
    // In the log too, so the gate reads readiness from the log rather than from a flag.
    shared.record(
        None,
        EventKind::Control {
            action: "ready".into(),
            closed: 0,
        },
    );
    let ready = ReadyLine {
        ws_url: format!("ws://{ws_addr}/ws"),
        token,
        control_url: format!("http://{control_addr}"),
        ready: true,
        machines: shared.cfg.world.machines,
        cards: shared.cfg.world.cards,
        epoch,
    };
    Ok(Running {
        ready,
        shared,
        ws_addr,
        control_addr,
    })
}

async fn churn_loop(shared: Arc<Shared>, started: tokio::sync::oneshot::Sender<()>) {
    let machines = shared.cfg.world.machines;
    let mut schedule = ChurnSchedule::new(Instant::now(), shared.cfg.churn_every, machines);
    let mut was_on = shared.churn_on.load(Ordering::SeqCst);
    let _ = started.send(());
    loop {
        let on = shared.churn_on.load(Ordering::SeqCst);
        if on && !was_on {
            schedule.restart(Instant::now());
        }
        was_on = on;
        let deadline = lock(&shared.core).batcher.deadline();
        let tick = if on { schedule.next_due() } else { None };
        let wake = match (deadline, tick) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match wake {
            Some(at) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(at)) => {}
                    _ = shared.churn_wake.notified() => continue,
                }
            }
            None => {
                shared.churn_wake.notified().await;
                continue;
            }
        }
        let now = Instant::now();
        let stamp = rfc3339_ms(now_ms());
        let mut core = lock(&shared.core);
        let core = &mut *core;
        if shared.churn_on.load(Ordering::SeqCst) {
            for machine in schedule.take_due(now) {
                let changed = core.world.churn_machine(machine, &stamp);
                {
                    let changes = changed
                        .iter()
                        .map(|&i| {
                            let card = core.world.card(i);
                            CardChange {
                                id: card.id.to_string(),
                                seq: card.card_seq,
                            }
                        })
                        .collect();
                    let mut metrics = lock(&shared.metrics);
                    metrics.record(now_ms(), None, EventKind::ChurnTick { changes });
                }
                core.batcher.add(now, changed);
            }
        }
        let opened = core.batcher.opened();
        if let Some(indexes) = core.batcher.take_due(now) {
            let window_ms = opened.map_or(0.0, |o| now.duration_since(o).as_secs_f64() * 1000.0);
            let cards: Vec<ThreadCard> = indexes
                .iter()
                .map(|&i| core.world.card(i).clone())
                .collect();
            {
                let mut metrics = lock(&shared.metrics);
                metrics.record(
                    now_ms(),
                    None,
                    EventKind::BatchPublished {
                        cards: cards.len() as u64,
                        window_ms,
                    },
                );
            }
            // Published under the core lock, so a subscribe's snapshot and its receiver agree.
            let _ = shared.batches.send(Arc::new(Batch {
                epoch: core.world.epoch().clone(),
                cards,
            }));
        }
    }
}

#[derive(Deserialize)]
struct Auth {
    token: Option<String>,
    ticket: Option<String>,
}

async fn ws_upgrade(
    State(shared): State<Arc<Shared>>,
    Query(auth): Query<Auth>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Some(ticket) = auth.ticket.as_deref() {
        if shared
            .guard
            .check_request(&Method::GET, &"/ws".parse().unwrap(), &headers)
            .is_err()
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        let origin = headers
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        if !shared
            .tickets
            .consume_for_origin(ticket, origin)
            .is_ok_and(|p| p.scope == "ws")
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        return ws
            .max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
            .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
            .on_upgrade(move |socket| connection(socket, shared));
    }
    let header = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let ok = header == Some(shared.token.as_str()) || auth.token.as_deref() == Some(&shared.token);
    if !ok {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| connection(socket, shared))
}

enum Out {
    Frames {
        texts: Vec<String>,
        cards: u64,
        resets: u64,
        live_bytes: usize,
        /// The cards subscription and generation these frames belong to; frames of an older
        /// generation were dropped by an overflow and are discarded unsent.
        owner: Option<(Arc<SubState>, u64)>,
        /// The cursor of the `cards_caught_up` among these frames, delivered once written.
        caught_up: Option<CardCursor>,
        /// Recorded once these frames are written and flushed (a catch-up counts only then).
        written: Option<Box<EventKind>>,
    },
    /// Answered once every frame queued before it has been written or discarded.
    Barrier(tokio::sync::oneshot::Sender<()>),
}

/// One cards subscription's overflow state, shared by its task and the connection's writer.
#[derive(Debug, Default)]
pub struct SubState {
    sub_id: String,
    generation: AtomicU64,
    /// The cursor of the last `cards_caught_up` written to the socket for this subscription.
    delivered: Mutex<Option<CardCursor>>,
    overflow: Notify,
}

fn frame_text(frame: &HostFrame) -> String {
    serde_json::to_string(frame).expect("host frames serialize")
}

/// Frames answering one `subscribe_cards` (reset, cards, caught-up), built from the world.
pub fn answer_frames(sub_id: &str, answer: &super::world::Answer) -> Vec<HostFrame> {
    let mut frames = Vec::with_capacity(answer.cards.len() + 2);
    if let AnswerKind::Reset(reason) = answer.kind {
        frames.push(HostFrame::CardsReset {
            machine: None,
            sub_id: sub_id.to_owned(),
            reason,
            epoch: answer.cursor.epoch.clone(),
        });
    }
    for card in &answer.cards {
        frames.push(HostFrame::CardChanged {
            sub_id: sub_id.to_owned(),
            card: Box::new(card.clone()),
        });
    }
    frames.push(HostFrame::CardsCaughtUp {
        remotes_truncated: Vec::new(),
        sub_id: sub_id.to_owned(),
        cursor: answer.cursor.clone(),
        delta: false,
    });
    frames
}

/// The refusal for a frame the fake host does not serve: commands get `command_result`
/// unavailable, other subscriptions `error {subId, not_available}`.
pub fn refusal(value: &Value) -> HostFrame {
    let ty = value.get("type").and_then(Value::as_str).unwrap_or("");
    let req_id = value
        .get("reqId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let sub_id = value
        .get("subId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    match (ty, req_id, sub_id) {
        ("read_page", req_id, _) => HostFrame::Error {
            sub_id: None,
            req_id,
            code: "not_available".into(),
            message: NO_THREAD_LOGS.into(),
        },
        (_, Some(req_id), _) => HostFrame::command_err(
            req_id,
            CommandError {
                code: AgentSurfaceErrorCode::Unavailable,
                reason: "not_available".into(),
                message: NO_COMMANDS.into(),
                retryable: false,
                details: None,
            },
        ),
        (_, None, Some(sub_id)) => HostFrame::Error {
            sub_id: Some(sub_id),
            req_id: None,
            code: "not_available".into(),
            message: FEED_NOT_AVAILABLE.into(),
        },
        _ => HostFrame::Error {
            sub_id: None,
            req_id: None,
            code: "not_available".into(),
            message: NO_COMMANDS.into(),
        },
    }
}

fn bad_frame(value: Option<&Value>) -> HostFrame {
    let tag = value
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        .filter(|t| {
            !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        });
    HostFrame::Error {
        sub_id: None,
        req_id: None,
        code: "bad_frame".into(),
        message: match tag {
            Some(tag) => format!("not a valid {tag} frame"),
            None => "not a valid client frame".into(),
        },
    }
}

fn one(frame: HostFrame) -> Out {
    Out::Frames {
        texts: vec![frame_text(&frame)],
        cards: 0,
        resets: 0,
        live_bytes: 0,
        owner: None,
        caught_up: None,
        written: None,
    }
}

async fn connection(socket: WebSocket, shared: Arc<Shared>) {
    let id = shared.next_conn.fetch_add(1, Ordering::SeqCst);
    let (ctl_tx, mut ctl_rx) = mpsc::unbounded_channel();
    lock(&shared.conns).insert(id, ctl_tx);
    shared.record(Some(id), EventKind::Connect);
    let (mut sink, mut stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Out>();
    let live_queued = Arc::new(AtomicUsize::new(0));
    let mut subs: HashMap<String, (JoinHandle<()>, Arc<SubState>)> = HashMap::new();
    let ping_every = shared.cfg.ping_interval;
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + ping_every, ping_every);
    let reason: &str = loop {
        tokio::select! {
            incoming = stream.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    handle_text(&shared, id, text.as_str(), &out_tx, &mut subs, &live_queued);
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break "client closed",
                Some(Ok(_)) => {}
            },
            out = out_rx.recv() => match out {
                Some(Out::Frames { texts, cards, resets, live_bytes, owner, caught_up, written }) => {
                    if let Some((state, generation)) = &owner
                        && *generation != state.generation.load(Ordering::SeqCst)
                    {
                        live_queued.fetch_sub(live_bytes, Ordering::SeqCst);
                        shared.record(Some(id), EventKind::Discarded { frames: texts.len() as u64, cards });
                        continue;
                    }
                    let frames = texts.len() as u64;
                    let mut failed = false;
                    for text in texts {
                        if sink.feed(Message::Text(text.into())).await.is_err() { failed = true; break; }
                    }
                    if failed || sink.flush().await.is_err() { break "write failed"; }
                    live_queued.fetch_sub(live_bytes, Ordering::SeqCst);
                    shared.record(Some(id), EventKind::Sent { frames, cards, resets, live: live_bytes > 0 });
                    if let Some(event) = written {
                        shared.record(Some(id), *event);
                    }
                    // The delivered cursor, logged after the catch-up that produced it, so the log
                    // shows which cursor each catch-up resumed from.
                    if let (Some((state, _)), Some(cursor)) = (&owner, caught_up) {
                        *lock(&state.delivered) = Some(cursor.clone());
                        shared.record(Some(id), EventKind::CaughtUpDelivered { sub_id: state.sub_id.clone(), cursor });
                    }
                }
                Some(Out::Barrier(done)) => {
                    let _ = done.send(());
                }
                None => break "host stopping",
            },
            control = ctl_rx.recv() => match control {
                Some(Control::Drop) => break "drop",
                Some(Control::Overflow) => {
                    for (sub_id, (_, state)) in &subs {
                        shared.record(Some(id), EventKind::OverflowRequested { sub_id: sub_id.clone(), trigger: "control".to_owned() });
                        state.overflow.notify_one();
                    }
                }
                Some(Control::Epoch) => break "epoch",
                None => break "host stopping",
            },
            _ = ping.tick() => {
                let _ = out_tx.send(one(HostFrame::Ping { at: rfc3339_ms(now_ms()) }));
            }
        }
    };
    for (_, (handle, _)) in subs {
        handle.abort();
    }
    lock(&shared.conns).remove(&id);
    shared.record(
        Some(id),
        EventKind::Close {
            reason: reason.into(),
        },
    );
    // Dropping both halves ends the TCP connection; a drop sends no close frame.
    drop(sink);
    drop(stream);
}

fn handle_text(
    shared: &Arc<Shared>,
    id: u64,
    text: &str,
    out_tx: &mpsc::UnboundedSender<Out>,
    subs: &mut HashMap<String, (JoinHandle<()>, Arc<SubState>)>,
    live_queued: &Arc<AtomicUsize>,
) {
    let value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => {
            let _ = out_tx.send(one(bad_frame(None)));
            return;
        }
    };
    let frame: ClientFrame = match serde_json::from_value(value.clone()) {
        Ok(f) => f,
        Err(_) => {
            let _ = out_tx.send(one(bad_frame(Some(&value))));
            return;
        }
    };
    match frame {
        ClientFrame::SubscribeCards {
            include_remote: _,
            sub_id,
            after,
            ..
        } => {
            if let Some((old, state)) = subs.remove(&sub_id) {
                // Frames the old subscription already queued are dropped unsent, never delivered late.
                state.generation.fetch_add(1, Ordering::SeqCst);
                old.abort();
            }
            let (answer, rx) = {
                let core = lock(&shared.core);
                (
                    core.world.subscribe(after.as_ref()),
                    shared.batches.subscribe(),
                )
            };
            shared.record(
                Some(id),
                EventKind::SubscribeCards {
                    sub_id: sub_id.clone(),
                    after,
                    answer: answer.kind.name().to_owned(),
                    reset_reason: answer.kind.reset_reason(),
                },
            );
            let frames = answer_frames(&sub_id, &answer);
            let state = Arc::new(SubState {
                sub_id: sub_id.clone(),
                ..SubState::default()
            });
            let _ = out_tx.send(Out::Frames {
                cards: answer.cards.len() as u64,
                resets: u64::from(answer.kind.reset_reason().is_some()),
                texts: frames.iter().map(frame_text).collect(),
                live_bytes: 0,
                owner: Some((state.clone(), 0)),
                caught_up: Some(answer.cursor.clone()),
                written: None,
            });
            let handle = tokio::spawn(live_cards(LiveCards {
                shared: shared.clone(),
                conn: id,
                rx,
                out_tx: out_tx.clone(),
                sub_id: sub_id.clone(),
                cursor: answer.cursor,
                state: state.clone(),
                live_queued: live_queued.clone(),
            }));
            subs.insert(sub_id, (handle, state));
        }
        ClientFrame::SubscribeThread {
            sub_id,
            thread_id,
            after,
            ..
        } => {
            shared.record(
                Some(id),
                EventKind::SubscribeThread {
                    sub_id: sub_id.clone(),
                    thread_id: thread_id.to_string(),
                    after,
                },
            );
            let _ = out_tx.send(one(HostFrame::Error {
                sub_id: Some(sub_id),
                req_id: None,
                code: "not_available".into(),
                message: NO_THREAD_LOGS.into(),
            }));
        }
        ClientFrame::Unsubscribe { sub_id } => {
            shared.record(
                Some(id),
                EventKind::Unsubscribe {
                    sub_id: sub_id.clone(),
                },
            );
            if let Some((old, state)) = subs.remove(&sub_id) {
                // Frames the old subscription already queued are dropped unsent, never delivered late.
                state.generation.fetch_add(1, Ordering::SeqCst);
                old.abort();
            }
        }
        ClientFrame::Pong { .. }
        | ClientFrame::ClientPing { .. }
        | ClientFrame::ResyncItem { .. } => {}
        _ => {
            // Every other stream subscription is counted (PRD perf.md #14: no unneeded stream
            // re-subscription of any kind), then refused like the rest.
            if let Some(frame) = value
                .get("type")
                .and_then(Value::as_str)
                .filter(|t| t.starts_with("subscribe_"))
            {
                shared.record(
                    Some(id),
                    EventKind::SubscribeOther {
                        frame: frame.to_owned(),
                        sub_id: value
                            .get("subId")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    },
                );
            }
            let _ = out_tx.send(one(refusal(&value)));
        }
    }
}

struct LiveCards {
    shared: Arc<Shared>,
    conn: u64,
    rx: broadcast::Receiver<Arc<Batch>>,
    out_tx: mpsc::UnboundedSender<Out>,
    sub_id: String,
    cursor: CardCursor,
    state: Arc<SubState>,
    live_queued: Arc<AtomicUsize>,
}

/// Live batches for one cards subscription: each card newer than what it last got.
///
/// Overflow (the connection's live queue over its cap, a receiver that fell behind the batch
/// stream, or POST /overflow) keeps the socket: the subscription's queued frames are dropped and
/// it is caught up in place from the last `cards_caught_up` cursor the socket delivered, in one
/// push (the cards changed since, latest state, then a new `cards_caught_up`). `cards_reset` comes
/// only when that cursor cannot be served (another epoch). PRD perf.md #6, owner 2026-11-29.
async fn live_cards(mut l: LiveCards) {
    let cap = l.shared.cfg.queue_cap_bytes;
    let mut seen: HashMap<ThreadId, u64> = HashMap::new();
    loop {
        let trigger: &'static str = tokio::select! {
            got = l.rx.recv() => match got {
                Ok(batch) => {
                    if batch.epoch != l.cursor.epoch {
                        continue;
                    }
                    let mut texts = Vec::new();
                    for card in &batch.cards {
                        let last = seen.get(&card.id).copied().unwrap_or(l.cursor.card_seq);
                        if card.card_seq > last {
                            seen.insert(card.id.clone(), card.card_seq);
                            texts.push(frame_text(&HostFrame::CardChanged {
                                sub_id: l.sub_id.clone(),
                                card: Box::new(card.clone()),
                            }));
                        }
                    }
                    if texts.is_empty() {
                        continue;
                    }
                    let bytes: usize = texts.iter().map(String::len).sum();
                    if l.live_queued.fetch_add(bytes, Ordering::SeqCst) + bytes > cap {
                        l.live_queued.fetch_sub(bytes, Ordering::SeqCst);
                        "queue cap"
                    } else {
                        let cards = texts.len() as u64;
                        let generation = l.state.generation.load(Ordering::SeqCst);
                        if l.out_tx
                            .send(Out::Frames {
                                texts,
                                cards,
                                resets: 0,
                                live_bytes: bytes,
                                owner: Some((l.state.clone(), generation)),
                                caught_up: None,
                                written: None,
                            })
                            .is_err()
                        {
                            return;
                        }
                        continue;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => "lagged",
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = l.state.overflow.notified() => "control",
        };
        if trigger != "control" {
            // POST /overflow requests are recorded by the connection when it notifies.
            l.shared.record(
                Some(l.conn),
                EventKind::OverflowRequested {
                    sub_id: l.sub_id.clone(),
                    trigger: trigger.to_owned(),
                },
            );
        }
        if !catch_up(&mut l, trigger).await {
            return;
        }
        seen.clear();
    }
}

/// Drop the subscription's queue and answer it again from its delivered cursor, in place.
/// False when the connection is gone.
async fn catch_up(l: &mut LiveCards, trigger: &'static str) -> bool {
    let generation = l.state.generation.fetch_add(1, Ordering::SeqCst) + 1;
    // Every frame queued before this point is now written or discarded.
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    if l.out_tx.send(Out::Barrier(done_tx)).is_err() || done_rx.await.is_err() {
        return false;
    }
    let after = lock(&l.state.delivered).clone();
    let (answer, rx) = {
        let core = lock(&l.shared.core);
        let answer = core.world.subscribe(after.as_ref());
        // Logged under the world lock: the snapshot's cursor is the last change logged before it.
        l.shared.record(
            Some(l.conn),
            EventKind::CatchUpSnapshot {
                sub_id: l.sub_id.clone(),
                cursor: answer.cursor.clone(),
            },
        );
        (answer, l.shared.batches.subscribe())
    };
    l.rx = rx;
    l.cursor = answer.cursor.clone();
    let resets = u64::from(answer.kind.reset_reason().is_some());
    let frames = answer_frames(&l.sub_id, &answer);
    // Counted as a catch-up only once the writer has written and flushed this push; a newer
    // overflow that discards it leaves its request unanswered until the next catch-up arrives.
    let written = EventKind::CatchUp {
        sub_id: l.sub_id.clone(),
        after,
        cursor: answer.cursor.clone(),
        cards: answer
            .cards
            .iter()
            .map(|c| CardChange {
                id: c.id.to_string(),
                seq: c.card_seq,
            })
            .collect(),
        frames: frames.len() as u64,
        reset_reason: answer.kind.reset_reason(),
        trigger: trigger.to_owned(),
    };
    l.out_tx
        .send(Out::Frames {
            cards: answer.cards.len() as u64,
            resets,
            texts: frames.iter().map(frame_text).collect(),
            live_bytes: 0,
            owner: Some((l.state.clone(), generation)),
            caught_up: Some(answer.cursor),
            written: Some(Box::new(written)),
        })
        .is_ok()
}

#[derive(Deserialize)]
struct PhaseBody {
    name: String,
    at: Option<f64>,
}

#[derive(Deserialize)]
struct ChurnBody {
    on: bool,
}

fn control_router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .route("/phase", get(get_phase).post(post_phase))
        .route("/drop", axum::routing::post(post_drop))
        .route("/overflow", axum::routing::post(post_overflow))
        .route("/epoch", axum::routing::post(post_epoch))
        .route("/churn", axum::routing::post(post_churn))
        .layer(axum::middleware::from_fn(cors))
        .with_state(shared)
}

/// The spec may call the control endpoint from the page as well as from Node.
async fn cors(request: Request, next: Next) -> Response {
    let preflight = request.method() == Method::OPTIONS;
    let mut response = if preflight {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    headers.insert(
        "access-control-allow-methods",
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        "access-control-allow-headers",
        HeaderValue::from_static("content-type"),
    );
    response
}

fn json_response(status: StatusCode, value: Value) -> Response {
    (status, axum::Json(value)).into_response()
}

async fn ready(State(shared): State<Arc<Shared>>) -> Response {
    let ready = shared.ready.load(Ordering::SeqCst);
    let (cards, epoch) = {
        let core = lock(&shared.core);
        (core.world.cards().len(), core.world.epoch().to_string())
    };
    let status = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    json_response(
        status,
        json!({"ready": ready, "cards": cards, "epoch": epoch, "churn": shared.churn_on.load(Ordering::SeqCst)}),
    )
}

async fn metrics(State(shared): State<Arc<Shared>>) -> Response {
    (StatusCode::OK, axum::Json(shared.metrics_report())).into_response()
}

async fn get_phase(State(shared): State<Arc<Shared>>) -> Response {
    let metrics = lock(&shared.metrics);
    let now = now_ms();
    let current = metrics
        .phase_index_at(now)
        .map(|i| metrics.phases()[i].clone());
    json_response(
        StatusCode::OK,
        json!({"name": current.as_ref().map(|p| p.name.clone()), "at": current.map(|p| p.at), "now": now}),
    )
}

async fn post_phase(State(shared): State<Arc<Shared>>, body: axum::body::Bytes) -> Response {
    let Ok(body) = serde_json::from_slice::<PhaseBody>(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "body must be {\"name\": string, \"at\"?: number (ms since 1970)}"}),
        );
    };
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.len() > 64 {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "name must be 1-64 characters"}),
        );
    }
    let received = now_ms();
    let at = body.at.filter(|at| at.is_finite()).unwrap_or(received);
    lock(&shared.metrics).mark_phase(name.clone(), at, received);
    json_response(
        StatusCode::OK,
        json!({"ok": true, "name": name, "at": at, "receivedAt": received}),
    )
}

async fn post_drop(State(shared): State<Arc<Shared>>) -> Response {
    let closed = shared.close_all(Control::Drop, "drop");
    json_response(StatusCode::OK, json!({"ok": true, "closed": closed}))
}

async fn post_overflow(State(shared): State<Arc<Shared>>) -> Response {
    // Nothing closes: every cards subscription is caught up in place.
    let connections = shared.close_all(Control::Overflow, "overflow");
    json_response(
        StatusCode::OK,
        json!({"ok": true, "connections": connections}),
    )
}

async fn post_epoch(State(shared): State<Arc<Shared>>) -> Response {
    // Logged while the world is locked, so no card change of the new epoch is logged before the
    // epoch control (the log's card changes never mix epochs).
    let (epoch, closed) = {
        let mut core = lock(&shared.core);
        core.batcher.clear();
        let epoch = core.world.new_epoch().to_string();
        (epoch, shared.close_all(Control::Epoch, "epoch"))
    };
    json_response(
        StatusCode::OK,
        json!({"ok": true, "epoch": epoch, "closed": closed}),
    )
}

async fn post_churn(State(shared): State<Arc<Shared>>, body: axum::body::Bytes) -> Response {
    let Ok(body) = serde_json::from_slice::<ChurnBody>(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "body must be {\"on\": boolean}"}),
        );
    };
    shared.churn_on.store(body.on, Ordering::SeqCst);
    shared.churn_wake.notify_one();
    shared.record(
        None,
        EventKind::Control {
            action: if body.on { "churn on" } else { "churn off" }.into(),
            closed: 0,
        },
    );
    json_response(StatusCode::OK, json!({"ok": true, "on": body.on}))
}
