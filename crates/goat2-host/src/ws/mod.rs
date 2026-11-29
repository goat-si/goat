//! Authenticated WebSocket subscriptions for the UI.
use std::{
    collections::HashMap,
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
    CardCursor, ClientFrame, Epoch, HostFrame, ItemId, LogLine, ResetReason, ThreadCursor,
    ThreadId, TurnItem, limits,
};
use serde::Deserialize;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
};

/// Kernel send buffer of each connection (set on the listening socket, which accepted sockets
/// inherit). The host's per-connection queue cap only bounds memory if the kernel cannot hold
/// megabytes more: Linux autotunes loopback buffers up to tcp_wmem (4 MiB on lidge), so a client
/// that stopped reading got about 4 MB before the cap filled (P5-N, owner option a).
/// Linux doubles the requested value for its own bookkeeping, so the ceiling there is 512 KiB.
pub const WS_SEND_BUFFER_BYTES: u32 = 256 * 1024;

/// Bound the kernel send buffer of a socket that will listen for UI and agent connections.
pub fn bound_send_buffer(socket: &tokio::net::TcpSocket) -> std::io::Result<()> {
    socket.set_send_buffer_size(WS_SEND_BUFFER_BYTES)
}

/// A loopback listener from the production bind path ([crate::server::bind_exclusive]), so the
/// ws tests fail if that path stops bounding the send buffer. The port guard lives as long as
/// the test process.
#[cfg(test)]
pub(crate) fn test_listener() -> tokio::net::TcpListener {
    let (listener, guard) = crate::server::bind_exclusive(0).unwrap();
    std::mem::forget(guard);
    listener
}

#[derive(Clone, Copy)]
pub struct WsOptions {
    pub ping_interval: Duration,
    /// Bytes a connection may have queued for the client; past it, subscription frames are
    /// dropped and the subscription resets once the client has caught up (PRD perf.md).
    pub queue_cap_bytes: usize,
    /// Text deltas are coalesced per item for this long, or up to `coalesce_bytes`.
    pub coalesce: Duration,
    pub coalesce_bytes: usize,
}
impl Default for WsOptions {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(limits::PING_INTERVAL_SECS),
            queue_cap_bytes: 8 * 1024 * 1024,
            coalesce: Duration::from_millis(25),
            coalesce_bytes: 4096,
        }
    }
}
#[derive(Clone)]
struct App {
    host: Arc<dyn WsHost>,
    options: WsOptions,
}
#[derive(Deserialize)]
struct Auth {
    token: Option<String>,
}

pub fn router(host: Arc<dyn WsHost>) -> Router {
    router_with(host, WsOptions::default())
}
pub fn router_with(host: Arc<dyn WsHost>, options: WsOptions) -> Router {
    Router::new()
        .route("/ws", get(upgrade))
        .with_state(App { host, options })
}
async fn upgrade(
    State(app): State<App>,
    Query(auth): Query<Auth>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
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
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| connection(socket, app))
}
/// A connection's outgoing queue, counted in bytes. The connection's own sender (command
/// results, errors, pings) never drops a frame; a subscription's sender ([Tx::for_subscription])
/// drops its frames once the queue is over the cap and remembers it, so the subscription can
/// start over when the client has caught up.
/// Not a frame: put on a connection's queue after the first cards frames, it tells the socket
/// writer to call [WsHost::cards_caught_up] once every frame before it was written (a failed
/// write ends the connection first, so it never fires for frames that did not go out). Frames
/// are JSON objects, so this text never collides with one.
const AFTER_CARDS_SENT: &str = "\u{0}goat2:after-cards-caught-up";
#[derive(Clone)]
struct Tx {
    inner: mpsc::UnboundedSender<String>,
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
}
impl Tx {
    fn new(inner: mpsc::UnboundedSender<String>, cap: usize) -> Self {
        Self {
            inner,
            queued: Arc::new(AtomicUsize::new(0)),
            enqueued: Arc::new(AtomicU64::new(0)),
            sent: Arc::new(AtomicU64::new(0)),
            cap,
            dropped: None,
            burst_end: Arc::new(AtomicU64::new(0)),
        }
    }
    fn for_subscription(&self) -> Self {
        Self {
            dropped: Some(Arc::new(AtomicBool::new(false))),
            ..self.clone()
        }
    }
    /// The same queue without the drop: a reset's replay and snapshot, a full card list and a
    /// providers list always go out whole (a replay larger than the cap would otherwise drop its
    /// own frames and reset forever). Memory: every reset first waits until the whole queue is
    /// under half the cap ([Tx::wait_drained]) and a large flush goes out whole only then, so the
    /// queue holds at most half the cap, the bursts in flight (one per resetting subscription)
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
    /// The queue has room for a whole burst: under half the cap, as a reset waits for.
    fn has_burst_room(&self) -> bool {
        self.queued.load(Ordering::SeqCst) <= self.cap / 2
    }
    /// Treat this subscription as behind: it resets once the client has caught up.
    fn mark_behind(&self) {
        if let Some(dropped) = &self.dropped {
            dropped.store(true, Ordering::SeqCst);
        }
    }
    /// A frame of this subscription was dropped over the cap.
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
    if let Some(dropped) = &tx.dropped
        && (dropped.load(Ordering::SeqCst)
            || tx.queued.load(Ordering::SeqCst) + text.len()
                > tx.cap.saturating_add(tx.unread_burst()))
    {
        dropped.store(true, Ordering::SeqCst);
        return;
    }
    let len = text.len();
    tx.queued.fetch_add(len, Ordering::SeqCst);
    tx.enqueued.fetch_add(len as u64, Ordering::SeqCst);
    if tx.inner.send(text).is_err() {
        tx.queued.fetch_sub(len, Ordering::SeqCst);
        tx.sent.fetch_add(len as u64, Ordering::SeqCst);
    }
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
async fn connection(socket: WebSocket, app: App) {
    let (mut sink, mut stream) = socket.split();
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<String>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    let mut subs: HashMap<String, (JoinHandle<()>, Option<mpsc::UnboundedSender<ItemId>>)> =
        HashMap::new();
    // This connection's providers subscription ids (see the refresh_providers answer below).
    let providers_subs: ProvidersFlush = Arc::default();
    let mut last_seen = Instant::now();
    // Terminal output has its own bounded queue: a slow client makes terminal streams wait and catch
    // up from their buffers, never grows this process (lane P3-T).
    let (terminal_tx, mut terminal_rx) =
        mpsc::channel::<Value>(crate::terminal::ws::TERMINAL_FRAMES);
    let mut terminal_conn = crate::terminal::ws::Conn::new(terminal_tx);
    // Changes tab reads in flight on this connection (lane P3-D): at most VCS_READS_IN_FLIGHT, and
    // each answer waits for the client to read the queue down before it is queued.
    let vcs_slots = Arc::new(tokio::sync::Semaphore::new(VCS_READS_IN_FLIGHT));
    // Workspace listings and open-folder watches (lane P3-F); their frames share the control channel.
    let mut files_conn = crate::files::ws::Conn::default();
    // Terminal command results and errors: small control frames, never dropped.
    let (terminal_ctrl_tx, mut terminal_ctrl_rx) = mpsc::unbounded_channel::<Value>();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break }; last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        let value: Value = match serde_json::from_str(&text) { Ok(v) => v, Err(e) => { error(&tx,None,None,"bad_frame",bad_frame_message(None,Some(&e))); continue; } };
                        let req_id = value.get("reqId").and_then(Value::as_str).map(str::to_owned);
                        let frame: ClientFrame = match serde_json::from_value(value.clone()) { Ok(f) => f, Err(_) => { error(&tx,None,None,"bad_frame",bad_frame_message(Some(&value),None)); continue; } };
                        // Terminal frames (lane P3-T) and workspace frames (lane P3-F) are served by their
                        // modules, outside the command lock.
                        let frame = { let mut spawn_sub = |sub_id: String, handle: JoinHandle<()>| { if let Some((old,_)) = subs.insert(sub_id,(handle,None)) { old.abort(); } };
                            let Some(frame) = crate::terminal::ws::handle(frame, &app.host, &terminal_ctrl_tx, &mut terminal_conn, &mut spawn_sub) else { continue };
                            match crate::files::ws::handle(frame, &app.host, &terminal_ctrl_tx, &mut files_conn, &mut spawn_sub) { Some(frame) => frame, None => continue } };
                        // list_refs (lane R-REF) is a git read: answered by the vcs_refs module, outside the command lock.
                        let frame = match crate::vcs_refs::take_frame(frame) {
                            Ok((req_id, request)) => { let tx=tx.clone(); tokio::spawn(async move { send(&tx, crate::vcs_refs::reply(req_id, request).await) }); continue; }
                            Err(frame) => frame,
                        };
                        if is_command(&frame) {
                            let Some(req_id) = req_id else { error(&tx,None,None,"bad_frame","missing reqId"); continue; };
                            let host=app.host.clone(); let tx=tx.clone();
                            // refresh_providers: before the answer, every providers subscription
                            // this connection has at that moment sends the current list from its
                            // own task (the only sender of its frames, so a list never arrives
                            // after a newer one), so the client has it when the answer arrives.
                            let refresh = matches!(frame, ClientFrame::RefreshProviders { .. }).then(|| providers_subs.clone());
                            tokio::spawn(async move { match host.command(frame).await {
                                Ok(value) => {
                                    if let Some(subs) = refresh { flush_providers(&subs).await; }
                                    send(&tx,HostFrame::command_ok(req_id,value))
                                }
                                Err(e) => send(&tx,HostFrame::command_err(req_id,e)) } });
                            continue;
                        }
                        match frame {
                            ClientFrame::SubscribeCards { sub_id, after } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                let host=app.host.clone(); let tx=tx.for_subscription(); let id=sub_id.clone();
                                let handle=tokio::spawn(async move { cards(host,tx,id,after).await }); subs.insert(sub_id,(handle,None));
                            }
                            ClientFrame::SubscribeThread { sub_id, thread_id, after } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                let host=app.host.clone(); let tx=tx.for_subscription(); let id=sub_id.clone(); let (resync_tx,resync_rx)=mpsc::unbounded_channel(); let coalesce=Coalesce{every:app.options.coalesce,bytes:app.options.coalesce_bytes};
                                let handle=tokio::spawn(async move { thread(host,tx,id,thread_id,after,resync_rx,coalesce).await }); subs.insert(sub_id,(handle,Some(resync_tx)));
                            }
                            ClientFrame::Unsubscribe { sub_id } => { providers_subs.lock().expect("providers subs").remove(&sub_id); if let Some((handle,_))=subs.remove(&sub_id) { handle.abort(); } }
                            ClientFrame::ResyncItem { sub_id, item_id } => { if let Some((_,Some(sender)))=subs.get(&sub_id) { let _=sender.send(item_id); } }
                            ClientFrame::ReadPage { req_id, thread_id, before, limit } => {
                                if limit > 500 || limit == 0 { error(&tx,None,Some(req_id),"bad_frame","limit must be between 1 and 500"); continue; }
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let id=thread_id.clone(); let result=tokio::task::spawn_blocking(move || store.read_page(&id,before,limit as usize)).await;
                                    // A page the client asked for is a burst (its unread rest does not
                                    // count against the subscriptions' live frames) only when the queue
                                    // had room for one, as for the other bursts: burst_done moves the
                                    // watermark every subscription shares, so a client asking for pages
                                    // without reading would otherwise free a full cap each time.
                                    match result { Ok(Ok((lines,has_more))) => { let room=tx.has_burst_room(); send(&tx,HostFrame::Page { machine: None,req_id,thread_id,lines,has_more}); if room { tx.burst_done(); } } Ok(Err(e)) => error(&tx,None,Some(req_id),"store_error",e), Err(e) => error(&tx,None,Some(req_id),"store_error",e) }
                                });
                            }
                            ClientFrame::Pong { .. } => {}
                            // Changes tab lists and patches (lane P3-D): read-only, outside the command lock.
                            ClientFrame::VcsDiff { req_id, thread_id, scope, run_id, ignore_whitespace, base_ref } => {
                                let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); continue; };
                                let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); continue; };
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let answer = crate::checkpoint::serve_diff(store.as_ref(),&svc,&thread_id,&scope,run_id.as_ref(),ignore_whitespace.unwrap_or(true),base_ref.as_ref().map(|b| b.as_str())).await;
                                    tx.wait_drained().await;
                                    match answer { Some(diff) => send(&tx,HostFrame::VcsDiff { machine: None,req_id,thread_id,diff}), None => error(&tx,None,Some(req_id),"thread_not_found","no such thread") }
                                    drop(slot);
                                });
                            }
                            ClientFrame::VcsPatch { req_id, thread_id, from, to, paths, ignore_whitespace } => {
                                let Some(svc)=app.host.checkpoints() else { error(&tx,None,Some(req_id),"not_available","this host serves no diffs"); continue; };
                                let Ok(slot)=vcs_slots.clone().try_acquire_owned() else { error(&tx,None,Some(req_id),"busy","too many diff reads in flight on this connection"); continue; };
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let answer = crate::checkpoint::serve_patch(store.as_ref(),&svc,&thread_id,&from,&to,&paths,ignore_whitespace.unwrap_or(true)).await;
                                    tx.wait_drained().await;
                                    match answer { Ok(patch) => send(&tx,HostFrame::VcsPatch { machine: None,req_id,thread_id,patch}), Err((code,message)) => error(&tx,None,Some(req_id),code,message) }
                                    drop(slot);
                                });
                            }
                            ClientFrame::SubscribeProviders { sub_id } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                let (flush_tx, flush_rx) = mpsc::unbounded_channel();
                                providers_subs.lock().expect("providers subs").insert(sub_id.clone(), flush_tx);
                                let rx=app.host.watch_providers(); let tx=tx.for_subscription(); let id=sub_id.clone();
                                let handle=tokio::spawn(async move { providers(rx,tx,id,flush_rx).await }); subs.insert(sub_id,(handle,None));
                            }
                            // Lanes E and P2-E implement these feeds (structure/71 I-1, I-2); until then the
                            // refusal carries the subId so the client can match it.
                            ClientFrame::SubscribeInbox { sub_id }
                            | ClientFrame::SubscribeAttention { sub_id, .. } => {
                                error(&tx,Some(sub_id),None,"not_available","this feed is not available yet")
                            }
                            ClientFrame::SubscribeProjects { sub_id } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                match app.host.watch_projects() {
                                    Ok(rx) => {
                                        let tx=tx.for_subscription(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { projects(rx,tx,id).await }); subs.insert(sub_id,(handle,None));
                                    }
                                    Err(reason) => error(&tx,Some(sub_id),None,"not_available",reason),
                                }
                            }
                            ClientFrame::SubscribeSettings { sub_id } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                match app.host.watch_settings() {
                                    Some(rx) => { let tx=tx.clone(); let id=sub_id.clone(); let handle=tokio::spawn(async move { settings_feed(rx,tx,id).await }); subs.insert(sub_id,(handle,None)); }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeFleet { sub_id } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { fleet(host,rx,tx,id).await }); subs.insert(sub_id,(handle,None));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            ClientFrame::SubscribeHostStatus { sub_id } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                match app.host.watch_host_status() {
                                    Some(rx) => {
                                        let host=app.host.clone(); let tx=tx.clone(); let id=sub_id.clone();
                                        let handle=tokio::spawn(async move { host_status(host,rx,tx,id).await }); subs.insert(sub_id,(handle,None));
                                    }
                                    None => error(&tx,Some(sub_id),None,"not_available","this feed is not available yet"),
                                }
                            }
                            _ => error(&tx,None,None,"bad_frame","unsupported frame"),
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            text = rx.recv() => {
                let Some(text)=text else { break };
                // Not a frame (never counted in the queue): every frame before it is written.
                if text == AFTER_CARDS_SENT { app.host.cards_caught_up(); continue; }
                let len=text.len(); let sent=sink.send(Message::Text(text.into())).await; tx.queued.fetch_sub(len, Ordering::SeqCst); tx.sent.fetch_add(len as u64, Ordering::SeqCst); if sent.is_err() { break; }
            }
            Some(value) = terminal_rx.recv() => { if sink.send(Message::Text(value.to_string().into())).await.is_err() { break; } }
            Some(value) = terminal_ctrl_rx.recv() => { if sink.send(Message::Text(value.to_string().into())).await.is_err() { break; } }
            _ = timer.tick() => {
                let silence=last_seen.elapsed().saturating_sub(Duration::from_millis(app.host.stalled_ms_since(last_seen)));
                if silence >= app.options.ping_interval.saturating_mul(3) { break; }
                send(&tx,HostFrame::Ping {at:util::now_rfc3339()});
            }
        }
    }
    for (_, (handle, _)) in subs {
        handle.abort();
    }
}

/// subscribe_settings: the whole settings at once and after every change (structure/71 I-2).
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
                settings,
            },
        );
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
) {
    let send_current = |rx: &mut tokio::sync::watch::Receiver<crate::providers::ProviderList>| {
        let list = rx.borrow_and_update().clone();
        if let Some(providers) = list {
            send(
                &tx.unbounded(),
                HostFrame::Providers {
                    sub_id: sub_id.clone(),
                    providers,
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
/// Cards are published after the store append returns, outside any lock, so two threads' cards
/// can reach a subscription out of cardSeq order (thread X's card 9 after thread Y's card 10).
/// Each card is judged against its own thread's last one, never against the newest card of any
/// thread: a global high-water mark dropped X's card 9 and X kept an old card until its next
/// change (lane D, Part 1 demo criterion 2: a thread waiting for a run slot read idle). The
/// cursor handed to the client stays the highest cardSeq the subscription has covered.
#[derive(Debug, Default)]
struct CardsSeen {
    /// Cards at or below this were in the client's cache when it subscribed (its resume cursor).
    floor: u64,
    by_thread: HashMap<ThreadId, u64>,
    cursor: u64,
}

impl CardsSeen {
    fn from_cursor(floor: u64) -> Self {
        Self {
            floor,
            by_thread: HashMap::new(),
            cursor: floor,
        }
    }

    /// True when this card (or removal) is newer than what the thread was last sent at.
    fn fresh(&mut self, thread: &ThreadId, card_seq: u64) -> bool {
        let seen = self.by_thread.get(thread).copied().unwrap_or(self.floor);
        if card_seq <= seen {
            return false;
        }
        self.by_thread.insert(thread.clone(), card_seq);
        self.cursor = self.cursor.max(card_seq);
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
) {
    let mut last = None;
    loop {
        rx.borrow_and_update();
        if let Some(value) = host.host_status()
            && last.as_ref() != Some(&value)
        {
            send(
                &tx,
                HostFrame::HostStatus {
                    sub_id: sub_id.clone(),
                    pressure: value.pressure.clone(),
                    disk: value.disk.clone(),
                    admission: value.admission.clone(),
                },
            );
            last = Some(value);
        }
        if rx.changed().await.is_err() {
            return;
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

async fn cards(host: Arc<dyn WsHost>, tx: Tx, sub_id: String, after: Option<CardCursor>) {
    let full = tx.unbounded();
    let mut rx = host.watch_cards();
    let store = host.store();
    // The store's cursor contract: other epoch, past the end, or before a deletion (no
    // tombstones in Part 1) answers every card plus a reset.
    let read = store.cards_after(after.as_ref());
    let epoch = read.cursor.epoch.clone();
    let mut seen = CardsSeen::from_cursor(match (&read.reset, &after) {
        (None, Some(cursor)) => cursor.card_seq,
        _ => 0,
    });
    if let (Some(reason), Some(_)) = (read.reset, &after) {
        send(
            &full,
            HostFrame::CardsReset {
                sub_id: sub_id.clone(),
                reason,
                epoch: epoch.clone(),
            },
        );
    }
    for card in read.cards {
        if seen.fresh(&card.id, card.card_seq) {
            send(
                &full,
                HostFrame::CardChanged {
                    sub_id: sub_id.clone(),
                    card: Box::new(card),
                },
            );
        }
    }
    for bot in host.bots() {
        send(
            &full,
            HostFrame::BotChanged {
                sub_id: sub_id.clone(),
                bot: Box::new(bot),
            },
        );
    }
    send(
        &full,
        HostFrame::CardsCaughtUp {
            sub_id: sub_id.clone(),
            cursor: CardCursor {
                epoch,
                card_seq: seen.cursor,
            },
        },
    );
    // The writer calls cards_caught_up once these frames are on the socket (P5-S backfill).
    let _ = full.inner.send(AFTER_CARDS_SENT.to_owned());
    tx.burst_done();
    loop {
        if tx.behind() {
            // Dropped over the cap: every card again once the client caught up.
            tx.wait_drained().await;
            // A fresh receiver: the old one may have overflowed again while the queue drained,
            // which would send a second full list right after this one.
            rx = host.watch_cards();
            seen = cards_reset(&host, &tx.unbounded(), &sub_id);
            tx.burst_done();
            continue;
        }
        match rx.recv().await {
            Ok(CardUpdate::Changed(card)) if seen.fresh(&card.id, card.card_seq) => {
                send(
                    &tx,
                    HostFrame::CardChanged {
                        sub_id: sub_id.clone(),
                        card: Box::new((*card).clone()),
                    },
                );
            }
            Ok(CardUpdate::Removed {
                thread_id,
                card_seq,
            }) if seen.fresh(&thread_id, card_seq) => {
                send(
                    &tx,
                    HostFrame::CardRemoved {
                        machine: None,
                        sub_id: sub_id.clone(),
                        thread_id,
                        card_seq,
                    },
                );
            }
            Ok(CardUpdate::BotChanged(bot)) => send(
                &tx,
                HostFrame::BotChanged {
                    sub_id: sub_id.clone(),
                    bot: Box::new((*bot).clone()),
                },
            ),
            Ok(CardUpdate::BotRemoved { bot_id }) => send(
                &tx,
                HostFrame::BotRemoved {
                    sub_id: sub_id.clone(),
                    bot_id,
                },
            ),
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => {
                tx.wait_drained().await;
                rx = host.watch_cards();
                seen = cards_reset(&host, &tx.unbounded(), &sub_id);
                tx.burst_done();
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

/// Every card again after a reset (the client fell behind); returns the newest card seq.
fn cards_reset(host: &Arc<dyn WsHost>, tx: &Tx, sub_id: &str) -> CardsSeen {
    let sub_id = sub_id.to_owned();
    let tx = tx.clone();
    let store = host.store();
    let epoch = store.index_epoch();
    send(
        &tx,
        HostFrame::CardsReset {
            sub_id: sub_id.clone(),
            reason: ResetReason::TooFarBehind,
            epoch: epoch.clone(),
        },
    );
    let mut seen = CardsSeen::from_cursor(0);
    for card in store.cards() {
        seen.fresh(&card.id, card.card_seq);
        send(
            &tx,
            HostFrame::CardChanged {
                sub_id: sub_id.clone(),
                card: Box::new(card),
            },
        );
    }
    for bot in host.bots() {
        send(
            &tx,
            HostFrame::BotChanged {
                sub_id: sub_id.clone(),
                bot: Box::new(bot),
            },
        );
    }
    send(
        &tx,
        HostFrame::CardsCaughtUp {
            sub_id: sub_id.clone(),
            cursor: CardCursor {
                epoch,
                card_seq: seen.cursor,
            },
        },
    );
    seen
}

struct Replay {
    epoch: Epoch,
    lines: Vec<LogLine>,
    last: u64,
    reset: Option<ResetReason>,
    native: NativeAgents,
}

/// A thread's native agent history (lane C C5-8) as of a replay's cursor: what
/// `thread_caught_up` carries, from the store (lane A), never from a checkpoint line.
type NativeAgents = goat2_thread_store::NativeAgents;

fn replay(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
) -> Result<Replay, StoreError> {
    // A thread deleted and recreated under the same id between the reads below would mix the
    // old thread's checkpoint with the new one's lines: read again when the epoch moved (once;
    // a second move answers what the second read saw, and the next resume resets on the epoch).
    let first = replay_once(store, id, after.clone(), forced)?;
    if store.thread_epoch(id).as_ref() == Some(&first.epoch) {
        return Ok(first);
    }
    replay_once(store, id, after, forced)
}

fn replay_once(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
) -> Result<Replay, StoreError> {
    // Order matters. The checkpoint first: the native history read next is as of a head at or
    // past it, so the fresh replay below always starts inside the history's range (a run
    // finishing in between would otherwise put the checkpoint past it; review P2). Then the
    // history with its head, from the store under the thread's lock (lane A): the replay sends
    // lines only up to that head, so the history matches the cursor sent; later lines reach
    // the client as live frames.
    // The epoch before everything: replay() compares it after all the reads, so a recreate
    // anywhere in between (checkpoint, history, lines) reads again (review P3).
    let epoch = store
        .thread_epoch(id)
        .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
    let checkpoint = store.latest_checkpoint_seq(id)?;
    let (head, native) = match store.native_agents(id)? {
        Some((head, native)) => (Some(head), native),
        None => (None, NativeAgents::default()),
    };
    let last = store
        .last_seq(id)
        .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
    let last = head.map_or(last, |head| head.min(last));
    let upto = |mut lines: Vec<LogLine>| {
        if let Some(head) = head {
            lines.retain(|line| line.seq <= head);
        }
        lines
    };
    let mut reset = forced;
    let mut start = match after {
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
        let lines = upto(store.read_after(id, seq)?);
        let bytes: usize = lines
            .iter()
            .map(|line| {
                serde_json::to_vec(line)
                    .map(|v| v.len() + 1)
                    .map_err(|e| StoreError::Io(std::io::Error::other(e)))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .sum();
        if lines.len() > limits::REPLAY_MAX_EVENTS || bytes > limits::REPLAY_MAX_BYTES {
            reset = Some(ResetReason::TooFarBehind);
            start = None;
        } else {
            return Ok(Replay {
                epoch,
                lines,
                last,
                reset,
                native,
            });
        }
    }
    let from = match start {
        Some(v) => v,
        None => checkpoint.unwrap_or(1).saturating_sub(1),
    };
    let lines = upto(store.read_after(id, from)?);
    Ok(Replay {
        epoch,
        lines,
        last,
        reset,
        native,
    })
}
async fn do_replay(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub: &str,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
) -> Option<u64> {
    let store = host.store();
    let read_id = id.clone();
    let result =
        tokio::task::spawn_blocking(move || replay(store.as_ref(), &read_id, after, forced)).await;
    let replay = match result {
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
    for line in replay.lines {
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
    send(
        tx,
        HostFrame::ThreadCaughtUp {
            machine: None,
            sub_id: sub.into(),
            thread_id: id.clone(),
            cursor: ThreadCursor {
                epoch: replay.epoch,
                seq: last,
            },
            native_agents: replay.native.agents,
            native_agents_truncated: replay.native.truncated,
            native_agents_from: replay.native.from,
        },
    );
    Some(last)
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
async fn thread(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub: String,
    id: ThreadId,
    after: Option<ThreadCursor>,
    mut resync: mpsc::UnboundedReceiver<ItemId>,
    coalesce: Coalesce,
) {
    let full = tx.unbounded();
    let (mut rx, snapshot) = host.watch_thread(&id);
    let Some(mut last) = do_replay(&host, &full, &sub, &id, after, None).await else {
        return;
    };
    let mut streams = Streams::default();
    streams.load(&full, &sub, &id, snapshot);
    send_running(&full, &sub, &id, host.running_items(&id));
    // The agent cursor (P3-K): after the snapshot and in the same burst, the latest snapshot of each
    // live target; then the host's coalesced snapshots. Ephemeral: never part of the replayed log.
    let (cursors, mut cursor_rx) = host.watch_cursor(&id);
    send_cursors(&full, &sub, &id, cursors);
    let mut cursor_open = true;
    tx.burst_done();
    let mut tick = tokio::time::interval(coalesce.every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        // Over the connection's queue cap a frame of this subscription was dropped: once the
        // client has read most of what is queued, start over from a fresh replay.
        let mut reset = None;
        if tx.behind() {
            streams.pending.clear();
            tx.wait_drained().await;
            reset = Some(ResetReason::TooFarBehind);
        }
        if reset.is_none() {
            tokio::select! {
                _ = tick.tick(), if !streams.pending.is_empty() => streams.flush(&tx, &full, &sub, &id),
                cursor = cursor_rx.recv(), if cursor_open => match cursor {
                    Some(snapshot) => {
                        streams.flush(&tx, &full, &sub, &id);
                        send(&tx, HostFrame::AgentCursor { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            snapshot,
                        });
                    }
                    None => cursor_open = false,
                },
                requested = resync.recv() => {
                    streams.flush(&tx, &full, &sub, &id);
                    if let Some(item_id) = requested
                        && let Some(stream) = streams.texts.get(&item_id)
                    {
                        // The whole item, asked for by the client: a burst like a snapshot while
                        // the queue has room; otherwise the subscription resets (a client that
                        // repeats resync_item without reading cannot grow the queue).
                        if tx.has_burst_room() && !tx.behind() {
                            send(&full, HostFrame::TextAppend { machine: None,
                                sub_id: sub.clone(),
                                thread_id: id.clone(),
                                item_id,
                                offset: 0,
                                stream_kind: wire_kind(stream.kind),
                                text: stream.text.clone(),
                            });
                            tx.burst_done();
                        } else {
                            tx.mark_behind();
                        }
                    }
                }
                update = rx.recv() => match update {
                    Ok(ThreadLive::Line(line)) if line.seq > last => {
                        streams.flush(&tx, &full, &sub, &id);
                        last = line.seq;
                        send_whole_if_large(&tx, &full, HostFrame::ThreadEvent { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            line: Box::new((*line).clone()),
                        });
                    }
                    Ok(ThreadLive::Text { item_id, offset, stream_kind, text }) => {
                        if !streams.append(item_id, offset, stream_kind, text) {
                            // Refresh rather than retain an incomplete or divergent buffer.
                            reset = Some(ResetReason::TooFarBehind);
                        } else if streams.pending_bytes >= coalesce.bytes {
                            streams.flush(&tx, &full, &sub, &id);
                        }
                    }
                    Ok(ThreadLive::ItemStarted(item)) => {
                        if host.item_is_running(&id, &item) {
                            streams.flush(&tx, &full, &sub, &id);
                            // A large start (e.g. a Write carrying a whole file) goes whole, as log lines do.
                            send_whole_if_large(&tx, &full, started_frame(&sub, &id, &item));
                        }
                    }
                    Ok(ThreadLive::Usage { usage, updated_at }) => {
                        streams.flush(&tx, &full, &sub, &id);
                        send(&tx, HostFrame::ThreadUsage { machine: None,
                            sub_id: sub.clone(),
                            thread_id: id.clone(),
                            usage: *usage,
                            updated_at,
                        });
                    }
                    Ok(ThreadLive::TextDone { item_id }) => {
                        streams.flush(&tx, &full, &sub, &id);
                        streams.texts.remove(&item_id);
                    }
                    Ok(ThreadLive::Reset { reason, .. }) => reset = Some(reason),
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        reset = Some(ResetReason::TooFarBehind);
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
        if let Some(reason) = reset {
            // Never start a burst on top of an unread one (a lag during a replay would otherwise
            // queue replay after replay): wait until the client has read the queue down first.
            tx.wait_drained().await;
            let (new_rx, items) = host.watch_thread(&id);
            rx = new_rx;
            streams = Streams::default();
            let Some(seq) = do_replay(&host, &full, &sub, &id, None, Some(reason)).await else {
                return;
            };
            last = seq;
            streams.load(&full, &sub, &id, items);
            send_running(&full, &sub, &id, host.running_items(&id));
            // The client drops what it showed on thread_reset: resend the live cursors in the burst.
            let (cursors, new_cursor_rx) = host.watch_cursor(&id);
            cursor_rx = new_cursor_rx;
            cursor_open = true;
            send_cursors(&full, &sub, &id, cursors);
            tx.burst_done();
        }
    }
}

/// The latest agent-cursor snapshot of each live target, as part of a replay burst.
fn send_cursors(
    tx: &Tx,
    sub: &str,
    id: &ThreadId,
    cursors: Vec<goat2_contracts::AgentCursorSnapshot>,
) {
    for snapshot in cursors {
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

/// How long and how much text deltas are held before they go out together.
#[derive(Clone, Copy)]
struct Coalesce {
    every: Duration,
    bytes: usize,
}

/// Text a thread subscription has sent per streaming item, and appends not yet sent: deltas are
/// coalesced per item (flushed on a short timer, at a size, and before any other frame, so the
/// client sees them in order), and each item keeps its UTF-16 length as it grows.
#[derive(Default)]
struct Streams {
    texts: HashMap<ItemId, Stream>,
    /// Items with unsent text, in the order their first unsent delta came.
    pending: Vec<ItemId>,
    pending_bytes: usize,
}
struct Stream {
    kind: goat2_contracts::ContentStreamKind,
    text: String,
    /// UTF-16 code units in `text` (wire offsets count those).
    units: u64,
    /// Offset and text of the deltas not sent yet.
    unsent: Option<(u64, String)>,
}
impl Streams {
    fn load(&mut self, tx: &Tx, sub: &str, id: &ThreadId, items: Vec<StreamingItem>) {
        for item in items {
            send(
                tx,
                HostFrame::TextAppend {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    item_id: item.item_id.clone(),
                    offset: 0,
                    stream_kind: wire_kind(item.stream_kind),
                    text: item.text.clone(),
                },
            );
            let units = utf16_len(&item.text);
            self.texts.insert(
                item.item_id,
                Stream {
                    kind: item.stream_kind,
                    text: item.text,
                    units,
                    unsent: None,
                },
            );
        }
    }

    /// Takes a delta: false when it neither continues nor repeats the item's text.
    fn append(
        &mut self,
        item_id: ItemId,
        offset: u64,
        kind: goat2_contracts::ContentStreamKind,
        text: String,
    ) -> bool {
        let stream = self.texts.entry(item_id.clone()).or_insert_with(|| Stream {
            kind,
            text: String::new(),
            units: 0,
            unsent: None,
        });
        if offset == stream.units {
            stream.text.push_str(&text);
            stream.units += utf16_len(&text);
            self.pending_bytes += text.len();
            match &mut stream.unsent {
                Some((_, unsent)) => unsent.push_str(&text),
                None => {
                    stream.unsent = Some((offset, text));
                    self.pending.push(item_id);
                }
            }
            true
        } else {
            // Already included in the snapshot.
            offset < stream.units && text_matches_at(&stream.text, offset, &text)
        }
    }

    /// `full` is the subscription's whole-burst sender: an item whose unsent text is larger
    /// than one piece goes out through it (like a snapshot; that text is in memory anyway) while
    /// the queue is under half the cap, so a single large delta never resets a client that keeps
    /// up. Over half the cap it goes through the capped sender like any frame, and a client that
    /// stopped reading gets the normal reset (review round 4 P1: large deltas grew the queue
    /// without bound).
    fn flush(&mut self, tx: &Tx, full: &Tx, sub: &str, id: &ThreadId) {
        let mut burst = false;
        for item_id in std::mem::take(&mut self.pending) {
            if let Some(stream) = self.texts.get_mut(&item_id)
                && let Some((mut offset, text)) = stream.unsent.take()
            {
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
                        },
                    );
                    offset += utf16_len(piece);
                }
            }
        }
        self.pending_bytes = 0;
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
    struct Fake {
        store: Arc<LaneAStore>,
        cards: broadcast::Sender<CardUpdate>,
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
    }
    #[async_trait]
    impl WsHost for Fake {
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
            self.store.clone()
        }
        fn bots(&self) -> Vec<BotProfile> {
            vec![]
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.cards.subscribe()
        }
        fn watch_thread(
            &self,
            _: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            let rx = self.lines.subscribe();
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
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    text: "hello".into(),
                }],
            )
        }
        fn running_items(&self, _: &ThreadId) -> Vec<Arc<TurnItem>> {
            vec![]
        }
        fn item_is_running(&self, _: &ThreadId, _: &Arc<TurnItem>) -> bool {
            false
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
        async fn command(&self, command: Command) -> CommandReply {
            if matches!(command, Command::RenameThread { .. }) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            match command {
                Command::StopThread { .. } => Ok(CommandValue {
                    thread_id: Some("t".into()),
                    ..Default::default()
                }),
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
            kind: ThreadKind::User,
            title: "test".into(),
            project_id: None,
            bot_id: None,
            side_chat_of: None,
            parent: None,
            engine: EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: test_selection(),
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            follow_up_mode: FollowUpMode::Steer,
        }
    }
    async fn setup() -> (tempfile::TempDir, Arc<Fake>, String) {
        setup_with(None).await
    }
    async fn setup_with(
        terminals: Option<Arc<crate::terminal::TerminalService>>,
    ) -> (tempfile::TempDir, Arc<Fake>, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        store.create(&ThreadId::from("t"), created()).unwrap();
        let (cards, _) = broadcast::channel(256);
        let (lines, _) = broadcast::channel(256);
        let host = Arc::new(Fake {
            store,
            cards,
            lines,
            inject_line: std::sync::atomic::AtomicBool::new(false),
            stalled_ms: std::sync::atomic::AtomicU64::new(0),
            terminals,
            cursor: crate::cursor::CursorHub::new(),
            caught_up: std::sync::atomic::AtomicUsize::new(0),
            caught_up_signal: tokio::sync::Notify::new(),
            providers: tokio::sync::watch::channel(None).0,
        });
        tokio::spawn(host.cursor.clone().run());
        let listener = super::test_listener();
        let addr = listener.local_addr().unwrap();
        let router = router(host.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (dir, host, format!("ws://{addr}/ws"))
    }
    async fn connect(url: &str) -> Socket {
        tokio_tungstenite::connect_async(format!("{url}?token=secret"))
            .await
            .unwrap()
            .0
    }
    async fn write(ws: &mut Socket, value: Value) {
        ws.send(ClientMessage::Text(value.to_string().into()))
            .await
            .unwrap();
    }
    async fn read(ws: &mut Socket) -> Value {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(msg.to_text().unwrap()).unwrap()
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
            json!({"type":"send_input","reqId":"s","clientRequestId":"s","threadId":"t","text":secret,"mode":secret}),
        ] {
            write(&mut ws, frame).await;
            let reply = read(&mut ws).await;
            assert_eq!(reply["code"], "bad_frame");
            assert!(!reply.to_string().contains(secret), "{reply}");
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
            let status = std::process::Command::new("git")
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
        assert_eq!(seen.cursor, 60);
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
        /// When set, the store's native history answer (as lane A's store gives it).
        native: Option<(u64, goat2_thread_store::NativeAgents)>,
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
        fn native_agents(
            &self,
            id: &ThreadId,
        ) -> crate::store::StoreResult<Option<(u64, goat2_thread_store::NativeAgents)>> {
            match &self.native {
                Some(native) => Ok(Some(native.clone())),
                None => self.inner.native_agents(id),
            }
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
            native: None,
        };
        let replay = super::replay(&racing, &id, Some(cursor), None).unwrap();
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

    /// Lane A's plan: checkpoints may stop carrying the history, so the replay takes it from
    /// the store, as of the head it reports, and sends lines only up to that head.
    #[test]
    fn the_history_and_the_cursor_come_from_the_stores_head() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let id = ThreadId::from("t");
        store.create(&id, created()).unwrap();
        store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default()); 3])
            .unwrap();
        let summary: goat2_contracts::NativeAgentSummary = serde_json::from_value(json!({
            "driver": "codex", "subagentId": "from-store", "runId": "r", "status": "completed",
            "firstSeq": 2, "lastSeq": 2, "firstAt": "2026-11-30T00:00:00Z",
            "lastAt": "2026-11-30T00:00:00Z"
        }))
        .unwrap();
        let racing = Racing {
            inner: store.clone(),
            trigger: u64::MAX,
            then: std::sync::Mutex::new(None),
            epochs: std::sync::Mutex::new(Vec::new()),
            // The store's history is as of seq 3; line 4 exists but is newer than it.
            native: Some((
                3,
                goat2_thread_store::NativeAgents {
                    agents: vec![summary],
                    truncated: 0,
                    from: Some(1),
                },
            )),
        };
        let replay = super::replay(&racing, &id, None, None).unwrap();
        assert_eq!(replay.native.agents[0].subagent_id, "from-store");
        assert_eq!(replay.last, 3, "cursor at the history's head");
        assert!(
            replay.lines.iter().all(|line| line.seq <= 3),
            "no line past it"
        );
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
            native: None,
        };
        let replay = super::replay(&racing, &id, None, None).unwrap();
        assert_eq!(
            replay.epoch, real,
            "read again with the thread's current epoch"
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
                    input_id: goat2_contracts::InputId::new("in_large"),
                    from: goat2_contracts::InputSource::User,
                    mode: goat2_contracts::InputMode::Followup,
                    text: "w".repeat(40 * 1024),
                    attachments: Vec::new(),
                    client_request_id: "large".into(),
                    starts_run: false,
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
    /// that kept asking without reading grew the queue without bound.
    #[tokio::test]
    async fn repeated_resync_requests_without_reading_reset_instead_of_queueing() {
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
        let (mut bytes, mut reset) = (0usize, false);
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let raw = msg.to_text().unwrap();
            bytes += raw.len();
            let v: Value = serde_json::from_str(raw).unwrap();
            if v["type"] == "thread_reset" {
                reset = true;
            }
            if reset && v["type"] == "thread_caught_up" {
                break;
            }
        }
        assert!(
            bytes < 2 * 1024 * 1024,
            "{bytes} bytes for 300 resync answers"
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
            assert_eq!(read(&mut ws).await["type"], "ping");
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
                })],
            )
            .unwrap();
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
        let checkpoint = host.store.latest_checkpoint_seq(&id).unwrap().unwrap();
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        let first = read(&mut ws).await;
        assert_eq!(first["line"]["seq"], checkpoint);
        assert_eq!(first["line"]["type"], "checkpoint");
        assert_eq!(read(&mut ws).await["line"]["seq"], checkpoint + 1);
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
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
    #[cfg(target_os = "linux")]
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
        let rearmed = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
        assert_eq!(
            rearmed["directories"],
            json!([""]),
            "watched at the new target"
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

    /// Lane P3-F slice 3: a read answers afresh for a reused clientRequestId (never replayed) and
    /// asset URLs are refused until the asset service lands (saves go through the host command
    /// path, tested in tests/workspace_files.rs).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_file_frames_read_afresh_and_refuse_assets_for_now() {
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
        write(&mut ws, json!({"type":"workspace_asset_url","reqId":"u1","clientRequestId":"k5","cwd":cwd,"relativePath":"a.txt"})).await;
        let asset = read_ws_until(&mut ws, result("u1")).await;
        assert_eq!(asset["error"]["reason"], "not_available", "{asset}");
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

    #[tokio::test]
    async fn a_terminal_that_loses_goats_labels_ends_its_stream_with_not_owned() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.relabel(&id, json!({}));
        let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(exited["reason"], "not_owned");
    }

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
        store.create(&ThreadId::from("t"), created()).unwrap();
        let (cards, _) = broadcast::channel(256);
        let (lines, _) = broadcast::channel(256);
        let host = Arc::new(Fake {
            store,
            cards,
            lines,
            inject_line: std::sync::atomic::AtomicBool::new(false),
            stalled_ms: std::sync::atomic::AtomicU64::new(0),
            terminals: None,
            cursor: crate::cursor::CursorHub::new(),
            caught_up: std::sync::atomic::AtomicUsize::new(0),
            caught_up_signal: tokio::sync::Notify::new(),
            providers: tokio::sync::watch::channel(None).0,
        });
        tokio::spawn(host.cursor.clone().run());
        let listener = super::test_listener();
        let addr = listener.local_addr().unwrap();
        let router = router_with(host.clone(), options);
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
    async fn a_client_that_stops_reading_gets_a_reset_instead_of_an_unbounded_queue() {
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
        // Reading again: the subscription starts over instead of delivering everything queued.
        let (mut bytes, mut reset) = (0usize, false);
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let raw = msg.to_text().unwrap();
            bytes += raw.len();
            let v: Value = serde_json::from_str(raw).unwrap();
            if v["type"] == "thread_reset" {
                assert_eq!(v["reason"], "too_far_behind");
                reset = true;
            }
            if reset && v["type"] == "thread_caught_up" {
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
    async fn a_client_that_stops_reading_large_deltas_gets_a_reset_too() {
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
        let (mut bytes, mut reset) = (0usize, false);
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let raw = msg.to_text().unwrap();
            bytes += raw.len();
            let v: Value = serde_json::from_str(raw).unwrap();
            if v["type"] == "thread_reset" {
                reset = true;
            }
            if reset && v["type"] == "thread_caught_up" {
                break;
            }
        }
        assert!(
            bytes < 2 * 1024 * 1024,
            "{bytes} bytes delivered for 8 MB of large deltas"
        );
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
}
