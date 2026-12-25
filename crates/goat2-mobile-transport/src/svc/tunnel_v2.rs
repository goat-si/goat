//! The relay's multiplexed client tunnel (contract "Multiplexed tunnel (v2)", Go `pen/internal/relay/tunnel.go`).
//!
//! One WebSocket per relay, node and channel (`GET /v2/tunnel/<nodeId>`) carries every client session opened there, so
//! a session after the first costs an OPEN frame instead of a socket upgrade. A relay whose switch is off answers the
//! upgrade with 404; the dial then takes a `/v1/client/<nodeId>` socket of its own ([RelayConn::Socket]).
//!
//! Support is learned without slowing a dial: while a relay is not known to offer tunnels, [Tunnels::dial] takes a
//! socket and starts one background probe (a tunnel whose `ping` must be answered with `pong`). A relay that refuses
//! the upgrade (404, or any 4xx other than 401, 403 and 429) or upgrades without answering the ping is probed again
//! after [TunnelConfig::unsupported_for]; a relay that could not be reached, after [TunnelConfig::retry_after_failure].
//!
//! A tunnel that received nothing for [TunnelConfig::stale_after], or whose last inbound message lies across a device
//! sleep (wall time ahead of monotonic time by more than [TunnelConfig::sleep_gap]), takes no new session: the next
//! dial opens a fresh tunnel and the old one ends with its last session. [Tunnels::retire] does the same for every
//! tunnel (network path change, return from background).
//!
//! Every session's receive queue starts at 1 MiB (contract "Receive queue"); the caller raises it with
//! [RelayConn::set_queue_limit] once its handshake confirmed. A message that does not fit closes that session with 4408.
//! Phone dials never send a relay entitlement, so none is attached here.

use super::{Cancel, ClockReading, SvcClock, SystemSvcClock, lock};
use crate::liveness::Liveness;
use crate::pen::wire::{
    CHANNEL_CONTROL, CHANNEL_PARAM, DIAL_RACE_TIMEOUT, FRAME_CLOSE, FRAME_DATA, HEADER_LEN,
    INBOUND_SILENCE_WATCHDOG, MAX_RELAY_MESSAGE, MuxFrame, PING_INTERVAL,
    PRE_CONFIRM_RECV_QUEUE_BYTES, RelayAckTracker, TUNNEL_IDLE_CLOSE, close_code,
    effective_relay_close_code, relay_key, websocket_url,
};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::task::{Context, Poll};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

mod conn;
mod link;

pub use conn::{ClientSocket, RelayConn, RelayIo, RelayQueueLimit, RelayRecv, relay_io};
pub use link::WriteGate;
use link::{Inbox, InboxRx, Link, LinkEvent, UpgradeError, Ws, inbox, upgrade};

/// Largest payload of one session message (a Noise record, or one write of [RelayIo]).
pub const MAX_SESSION_MESSAGE: usize = MAX_RELAY_MESSAGE - HEADER_LEN;
/// Sessions one tunnel carries at most (the relay's default stream cap per tunnel); a full tunnel takes no new session
/// and the next dial opens another tunnel.
pub const MAX_TUNNEL_SESSIONS: usize = 256;

/// Timing of the tunnel client (Go parity defaults).
#[derive(Debug, Clone)]
pub struct TunnelConfig {
    /// How long a tunnel without sessions stays open (Go `TunnelIdleClose`).
    pub idle_close: Duration,
    /// How long a relay that refused a tunnel is not probed again (Go `TunnelUnsupportedFor`).
    pub unsupported_for: Duration,
    /// Bound of a probe: the upgrade and its pong.
    pub probe_timeout: Duration,
    /// Bound of a shared tunnel's upgrade and of a v1 socket's upgrade.
    pub upgrade_timeout: Duration,
    /// Bound of one write; a stalled write fails every session of the socket with 4408.
    pub write_timeout: Duration,
    /// A tunnel silent this long takes no new session (Go `tunnelStaleAfter`).
    pub stale_after: Duration,
    /// Wall-minus-monotonic gap that marks a device sleep (Go `tunnelSleepGap`).
    pub sleep_gap: Duration,
    /// When a probe failed without a refusal (unreachable, node offline), the next probe waits this long.
    pub retry_after_failure: Duration,
    /// Text `ping` interval on every socket.
    pub ping_interval: Duration,
    /// A socket that receives nothing for this long ends with 4408.
    pub inbound_silence: Duration,
    /// Tells every socket when the app is in the foreground (shorter times) and when to check at once.
    pub liveness: Liveness,
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            idle_close: TUNNEL_IDLE_CLOSE,
            unsupported_for: Duration::from_secs(3600),
            probe_timeout: DIAL_RACE_TIMEOUT,
            upgrade_timeout: DIAL_RACE_TIMEOUT,
            write_timeout: Duration::from_secs(10),
            stale_after: PING_INTERVAL + Duration::from_secs(15),
            sleep_gap: Duration::from_secs(2),
            retry_after_failure: PING_INTERVAL,
            ping_interval: PING_INTERVAL,
            inbound_silence: INBOUND_SILENCE_WATCHDOG,
            liveness: Liveness::process(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TunnelError {
    /// The relay is not known to offer a tunnel (the caller takes a v1 socket).
    #[error("tunnel: the relay offers no multiplexed tunnel")]
    Unsupported,
    /// The session ended with this close code (the node's, the relay's, or 1006 when the socket dropped).
    #[error("tunnel: session closed ({0})")]
    Closed(u16),
    #[error("tunnel: canceled")]
    Canceled,
    #[error("tunnel: message exceeds {MAX_SESSION_MESSAGE} bytes")]
    MessageTooLarge,
    #[error("tunnel: {0}")]
    Transport(String),
}

impl TunnelError {
    pub fn close_code(&self) -> Option<u16> {
        match self {
            Self::Closed(code) => Some(*code),
            _ => None,
        }
    }
}

/// What a probe learned about a relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// The relay upgraded and answered `ping` with `pong`: later dials open tunnel sessions.
    Supported,
    /// The relay refused the upgrade (404 while its switch is off) or did not answer the ping.
    Unsupported,
    /// The relay offers tunnels but the node has no uplink there (closed 4404).
    Offline,
    /// The relay could not be reached, or refused for a transient reason (401, 403, 429).
    Unreachable,
}

/// Counters of real socket upgrades and tunnel sessions (for tests and diagnostics).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TunnelStats {
    /// `/v2/tunnel` WebSocket upgrades that succeeded.
    pub tunnel_upgrades: u64,
    /// `/v1/client` WebSocket upgrades that succeeded.
    pub socket_upgrades: u64,
    /// Sessions opened on tunnels (OPEN frames sent).
    pub tunnel_sessions: u64,
}

/// The phone's set of tunnels. Clones share it.
#[derive(Clone)]
pub struct Tunnels {
    inner: Arc<TunnelsInner>,
}

impl std::fmt::Debug for Tunnels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnels")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

struct TunnelsInner {
    cfg: TunnelConfig,
    clock: Arc<dyn SvcClock>,
    state: Mutex<TunnelsState>,
    tunnel_upgrades: AtomicU64,
    socket_upgrades: AtomicU64,
    tunnel_sessions: AtomicU64,
}

#[derive(Default)]
struct TunnelsState {
    /// By tunnel socket URL.
    socks: HashMap<String, Arc<TunnelSock>>,
    /// By relay key.
    relays: HashMap<String, Support>,
}

#[derive(Default)]
struct Support {
    supported: bool,
    probing: bool,
    /// Monotonic time before which no probe starts.
    retry_after: Option<Duration>,
}

impl Default for Tunnels {
    fn default() -> Self {
        Self::new(TunnelConfig::default(), Arc::new(SystemSvcClock::new()))
    }
}

impl Tunnels {
    pub fn new(cfg: TunnelConfig, clock: Arc<dyn SvcClock>) -> Self {
        let tunnels = Self {
            inner: Arc::new(TunnelsInner {
                cfg,
                clock,
                state: Mutex::new(TunnelsState::default()),
                tunnel_upgrades: AtomicU64::new(0),
                socket_upgrades: AtomicU64::new(0),
                tunnel_sessions: AtomicU64::new(0),
            }),
        };
        let mut all = lock(process_tunnels());
        all.retain(|w| w.strong_count() > 0);
        all.push(Arc::downgrade(&tunnels.inner));
        tunnels
    }

    pub fn stats(&self) -> TunnelStats {
        TunnelStats {
            tunnel_upgrades: self.inner.tunnel_upgrades.load(Ordering::Relaxed),
            socket_upgrades: self.inner.socket_upgrades.load(Ordering::Relaxed),
            tunnel_sessions: self.inner.tunnel_sessions.load(Ordering::Relaxed),
        }
    }

    /// Whether a probe found that `relay_url` offers tunnels.
    pub fn supported(&self, relay_url: &str) -> bool {
        lock(&self.inner.state)
            .relays
            .get(&relay_key(relay_url))
            .is_some_and(|s| s.supported)
    }

    /// Tunnels open right now (connecting included).
    pub fn open_tunnels(&self) -> usize {
        lock(&self.inner.state).socks.len()
    }

    /// Stops every open tunnel from taking new sessions; each ends once its sessions have. Call it when the network
    /// path changed or the app returned from the background: a socket on the old path may be dead without knowing it.
    pub fn retire(&self) {
        let socks: Vec<_> = lock(&self.inner.state)
            .socks
            .drain()
            .map(|(_, s)| s)
            .collect();
        for s in socks {
            s.retire();
        }
    }

    /// [Self::retire] for the tunnels that are stale now: silent for too long, or their last message lies across a device
    /// sleep. Returns how many there were.
    pub fn retire_stale(&self) -> usize {
        let socks: Vec<_> = lock(&self.inner.state).socks.values().cloned().collect();
        let now = self.inner.clock.now();
        let stale: Vec<_> = socks
            .into_iter()
            .filter(|s| s.is_stale(now, lock(&s.state).last_recv))
            .collect();
        for s in &stale {
            s.forget_in_map();
            s.retire();
        }
        stale.len()
    }

    /// A session to `node_id` through `relay_url`: a tunnel session where the relay is known to offer tunnels, a
    /// `/v1/client` socket otherwise (starting a background probe when one is due). `cancel` abandons the dial; a
    /// tunnel upgrade shared with other dials goes on for them.
    pub async fn dial(
        &self,
        relay_url: &str,
        node_id: &str,
        control: bool,
        cancel: &Cancel,
    ) -> Result<RelayConn, TunnelError> {
        match self.open(relay_url, node_id, control, cancel).await {
            Ok(s) => Ok(RelayConn::Tunnel(s)),
            Err(TunnelError::Unsupported) => self
                .socket(relay_url, node_id, control, cancel)
                .await
                .map(RelayConn::Socket),
            Err(e) => Err(e),
        }
    }

    /// Probes `relay_url` now (the same probe [Self::dial] starts in the background) and records the outcome.
    pub async fn probe(&self, relay_url: &str, node_id: &str, control: bool) -> ProbeOutcome {
        let Ok(url) = tunnel_url(relay_url, node_id, control) else {
            return ProbeOutcome::Unreachable;
        };
        lock(&self.inner.state)
            .relays
            .entry(relay_key(relay_url))
            .or_default()
            .probing = true;
        // The probe runs in a task of its own: a caller that gives up never leaves the relay marked as probing.
        let inner = Arc::clone(&self.inner);
        let relay = relay_url.to_owned();
        tokio::spawn(async move { probe(&inner, url, relay).await })
            .await
            .unwrap_or(ProbeOutcome::Unreachable)
    }

    /// A new session on a tunnel at `relay_url`, or [TunnelError::Unsupported] when the relay is not known to offer
    /// one (a probe may start).
    pub async fn open(
        &self,
        relay_url: &str,
        node_id: &str,
        control: bool,
        cancel: &Cancel,
    ) -> Result<TunnelStream, TunnelError> {
        let url = tunnel_url(relay_url, node_id, control)
            .map_err(|e| TunnelError::Transport(e.to_string()))?;
        let rkey = relay_key(relay_url);
        let inner = &self.inner;
        for _ in 0..3 {
            let sock = {
                let mut st = lock(&inner.state);
                let now = inner.clock.now().mono;
                let support = st.relays.entry(rkey.clone()).or_default();
                if !support.supported {
                    if !support.probing && support.retry_after.is_none_or(|t| now >= t) {
                        support.probing = true;
                        let (inner2, url2, relay2) =
                            (Arc::clone(inner), url.clone(), relay_url.to_owned());
                        tokio::spawn(async move {
                            probe(&inner2, url2, relay2).await;
                        });
                    }
                    return Err(TunnelError::Unsupported);
                }
                match st.socks.get(&url) {
                    Some(s) => Arc::clone(s),
                    None => {
                        let s = TunnelSock::new(inner, url.clone(), relay_url.to_owned());
                        st.socks.insert(url.clone(), Arc::clone(&s));
                        let s2 = Arc::clone(&s);
                        let timeout = inner.cfg.upgrade_timeout;
                        // The upgrade serves every dial that waits on it, not only this one: it is not cancelled with
                        // this dial and has a bound of its own.
                        tokio::spawn(async move {
                            if connect(&s2, false, timeout).await.is_ok() {
                                s2.arm_idle_if_empty();
                            }
                        });
                        s
                    }
                }
            };
            sock.wait_ready(cancel).await?;
            if let Some(stream) = sock.open_stream().await {
                return Ok(stream);
            }
            // The tunnel ended or went stale between lookup and open: take or make another.
            sock.forget_in_map();
        }
        Err(TunnelError::Unsupported)
    }

    /// A `/v1/client/<nodeId>` socket of its own.
    pub async fn socket(
        &self,
        relay_url: &str,
        node_id: &str,
        control: bool,
        cancel: &Cancel,
    ) -> Result<ClientSocket, TunnelError> {
        let mut url = websocket_url(relay_url, &format!("/v1/client/{node_id}"))
            .map_err(|e| TunnelError::Transport(e.to_string()))?;
        if control {
            url.push_str(&format!("?{CHANNEL_PARAM}={CHANNEL_CONTROL}"));
        }
        let cfg = &self.inner.cfg;
        let ws = tokio::select! {
            biased;
            _ = cancel.canceled() => return Err(TunnelError::Canceled),
            r = tokio::time::timeout(cfg.upgrade_timeout, upgrade(&url, MAX_RELAY_MESSAGE)) => match r {
                Err(_) => return Err(TunnelError::Closed(close_code::TIMEOUT)),
                Ok(Err(e)) => return Err(e.into_error()),
                Ok(Ok(ws)) => ws,
            },
        };
        self.inner.socket_upgrades.fetch_add(1, Ordering::Relaxed);
        Ok(ClientSocket::start(ws, cfg))
    }
}

/// Every [Tunnels] of the process (weakly): [retire_process_tunnels] reaches them all.
fn process_tunnels() -> &'static Mutex<Vec<Weak<TunnelsInner>>> {
    static ALL: OnceLock<Mutex<Vec<Weak<TunnelsInner>>>> = OnceLock::new();
    ALL.get_or_init(|| Mutex::new(Vec::new()))
}

/// [Tunnels::retire] on every set of tunnels in the process (Go `mobile.RetireTunnels`, one process set there): after a
/// network path change or a long background stay no open tunnel takes a new session; each ends with its last one.
/// Returns how many sets were reached.
pub fn retire_process_tunnels() -> usize {
    let live = live_tunnels();
    for t in &live {
        t.retire();
    }
    live.len()
}

fn live_tunnels() -> Vec<Tunnels> {
    lock(process_tunnels())
        .iter()
        .filter_map(Weak::upgrade)
        .map(|inner| Tunnels { inner })
        .collect()
}

/// Tunnels open now in every set of the process.
pub fn open_process_tunnels() -> usize {
    live_tunnels().iter().map(Tunnels::open_tunnels).sum()
}

/// [Tunnels::retire_stale] on every set of tunnels in the process: how many sets there are and how many tunnels were
/// stale.
pub fn retire_stale_process_tunnels() -> (usize, usize) {
    let live = live_tunnels();
    (live.len(), live.iter().map(Tunnels::retire_stale).sum())
}

fn tunnel_url(
    relay_url: &str,
    node_id: &str,
    control: bool,
) -> Result<String, crate::pen::wire::WireError> {
    let mut url = websocket_url(relay_url, &format!("/v2/tunnel/{node_id}"))?;
    if control {
        url.push_str(&format!("?{CHANNEL_PARAM}={CHANNEL_CONTROL}"));
    }
    Ok(url)
}

async fn probe(inner: &Arc<TunnelsInner>, url: String, relay_url: String) -> ProbeOutcome {
    let rkey = relay_key(&relay_url);
    enum Next {
        Wait(Arc<TunnelSock>),
        Probe(Arc<TunnelSock>),
    }
    let next = {
        let mut st = lock(&inner.state);
        match st.socks.get(&url) {
            // A tunnel is already up or coming up here: it proves support once it is ready.
            Some(existing) => Next::Wait(Arc::clone(existing)),
            None => {
                let s = TunnelSock::new(inner, url.clone(), relay_url);
                st.socks.insert(url, Arc::clone(&s));
                Next::Probe(s)
            }
        }
    };
    let sock = match next {
        Next::Probe(s) => s,
        Next::Wait(existing) => {
            let ok = existing.wait_ready(&Cancel::new()).await.is_ok();
            lock(&inner.state).relays.entry(rkey).or_default().probing = false;
            return if ok {
                ProbeOutcome::Supported
            } else {
                ProbeOutcome::Unreachable
            };
        }
    };
    let outcome = connect(&sock, true, inner.cfg.probe_timeout).await;
    let mut st = lock(&inner.state);
    let now = inner.clock.now().mono;
    let support = st.relays.entry(rkey).or_default();
    support.probing = false;
    let result = match outcome {
        Ok(()) => {
            support.supported = true;
            support.retry_after = None;
            ProbeOutcome::Supported
        }
        Err(ProbeFail::Refused) => ProbeOutcome::Unsupported,
        Err(fail) => {
            if support.retry_after.is_none_or(|t| now >= t) {
                support.retry_after = Some(now + inner.cfg.retry_after_failure);
            }
            if fail == ProbeFail::Offline {
                ProbeOutcome::Offline
            } else {
                ProbeOutcome::Unreachable
            }
        }
    };
    drop(st);
    if result == ProbeOutcome::Supported {
        sock.arm_idle_if_empty();
    }
    result
}

fn mark_unsupported(inner: &TunnelsInner, relay_url: &str) {
    let now = inner.clock.now().mono;
    let mut st = lock(&inner.state);
    let support = st.relays.entry(relay_key(relay_url)).or_default();
    support.supported = false;
    support.retry_after = Some(now + inner.cfg.unsupported_for);
}

// ---- Tunnel sockets ----

struct TunnelSock {
    tunnels: Weak<TunnelsInner>,
    clock: Arc<dyn SvcClock>,
    cfg: TunnelConfig,
    key: String,
    relay_url: String,
    link: OnceLock<Link>,
    ready: watch::Sender<Option<Result<(), TunnelError>>>,
    pong: Notify,
    state: Mutex<SockState>,
}

struct SockState {
    streams: HashMap<u32, Inbox>,
    next_sid: u32,
    ended: bool,
    retired: bool,
    end_code: u16,
    last_recv: ClockReading,
    idle_gen: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeFail {
    Refused,
    Offline,
    Unreachable,
}

impl TunnelSock {
    fn new(inner: &Arc<TunnelsInner>, key: String, relay_url: String) -> Arc<Self> {
        let (ready, _) = watch::channel(None);
        Arc::new(Self {
            tunnels: Arc::downgrade(inner),
            clock: Arc::clone(&inner.clock),
            cfg: inner.cfg.clone(),
            key,
            relay_url,
            link: OnceLock::new(),
            ready,
            pong: Notify::new(),
            state: Mutex::new(SockState {
                streams: HashMap::new(),
                next_sid: 0,
                ended: false,
                retired: false,
                end_code: close_code::ABNORMAL,
                last_recv: inner.clock.now(),
                idle_gen: 0,
            }),
        })
    }

    async fn wait_ready(&self, cancel: &Cancel) -> Result<(), TunnelError> {
        let mut rx = self.ready.subscribe();
        tokio::select! {
            biased;
            _ = cancel.canceled() => Err(TunnelError::Canceled),
            r = rx.wait_for(Option::is_some) => match r {
                Ok(v) => v.clone().unwrap_or(Err(TunnelError::Unsupported)),
                Err(_) => Err(TunnelError::Unsupported),
            },
        }
    }

    fn forget_in_map(self: &Arc<Self>) {
        if let Some(t) = self.tunnels.upgrade() {
            let mut st = lock(&t.state);
            if st
                .socks
                .get(&self.key)
                .is_some_and(|s| Arc::ptr_eq(s, self))
            {
                st.socks.remove(&self.key);
            }
        }
    }

    fn set_ready(self: &Arc<Self>, r: Result<(), TunnelError>) {
        if r.is_err() {
            self.forget_in_map();
        }
        self.ready.send_replace(Some(r));
    }

    fn is_stale(&self, now: ClockReading, last_recv: ClockReading) -> bool {
        let stale_after = self.cfg.liveness.stale_after(self.cfg.stale_after);
        now.stale(last_recv, stale_after, self.cfg.sleep_gap)
    }

    fn retire(self: &Arc<Self>) {
        lock(&self.state).retired = true;
        if matches!(*self.ready.borrow(), Some(Ok(()))) {
            self.end_if_retired_and_empty();
        }
        // Still connecting: `connect` ends it once the socket is up (retired was marked first).
    }

    fn end_if_retired_and_empty(self: &Arc<Self>) {
        let end_now = {
            let st = lock(&self.state);
            st.retired && !st.ended && st.streams.is_empty()
        };
        if end_now {
            self.end(close_code::NORMAL);
        }
    }

    /// Fails every session with `code` and takes the tunnel out of the map; the socket's close runs behind it.
    fn end(self: &Arc<Self>, code: u16) {
        self.fail(code);
        if let Some(link) = self.link.get() {
            link.close(code);
        }
    }

    fn fail(self: &Arc<Self>, code: u16) {
        {
            let mut st = lock(&self.state);
            if !st.ended {
                st.end_code = code;
            }
            st.ended = true;
            st.idle_gen += 1;
            // Every session's end is published in the same step that marks the tunnel ended: a send that finds the
            // tunnel ended reads its session's code, and a close by this side cannot overtake it.
            let end_code = st.end_code;
            for (_, inbox) in std::mem::take(&mut st.streams) {
                inbox.end(TunnelError::Closed(end_code));
            }
        }
        self.forget_in_map();
    }

    fn on_event(self: &Arc<Self>, ev: LinkEvent) -> bool {
        if !matches!(ev, LinkEvent::End(_)) {
            lock(&self.state).last_recv = self.clock.now();
        }
        match ev {
            LinkEvent::Pong => {
                self.pong.notify_one();
                true
            }
            LinkEvent::Alive => true,
            LinkEvent::End(code) => {
                self.fail(code);
                false
            }
            LinkEvent::Binary(bytes) => {
                let frame = match MuxFrame::decode(&bytes) {
                    Ok(f) if f.frame_type == FRAME_DATA || f.frame_type == FRAME_CLOSE => f,
                    // The relay never sends OPEN or a reserved type to a client: a protocol error ends the tunnel.
                    _ => {
                        self.end(close_code::RELAY_PROTOCOL);
                        return false;
                    }
                };
                if frame.frame_type == FRAME_CLOSE {
                    // The session's end is published before its SID leaves the table: a send that finds the SID gone
                    // reads this code, never the tunnel's.
                    let ended = {
                        let mut st = lock(&self.state);
                        match st.streams.remove(&frame.sid) {
                            Some(inbox) => {
                                inbox.end(TunnelError::Closed(
                                    frame.close_code().unwrap_or(close_code::NORMAL),
                                ));
                                true
                            }
                            None => false,
                        }
                    };
                    if ended {
                        self.arm_idle_if_empty();
                    }
                    return true;
                }
                let overflow = {
                    let mut st = lock(&self.state);
                    match st.streams.get(&frame.sid) {
                        // A frame for a session this side already closed.
                        None => false,
                        Some(inbox) => {
                            if inbox.push(frame.payload) {
                                false
                            } else {
                                if let Some(inbox) = st.streams.remove(&frame.sid) {
                                    inbox.end(TunnelError::Closed(close_code::TIMEOUT));
                                }
                                true
                            }
                        }
                    }
                };
                if overflow {
                    if let Some(link) = self.link.get() {
                        link.send_frame(Message::Binary(
                            MuxFrame::close(frame.sid, close_code::TIMEOUT)
                                .encode()
                                .into(),
                        ));
                    }
                    self.arm_idle_if_empty();
                }
                true
            }
        }
    }

    /// Admits one session: a fresh SID and its OPEN frame. None when the tunnel ended, was retired, went stale or is
    /// full.
    async fn open_stream(self: &Arc<Self>) -> Option<TunnelStream> {
        let link = self.link.get()?;
        let (sid, rx) = {
            let mut st = lock(&self.state);
            let now = self.clock.now();
            if st.ended || st.retired || self.is_stale(now, st.last_recv) {
                st.retired = true;
                drop(st);
                self.end_if_retired_and_empty();
                return None;
            }
            if st.streams.len() >= MAX_TUNNEL_SESSIONS {
                return None;
            }
            loop {
                st.next_sid = st.next_sid.wrapping_add(1);
                if st.next_sid != 0 && !st.streams.contains_key(&st.next_sid) {
                    break;
                }
            }
            let sid = st.next_sid;
            let (tx, rx) = inbox();
            st.streams.insert(sid, tx);
            st.idle_gen += 1;
            (sid, rx)
        };
        let stream = TunnelStream {
            sock: Arc::clone(self),
            sid,
            rx,
            closed: false,
        };
        if !link.send_frame(Message::Binary(MuxFrame::open(sid).encode().into())) {
            return None;
        }
        if let Some(t) = self.tunnels.upgrade() {
            t.tunnel_sessions.fetch_add(1, Ordering::Relaxed);
        }
        Some(stream)
    }

    fn forget(self: &Arc<Self>, sid: u32) {
        lock(&self.state).streams.remove(&sid);
        self.arm_idle_if_empty();
    }

    /// Starts the idle close of a tunnel without sessions (a retired one ends at once).
    fn arm_idle_if_empty(self: &Arc<Self>) {
        let generation = {
            let mut st = lock(&self.state);
            if !st.streams.is_empty() || st.ended {
                return;
            }
            if st.retired {
                drop(st);
                self.end(close_code::NORMAL);
                return;
            }
            st.idle_gen += 1;
            st.idle_gen
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.end(close_code::NORMAL);
            return;
        };
        let me = Arc::clone(self);
        rt.spawn(async move {
            tokio::time::sleep(me.cfg.idle_close).await;
            let quiet = {
                let mut st = lock(&me.state);
                let quiet = st.idle_gen == generation && st.streams.is_empty() && !st.ended;
                if quiet {
                    st.retired = true;
                }
                quiet
            };
            if quiet {
                me.end(close_code::NORMAL);
            }
        });
    }
}

/// Dials `sock`'s socket. `verify` (a probe) also requires the relay to answer `ping` with `pong`.
async fn connect(sock: &Arc<TunnelSock>, verify: bool, timeout: Duration) -> Result<(), ProbeFail> {
    let deadline = tokio::time::Instant::now() + timeout;
    let ws =
        match tokio::time::timeout_at(deadline, upgrade(&sock.key, MAX_RELAY_MESSAGE + 64)).await {
            Ok(Ok(ws)) => ws,
            Ok(Err(UpgradeError::Status(s)))
                if (400..500).contains(&s) && !matches!(s, 401 | 403 | 429) =>
            {
                // 404 while the relay's switch is off.
                if let Some(t) = sock.tunnels.upgrade() {
                    mark_unsupported(&t, &sock.relay_url);
                }
                sock.set_ready(Err(TunnelError::Unsupported));
                return Err(ProbeFail::Refused);
            }
            // Unreachable, or a transient refusal: a socket per session would not do better, but it decides.
            Ok(Err(_)) | Err(_) => {
                sock.set_ready(Err(TunnelError::Unsupported));
                return Err(ProbeFail::Unreachable);
            }
        };
    if let Some(t) = sock.tunnels.upgrade() {
        t.tunnel_upgrades.fetch_add(1, Ordering::Relaxed);
    }
    lock(&sock.state).last_recv = sock.clock.now();
    let me = Arc::clone(sock);
    let link = Link::start(ws, &sock.cfg, move |ev| me.on_event(ev));
    let stop = link.stop.clone();
    let probe_link = link.clone();
    let _ = sock.link.set(link);
    if verify {
        // The first tunnel at a relay proves the relay speaks the contract's tunnel: ping is answered with pong.
        probe_link.ping();
        let pong = tokio::select! {
            _ = sock.pong.notified() => true,
            _ = stop.canceled() => false,
            _ = tokio::time::sleep_until(deadline) => {
                // Upgraded but no pong in time: not the contract's tunnel (or not usable).
                if let Some(t) = sock.tunnels.upgrade() {
                    mark_unsupported(&t, &sock.relay_url);
                }
                sock.end(close_code::NORMAL);
                sock.set_ready(Err(TunnelError::Unsupported));
                return Err(ProbeFail::Refused);
            }
        };
        if !pong {
            let code = lock(&sock.state).end_code;
            if code == close_code::OFFLINE {
                // A tunnel to an offline node closes 4404 at once: the contract's answer, and the session's.
                sock.set_ready(Err(TunnelError::Closed(code)));
                return Err(ProbeFail::Offline);
            }
            if let Some(t) = sock.tunnels.upgrade() {
                mark_unsupported(&t, &sock.relay_url);
            }
            sock.set_ready(Err(TunnelError::Unsupported));
            return Err(ProbeFail::Refused);
        }
    }
    sock.set_ready(Ok(()));
    // Retired while it connected (marked first): it ends here, or with its last session.
    sock.end_if_retired_and_empty();
    Ok(())
}

/// One client session on a tunnel. Dropping it closes the session (1000); the tunnel and its other sessions stay.
pub struct TunnelStream {
    sock: Arc<TunnelSock>,
    sid: u32,
    rx: InboxRx,
    closed: bool,
}

impl std::fmt::Debug for TunnelStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TunnelStream")
            .field("sid", &self.sid)
            .finish()
    }
}

impl TunnelStream {
    pub fn sid(&self) -> u32 {
        self.sid
    }

    fn live(&self) -> bool {
        let st = lock(&self.sock.state);
        !st.ended && st.streams.contains_key(&self.sid)
    }

    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        self.send_inner(payload, false, None).await
    }

    /// [Self::send] that returns once the frame was written to the tunnel's socket; `gate` as [RelayConn::send_flushed].
    pub async fn send_flushed(
        &self,
        payload: Vec<u8>,
        gate: Option<WriteGate>,
    ) -> Result<(), TunnelError> {
        self.send_inner(payload, true, gate).await
    }

    async fn send_inner(
        &self,
        payload: Vec<u8>,
        flushed: bool,
        gate: Option<WriteGate>,
    ) -> Result<(), TunnelError> {
        if payload.len() > MAX_SESSION_MESSAGE {
            return Err(TunnelError::MessageTooLarge);
        }
        if self.closed {
            return Err(TunnelError::Closed(close_code::NORMAL));
        }
        if !self.live() {
            return Err(self.ended_with());
        }
        let link = self
            .sock
            .link
            .get()
            .ok_or(TunnelError::Closed(close_code::ABNORMAL))?;
        let len = payload.len() + HEADER_LEN;
        let msg = Message::Binary(MuxFrame::data(self.sid, payload).encode().into());
        let sent = if flushed {
            link.send_data_flushed(msg, len, gate).await
        } else {
            link.send_data(msg, len).await
        };
        sent.map_err(|_| self.ended_with())
    }

    /// The session's own end (the node's or relay's CLOSE for this SID, a queue overflow) before the tunnel's.
    fn ended_with(&self) -> TunnelError {
        self.rx
            .terminal()
            .unwrap_or_else(|| TunnelError::Closed(lock(&self.sock.state).end_code))
    }

    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        self.rx.recv().await
    }

    pub fn set_queue_limit(&self, bytes: usize) {
        self.rx.set_limit(bytes);
    }

    /// Ends this session only (CLOSE on the tunnel, queued after any data already sent; never skipped, even when the
    /// caller's future is dropped).
    pub async fn close(mut self, code: u16) {
        self.close_now(code);
    }

    fn close_now(&mut self, code: u16) {
        drop(self.close_reported(code));
    }

    /// Ends this session and returns once its CLOSE frame was written to the tunnel's socket, or the tunnel ended, or
    /// `bound` passed (the frame still goes out after it).
    pub async fn close_flushed(mut self, code: u16, bound: Duration) {
        if let Some(written) = self.close_reported(code) {
            let _ = tokio::time::timeout(bound, written).await;
        }
    }

    fn close_reported(&mut self, code: u16) -> Option<tokio::sync::oneshot::Receiver<bool>> {
        if self.closed {
            return None;
        }
        self.closed = true;
        // A split receiver learns that this side closed the session.
        self.rx.finish(TunnelError::Closed(code));
        let written = if self.live()
            && let Some(link) = self.sock.link.get()
        {
            Some(link.send_frame_reported(Message::Binary(
                MuxFrame::close(self.sid, code).encode().into(),
            )))
        } else {
            None
        };
        self.sock.forget(self.sid);
        written
    }
}

impl Drop for TunnelStream {
    fn drop(&mut self) {
        self.close_now(close_code::NORMAL);
    }
}

/// A running [Link] for the tests of [crate::liveness], over any stream.
#[cfg(test)]
pub(crate) struct TestLink(Link);

#[cfg(test)]
impl TestLink {
    pub(crate) fn stats(&self) -> crate::liveness::LinkSnapshot {
        self.0.stats.snapshot()
    }

    pub(crate) async fn write(&self, data: Vec<u8>) {
        let len = data.len();
        self.0
            .send_data(Message::Binary(data.into()), len)
            .await
            .expect("the link runs");
    }
}

/// Starts `ws` and reports the code it ends with.
#[cfg(test)]
pub(crate) fn test_link<S>(
    ws: WebSocketStream<S>,
    cfg: &TunnelConfig,
) -> (TestLink, tokio::sync::oneshot::Receiver<u16>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut tx = Some(tx);
    let link = Link::start(ws, cfg, move |ev| {
        if let LinkEvent::End(code) = ev {
            let _ = tx.take().expect("one end").send(code);
        }
        true
    });
    (TestLink(link), rx)
}

#[cfg(test)]
mod stale_tests;
