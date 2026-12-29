//! Outer relay or direct WebSocket link: the socket writer and control state, the relay and direct dials,
//! and the failback relay probe.

use crate::liveness::{LinkStats, LinkTiming, Liveness, Pinger, Watchdog, WorkChange, WorkWatch};
use crate::pen::wire::{
    DIRECT_KEEPALIVE_ADAPTIVE, DIRECT_KEEPALIVE_HEADER, DIRECT_LINK_ACTIVE, DIRECT_LINK_IDLE,
    MAX_RELAY_MESSAGE, POST_CONFIRM_RECV_QUEUE_BYTES, PRE_CONFIRM_RECV_QUEUE_BYTES,
    RelayAckTracker, close_code, effective_relay_close_code, websocket_url,
};
use crate::svc::tunnel_v2::{RelayConn, RelayQueueLimit, RelayRecv, WriteGate};
use futures_util::{SinkExt, StreamExt};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode as WsCloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame as WsCloseFrame, WebSocketConfig};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream, client_async_with_config};

use super::{
    CLOSE_HANDSHAKE_TIMEOUT, OUTER_WRITE_TIMEOUT, PenClientError, relay_close_error,
    relay_conn_error, relay_connector,
};

// ---- Outer relay/direct WebSocket link ----

// relayserver.go room.onText resets the 90s idle deadline only for text
// "ping". Even a busy binary stream must ping. Align all links on one
// monotonic grid and skip missed ticks after a suspended phone wakes.
fn ping_grid() -> tokio::time::Instant {
    static GRID: std::sync::OnceLock<tokio::time::Instant> = std::sync::OnceLock::new();
    *GRID.get_or_init(tokio::time::Instant::now)
}

pub struct OuterLink {
    // A link is the sole owner of both halves, including during handshake and race cancellation.
    pub(super) _workers: JoinSet<()>,
    pub(super) rx: LinkRx,
    pub(super) tx: mpsc::Sender<OuterWrite>,
    pub(super) queue_cap: Arc<AtomicUsize>,
    pub(super) queued_bytes: Arc<AtomicUsize>,
    /// Close code recorded by the outer writer when a write stalls/fails (`0` while healthy).
    pub(super) writer_close_code: Arc<AtomicU16>,
    /// A relay session's own receive queue (tunnel_v2): its limit is the link's one budget.
    pub(super) relay_limit: Option<RelayQueueLimit>,
    /// While the dial that owns this link runs: whether it still wants its handshake records written (its cancel flag
    /// and deadline, read by the socket writer right before a flushed write).
    pub(super) dial_gate: Option<WriteGate>,
    pub(super) is_direct: bool,
    pub(super) stats: Option<Arc<LinkStats>>,
}

pub(super) enum LinkRx {
    /// Messages a socket of this module's reader queued (bounded by `queue_cap`).
    Ws(mpsc::Receiver<Result<Vec<u8>, PenClientError>>),
    /// The receiving side of a relay session from `svc::tunnel_v2` (bounded by its own queue).
    Relay(RelayRecv),
}

pub(super) type FlushAck = oneshot::Sender<Result<(), PenClientError>>;

/// The socket writer's gate for a relay leg's flushed record: true while the dial still waits for its answer.
pub(super) fn ack_gate(ack: &Arc<std::sync::Mutex<Option<FlushAck>>>) -> WriteGate {
    let waiting = Arc::clone(ack);
    Arc::new(move || {
        waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|a| !a.is_closed())
    })
}

pub(super) enum OuterWrite {
    Binary {
        data: Vec<u8>,
        ack: Option<oneshot::Sender<Result<(), PenClientError>>>,
        /// For a flushed record: the dial's gate, asked right before the write (false drops the record).
        gate: Option<WriteGate>,
    },
    Close(u16),
}

impl OuterLink {
    pub fn is_direct(&self) -> bool {
        self.is_direct
    }

    /// Measurements of the socket below: the phone to the relay, or to the node on a direct path.
    pub fn stats(&self) -> Option<Arc<LinkStats>> {
        self.stats.clone()
    }

    pub(super) fn raise_queue_cap(&self) {
        self.queue_cap
            .store(POST_CONFIRM_RECV_QUEUE_BYTES, Ordering::Release);
        if let Some(limit) = &self.relay_limit {
            limit.set(POST_CONFIRM_RECV_QUEUE_BYTES);
        }
    }

    /// A relay session from `svc::tunnel_v2` (a tunnel session or a v1 socket of its own) as the race's link. Reads come
    /// straight from the session's queue (1 MiB until [Self::raise_queue_cap], then 16 MiB; an overflow ends that session
    /// 4408); one writer task owns the session for sends and the close, so reading and writing never wait on each other.
    /// A flushed send returns once the session message was written to the relay socket. Dropping the link closes the
    /// session (1000).
    pub(crate) fn from_relay_conn(conn: RelayConn) -> OuterLink {
        let stats = conn.stats();
        let (conn, recv) = conn.split();
        let relay_limit = recv.queue_limit();
        let (tx, mut out_rx) = mpsc::channel::<OuterWrite>(128);
        let writer_close_code = Arc::new(AtomicU16::new(0));
        let writer_close_code_w = Arc::clone(&writer_close_code);
        let mut workers = JoinSet::new();
        workers.spawn(async move {
            while let Some(cmd) = out_rx.recv().await {
                match cmd {
                    OuterWrite::Binary { data, ack, gate } => {
                        if ack.as_ref().is_some_and(|a| a.is_closed())
                            || gate.as_ref().is_some_and(|g| !g())
                        {
                            continue;
                        }
                        let (sent, ack) = match ack {
                            Some(ack) => {
                                // The socket writer asks right before the write whether the dial still waits for
                                // it: a dial dropped (cancelled, timed out, its owner retired) while this record
                                // queued behind other sessions' writes sends nothing.
                                let ack = Arc::new(std::sync::Mutex::new(Some(ack)));
                                let waiting = ack_gate(&ack);
                                let both: WriteGate = match gate {
                                    Some(dial) => Arc::new(move || waiting() && dial()),
                                    None => waiting,
                                };
                                let sent = conn.send_flushed(data, Some(both)).await;
                                let ack = ack.lock().unwrap_or_else(|e| e.into_inner()).take();
                                (sent, ack)
                            }
                            None => (conn.send(data).await, None),
                        };
                        let sent = sent.map_err(|e| relay_conn_error(&e));
                        if let Err(ref err) = sent {
                            let code = err.close_code().unwrap_or(close_code::ABNORMAL);
                            let _ = writer_close_code_w.compare_exchange(
                                0,
                                code,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            );
                        }
                        let failed = sent.is_err();
                        if let Some(ack) = ack {
                            let _ = ack.send(sent);
                        }
                        if failed {
                            // Dropping the session closes it; its reader sees the end.
                            return;
                        }
                    }
                    OuterWrite::Close(code) => {
                        // The link's close is bounded by its caller; the writer stays until the close is written.
                        conn.close_flushed(code, CLOSE_HANDSHAKE_TIMEOUT).await;
                        return;
                    }
                }
            }
        });
        OuterLink {
            _workers: workers,
            rx: LinkRx::Relay(recv),
            tx,
            queue_cap: Arc::new(AtomicUsize::new(PRE_CONFIRM_RECV_QUEUE_BYTES)),
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            writer_close_code,
            relay_limit: Some(relay_limit),
            dial_gate: None,
            is_direct: false,
            stats,
        }
    }

    fn closed_send_error(&self, reason: &str) -> PenClientError {
        match self.writer_close_code.load(Ordering::Acquire) {
            close_code::TIMEOUT => PenClientError::Timeout,
            code if code != 0 => PenClientError::Closed {
                code,
                reason: reason.into(),
            },
            _ => PenClientError::Closed {
                code: close_code::ABNORMAL,
                reason: reason.into(),
            },
        }
    }

    pub(super) async fn send_binary(&self, data: Vec<u8>) -> Result<(), PenClientError> {
        self.tx
            .send(OuterWrite::Binary {
                data,
                ack: None,
                gate: None,
            })
            .await
            .map_err(|_| self.closed_send_error("outer link closed"))
    }

    /// Sends one binary record and awaits the actual outer WebSocket write/flush completion
    /// (`pen/internal/relay/socket.go:576-586`), so PathRace confirmation only succeeds after the
    /// network write completes.
    pub(crate) async fn send_binary_flushed(&self, data: Vec<u8>) -> Result<(), PenClientError> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.tx
            .send(OuterWrite::Binary {
                data,
                ack: Some(ack_tx),
                gate: self.dial_gate.clone(),
            })
            .await
            .map_err(|_| self.closed_send_error("outer link closed"))?;
        ack_rx
            .await
            .map_err(|_| self.closed_send_error("outer link writer ended"))?
    }

    pub(crate) async fn recv_binary(&mut self) -> Result<Vec<u8>, PenClientError> {
        let rx = match &mut self.rx {
            LinkRx::Ws(rx) => rx,
            LinkRx::Relay(recv) => return recv.recv().await.map_err(|e| relay_conn_error(&e)),
        };
        match rx.recv().await {
            Some(Ok(bytes)) => {
                self.queued_bytes.fetch_sub(bytes.len(), Ordering::AcqRel);
                Ok(bytes)
            }
            Some(Err(err)) => Err(err),
            None => Err(PenClientError::Closed {
                code: close_code::ABNORMAL,
                reason: "outer link ended".into(),
            }),
        }
    }

    pub(crate) async fn close(&self, code: u16) {
        let _ = tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, async {
            let _ = self.tx.send(OuterWrite::Close(code)).await;
            self.tx.closed().await;
        })
        .await;
    }
}

#[derive(Default)]
pub(super) struct OuterCtrlState {
    pong_text: bool,
    ack_text: Option<String>,
}

pub(super) struct OuterCtrl {
    state: std::sync::Mutex<OuterCtrlState>,
    notify: Notify,
}

pub(super) async fn send_outer_ws_frame<S>(
    sink: &mut S,
    msg: WsMessage,
    write_timeout: Duration,
) -> Result<(), PenClientError>
where
    S: futures_util::Sink<WsMessage, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match tokio::time::timeout(write_timeout, sink.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(PenClientError::Transport(format!(
            "outer ws write failed: {e}"
        ))),
        Err(_) => Err(PenClientError::Timeout),
    }
}

pub(super) async fn wait_outer_writer_err(
    rx: &mut watch::Receiver<Option<PenClientError>>,
) -> PenClientError {
    loop {
        if let Some(err) = rx.borrow_and_update().clone() {
            return err;
        }
        if rx.changed().await.is_err() {
            return PenClientError::Closed {
                code: close_code::ABNORMAL,
                reason: "outer link writer ended".into(),
            };
        }
    }
}

pub(super) async fn dial_outer_ws(
    url: &str,
    is_direct: bool,
    connector: Connector,
) -> Result<OuterLink, PenClientError> {
    dial_outer_ws_with_write_timeout(url, is_direct, connector, OUTER_WRITE_TIMEOUT).await
}

/// [dial_outer_ws] for a direct candidate that gives up when `too_late` resolves before its TCP connection is up. After that
/// the dial keeps the race's own deadline.
pub(super) async fn dial_direct_ws(
    url: &str,
    connector: Connector,
    too_late: impl Future<Output = ()>,
) -> Result<OuterLink, PenClientError> {
    dial_outer_ws_inner(url, true, connector, OUTER_WRITE_TIMEOUT, too_late).await
}

pub(super) async fn dial_outer_ws_with_write_timeout(
    url: &str,
    is_direct: bool,
    connector: Connector,
    write_timeout: Duration,
) -> Result<OuterLink, PenClientError> {
    dial_outer_ws_inner(
        url,
        is_direct,
        connector,
        write_timeout,
        std::future::pending(),
    )
    .await
}

async fn dial_outer_ws_inner(
    url: &str,
    is_direct: bool,
    connector: Connector,
    write_timeout: Duration,
    too_late: impl Future<Output = ()>,
) -> Result<OuterLink, PenClientError> {
    let mut req = url
        .into_client_request()
        .map_err(|e| PenClientError::Transport(format!("invalid ws url: {e}")))?;
    let mut keepalive = NodeKeepalive::EverySecond;
    if is_direct {
        req.headers_mut().insert(
            DIRECT_KEEPALIVE_HEADER,
            HeaderValue::from_static(DIRECT_KEEPALIVE_ADAPTIVE),
        );
    }

    let mut ws_cfg = WebSocketConfig::default();
    ws_cfg.max_message_size = Some(MAX_RELAY_MESSAGE);
    ws_cfg.max_frame_size = Some(MAX_RELAY_MESSAGE);

    let ws: WebSocketStream<MaybeTlsStream<TcpStream>> = if url.starts_with("wss://") {
        let (stream, _resp) = tokio_tungstenite::connect_async_tls_with_config(
            req,
            Some(ws_cfg),
            false,
            Some(connector),
        )
        .await
        .map_err(|e| PenClientError::Transport(format!("wss connect failed: {e}")))?;
        stream
    } else {
        // Direct or plain loopback ws:// — direct TCP connect, no redirects, no proxy env vars, no credentials.
        let parsed = url::Url::parse(url)
            .map_err(|e| PenClientError::Transport(format!("url parse: {e}")))?;
        let port = parsed.port().unwrap_or(80);
        // A direct candidate is already validated. Never send it through name resolution.
        let connect = async {
            match parsed.host() {
                Some(url::Host::Ipv4(ip)) => {
                    TcpStream::connect(SocketAddr::new(ip.into(), port)).await
                }
                Some(url::Host::Ipv6(ip)) => {
                    TcpStream::connect(SocketAddr::new(ip.into(), port)).await
                }
                Some(url::Host::Domain(host)) if !is_direct => {
                    TcpStream::connect((host, port)).await
                }
                _ => Err(std::io::Error::other("missing literal address")),
            }
        };
        let tcp = tokio::select! {
            biased;
            tcp = connect => tcp,
            () = too_late => return Err(PenClientError::Timeout),
        }
        .map_err(|e| PenClientError::Transport(format!("tcp connect failed: {e}")))?;
        let _ = tcp.set_nodelay(true);
        let (stream, resp) =
            client_async_with_config(req, MaybeTlsStream::Plain(tcp), Some(ws_cfg))
                .await
                .map_err(|e| PenClientError::Transport(format!("ws handshake failed: {e}")))?;
        let answer = resp.headers().get(DIRECT_KEEPALIVE_HEADER);
        if is_direct && answer.is_some_and(|v| v == DIRECT_KEEPALIVE_ADAPTIVE) {
            keepalive = NodeKeepalive::FollowsWork;
        }
        stream
    };

    Ok(start_outer_link(
        ws,
        is_direct,
        keepalive,
        write_timeout,
        &Liveness::process(),
        ping_grid(),
    ))
}

/// How the node pings a direct socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeKeepalive {
    /// An older node: it does not know the texts about work and would close the socket.
    EverySecond,
    FollowsWork,
}

/// Runs an upgraded socket: its writer and its reader.
pub(super) fn start_outer_link<S>(
    ws: WebSocketStream<S>,
    is_direct: bool,
    keepalive: NodeKeepalive,
    write_timeout: Duration,
    liveness: &Liveness,
    grid: tokio::time::Instant,
) -> OuterLink
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let stats = LinkStats::new();
    let mut pinger = Pinger::new(
        liveness,
        LinkTiming::default(),
        Some(grid),
        Arc::clone(&stats),
    );
    let mut work = WorkWatch::new(Arc::clone(&stats));
    let liveness_w = liveness.clone();
    let mut watchdog = Watchdog::new(liveness, LinkTiming::default(), Arc::clone(&stats));
    let (stats_w, stats_r) = (Arc::clone(&stats), Arc::clone(&stats));
    let (mut sink, mut stream) = ws.split();
    let (in_tx, in_rx) = mpsc::channel::<Result<Vec<u8>, PenClientError>>(256);
    let (out_tx, mut out_rx) = mpsc::channel::<OuterWrite>(128);
    let ctrl = Arc::new(OuterCtrl {
        state: std::sync::Mutex::new(OuterCtrlState::default()),
        notify: Notify::new(),
    });
    let ctrl_w = Arc::clone(&ctrl);
    let (writer_err_tx, mut writer_err_rx) = watch::channel::<Option<PenClientError>>(None);
    let (reader_close_tx, mut reader_close_rx) = watch::channel::<Option<u16>>(None);

    let queue_cap = Arc::new(AtomicUsize::new(PRE_CONFIRM_RECV_QUEUE_BYTES));
    let queued_bytes = Arc::new(AtomicUsize::new(0));
    let writer_close_code = Arc::new(AtomicU16::new(0));
    let queue_cap_r = Arc::clone(&queue_cap);
    let queued_bytes_r = Arc::clone(&queued_bytes);
    let writer_close_code_w = Arc::clone(&writer_close_code);
    let mut workers = JoinSet::new();

    // Writer task: serializes coalesced control frames (`ping` / `pong` / `a:<bytes>`), binary
    // frames, and close frames, bounding every socket write by `write_timeout` so a stalled/wedged
    // peer trips `4408` and tears down the reader immediately instead of wedging outbound queues.
    workers.spawn(async move {
        let record_fail = |err: PenClientError| {
            let code = err.close_code().unwrap_or(close_code::ABNORMAL);
            let _ =
                writer_close_code_w.compare_exchange(0, code, Ordering::AcqRel, Ordering::Acquire);
            let _ = writer_err_tx.send(Some(err));
        };
        loop {
            tokio::select! {
                biased;
                changed = reader_close_rx.changed() => {
                    let close_opt = match changed {
                        Ok(()) => *reader_close_rx.borrow_and_update(),
                        Err(_) => *reader_close_rx.borrow(),
                    };
                    if let Some(code) = close_opt {
                        let _ = tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, async {
                            let _ = sink.send(WsMessage::Close(Some(WsCloseFrame {
                                code: WsCloseCode::from(code),
                                reason: "".into(),
                            }))).await;
                            let _ = sink.close().await;
                        }).await;
                    }
                    break;
                }
                () = ctrl_w.notify.notified() => {
                    let st = std::mem::take(
                        &mut *ctrl_w.state.lock().unwrap_or_else(|e| e.into_inner()),
                    );
                    let mut frames = Vec::with_capacity(2);
                    if st.pong_text {
                        frames.push(WsMessage::Text("pong".into()));
                    }
                    if let Some(ack_text) = st.ack_text {
                        frames.push(WsMessage::Text(ack_text.into()));
                    }
                    for msg in frames {
                        if let Err(err) = send_outer_ws_frame(&mut sink, msg, write_timeout).await {
                            record_fail(err);
                            return;
                        }
                    }
                }
                change = work.changed(), if is_direct => {
                    let text = match change {
                        WorkChange::Began => Some(DIRECT_LINK_ACTIVE),
                        WorkChange::Ended => Some(DIRECT_LINK_IDLE),
                        WorkChange::SentIntoSilence => None,
                    };
                    if let Some(text) = text.filter(|_| keepalive == NodeKeepalive::FollowsWork)
                        && let Err(err) = send_outer_ws_frame(
                            &mut sink,
                            WsMessage::Text(text.into()),
                            write_timeout,
                        )
                        .await
                    {
                        record_fail(err);
                        return;
                    }
                    if change != WorkChange::Ended {
                        stats_w.check_after_rest(&liveness_w);
                    }
                }
                () = pinger.due() => {
                    if let Err(err) = send_outer_ws_frame(
                        &mut sink,
                        WsMessage::Text("ping".into()),
                        write_timeout,
                    ).await {
                        record_fail(err);
                        return;
                    }
                    pinger.written();
                }
                cmd = out_rx.recv() => {
                    match cmd {
                        Some(OuterWrite::Binary { data, ack, gate }) => {
                            // A flushed write whose dial stopped (cancelled, past its deadline, or abandoned while this
                            // record waited its turn) never leaves.
                            if ack.as_ref().is_some_and(|a| a.is_closed())
                                || gate.as_ref().is_some_and(|g| !g())
                            {
                                continue;
                            }
                            let bytes = data.len();
                            match send_outer_ws_frame(
                                &mut sink,
                                WsMessage::Binary(data.into()),
                                write_timeout,
                            ).await {
                                Ok(()) => {
                                    stats_w.wrote(bytes);
                                    if let Some(tx) = ack {
                                        let _ = tx.send(Ok(()));
                                    }
                                }
                                Err(err) => {
                                    if let Some(tx) = ack {
                                        let _ = tx.send(Err(err.clone()));
                                    }
                                    record_fail(err);
                                    return;
                                }
                            }
                        }
                        Some(OuterWrite::Close(code)) => {
                            let _ = tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, async {
                                let _ = sink.send(WsMessage::Close(Some(WsCloseFrame {
                                    code: WsCloseCode::from(code),
                                    reason: "".into(),
                                }))).await;
                                let _ = sink.close().await;
                            }).await;
                            break;
                        }
                        None => break,
                    }
                }
            }
        }
    });

    // Reader task: ends a link that no longer answers ([Watchdog]), handles `ping`/`pong`, emits coalesced
    // cumulative `a:<bytes>` every 64 KiB, enforces 1 MiB -> 16 MiB receive queue cap (`4408`
    // overflow), and exits immediately if the writer trips a write timeout or transport error.
    workers.spawn(async move {
        let mut acks = RelayAckTracker::default();
        loop {
            let next_msg = tokio::select! {
                biased;
                err = wait_outer_writer_err(&mut writer_err_rx) => {
                    let _ = in_tx.send(Err(err)).await;
                    break;
                }
                msg = stream.next() => Some(msg),
                () = watchdog.expired() => None,
            };
            let item = match next_msg {
                Some(Some(res)) => res,
                Some(None) => {
                    let _ = in_tx
                        .send(Err(PenClientError::Closed {
                            code: close_code::ABNORMAL,
                            reason: "socket EOF".into(),
                        }))
                        .await;
                    break;
                }
                None => {
                    let _ = reader_close_tx.send(Some(close_code::TIMEOUT));
                    let _ = in_tx.send(Err(PenClientError::Timeout)).await;
                    break;
                }
            };

            if item.is_ok() {
                stats_r.received();
            }
            match item {
                Ok(WsMessage::Binary(bytes)) => {
                    let len = bytes.len();
                    if len > MAX_RELAY_MESSAGE {
                        let _ = reader_close_tx.send(Some(close_code::MESSAGE_TOO_BIG));
                        let _ = in_tx
                            .send(Err(PenClientError::Closed {
                                code: close_code::MESSAGE_TOO_BIG,
                                reason: "relay message > 1 MiB".into(),
                            }))
                            .await;
                        break;
                    }
                    if let Some(ack_text) = acks.on_binary_received(len as u64) {
                        ctrl.state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .ack_text = Some(ack_text);
                        ctrl.notify.notify_one();
                    }
                    let cap = queue_cap_r.load(Ordering::Acquire);
                    let prev = queued_bytes_r.fetch_add(len, Ordering::AcqRel);
                    if prev.saturating_add(len) > cap {
                        queued_bytes_r.fetch_sub(len, Ordering::AcqRel);
                        let _ = reader_close_tx.send(Some(close_code::TIMEOUT));
                        let _ = in_tx.send(Err(PenClientError::Timeout)).await;
                        break;
                    }
                    if in_tx.send(Ok(bytes.to_vec())).await.is_err() {
                        queued_bytes_r.fetch_sub(len, Ordering::AcqRel);
                        break;
                    }
                }
                Ok(WsMessage::Text(txt)) => {
                    if txt == "ping" {
                        ctrl.state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .pong_text = true;
                        ctrl.notify.notify_one();
                    }
                    if txt == "pong" {
                        watchdog.on_pong();
                    }
                }
                // The next read writes the pong (tungstenite `WebSocketContext::read`). A second one here doubled every answer.
                Ok(WsMessage::Ping(_) | WsMessage::Pong(_)) => {}
                Ok(WsMessage::Close(frame)) => {
                    let (raw_code, reason) = match frame {
                        Some(f) => (u16::from(f.code), f.reason.to_string()),
                        None => (close_code::ABNORMAL, String::new()),
                    };
                    let err = if is_direct {
                        // Direct close codes are unauthenticated; suppress node refusal semantics.
                        PenClientError::Closed {
                            code: close_code::ABNORMAL,
                            reason: "direct closed".into(),
                        }
                    } else {
                        relay_close_error(effective_relay_close_code(raw_code, &reason))
                    };
                    let _ = in_tx.send(Err(err)).await;
                    break;
                }
                Ok(WsMessage::Frame(_)) => {}
                Err(e) => {
                    let _ = in_tx
                        .send(Err(PenClientError::Transport(format!(
                            "ws read error: {e}"
                        ))))
                        .await;
                    break;
                }
            }
        }
    });

    OuterLink {
        _workers: workers,
        rx: LinkRx::Ws(in_rx),
        tx: out_tx,
        queue_cap,
        queued_bytes,
        writer_close_code,
        relay_limit: None,
        dial_gate: None,
        is_direct,
        stats: Some(stats),
    }
}

/// The URL a failback probe opens: the relay's client socket for `node_id` on the control channel
/// (Go `relay.Racer.Dial` under `relay.WithControl`).
pub fn failback_probe_url(relay: &str, node_id: &str) -> Result<String, PenClientError> {
    let mut url = websocket_url(relay, &format!("/v1/client/{node_id}"))
        .map_err(|e| PenClientError::Transport(e.to_string()))?;
    url.push_str("?channel=control");
    Ok(url)
}

/// Ask `relay` whether it carries `node_id` right now (the deleted Go phone client's `ProbeRelay`): one client socket, a text
/// `ping`, and `Ok` once the relay answers `pong` (the node's uplink is up there). A relay where the node has no
/// uplink closes 4404 before any `pong` ([`PenClientError::Offline`]). The socket is closed 1000 before any
/// handshake message, so the node only sees a race loser's OPEN and CLOSE and no phone slot is taken. No relay
/// entitlement is sent (as for every phone dial). The whole probe is bounded by `timeout`.
pub async fn probe_relay(
    relay: &str,
    node_id: &str,
    timeout: Duration,
) -> Result<(), PenClientError> {
    let url = failback_probe_url(relay, node_id)?;
    let probe = async {
        let req = url
            .as_str()
            .into_client_request()
            .map_err(|e| PenClientError::Transport(format!("invalid ws url: {e}")))?;
        let mut ws_cfg = WebSocketConfig::default();
        ws_cfg.max_message_size = Some(MAX_RELAY_MESSAGE);
        ws_cfg.max_frame_size = Some(MAX_RELAY_MESSAGE);
        let mut ws: WebSocketStream<MaybeTlsStream<TcpStream>> = if url.starts_with("wss://") {
            tokio_tungstenite::connect_async_tls_with_config(
                req,
                Some(ws_cfg),
                false,
                Some(relay_connector()?),
            )
            .await
            .map_err(|e| PenClientError::Transport(format!("wss connect failed: {e}")))?
            .0
        } else {
            let parsed = url::Url::parse(&url)
                .map_err(|e| PenClientError::Transport(format!("url parse: {e}")))?;
            let port = parsed.port().unwrap_or(80);
            let tcp = match parsed.host() {
                Some(url::Host::Ipv4(ip)) => {
                    TcpStream::connect(SocketAddr::new(ip.into(), port)).await
                }
                Some(url::Host::Ipv6(ip)) => {
                    TcpStream::connect(SocketAddr::new(ip.into(), port)).await
                }
                Some(url::Host::Domain(host)) => TcpStream::connect((host, port)).await,
                None => return Err(PenClientError::Transport("missing relay host".into())),
            }
            .map_err(|e| PenClientError::Transport(format!("tcp connect failed: {e}")))?;
            let _ = tcp.set_nodelay(true);
            client_async_with_config(req, MaybeTlsStream::Plain(tcp), Some(ws_cfg))
                .await
                .map_err(|e| PenClientError::Transport(format!("ws handshake failed: {e}")))?
                .0
        };
        let answer = async {
            ws.send(WsMessage::Text("ping".into()))
                .await
                .map_err(|e| PenClientError::Transport(format!("probe write failed: {e}")))?;
            loop {
                match ws.next().await {
                    Some(Ok(WsMessage::Text(t))) if t.as_str() == "pong" => return Ok(()),
                    Some(Ok(WsMessage::Close(frame))) => {
                        let (raw, reason) = frame
                            .map(|f| (u16::from(f.code), f.reason.to_string()))
                            .unwrap_or((close_code::ABNORMAL, String::new()));
                        // As for a dial, the relay's close reason text is never trusted.
                        return Err(match effective_relay_close_code(raw, &reason) {
                            close_code::OFFLINE => PenClientError::Offline,
                            close_code::RELAY_AUTH => {
                                PenClientError::RelayAuth("relay auth refused".into())
                            }
                            code => PenClientError::Closed {
                                code,
                                reason: format!("closed {code}"),
                            },
                        });
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        return Err(PenClientError::Transport(format!("probe read failed: {e}")));
                    }
                    None => {
                        return Err(PenClientError::Closed {
                            code: close_code::ABNORMAL,
                            reason: "socket EOF".into(),
                        });
                    }
                }
            }
        }
        .await;
        let _ = tokio::time::timeout(
            CLOSE_HANDSHAKE_TIMEOUT,
            ws.close(Some(WsCloseFrame {
                code: WsCloseCode::from(close_code::NORMAL),
                reason: "".into(),
            })),
        )
        .await;
        answer
    };
    tokio::time::timeout(timeout, probe)
        .await
        .map_err(|_| PenClientError::Timeout)?
}
