//! The v2 `Tunnels` pool (`/v2/tunnel`: idle 30 s, unsupported 1 h, stale 45 s).
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/tunnel.go`.
//!
//! One WebSocket per relay, node and channel carries every client session a dialer opens there, so a session after the
//! first costs an OPEN frame instead of a new socket. Support is learned without slowing a dial: while a relay is not
//! known to offer tunnels, a dial takes a socket of its own and starts one background probe, a tunnel whose ping must
//! be answered with pong. A relay that refuses the upgrade (404 while its switch is off), or upgrades but does not
//! answer the ping, is probed again after `unsupported_for`.

use crate::clock::{Cancel, timeout};
use crate::conn::{BoxConn, Conn, Inbox, Link, LinkError, close_code};
use crate::limits::{
    CLOSED_WITH_WAIT, DIAL_RACE_TIMEOUT, PING_INTERVAL, RELAY_READ_LIMIT, TUNNEL_IDLE_CLOSE,
    TUNNEL_OPEN_ATTEMPTS, TUNNEL_PROBE_RETRY, TUNNEL_SLEEP_GAP, TUNNEL_STALE_AFTER,
    TUNNEL_UNSUPPORTED_FOR, TUNNEL_WRITE_TIMEOUT,
};
use crate::socket::{
    Acker, DialError, DialOptions, NetEnv, ReadEnd, WS_CLOSE_HANDSHAKE_WAIT, WsRead, WsWriter,
    can_send_entitlement, dial_ws, read_message, relay_refusal,
};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use goat2_pen_proto::wire::{
    CHANNEL_CONTROL, CHANNEL_PARAM, FRAME_CLOSE, FRAME_DATA, MuxFrame, relay_key, websocket_url,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;

/// What [`Tunnels::open`] gives.
pub enum TunnelOpen {
    /// A session on a tunnel.
    Conn(BoxConn),
    /// The relay is not known to offer tunnels: dial a socket instead (Go `errTunnelUnsupported`).
    Unsupported,
    /// The session's own failure (a 4404 for an offline node).
    Failed(LinkError),
}

/// The pool's options; zero values take Go's defaults.
#[derive(Clone, Default)]
pub struct TunnelOptions {
    /// How long a tunnel without sessions stays open ([`TUNNEL_IDLE_CLOSE`]).
    pub idle_close: Duration,
    /// How long a relay that refused a tunnel is not probed again ([`TUNNEL_UNSUPPORTED_FOR`]).
    pub unsupported_for: Duration,
    /// The bound of a probe and of a shared tunnel's upgrade ([`DIAL_RACE_TIMEOUT`]).
    pub probe_timeout: Duration,
    /// Returns the entitlement sent on upgrades when the dial carries none.
    pub entitlement: Option<Arc<dyn Fn() -> String + Send + Sync>>,
}

/// A relay's tunnel support as the pool knows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TunnelSupport {
    /// A probe found the relay's tunnel.
    pub supported: bool,
    /// A probe is running.
    pub probing: bool,
    /// How long until a probe may run again, when one failed.
    pub retry_in: Option<Duration>,
}

/// An opened stream nobody has taken yet: dropped armed, it is closed 1000 (CLOSE on the tunnel, then removed).
struct UnclaimedStream(Option<Arc<TunnelStream>>);

impl Drop for UnclaimedStream {
    fn drop(&mut self) {
        if let Some(st) = self.0.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move { st.close_now(close_code::NORMAL).await });
        }
    }
}

/// Takes an unopened stream back out of its tunnel when dropped armed.
struct OpenGuard<'a> {
    sock: &'a Arc<TunnelSock>,
    st: Option<Arc<TunnelStream>>,
}

impl Drop for OpenGuard<'_> {
    fn drop(&mut self) {
        if let Some(st) = self.st.take() {
            self.sock.forget(&st);
        }
    }
}

#[derive(Debug, Default)]
struct Support {
    supported: bool,
    probing: bool,
    retry_after: Option<Instant>,
}

/// Shared multiplexed client tunnels (Go `relay.Tunnels`).
pub struct Tunnels {
    env: NetEnv,
    opts: TunnelOptions,
    st: Mutex<PoolState>,
}

#[derive(Default)]
struct PoolState {
    socks: HashMap<String, Arc<TunnelSock>>,
    relays: HashMap<String, Support>,
}

impl std::fmt::Debug for Tunnels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnels").finish_non_exhaustive()
    }
}

impl Tunnels {
    /// An empty pool.
    pub fn new(env: NetEnv, opts: TunnelOptions) -> Arc<Self> {
        Arc::new(Self {
            env,
            opts,
            st: Mutex::new(PoolState::default()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PoolState> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn idle_close(&self) -> Duration {
        if self.opts.idle_close.is_zero() {
            TUNNEL_IDLE_CLOSE
        } else {
            self.opts.idle_close
        }
    }

    fn unsupported_for(&self) -> Duration {
        if self.opts.unsupported_for.is_zero() {
            TUNNEL_UNSUPPORTED_FOR
        } else {
            self.opts.unsupported_for
        }
    }

    fn probe_timeout(&self) -> Duration {
        if self.opts.probe_timeout.is_zero() {
            DIAL_RACE_TIMEOUT
        } else {
            self.opts.probe_timeout
        }
    }

    /// Whether a probe found that `relay_url` offers tunnels.
    pub fn supported(&self, relay_url: &str) -> bool {
        self.lock()
            .relays
            .get(&relay_key(relay_url))
            .is_some_and(|s| s.supported)
    }

    /// What the pool knows about `relay_url`'s tunnels.
    pub fn support(&self, relay_url: &str) -> TunnelSupport {
        let now = self.env.clock.now();
        let st = self.lock();
        match st.relays.get(&relay_key(relay_url)) {
            Some(s) => TunnelSupport {
                supported: s.supported,
                probing: s.probing,
                retry_in: s.retry_after.map(|t| t.saturating_duration_since(now)),
            },
            None => TunnelSupport::default(),
        }
    }

    /// Open tunnels in the pool (tests).
    pub fn open_tunnels(&self) -> usize {
        self.lock().socks.len()
    }

    /// Stops every open tunnel from taking new sessions; each ends once its sessions have.
    pub fn retire(&self) {
        let socks: Vec<_> = self.lock().socks.drain().map(|(_, s)| s).collect();
        for s in socks {
            s.retire();
        }
    }

    fn mark_unsupported(&self, relay_url: &str) {
        let until = self.env.clock.now() + self.unsupported_for();
        let mut st = self.lock();
        let s = st.relays.entry(relay_key(relay_url)).or_default();
        s.supported = false;
        s.retry_after = Some(until);
    }

    fn remove_sock(&self, s: &Arc<TunnelSock>) {
        let mut st = self.lock();
        if st.socks.get(&s.key).is_some_and(|cur| Arc::ptr_eq(cur, s)) {
            st.socks.remove(&s.key);
        }
    }

    fn entitlement_token(&self, opts: &DialOptions) -> Option<String> {
        if let Some(t) = opts.entitlement() {
            return Some(t.to_owned());
        }
        self.opts
            .entitlement
            .as_ref()
            .map(|f| f().trim().to_owned())
            .filter(|t| !t.is_empty())
    }

    fn new_sock(self: &Arc<Self>, key: &str, relay_url: &str) -> Arc<TunnelSock> {
        let now = (self.env.clock.now(), self.env.clock.wall());
        Arc::new(TunnelSock {
            t: Arc::downgrade(self),
            env: self.env.clone(),
            key: key.to_owned(),
            relay_url: relay_url.to_owned(),
            ready: Cancel::new(),
            setup: OnceLock::new(),
            writer: OnceLock::new(),
            life: Cancel::new(),
            done: Cancel::new(),
            pong: Notify::new(),
            st: Mutex::new(SockState {
                streams: HashMap::new(),
                next_sid: 0,
                ended: false,
                retired: false,
                end_err: None,
                last_recv: now,
                idle: None,
            }),
        })
    }

    /// Opens a tunnel at `relay_url` in the background and keeps it (for the idle time) when the relay answers its ping.
    async fn probe(self: Arc<Self>, key: String, relay_url: String, entitlement: Option<String>) {
        let s = self.new_sock(&key, &relay_url);
        {
            let mut st = self.lock();
            if st.socks.contains_key(&key) {
                st.relays.entry(relay_key(&relay_url)).or_default().probing = false;
                return;
            }
            st.socks.insert(key, s.clone());
        }
        s.connect(true, self.probe_timeout(), entitlement).await;
        let ok = matches!(s.setup.get(), Some(Setup::Ok));
        {
            let now = self.env.clock.now();
            let mut st = self.lock();
            let sup = st.relays.entry(relay_key(&relay_url)).or_default();
            sup.probing = false;
            if ok {
                sup.supported = true;
            } else if sup.retry_after.is_none_or(|t| now > t) {
                // Not refused (unreachable, busy or the node offline): try again on a later dial, not at once.
                sup.retry_after = Some(now + TUNNEL_PROBE_RETRY);
            }
        }
        if ok {
            s.arm_idle_if_empty();
        }
    }

    /// A new session to `node_id` on a tunnel at `relay_url`, or [`TunnelOpen::Unsupported`] when the relay is not
    /// known to offer one (a probe may start).
    pub async fn open(
        self: &Arc<Self>,
        relay_url: &str,
        node_id: &str,
        opts: &DialOptions,
    ) -> TunnelOpen {
        let mut key = match websocket_url(relay_url, &format!("/v2/tunnel/{node_id}")) {
            Ok(u) => u,
            Err(e) => return TunnelOpen::Failed(LinkError::Failed(e.to_string())),
        };
        if opts.control {
            key.push_str(&format!("?{CHANNEL_PARAM}={CHANNEL_CONTROL}"));
        }
        // The entitlement callback runs before the pool lock is taken: it may read the pool itself.
        let entitlement = self.entitlement_token(opts);
        for _ in 0..TUNNEL_OPEN_ATTEMPTS {
            let s = {
                let now = self.env.clock.now();
                let mut st = self.lock();
                let sup = st.relays.entry(relay_key(relay_url)).or_default();
                if !sup.supported {
                    if !sup.probing && sup.retry_after.is_none_or(|t| now > t) {
                        sup.probing = true;
                        tokio::spawn(self.clone().probe(
                            key.clone(),
                            relay_url.to_owned(),
                            entitlement.clone(),
                        ));
                    }
                    return TunnelOpen::Unsupported;
                }
                match st.socks.get(&key) {
                    Some(s) => s.clone(),
                    None => {
                        let s = self.new_sock(&key, relay_url);
                        st.socks.insert(key.clone(), s.clone());
                        // The upgrade serves every session that waits on it, not only this dial: it keeps the
                        // entitlement but not this dial's cancellation, with a bound of its own.
                        let (s2, bound, ent) =
                            (s.clone(), self.probe_timeout(), entitlement.clone());
                        tokio::spawn(async move {
                            s2.connect(false, bound, ent).await;
                            if matches!(s2.setup.get(), Some(Setup::Ok)) {
                                s2.arm_idle_if_empty();
                            }
                        });
                        s
                    }
                }
            };
            s.ready.cancelled().await;
            match s.setup.get() {
                Some(Setup::Ok) => {}
                Some(Setup::Unsupported) | None => return TunnelOpen::Unsupported,
                Some(Setup::Failed(e)) => return TunnelOpen::Failed(e.clone()),
            }
            if let Some(c) = s.open_stream_owned().await {
                return TunnelOpen::Conn(c);
            }
            // The tunnel ended or went stale between lookup and open: take or make another.
            self.remove_sock(&s);
        }
        // Tunnels here keep ending as soon as they open: this dial takes a socket of its own.
        TunnelOpen::Unsupported
    }
}

#[derive(Debug, Clone)]
enum Setup {
    Ok,
    Unsupported,
    Failed(LinkError),
}

struct SockState {
    streams: HashMap<u32, Arc<TunnelStream>>,
    next_sid: u32,
    ended: bool,
    retired: bool,
    end_err: Option<LinkError>,
    last_recv: (Instant, SystemTime),
    idle: Option<Cancel>,
}

/// One tunnel socket (Go `relay.tunnelSock`).
struct TunnelSock {
    t: Weak<Tunnels>,
    env: NetEnv,
    key: String,
    relay_url: String,
    /// Ends when connect finished; `setup` says how.
    ready: Cancel,
    setup: OnceLock<Setup>,
    writer: OnceLock<Arc<WsWriter>>,
    life: Cancel,
    /// Ends when the reader ended.
    done: Cancel,
    pong: Notify,
    st: Mutex<SockState>,
}

impl TunnelSock {
    fn lock(&self) -> std::sync::MutexGuard<'_, SockState> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn set_up(self: &Arc<Self>, s: Setup) {
        if !matches!(s, Setup::Ok)
            && let Some(t) = self.t.upgrade()
        {
            t.remove_sock(self);
        }
        let _ = self.setup.set(s);
        self.ready.cancel();
    }

    /// Dials the tunnel socket; `bound` limits the dial (and a probe's pong) only.
    async fn connect(self: &Arc<Self>, verify: bool, bound: Duration, entitlement: Option<String>) {
        let deadline = self.env.clock.now() + bound;
        let mut headers = Vec::new();
        if can_send_entitlement(&self.key)
            && let Some(tok) = entitlement
        {
            headers.push(("Authorization".to_owned(), format!("Bearer {tok}")));
        }
        let dialed = timeout(
            &*self.env.clock,
            bound,
            dial_ws(&self.env, &self.key, &headers, None, true, RELAY_READ_LIMIT),
        )
        .await;
        let ws = match dialed {
            Some(Ok(ws)) => ws,
            Some(Err(e @ (DialError::Http { .. } | DialError::NotLiveMember { .. }))) => {
                let status = e.status();
                // 404 while the relay's switch is off; auth (401/403) and rate-limit (429) refusals are transient.
                if (400..500).contains(&status)
                    && ![429, 401, 403].contains(&status)
                    && let Some(t) = self.t.upgrade()
                {
                    t.mark_unsupported(&self.relay_url);
                }
                self.set_up(Setup::Unsupported);
                return;
            }
            // The relay could not be reached at all: a socket per session decides.
            Some(Err(_)) | None => {
                self.set_up(Setup::Unsupported);
                return;
            }
        };
        let (sink, read) = ws.split();
        let writer = WsWriter::new(sink);
        let _ = self.writer.set(writer.clone());
        self.lock().last_recv = (self.env.clock.now(), self.env.clock.wall());
        tokio::spawn(self.clone().read_loop(read));
        tokio::spawn(tunnel_pinger(self.clone()));
        if verify {
            // The first tunnel at a relay proves the relay speaks the contract's tunnel: ping is answered with pong.
            // One deadline bounds the ping's write and its pong (Go uses the probe's context for both).
            let left = deadline.saturating_duration_since(self.env.clock.now());
            let wrote = timeout(&*self.env.clock, left, self.write(Message::text("ping"))).await;
            if wrote == Some(Ok(())) {
                let left = deadline.saturating_duration_since(self.env.clock.now());
                let sleep = self.env.clock.sleep(left);
                tokio::select! {
                    () = self.pong.notified() => {
                        self.set_up(Setup::Ok);
                        self.end_if_retired_and_empty();
                        return;
                    }
                    () = self.done.cancelled() => {}
                    () = sleep => {
                        // Upgraded but no pong in time: not the contract's tunnel, probed again after unsupported_for.
                        if let Some(t) = self.t.upgrade() {
                            t.mark_unsupported(&self.relay_url);
                        }
                        self.end(close_code::NORMAL, LinkError::Failed("tunnel probe timed out".into()));
                        self.set_up(Setup::Failed(LinkError::Failed("tunnel probe timed out".into())));
                        return;
                    }
                }
            }
            let left = deadline.saturating_duration_since(self.env.clock.now());
            if timeout(&*self.env.clock, left, self.done.cancelled())
                .await
                .is_none()
            {
                self.end(
                    close_code::NORMAL,
                    LinkError::Failed("tunnel probe timed out".into()),
                );
                self.set_up(Setup::Failed(LinkError::Failed(
                    "tunnel probe timed out".into(),
                )));
                return;
            }
            let end = self.lock().end_err.clone();
            if end
                .as_ref()
                .is_some_and(|e| e.code() == close_code::OFFLINE)
            {
                // A tunnel to an offline node closes 4404 at once: the contract's answer, and the session's.
                self.set_up(Setup::Failed(LinkError::closed(close_code::OFFLINE)));
                return;
            }
            if let Some(t) = self.t.upgrade() {
                t.mark_unsupported(&self.relay_url);
            }
            self.set_up(Setup::Unsupported);
            return;
        }
        self.set_up(Setup::Ok);
        self.end_if_retired_and_empty();
    }

    async fn read_loop(self: Arc<Self>, mut read: WsRead) {
        let mut ack = Acker::default();
        loop {
            let m = tokio::select! {
                m = read_message(&mut read) => m,
                () = self.life.cancelled() => Err(ReadEnd::Dropped),
            };
            let m = match m {
                Ok(Some(m)) => m,
                Ok(None) => continue,
                Err(end) => {
                    if let Some(w) = self.writer.get() {
                        match end {
                            ReadEnd::Close(..) => w.flush(&self.env.clock, &self.life).await,
                            // coder/websocket answers a message past the read limit with 1009.
                            ReadEnd::TooBig => {
                                w.close_frame(
                                    close_code::MESSAGE_TOO_BIG,
                                    &self.env.clock,
                                    WS_CLOSE_HANDSHAKE_WAIT,
                                )
                                .await;
                            }
                            ReadEnd::Dropped => {}
                        }
                    }
                    self.fail(LinkError::Closed(relay_refusal(&end)));
                    break;
                }
            };
            self.lock().last_recv = (self.env.clock.now(), self.env.clock.wall());
            let p = match m {
                Message::Text(t) => {
                    if t.as_str() == "pong" {
                        self.pong.notify_one();
                    }
                    continue;
                }
                Message::Binary(p) => p,
                _ => continue,
            };
            if let Some(a) = ack.add(p.len())
                && self.write(Message::text(a)).await.is_err()
            {
                self.fail(LinkError::closed(close_code::ABNORMAL));
                break;
            }
            let f = match MuxFrame::decode(&p) {
                Ok(f) if f.frame_type == FRAME_DATA || f.frame_type == FRAME_CLOSE => f,
                // The relay never sends OPEN or a reserved type to a client: a protocol error ends the tunnel.
                _ => {
                    // The close goes out before the reader drops the socket.
                    self.fail(LinkError::closed(close_code::RELAY_PROTOCOL));
                    if let Some(w) = self.writer.get() {
                        w.close_frame(
                            close_code::RELAY_PROTOCOL,
                            &self.env.clock,
                            WS_CLOSE_HANDSHAKE_WAIT,
                        )
                        .await;
                    }
                    break;
                }
            };
            let Some(st) = self.lock().streams.get(&f.sid).cloned() else {
                continue;
            };
            if let Some(code) = f.close_code() {
                st.closed_by_peer(code);
                continue;
            }
            if !st.inbox.push(f.payload) {
                st.close_now(close_code::TIMEOUT).await;
                st.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
            }
        }
        self.life.cancel();
        drop(read);
        if let Some(w) = self.writer.get() {
            w.try_cut();
        }
        self.done.cancel();
    }

    /// Ends every session of the tunnel with `err` and takes it out of the pool.
    fn fail(self: &Arc<Self>, err: LinkError) {
        let streams = {
            let mut st = self.lock();
            if st.end_err.is_none() {
                st.end_err = Some(err.clone());
            }
            st.ended = true;
            if let Some(i) = st.idle.take() {
                i.cancel();
            }
            std::mem::take(&mut st.streams)
        };
        for s in streams.into_values() {
            s.inbox.fail(err.clone());
        }
        if let Some(t) = self.t.upgrade() {
            t.remove_sock(self);
        }
    }

    /// Sends one message; a write that does not finish in time fails the tunnel 4408 and cuts it.
    async fn write(self: &Arc<Self>, m: Message) -> Result<(), ()> {
        let Some(w) = self.writer.get() else {
            return Err(());
        };
        let stall = self.env.clock.sleep(TUNNEL_WRITE_TIMEOUT);
        tokio::select! {
            r = w.send(m, &self.life) => r,
            () = stall => {
                self.fail(LinkError::closed(close_code::TIMEOUT));
                w.try_cut();
                self.life.cancel();
                Err(())
            }
        }
    }

    /// Fails every session now and runs the close handshake behind it.
    fn end(self: &Arc<Self>, code: u16, err: LinkError) {
        self.fail(err);
        let me = self.clone();
        tokio::spawn(async move {
            if let Some(w) = me.writer.get() {
                w.close_frame(code, &me.env.clock, WS_CLOSE_HANDSHAKE_WAIT)
                    .await;
                let _ = timeout(&*me.env.clock, WS_CLOSE_HANDSHAKE_WAIT, me.done.cancelled()).await;
            }
            me.life.cancel();
            if let Some(w) = me.writer.get() {
                w.cut().await;
            }
        });
    }

    fn retire(self: &Arc<Self>) {
        self.lock().retired = true;
        if self.ready.is_cancelled() && matches!(self.setup.get(), Some(Setup::Ok)) {
            self.end_if_retired_and_empty();
        }
    }

    fn end_if_retired_and_empty(self: &Arc<Self>) {
        let now = {
            let st = self.lock();
            st.retired && !st.ended && st.streams.is_empty()
        };
        if now {
            self.end(close_code::NORMAL, LinkError::LocalClosed);
        }
    }

    /// [`Self::open_stream`] in a task of its own: the OPEN, once started, is written to the end, and when the caller
    /// gave up meanwhile the stream it opened is closed 1000 (an OPEN the relay saw never lingers at the node).
    async fn open_stream_owned(self: &Arc<Self>) -> Option<BoxConn> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let me = self.clone();
        tokio::spawn(async move {
            // The stream travels armed: whether the send fails or the receiver is dropped before it reads, the guard's
            // drop closes the stream 1000.
            let _ = tx.send(UnclaimedStream(me.open_stream().await));
        });
        let mut opened = rx.await.ok()?;
        opened.0.take().map(|st| st as BoxConn)
    }

    /// Admits one session: a fresh client sid and its OPEN frame.
    async fn open_stream(self: &Arc<Self>) -> Option<Arc<TunnelStream>> {
        let st = {
            let now = (self.env.clock.now(), self.env.clock.wall());
            let mut g = self.lock();
            let since = now.0.saturating_duration_since(g.last_recv.0);
            let wall = now.1.duration_since(g.last_recv.1).unwrap_or_default();
            if g.ended
                || g.retired
                || since > TUNNEL_STALE_AFTER
                || wall.saturating_sub(since) > TUNNEL_SLEEP_GAP
            {
                g.retired = true;
                drop(g);
                self.end_if_retired_and_empty();
                return None;
            }
            loop {
                g.next_sid = g.next_sid.wrapping_add(1);
                if g.next_sid != 0 && !g.streams.contains_key(&g.next_sid) {
                    break;
                }
            }
            let st = Arc::new(TunnelStream {
                sock: self.clone(),
                sid: g.next_sid,
                inbox: Inbox::new(),
                closed: AtomicBool::new(false),
            });
            g.streams.insert(st.sid, st.clone());
            if let Some(i) = g.idle.take() {
                i.cancel();
            }
            st
        };
        // Until the OPEN is out, a dropped open (its caller gave up) takes the stream back out of the tunnel.
        let mut pending = OpenGuard {
            sock: self,
            st: Some(st.clone()),
        };
        if self
            .write(Message::binary(MuxFrame::open(st.sid).encode()))
            .await
            .is_err()
        {
            return None;
        }
        pending.st = None;
        Some(st)
    }

    pub(crate) fn forget(self: &Arc<Self>, st: &Arc<TunnelStream>) {
        {
            let mut g = self.lock();
            if g.streams
                .get(&st.sid)
                .is_some_and(|cur| Arc::ptr_eq(cur, st))
            {
                g.streams.remove(&st.sid);
            }
        }
        self.arm_idle_if_empty();
    }

    /// Starts the idle close of a tunnel without sessions (a retired one ends at once, and so does one whose pool is
    /// gone: nothing can open a session on it any more).
    fn arm_idle_if_empty(self: &Arc<Self>) {
        let Some(t) = self.t.upgrade() else {
            let empty = {
                let g = self.lock();
                g.streams.is_empty() && !g.ended
            };
            if empty {
                self.end(close_code::NORMAL, LinkError::LocalClosed);
            }
            return;
        };
        let stop = {
            let mut g = self.lock();
            if !g.streams.is_empty() || g.ended {
                return;
            }
            if g.retired {
                drop(g);
                self.end(close_code::NORMAL, LinkError::LocalClosed);
                return;
            }
            if let Some(i) = g.idle.take() {
                i.cancel();
            }
            let stop = Cancel::new();
            g.idle = Some(stop.clone());
            stop
        };
        let me = self.clone();
        let idle = t.idle_close();
        tokio::spawn(async move {
            let sleep = me.env.clock.sleep(idle);
            tokio::select! {
                () = sleep => {}
                () = stop.cancelled() => return,
            }
            let quiet = {
                let mut g = me.lock();
                let quiet = g.streams.is_empty() && !g.ended;
                if quiet {
                    g.retired = true;
                }
                quiet
            };
            if quiet {
                if let Some(t) = me.t.upgrade() {
                    t.remove_sock(&me);
                }
                me.end(close_code::NORMAL, LinkError::LocalClosed);
            }
        });
    }
}

async fn tunnel_pinger(s: Arc<TunnelSock>) {
    loop {
        let tick = s.env.clock.sleep(PING_INTERVAL);
        tokio::select! {
            () = tick => {}
            () = s.life.cancelled() => return,
        }
        if s.write(Message::text("ping")).await.is_err() {
            return;
        }
    }
}

/// One client session on a tunnel (Go `relay.tunnelStream`).
struct TunnelStream {
    sock: Arc<TunnelSock>,
    sid: u32,
    inbox: Inbox,
    closed: AtomicBool,
}

impl TunnelStream {
    fn closed_by_peer(self: &Arc<Self>, code: u16) {
        self.inbox.fail(LinkError::closed(code));
        self.sock.forget(self);
    }

    async fn close_now(self: &Arc<Self>, code: u16) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inbox.drop_all(LinkError::LocalClosed);
        let live = {
            let g = self.sock.lock();
            !g.ended
                && g.streams
                    .get(&self.sid)
                    .is_some_and(|cur| Arc::ptr_eq(cur, self))
        };
        // The CLOSE write and the removal run on their own, so a caller that gives up mid-close leaves no stream behind
        // (Go's Close finishes both, tunnel.go:632-649).
        let me = self.clone();
        let finish = tokio::spawn(async move {
            if live {
                let _ = me
                    .sock
                    .write(Message::binary(MuxFrame::close(me.sid, code).encode()))
                    .await;
            }
            me.sock.forget(&me);
        });
        let _ = finish.await;
    }

    fn me(&self) -> Option<Arc<TunnelStream>> {
        self.sock.lock().streams.get(&self.sid).cloned()
    }
}

impl Link for TunnelStream {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst) {
                return Err(LinkError::LocalClosed);
            }
            if let Some(e @ LinkError::Closed(_)) = self.inbox.terminal() {
                // The node or the relay already closed this session.
                return Err(e);
            }
            if self
                .sock
                .write(Message::binary(
                    MuxFrame::data(self.sid, p.to_vec()).encode(),
                ))
                .await
                .is_err()
            {
                let _ = timeout(
                    &*self.sock.env.clock,
                    CLOSED_WITH_WAIT,
                    self.sock.done.cancelled(),
                )
                .await;
                return Err(match self.inbox.terminal() {
                    Some(e @ LinkError::Closed(_)) => e,
                    _ => LinkError::closed(close_code::ABNORMAL),
                });
            }
            Ok(())
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match self.me() {
                Some(me) => me.close_now(code).await,
                None => {
                    self.closed.store(true, Ordering::SeqCst);
                    self.inbox.drop_all(LinkError::LocalClosed);
                }
            }
        })
    }
}

impl Conn for TunnelStream {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }

    fn relay(&self) -> Option<String> {
        Some(self.sock.relay_url.clone())
    }

    fn sid(&self) -> Option<u32> {
        Some(self.sid)
    }
}
