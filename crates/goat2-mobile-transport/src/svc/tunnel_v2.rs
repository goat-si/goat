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
#[cfg(test)]
use crate::liveness::Liveness;
use crate::pen::wire::{
    CHANNEL_CONTROL, CHANNEL_PARAM, FRAME_CLOSE, FRAME_DATA, HEADER_LEN, MAX_RELAY_MESSAGE,
    MuxFrame, PRE_CONFIRM_RECV_QUEUE_BYTES, RelayAckTracker, close_code,
    effective_relay_close_code, relay_key, websocket_url,
};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

mod conn;
mod link;
mod sock;
mod stream;
mod types;

pub use conn::{ClientSocket, RelayConn, RelayIo, RelayQueueLimit, RelayRecv, relay_io};
pub use link::WriteGate;
use link::{InboxRx, Link, LinkEvent, Ws, inbox, upgrade};
use sock::{TunnelSock, connect, probe, tunnel_url};
pub use stream::TunnelStream;
pub use types::{
    MAX_SESSION_MESSAGE, MAX_TUNNEL_SESSIONS, ProbeOutcome, TunnelConfig, TunnelError, TunnelStats,
};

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

pub(super) struct TunnelsInner {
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
