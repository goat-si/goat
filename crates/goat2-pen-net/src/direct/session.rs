//! One direct session: the node's side of a client socket on the direct listener.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/direct.go` (`directConn` and the upgrade handoff).

use super::{DIRECT_LABEL, DirectServer};
use crate::clock::{Cancel, timeout};
use crate::conn::{BoxConn, Conn, Inbox, Link, LinkError, close_code};
use crate::limits::{
    DIRECT_CLOSE_WAIT, DIRECT_FIRST_MESSAGE, DIRECT_FIRST_MESSAGE_TIMEOUT,
    DIRECT_IDLE_PING_INTERVAL, DIRECT_IDLE_PONG_TIMEOUT, DIRECT_IDLE_TIMEOUT,
    DIRECT_LIVENESS_STALL_THRESHOLD, DIRECT_MAX_SESSIONS, DIRECT_PENDING_TIMEOUT,
    DIRECT_WRITE_TIMEOUT,
};
use crate::liveness::{LivenessClock, tick_interval};
use crate::ws::{NetEnv, ReadEnd, Ws, WsWriter, read_message_pongs};
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use goat2_pen_proto::wire::{DIRECT_LINK_ACTIVE, DIRECT_LINK_IDLE, parse_ack};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, oneshot};
use tokio_tungstenite::tungstenite::Message;

/// Registers an upgraded socket and hands it to the accept queue.
pub(super) async fn upgraded(
    server: Arc<DirectServer>,
    ws: Ws,
    key: String,
    abort_rst: Arc<AtomicBool>,
    adaptive: bool,
) {
    let (sink, read) = ws.split();
    let life = server.opts.life.child();
    let c = Arc::new_cyclic(|this| DirectConn {
        this: this.clone(),
        s: Arc::downgrade(&server),
        env: server.env.clone(),
        writer: WsWriter::new(sink),
        abort_rst,
        key,
        inbox: Inbox::new(),
        life: life.clone(),
        done: Cancel::new(),
        timers: life.child(),
        state: AtomicU8::new(PENDING),
        got: Mutex::new(0),
        first_seen: Notify::new(),
        answered: Cancel::new(),
        last_heard: Mutex::new(server.env.clock.now()),
        last_interactive: Mutex::new(server.env.clock.now()),
        ping_wait: Mutex::new(None),
        ping_seq: AtomicU64::new(0),
        adaptive,
        idle: AtomicBool::new(false),
        idle_changed: Notify::new(),
        close_once: AtomicBool::new(false),
        auth_once: AtomicBool::new(false),
    });
    let reader = c.clone();
    if !server.go_live(true, Box::pin(async move { reader.read_loop(read).await })) {
        // The node is stopping: this socket never starts.
        c.done.cancel();
        c.ended();
        return;
    }
    c.start_timers();
    let handoff = server.env.clock.sleep(DIRECT_PENDING_TIMEOUT);
    let conn: BoxConn = c.clone();
    tokio::select! {
        ok = server.opts.accept.put(conn) => if !ok { c.close_now(close_code::OFFLINE); },
        () = c.done.cancelled() => {}
        () = c.life.cancelled() => {}
        () = handoff => c.close_now(close_code::TIMEOUT),
    }
}

const PENDING: u8 = 0;
const ACTIVE: u8 = 1;
const RELEASED: u8 = 2;

/// One direct session: the node's side of a client socket (Go `relay.directConn`). Its slot state changes only under
/// the server's lock, so a socket gives back exactly the slot it holds, once.
struct DirectConn {
    this: Weak<DirectConn>,
    s: Weak<DirectServer>,
    env: NetEnv,
    writer: Arc<WsWriter>,
    /// Armed before cutting a confirmed dead link so `CountedTcp::drop` sets `SO_LINGER(on=1, 0)` (TCP RST).
    abort_rst: Arc<AtomicBool>,
    key: String,
    inbox: Inbox,
    life: Cancel,
    done: Cancel,
    /// Ends the idle, pending and first-message timers.
    timers: Cancel,
    state: AtomicU8,
    got: Mutex<usize>,
    first_seen: Notify,
    /// Ends when the node answers (Go stops the pending timer then).
    answered: Cancel,
    last_heard: Mutex<Instant>,
    /// Last interactive traffic (binary frames or transition to active); keepalive text frames do
    /// not extend this so lazy idle direct peers tear down cleanly once idle timeout elapses.
    last_interactive: Mutex<Instant>,
    /// The outstanding keepalive ping: its payload and who waits for the matching pong.
    ping_wait: Mutex<Option<(Vec<u8>, oneshot::Sender<()>)>>,
    ping_seq: AtomicU64,
    /// The client asked for adaptive pings in its upgrade.
    adaptive: bool,
    /// The client says that nothing runs on this session.
    idle: AtomicBool,
    idle_changed: Notify,
    close_once: AtomicBool,
    auth_once: AtomicBool,
}

impl DirectConn {
    fn is_pending(&self) -> bool {
        match self.s.upgrade() {
            Some(s) => {
                let _g = s.lock();
                self.state.load(Ordering::SeqCst) == PENDING
            }
            None => false,
        }
    }

    /// Moves the socket from pending to active once: (ok, first).
    fn answer(&self) -> (bool, bool) {
        let Some(s) = self.s.upgrade() else {
            return (false, false);
        };
        let mut st = s.lock();
        match self.state.load(Ordering::SeqCst) {
            ACTIVE => return (true, false),
            RELEASED => return (false, false),
            _ => {}
        }
        if st.active >= DIRECT_MAX_SESSIONS {
            return (false, true);
        }
        self.state.store(ACTIVE, Ordering::SeqCst);
        st.unpend(&self.key);
        st.active += 1;
        (true, true)
    }

    fn release(&self) {
        let Some(s) = self.s.upgrade() else { return };
        let mut st = s.lock();
        match self.state.load(Ordering::SeqCst) {
            PENDING => st.unpend(&self.key),
            ACTIVE => st.active -= 1,
            _ => return,
        }
        self.state.store(RELEASED, Ordering::SeqCst);
    }

    fn start_timers(self: &Arc<Self>) {
        let clock = self.env.clock.clone();
        // Idle: active sessions stay open on traffic; lazy idle peers tear down once no
        // interactive traffic occurs for DIRECT_IDLE_TIMEOUT even if keepalive pings continue.
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                let idle = me.idle.load(Ordering::SeqCst);
                let anchor = if idle {
                    *me.last_interactive
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                } else {
                    let heard = *me
                        .last_heard
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let interactive = *me
                        .last_interactive
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    heard.max(interactive)
                };
                let due = anchor + DIRECT_IDLE_TIMEOUT;
                let now = me.env.clock.now();
                if now >= due {
                    me.close_now(close_code::TIMEOUT);
                    return;
                }
                let s = me.env.clock.sleep(due - now);
                tokio::select! {
                    () = s => {}
                    () = me.idle_changed.notified() => {}
                    () = me.timers.cancelled() => return,
                }
            }
        });
        // Pending: an unanswered socket ends after DIRECT_PENDING_TIMEOUT.
        let me = self.clone();
        let s = clock.sleep(DIRECT_PENDING_TIMEOUT);
        tokio::spawn(async move {
            tokio::select! {
                () = s => if me.is_pending() { me.close_now(close_code::TIMEOUT) },
                () = me.answered.cancelled() => {}
                () = me.timers.cancelled() => {}
            }
        });
        // First message: a socket that stays silent gives its pending slot back.
        let me = self.clone();
        let s = clock.sleep(DIRECT_FIRST_MESSAGE_TIMEOUT);
        tokio::spawn(async move {
            tokio::select! {
                // A first message already in counts even when its notification and this timer are ready together
                // (Go stops the timer as the message is read, direct.go:611).
                () = s => if me.is_pending() && *me.got.lock().unwrap_or_else(std::sync::PoisonError::into_inner) == 0 {
                    me.close_now(close_code::TIMEOUT)
                },
                () = me.first_seen.notified() => {}
                () = me.timers.cancelled() => {}
            }
        });
        // The server's end closes the socket 4404.
        let me = self.clone();
        tokio::spawn(async move {
            me.life.cancelled().await;
            me.close_now(close_code::OFFLINE);
        });
    }

    async fn read_loop(self: Arc<Self>, mut read: crate::socket::WsRead) {
        loop {
            let m = tokio::select! {
                m = read_message_pongs(&mut read) => m,
                () = self.life.cancelled() => Err(ReadEnd::Dropped),
            };
            let m = match m {
                Ok(Some(m)) => m,
                Ok(None) => continue,
                Err(end) => {
                    if end == ReadEnd::TooBig {
                        self.writer
                            .close_frame(
                                close_code::MESSAGE_TOO_BIG,
                                &self.env.clock,
                                DIRECT_CLOSE_WAIT,
                            )
                            .await;
                    }
                    if matches!(end, ReadEnd::Close(..)) {
                        self.writer.flush(&self.env.clock, &self.life).await;
                    }
                    // What the client sent before stays readable, then its close code.
                    self.inbox.fail(LinkError::closed(end.code()));
                    self.ended();
                    break;
                }
            };
            if let Message::Pong(pong_payload) = &m {
                // Only the pong of the outstanding ping counts (coder/websocket matches the payload).
                let mut wait = self
                    .ping_wait
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if wait
                    .as_ref()
                    .is_some_and(|(want, _)| want.as_slice() == pong_payload.as_ref())
                    && let Some((_, tx)) = wait.take()
                {
                    let _ = tx.send(());
                }
                drop(wait);
                continue;
            }
            *self
                .last_heard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
            let p = match m {
                Message::Text(t) => {
                    if t.as_str() == "ping" {
                        if self.write(Message::text("pong")).await.is_err() {
                            self.inbox.fail(LinkError::closed(close_code::ABNORMAL));
                            self.ended();
                            break;
                        }
                        continue;
                    }
                    if self.adaptive && matches!(t.as_str(), DIRECT_LINK_ACTIVE | DIRECT_LINK_IDLE)
                    {
                        let now_idle = t.as_str() == DIRECT_LINK_IDLE;
                        self.idle.store(now_idle, Ordering::SeqCst);
                        if !now_idle {
                            *self
                                .last_interactive
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                self.env.clock.now();
                        }
                        self.idle_changed.notify_waiters();
                        continue;
                    }
                    if parse_ack(t.as_str()).is_some() {
                        // The client's acks pace a relay's window; here TCP does that.
                        continue;
                    }
                    self.inbox
                        .drop_all(LinkError::closed(close_code::UNSUPPORTED_DATA));
                    self.close_now(close_code::UNSUPPORTED_DATA);
                    break;
                }
                Message::Binary(p) => {
                    *self
                        .last_interactive
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
                    p
                }
                _ => continue,
            };
            if p.is_empty() {
                // No Noise message is empty; an empty one would cost the queue nothing per entry.
                self.inbox.drop_all(LinkError::closed(close_code::CRYPTO));
                self.close_now(close_code::CRYPTO);
                break;
            }
            if self.is_pending() {
                if p.len() > DIRECT_FIRST_MESSAGE {
                    // Go's read limit of an unanswered socket: the message is refused with 1009.
                    self.writer
                        .close_frame(
                            close_code::MESSAGE_TOO_BIG,
                            &self.env.clock,
                            DIRECT_CLOSE_WAIT,
                        )
                        .await;
                    self.inbox.fail(LinkError::closed(close_code::ABNORMAL));
                    self.ended();
                    break;
                }
                // The relay's rule: before the node answers, one message.
                let mut got = self
                    .got
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *got += 1;
                if *got > 1 {
                    drop(got);
                    self.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                    self.close_now(close_code::TIMEOUT);
                    break;
                }
                drop(got);
                self.first_seen.notify_one();
            }
            if !self.inbox.push(p.to_vec()) {
                self.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                self.close_now(close_code::TIMEOUT);
                break;
            }
        }
        drop(read);
        self.done.cancel();
    }

    async fn write(&self, m: Message) -> Result<(), ()> {
        match timeout(
            &*self.env.clock,
            DIRECT_WRITE_TIMEOUT,
            self.writer.send(m, &self.life),
        )
        .await
        {
            Some(Ok(())) => Ok(()),
            _ => Err(()),
        }
    }

    /// Waits for the next ping: every after the last round, or once an idle phone was silent for
    /// [DIRECT_IDLE_PING_INTERVAL]. A session that turns active again gets one as soon as every allows. Returns how
    /// long its pong may take, or None when the session ends.
    async fn next_ping(&self, every: Duration, wait: Duration) -> Option<Duration> {
        let from = self.env.clock.now();
        loop {
            let idle = self.idle.load(Ordering::SeqCst);
            let due = if idle {
                let heard = *self
                    .last_heard
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                from.max(heard) + DIRECT_IDLE_PING_INTERVAL
            } else {
                from + every
            };
            let left = due.saturating_duration_since(self.env.clock.now());
            if left.is_zero() {
                return Some(if idle { DIRECT_IDLE_PONG_TIMEOUT } else { wait });
            }
            let sleep = self.env.clock.sleep(left);
            tokio::select! {
                () = sleep => {}
                () = self.idle_changed.notified() => {}
                () = self.timers.cancelled() => return None,
                () = self.life.cancelled() => return None,
            }
        }
    }

    /// Drives [`LivenessClock`] on an answered direct session: sends one WebSocket ping at each [`Self::next_ping`],
    /// anchors on the first unanswered probe before sending (so a full send buffer cannot stall detection),
    /// ticks while ignoring local stalls >= 1 s, and aborts a confirmed dead link with TCP RST (4408).
    async fn pinger(self: Arc<Self>) {
        enum ProbeOutcome {
            Pong,
            Stopped,
            TimedOut,
        }

        let Some(s) = self.s.upgrade() else { return };
        let (every, active_wait) = s.keepalive();
        drop(s);

        while let Some(wait) = self.next_ping(every, active_wait).await {
            let tick = tick_interval(wait);
            let mut lc = LivenessClock::new(wait, DIRECT_LIVENESS_STALL_THRESHOLD);
            // Anchor on the first unanswered probe BEFORE writing so a stalled send buffer is bounded too.
            lc.on_probe_sent(self.env.clock.now(), self.env.clock.wall());
            let seq = self.ping_seq.fetch_add(1, Ordering::SeqCst);
            let payload = format!("pen-{seq}").into_bytes();
            let (tx, rx) = oneshot::channel();
            *self
                .ping_wait
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((payload.clone(), tx));

            // Scope `probe` inside a block so it (and any `WsWriter::sink` mutex guard held by a
            // backpressured `writer.send`) is dropped BEFORE `abort_dead()` calls `writer.cut().await`.
            let outcome = {
                let probe = async {
                    if self
                        .writer
                        .send(Message::Ping(Bytes::from(payload)), &self.life)
                        .await
                        .is_err()
                    {
                        return false;
                    }
                    tokio::select! {
                        r = rx => r.is_ok(),
                        () = self.timers.cancelled() => false,
                        () = self.life.cancelled() => false,
                    }
                };
                tokio::pin!(probe);
                let mut probe_failed = false;

                loop {
                    let tick_sleep = self.env.clock.sleep(tick);
                    tokio::select! {
                        () = self.done.cancelled() => break ProbeOutcome::Stopped,
                        () = self.timers.cancelled() => break ProbeOutcome::Stopped,
                        () = self.life.cancelled() => break ProbeOutcome::Stopped,
                        ok = &mut probe, if !probe_failed => {
                            if ok {
                                lc.on_pong(self.env.clock.now(), self.env.clock.wall());
                                break ProbeOutcome::Pong;
                            }
                            // If a ping write fails because the peer already sent a graceful Close frame,
                            // let `read_loop` finish delivering buffered frames and the true close code
                            // rather than clobbering it with 4408/RST; LivenessClock still bounds any
                            // truly wedged socket until `done` or cutoff.
                            probe_failed = true;
                        }
                        () = tick_sleep => {
                            let out = lc.tick(self.env.clock.now(), self.env.clock.wall());
                            if out.dead {
                                break ProbeOutcome::TimedOut;
                            }
                        }
                    }
                }
            };
            self.clear_ping_wait();

            match outcome {
                ProbeOutcome::Pong => continue,
                ProbeOutcome::Stopped => return,
                ProbeOutcome::TimedOut => {
                    if !self.timers.is_cancelled()
                        && !self.life.is_cancelled()
                        && !self.done.is_cancelled()
                    {
                        if let Some(s) = self.s.upgrade() {
                            s.logf(&format!(
                                "direct: a session from {} did not answer a ping within {wait:?}; aborting with RST",
                                self.key
                            ));
                        }
                        self.abort_dead(close_code::TIMEOUT).await;
                    }
                    return;
                }
            }
        }
    }

    fn clear_ping_wait(&self) {
        *self
            .ping_wait
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Tears down a confirmed dead link immediately: releases the slot, stamps `code` on the inbox before
    /// closing, arms `SO_LINGER(on=1, 0)` on `CountedTcp`, cancels timers and `life`, and cuts the writer
    /// directly so `CountedTcp::drop` emits TCP RST without waiting `DIRECT_CLOSE_WAIT`.
    async fn abort_dead(self: &Arc<Self>, code: u16) {
        if self.close_once.swap(true, Ordering::SeqCst) {
            return;
        }
        self.release();
        self.inbox.drop_all(LinkError::closed(code));
        self.abort_rst.store(true, Ordering::Release);
        self.timers.cancel();
        self.life.cancel();
        self.writer.cut().await;
    }

    /// Ends the socket now: its life (reader, pinger, in-flight writes) and its write half, so its TCP connection and
    /// place in the listener's caps are given back.
    fn cut(&self) {
        self.life.cancel();
        self.writer.try_cut();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let w = self.writer.clone();
            rt.spawn(async move { w.cut().await });
        }
    }

    /// Gives the slot back after the socket itself ended.
    fn ended(&self) {
        if self.close_once.swap(true, Ordering::SeqCst) {
            return;
        }
        self.release();
        self.timers.cancel();
        self.cut();
    }

    /// Gives the slot back at once and closes the socket in the background: the close frame goes out, and a peer that
    /// does not answer within [`DIRECT_CLOSE_WAIT`] is cut.
    fn close_now(self: &Arc<Self>, code: u16) {
        if self.close_once.swap(true, Ordering::SeqCst) {
            return;
        }
        self.release();
        self.inbox.drop_all(LinkError::LocalClosed);
        self.timers.cancel();
        let me = self.clone();
        let closing: BoxFuture<'static, ()> = Box::pin(async move {
            // One hard bound for the close frame and the peer's answer (Go's cut timer, direct.go:728).
            let clock = me.env.clock.clone();
            let _ = timeout(&*clock, DIRECT_CLOSE_WAIT, async {
                me.writer.close_frame(code, &clock, DIRECT_CLOSE_WAIT).await;
                me.done.cancelled().await;
            })
            .await;
            // The life's end aborts any write still holding the writer, so the cut below does not wait on it.
            me.life.cancel();
            me.writer.cut().await;
        });
        let started = self.s.upgrade().is_some_and(|s| s.go_live(false, closing));
        if !started {
            self.cut();
        }
    }
}

impl Link for DirectConn {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            let (ok, first) = self.answer();
            if !ok {
                if first {
                    self.close_self(close_code::CAPS);
                    return Err(LinkError::closed(close_code::CAPS));
                }
                return Err(LinkError::LocalClosed);
            }
            if first {
                self.answered.cancel();
                // Answered: from now on the listener checks the client is still there.
                if let (Some(s), Some(me)) = (self.s.upgrade(), self.this.upgrade()) {
                    s.go_live(false, Box::pin(me.pinger()));
                }
            }
            if self.write(Message::binary(p.to_vec())).await.is_err() {
                self.close_self(close_code::TIMEOUT);
                return Err(LinkError::closed(close_code::OFFLINE));
            }
            *self
                .last_interactive
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
            Ok(())
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.close_self(code);
        Box::pin(async {})
    }
}

impl DirectConn {
    /// Closes through the shared handle (the trait methods take a plain reference).
    fn close_self(&self, code: u16) {
        if let Some(me) = self.this.upgrade() {
            me.close_now(code);
        }
    }
}

impl Conn for DirectConn {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }

    fn relay(&self) -> Option<String> {
        Some(DIRECT_LABEL.to_owned())
    }

    fn peer_key(&self) -> Option<String> {
        Some(self.key.clone())
    }

    fn authenticated(&self) {
        if !self.auth_once.swap(true, Ordering::SeqCst)
            && let Some(s) = self.s.upgrade()
        {
            s.give_back_handshake(&self.key);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::clock::ManualClock;
    use crate::direct::DirectOptions;
    use crate::uplink::AcceptQueue;
    use futures_util::SinkExt;
    use goat2_pen_proto::wire::{DIRECT_KEEPALIVE_ADAPTIVE, DIRECT_KEEPALIVE_HEADER};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    async fn open_adaptive_direct() -> (
        Arc<ManualClock>,
        Arc<DirectServer>,
        Cancel,
        tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
        BoxConn,
    ) {
        let clock = ManualClock::new();
        let accept = AcceptQueue::new();
        let life = Cancel::new();
        let node_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
        let opts = DirectOptions {
            node_id: node_id.clone(),
            noise_pub: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
            accept: accept.clone(),
            life: life.clone(),
            logf: None,
            private_peers_only: false,
            ping_interval: Duration::ZERO,
            pong_timeout: Duration::ZERO,
        };
        let server = DirectServer::new(NetEnv::system().with_clock(clock.clone()), opts);
        let ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = ln.local_addr().unwrap();
        let srv = server.clone();
        tokio::spawn(async move { srv.serve(ln).await });

        let mut req = format!("ws://{addr}/v1/client/{node_id}")
            .into_client_request()
            .unwrap();
        req.headers_mut().insert(
            DIRECT_KEEPALIVE_HEADER,
            DIRECT_KEEPALIVE_ADAPTIVE.parse().unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        ws.send(Message::binary(b"hi".to_vec())).await.unwrap();
        let session = tokio::time::timeout(Duration::from_secs(5), accept.accept())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(session.recv().await.unwrap(), b"hi");
        session.send(b"ok").await.unwrap();
        assert_eq!(
            ws.next().await.unwrap().unwrap(),
            Message::binary(b"ok".to_vec())
        );
        (clock, server, life, ws, session)
    }

    async fn wait_next_sleep(clock: &ManualClock, want: Duration) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while clock.next_sleep() != Some(want) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "timed out waiting for next_sleep == {want:?}, got {:?}",
                clock.next_sleep()
            )
        });
    }

    async fn send_ping_expect_pong(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) {
        ws.send(Message::text("ping")).await.unwrap();
        loop {
            match ws.next().await.unwrap().unwrap() {
                Message::Ping(_) => ws.flush().await.unwrap(),
                Message::Text(t) if t.as_str() == "pong" => return,
                other => panic!("unexpected ws frame: {other:?}"),
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lazy_idle_direct_peer_tears_down_after_idle_timeout_despite_text_pings() {
        let (clock, server, life, mut ws, session) = open_adaptive_direct().await;
        wait_next_sleep(&clock, crate::limits::DIRECT_PING_INTERVAL).await;
        ws.send(Message::text(DIRECT_LINK_IDLE)).await.unwrap();
        wait_next_sleep(&clock, DIRECT_IDLE_PING_INTERVAL).await;

        // Send periodic text pings for 80s (less than DIRECT_IDLE_TIMEOUT = 90s): stays open.
        for _ in 0..8 {
            clock.advance(Duration::from_secs(10));
            send_ping_expect_pong(&mut ws).await;
        }
        assert_eq!(server.counts(), (0, 1));

        // Cross DIRECT_IDLE_TIMEOUT (90s) with no interactive streams/calls: tears down cleanly.
        clock.advance(Duration::from_secs(10));
        assert_eq!(session.recv().await, Err(LinkError::LocalClosed));
        assert_eq!(server.counts(), (0, 0));
        drop(ws);
        clock.advance(DIRECT_CLOSE_WAIT);

        life.cancel();
        tokio::time::timeout(Duration::from_secs(5), server.wait())
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn interactive_binary_traffic_prevents_lazy_idle_teardown() {
        let (clock, server, life, mut ws, session) = open_adaptive_direct().await;
        wait_next_sleep(&clock, crate::limits::DIRECT_PING_INTERVAL).await;
        ws.send(Message::text(DIRECT_LINK_IDLE)).await.unwrap();
        wait_next_sleep(&clock, DIRECT_IDLE_PING_INTERVAL).await;
        for _ in 0..6 {
            clock.advance(Duration::from_secs(10));
            send_ping_expect_pong(&mut ws).await;
        }

        // Peer becomes interactive again at 60s; answer the immediate active probe, then go idle.
        ws.send(Message::text(DIRECT_LINK_ACTIVE)).await.unwrap();
        let ping = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(ping, Message::Ping(_)), "{ping:?}");
        ws.flush().await.unwrap();
        ws.send(Message::binary(b"call-1".to_vec())).await.unwrap();
        assert_eq!(session.recv().await.unwrap(), b"call-1");
        ws.send(Message::text(DIRECT_LINK_IDLE)).await.unwrap();
        wait_next_sleep(&clock, DIRECT_IDLE_PING_INTERVAL).await;

        // Advance another 50s (110s total, 50s since last interactive call): still alive.
        for _ in 0..5 {
            clock.advance(Duration::from_secs(10));
            send_ping_expect_pong(&mut ws).await;
        }
        assert_eq!(server.counts(), (0, 1));

        life.cancel();
        drop(ws);
        clock.advance(DIRECT_CLOSE_WAIT);
        tokio::time::timeout(Duration::from_secs(5), server.wait())
            .await
            .unwrap();
    }
}
