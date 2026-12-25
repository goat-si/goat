//! WebSocket plumbing shared by tunnels and v1 sockets: the upgrade, the receive queue and the reader/writer tasks.

use super::*;
use crate::liveness::{LinkStats, LinkTiming, Pinger, Watchdog};
use std::collections::VecDeque;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub(crate) type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(crate) enum UpgradeError {
    Status(u16),
    Other(String),
}

impl UpgradeError {
    pub(crate) fn into_error(self) -> TunnelError {
        match self {
            Self::Status(s) => TunnelError::Transport(format!("relay answered HTTP {s}")),
            Self::Other(e) => TunnelError::Transport(e),
        }
    }
}

#[cfg(target_vendor = "apple")]
pub(crate) fn tls_connector() -> Result<Connector, String> {
    let mut builder = native_tls::TlsConnector::builder();
    builder.min_protocol_version(Some(native_tls::Protocol::Tlsv12));
    builder
        .build()
        .map(Connector::NativeTls)
        .map_err(|e| format!("Apple TLS: {e}"))
}

#[cfg(not(target_vendor = "apple"))]
pub(crate) fn tls_connector() -> Result<Connector, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)]
    // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("rustls versions: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
}

pub(crate) async fn upgrade(url: &str, max_message: usize) -> Result<Ws, UpgradeError> {
    let req = url
        .into_client_request()
        .map_err(|e| UpgradeError::Other(format!("invalid ws url: {e}")))?;
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(max_message);
    cfg.max_frame_size = Some(max_message);
    let connector = if url.starts_with("wss://") {
        Some(tls_connector().map_err(UpgradeError::Other)?)
    } else {
        Some(Connector::Plain)
    };
    match tokio_tungstenite::connect_async_tls_with_config(req, Some(cfg), true, connector).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            Err(UpgradeError::Status(resp.status().as_u16()))
        }
        Err(e) => Err(UpgradeError::Other(format!("ws upgrade failed: {e}"))),
    }
}

/// Bytes of session data a socket queues for its writer before a sender waits (backpressure).
pub(crate) const WRITE_WINDOW: usize = 1 << 20;
/// What every received message costs against a receive queue on top of its length: an empty message is never free.
pub(crate) const MESSAGE_COST: usize = 64;

/// The receive queue of one session: bounded in bytes (each message costs its length plus [MESSAGE_COST]) by a limit
/// the caller may raise. A message that does not fit drops the whole backlog at once and ends the queue with 4408.
pub(crate) struct Inbox(Arc<InboxShared>);

pub(crate) struct InboxRx(Arc<InboxShared>);

struct InboxShared {
    state: Mutex<InboxState>,
    notify: Notify,
    /// Woken (every waiter) when the queue ends: for a sender waiting for the session's code, apart from the reader.
    ended: Notify,
}

struct InboxState {
    msgs: VecDeque<Vec<u8>>,
    bytes: usize,
    limit: usize,
    end: Option<TunnelError>,
}

pub(crate) fn inbox() -> (Inbox, InboxRx) {
    let shared = Arc::new(InboxShared {
        state: Mutex::new(InboxState {
            msgs: VecDeque::new(),
            bytes: 0,
            limit: PRE_CONFIRM_RECV_QUEUE_BYTES,
            end: None,
        }),
        notify: Notify::new(),
        ended: Notify::new(),
    });
    (Inbox(Arc::clone(&shared)), InboxRx(shared))
}

impl Inbox {
    /// Queues one message; false when it did not fit (the queue ended 4408 and the session must end).
    pub(crate) fn push(&self, msg: Vec<u8>) -> bool {
        let mut st = lock(&self.0.state);
        if st.end.is_some() {
            return true;
        }
        let cost = msg.len() + MESSAGE_COST;
        if st.bytes.saturating_add(cost) > st.limit {
            st.msgs.clear();
            st.bytes = 0;
            st.end = Some(TunnelError::Closed(close_code::TIMEOUT));
            drop(st);
            self.0.notify.notify_one();
            self.0.ended.notify_waiters();
            return false;
        }
        st.bytes += cost;
        st.msgs.push_back(msg);
        drop(st);
        self.0.notify.notify_one();
        true
    }

    /// Ends the queue after the messages already in it (the first end wins).
    pub(crate) fn end(&self, err: TunnelError) {
        let mut st = lock(&self.0.state);
        if st.end.is_none() {
            st.end = Some(err);
        }
        drop(st);
        self.0.notify.notify_one();
        self.0.ended.notify_waiters();
    }
}

impl InboxRx {
    pub(crate) async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        loop {
            let notified = self.0.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut st = lock(&self.0.state);
                if let Some(m) = st.msgs.pop_front() {
                    st.bytes -= m.len() + MESSAGE_COST;
                    return Ok(m);
                }
                if let Some(e) = &st.end {
                    return Err(e.clone());
                }
            }
            notified.await;
        }
    }

    pub(crate) fn set_limit(&self, bytes: usize) {
        lock(&self.0.state).limit = bytes;
    }

    /// A second handle to the same queue (for its limit; only one side may read).
    pub(crate) fn clone_handle(&self) -> InboxRx {
        InboxRx(Arc::clone(&self.0))
    }

    /// How the queue ended, once it has (the session's own close code).
    pub(crate) fn terminal(&self) -> Option<TunnelError> {
        lock(&self.0.state).end.clone()
    }

    /// Ends the queue from the reading side's owner (this side closed the session): a reader waiting on another handle
    /// sees the end after the messages already queued. The first end wins.
    pub(crate) fn finish(&self, err: TunnelError) {
        let mut st = lock(&self.0.state);
        if st.end.is_none() {
            st.end = Some(err);
        }
        drop(st);
        self.0.notify.notify_one();
        self.0.ended.notify_waiters();
    }

    /// The queue's end once it has one, waiting for it at most `bound` (none: the session has not ended yet).
    pub(crate) async fn wait_terminal(&self, bound: Duration) -> Option<TunnelError> {
        let wait = async {
            loop {
                let ended = self.0.ended.notified();
                tokio::pin!(ended);
                ended.as_mut().enable();
                if let Some(t) = self.terminal() {
                    return t;
                }
                ended.await;
            }
        };
        tokio::time::timeout(bound, wait).await.ok()
    }
}

/// Control messages waiting for the writer, coalesced: one pong, the latest acknowledgement, one ping.
#[derive(Default)]
struct CtrlState {
    pong: bool,
    ping: bool,
    ack: Option<String>,
}

struct Ctrl {
    state: Mutex<CtrlState>,
    notify: Notify,
}

struct Outgoing {
    msg: Message,
    /// Held until the write finished: a session's data waits while the socket's window is full.
    _permit: Option<OwnedSemaphorePermit>,
    /// Told whether the write finished (a flushed send waits for it).
    done: Option<tokio::sync::oneshot::Sender<bool>>,
    /// Whether the frame should still go out, checked right before the write (the dial that queued it is alive).
    gate: Option<WriteGate>,
}

/// Checked by the socket writer right before it writes a flushed frame: false drops the frame.
pub type WriteGate = Arc<dyn Fn() -> bool + Send + Sync>;

// DATA also has a byte window; this count bounds OPEN/CLOSE frames when the socket stalls.
// Synchronous senders cannot wait (the reader sends CLOSE), so overflow ends the link with 4408.
const OUTGOING_FRAME_LIMIT: usize = 1024;

/// A running WebSocket: one writer task and one reader task. Every frame (OPEN, DATA, CLOSE, the socket's close) goes
/// through one FIFO, so a session's CLOSE never overtakes its OPEN or DATA; session data waits for room in a 1 MiB
/// window that a finished write frees. Control text (pong, acknowledgements, a probe's ping) is coalesced and sent
/// first; a ping goes out every interval; every write is bounded, and a stalled one ends the socket with 4408.
/// Cancelling `stop` ends both tasks after the writer flushed a queued close (bounded).
#[derive(Clone)]
pub(crate) struct Link {
    fifo: mpsc::Sender<Outgoing>,
    window: Arc<Semaphore>,
    ctrl: Arc<Ctrl>,
    write_fail: Arc<OnceLock<u16>>,
    pub(crate) stop: Cancel,
    pub(crate) stats: Arc<LinkStats>,
}

pub(crate) enum LinkEvent {
    Binary(Vec<u8>),
    /// The exact text `pong`.
    Pong,
    /// Any other control text: it only proves the socket is alive.
    Alive,
    /// The socket ended: the relay's close code (mapped), 1006 for a drop, 4408 for silence or a stalled write.
    End(u16),
}

impl Link {
    /// Starts the tasks. `on_event` runs on the reader task; returning false ends the socket.
    pub(crate) fn start<S>(
        ws: WebSocketStream<S>,
        cfg: &TunnelConfig,
        mut on_event: impl FnMut(LinkEvent) -> bool + Send + 'static,
    ) -> Link
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (mut sink, mut stream) = ws.split();
        let (fifo, mut fifo_rx) = mpsc::channel::<Outgoing>(OUTGOING_FRAME_LIMIT);
        let window = Arc::new(Semaphore::new(WRITE_WINDOW));
        let ctrl = Arc::new(Ctrl {
            state: Mutex::new(CtrlState::default()),
            notify: Notify::new(),
        });
        let stop = Cancel::new();
        let write_timeout = cfg.write_timeout;
        let timing = LinkTiming {
            ping_interval: cfg.ping_interval,
            inbound_silence: cfg.inbound_silence,
        };
        let stats = LinkStats::new();
        let mut pinger = Pinger::new(&cfg.liveness, timing, None, Arc::clone(&stats));
        let mut watchdog = Watchdog::new(&cfg.liveness, timing, Arc::clone(&stats));
        // The writer reports a stalled or failed write to the reader's handler through this slot.
        let write_fail: Arc<OnceLock<u16>> = Arc::new(OnceLock::new());
        let wf = Arc::clone(&write_fail);
        let (stop_w, ctrl_w, window_w) = (stop.clone(), Arc::clone(&ctrl), Arc::clone(&window));
        let stats_w = Arc::clone(&stats);
        tokio::spawn(async move {
            'run: loop {
                let mut batch: Vec<Outgoing> = Vec::new();
                tokio::select! {
                    biased;
                    _ = stop_w.canceled() => {
                        // Let a close already queued reach the peer (bounded), so it sees the code, not a reset.
                        while let Ok(o) = fifo_rx.try_recv() {
                            if matches!(o.msg, Message::Close(_)) {
                                let _ = tokio::time::timeout(Duration::from_secs(1), sink.send(o.msg)).await;
                                break;
                            }
                        }
                        break 'run;
                    }
                    _ = ctrl_w.notify.notified() => {
                        let st = std::mem::take(&mut *lock(&ctrl_w.state));
                        if st.pong {
                            batch.push(Outgoing { msg: Message::Text("pong".into()), _permit: None, done: None, gate: None });
                        }
                        if let Some(a) = st.ack {
                            batch.push(Outgoing { msg: Message::Text(a.into()), _permit: None, done: None, gate: None });
                        }
                        if st.ping {
                            batch.push(Outgoing { msg: Message::Text("ping".into()), _permit: None, done: None, gate: None });
                        }
                    }
                    () = pinger.due() => batch.push(Outgoing { msg: Message::Text("ping".into()), _permit: None, done: None, gate: None }),
                    o = fifo_rx.recv() => match o { Some(o) => batch.push(o), None => break 'run },
                }
                for o in batch {
                    let Outgoing {
                        msg,
                        _permit,
                        done,
                        gate,
                    } = o;
                    // A flushed frame whose sender stopped waiting (its dial was abandoned while the frame queued behind
                    // other sessions' writes) is dropped here, before it reaches the socket. A write already started
                    // finishes.
                    if _permit.is_some()
                        && (done.as_ref().is_some_and(|d| d.is_closed())
                            || gate.as_ref().is_some_and(|g| !g()))
                    {
                        continue;
                    }
                    let closing = matches!(msg, Message::Close(_));
                    let is_ping = matches!(&msg, Message::Text(t) if t.as_str() == "ping");
                    let data = match &msg {
                        Message::Binary(b) => b.len(),
                        _ => 0,
                    };
                    match tokio::time::timeout(write_timeout, sink.send(msg)).await {
                        Ok(Ok(())) => {
                            stats_w.wrote(data);
                            if is_ping {
                                pinger.written();
                            }
                            if let Some(done) = done {
                                let _ = done.send(true);
                            }
                        }
                        Ok(Err(_)) => {
                            let _ = wf.set(close_code::ABNORMAL);
                            break 'run;
                        }
                        Err(_) => {
                            let _ = wf.set(close_code::TIMEOUT);
                            break 'run;
                        }
                    }
                    if closing {
                        let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
                        break 'run;
                    }
                }
            }
            // Whatever ended the writer ends the socket; senders waiting for room give up.
            window_w.close();
            stop_w.cancel();
        });
        let (stop_r, ctrl_r) = (stop.clone(), Arc::clone(&ctrl));
        let reader_fail = Arc::clone(&write_fail);
        let stats_r = Arc::clone(&stats);
        tokio::spawn(async move {
            let mut acks = RelayAckTracker::default();
            let code = loop {
                let next = tokio::select! {
                    biased;
                    _ = stop_r.canceled() => break *reader_fail.get().unwrap_or(&close_code::NORMAL),
                    n = stream.next() => Some(n),
                    () = watchdog.expired() => None,
                };
                let item = match next {
                    None => break close_code::TIMEOUT,
                    Some(None) => break close_code::ABNORMAL,
                    Some(Some(Err(_))) => break close_code::ABNORMAL,
                    Some(Some(Ok(item))) => item,
                };
                stats_r.received();
                match item {
                    Message::Binary(b) => {
                        if let Some(ack) = acks.on_binary_received(b.len() as u64) {
                            lock(&ctrl_r.state).ack = Some(ack);
                            ctrl_r.notify.notify_one();
                        }
                        if !on_event(LinkEvent::Binary(b.to_vec())) {
                            break close_code::RELAY_PROTOCOL;
                        }
                    }
                    Message::Text(t) => match t.as_str() {
                        "ping" => {
                            lock(&ctrl_r.state).pong = true;
                            ctrl_r.notify.notify_one();
                            on_event(LinkEvent::Alive);
                        }
                        "pong" => {
                            watchdog.on_pong();
                            on_event(LinkEvent::Pong);
                        }
                        _ => {
                            on_event(LinkEvent::Alive);
                        }
                    },
                    Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
                    Message::Close(frame) => {
                        break match frame {
                            Some(f) => effective_relay_close_code(u16::from(f.code), &f.reason),
                            None => close_code::ABNORMAL,
                        };
                    }
                }
            };
            on_event(LinkEvent::End(code));
            stop_r.cancel();
        });
        Link {
            fifo,
            window,
            ctrl,
            write_fail,
            stop,
            stats,
        }
    }

    /// Queues one frame of session data in order, waiting while the socket's write window is full.
    pub(crate) async fn send_data(&self, msg: Message, len: usize) -> Result<(), ()> {
        self.queue_data(msg, len, None, None).await
    }

    /// [Self::send_data] that returns once the frame was written to the socket (Go's tunnel `Send` writes before it
    /// returns, `pen/internal/relay/tunnel.go:592-607`): a handshake confirmation counts only once it left.
    /// `gate`, when given, is asked right before the write: false drops the frame (the dial that queued it ended).
    pub(crate) async fn send_data_flushed(
        &self,
        msg: Message,
        len: usize,
        gate: Option<WriteGate>,
    ) -> Result<(), ()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.queue_data(msg, len, Some(tx), gate).await?;
        match rx.await {
            Ok(true) => Ok(()),
            _ => Err(()),
        }
    }

    async fn queue_data(
        &self,
        msg: Message,
        len: usize,
        done: Option<tokio::sync::oneshot::Sender<bool>>,
        gate: Option<WriteGate>,
    ) -> Result<(), ()> {
        // Every queued frame costs its overhead too, so many small sends cannot queue without bound.
        let permits = u32::try_from((len + MESSAGE_COST).min(WRITE_WINDOW)).map_err(|_| ())?;
        let permit = tokio::select! {
            biased;
            _ = self.stop.canceled() => return Err(()),
            p = Arc::clone(&self.window).acquire_many_owned(permits) => p.map_err(|_| ())?,
        };
        tokio::select! {
            biased;
            _ = self.stop.canceled() => Err(()),
            result = self.fifo.send(Outgoing {
                msg,
                _permit: Some(permit),
                done,
                gate,
            }) => result.map_err(|_| ()),
        }
    }

    fn try_queue_frame(&self, outgoing: Outgoing) -> bool {
        if self.stop.is_canceled() {
            return false;
        }
        match self.fifo.try_send(outgoing) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                let _ = self.write_fail.set(close_code::TIMEOUT);
                self.stop.cancel();
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }

    /// Queues one frame in order without waiting; if full, ends the link rather than skipping a frame.
    pub(crate) fn send_frame(&self, msg: Message) -> bool {
        self.try_queue_frame(Outgoing {
            msg,
            _permit: None,
            done: None,
            gate: None,
        })
    }

    /// [Self::send_frame] that also reports when the frame was written (true) or the socket ended first (false or a
    /// closed receiver). Overflow ends the link, even when nobody waits for the report.
    pub(crate) fn send_frame_reported(&self, msg: Message) -> tokio::sync::oneshot::Receiver<bool> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = self.try_queue_frame(Outgoing {
            msg,
            _permit: None,
            done: Some(tx),
            gate: None,
        });
        rx
    }

    /// Asks the writer to send one text `ping` (a probe).
    pub(crate) fn ping(&self) {
        lock(&self.ctrl.state).ping = true;
        self.ctrl.notify.notify_one();
    }

    /// Closes the socket with `code` after the frames already queued.
    pub(crate) fn close(&self, code: u16) {
        drop(self.close_reported(code));
    }

    /// [Self::close] that reports when the close frame was written.
    pub(crate) fn close_reported(&self, code: u16) -> tokio::sync::oneshot::Receiver<bool> {
        let written = self.send_frame_reported(Message::Close(Some(CloseFrame {
            code: CloseCode::from(code),
            reason: "".into(),
        })));
        // A peer that answers nothing (a path that died in the background) never holds the socket open.
        let stop = self.stop.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                stop.cancel();
            });
        } else {
            stop.cancel();
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[tokio::test(flavor = "current_thread")]
    async fn stalled_writer_bounds_frames_and_ends_link_with_timeout() {
        let (ws, _seen) = peer().await;
        let (ended_tx, ended_rx) = tokio::sync::oneshot::channel();
        let mut ended_tx = Some(ended_tx);
        let link = Link::start(ws, &TunnelConfig::default(), move |event| {
            if let LinkEvent::End(code) = event {
                let _ = ended_tx.take().unwrap().send(code);
            }
            true
        });
        // The current-thread writer cannot run while this loop fills its FIFO.
        for sid in 1..=OUTGOING_FRAME_LIMIT as u32 / 2 {
            assert!(link.send_frame(Message::Binary(MuxFrame::open(sid).encode().into())));
            assert!(link.send_frame(Message::Binary(
                MuxFrame::close(sid, close_code::NORMAL).encode().into()
            )));
        }
        assert_eq!(link.fifo.capacity(), 0);
        let close = link.send_frame_reported(Message::Binary(
            MuxFrame::close(1, close_code::NORMAL).encode().into(),
        ));
        assert!(close.await.is_err());
        assert!(!link.send_frame(Message::Binary(MuxFrame::open(1).encode().into())));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), ended_rx)
                .await
                .unwrap()
                .unwrap(),
            close_code::TIMEOUT
        );
    }

    /// A loopback WebSocket peer that reports every binary message it reads.
    async fn peer() -> (Ws, mpsc::UnboundedReceiver<Vec<u8>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                if let Message::Binary(b) = m {
                    let _ = tx.send(b.to_vec());
                }
            }
        });
        let ws = upgrade(&format!("ws://{addr}/t"), MAX_RELAY_MESSAGE)
            .await
            .unwrap_or_else(|_| panic!("upgrade"));
        (ws, rx)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_flushed_frame_whose_sender_gave_up_never_reaches_the_socket() {
        let (ws, mut seen) = peer().await;
        let link = Link::start(ws, &TunnelConfig::default(), |_| true);
        // Queued (the writer has not run on this thread yet), then abandoned: its dial was dropped.
        let abandoned = link
            .send_data_flushed(Message::Binary(vec![1].into()), 1, None)
            .now_or_never();
        assert!(abandoned.is_none(), "still queued");
        link.send_data_flushed(Message::Binary(vec![2].into()), 1, None)
            .await
            .expect("written");
        assert_eq!(
            seen.recv().await.unwrap(),
            vec![2],
            "the abandoned frame was skipped"
        );
        // A plain send (no waiter) is never skipped.
        link.send_data(Message::Binary(vec![3].into()), 1)
            .await
            .unwrap();
        assert_eq!(seen.recv().await.unwrap(), vec![3]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_flushed_frame_whose_gate_closed_is_dropped_at_the_writer() {
        let (ws, mut seen) = peer().await;
        let link = Link::start(ws, &TunnelConfig::default(), |_| true);
        let closed: WriteGate = Arc::new(|| false);
        assert!(
            link.send_data_flushed(Message::Binary(vec![1].into()), 1, Some(closed))
                .await
                .is_err(),
            "dropped, not written"
        );
        let open: WriteGate = Arc::new(|| true);
        link.send_data_flushed(Message::Binary(vec![2].into()), 1, Some(open))
            .await
            .expect("written");
        assert_eq!(seen.recv().await.unwrap(), vec![2]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_flushed_send_fails_when_the_socket_ends_before_writing() {
        let (ws, _seen) = peer().await;
        let link = Link::start(ws, &TunnelConfig::default(), |_| true);
        link.stop.cancel();
        assert!(
            link.send_data_flushed(Message::Binary(vec![1].into()), 1, None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn empty_messages_cost_room_and_an_overflow_drops_the_backlog() {
        let (tx, mut rx) = inbox();
        let mut taken = 0usize;
        while tx.push(Vec::new()) {
            taken += 1;
            assert!(
                taken <= PRE_CONFIRM_RECV_QUEUE_BYTES,
                "empty messages must not be free"
            );
        }
        assert_eq!(taken, PRE_CONFIRM_RECV_QUEUE_BYTES / MESSAGE_COST);
        // The backlog was dropped at once: the next read is the end, not 16384 queued messages.
        assert_eq!(
            rx.recv().await,
            Err(TunnelError::Closed(close_code::TIMEOUT))
        );
    }

    #[tokio::test]
    async fn a_raised_limit_takes_more_and_an_end_follows_the_backlog() {
        let (tx, mut rx) = inbox();
        rx.set_limit(16 << 20);
        assert!(tx.push(vec![1u8; 2 << 20]), "16 MiB after confirmation");
        tx.end(TunnelError::Closed(close_code::NORMAL));
        assert_eq!(rx.recv().await.unwrap().len(), 2 << 20);
        assert_eq!(
            rx.recv().await,
            Err(TunnelError::Closed(close_code::NORMAL))
        );
    }
}
