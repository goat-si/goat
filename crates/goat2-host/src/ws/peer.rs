//! The peer router (R-D S13; owner and lane E, 2026-11-30): what another machine of this mesh reaches over the Pen 2
//! service stream `goat2`. A separate axum Router on the same host state, never mounted on the UI listener and fed
//! only Pen-delivered streams ([serve_peers]); the caller is the Pen node the delivery proved (pen/proof.rs), never a
//! token. In this slice a peer may only read this host's cards: `subscribe_cards` (its `includeRemote` is forced off,
//! so cards never travel two hops), `unsubscribe` and `pong`; every other frame is refused, nothing reaches the store
//! or an actor. Each stream gets the UI's queue cap and in-place overflow catch-up (the same [cards] task) and its
//! host frame cap (C5-28: a frame over it is refused on the same queue path, never cut), and the
//! Pen listener's caps (32 per node, 128 in total, proof before any byte is read) sit in front of it. Who may do what
//! is one function, [PeerAccess::peer_may], so per-device rules, cordon and revoke plug in there later; a member
//! that leaves the mesh loses its open streams at once.

use std::collections::{BTreeSet, HashMap};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};

use super::{AFTER_CARDS_SENT, Tx, WsHost, WsOptions, cards, error, send};

/// The mesh protocol this host speaks on a peer stream, newest first (mesh_hello's protocolVersion,
/// minProtocolVersion).
pub const MESH_PROTOCOL: u32 = 1;
pub const MESH_MIN_PROTOCOL: u32 = 1;

/// What this host can serve a peer (an open set; a peer reads a missing flag as not supported).
pub const MESH_CAPABILITIES: [&str; 1] = ["cards"];

/// This host's mesh_hello.
pub fn this_hello() -> goat2_contracts::MeshHello {
    goat2_contracts::MeshHello {
        protocol_version: MESH_PROTOCOL,
        min_protocol_version: MESH_MIN_PROTOCOL,
        capabilities: MESH_CAPABILITIES.iter().map(|c| (*c).to_owned()).collect(),
        host_version: crate::server::version(),
    }
}

/// Card subscriptions one peer stream may hold (a linking host needs one; lane E P2 on 190566ffbf).
pub const MAX_PEER_SUBSCRIPTIONS: usize = 4;

/// The peer router's one path; the UI listener has no such route (and the peer router has no `/ws`).
pub const PEER_CARDS_PATH: &str = "/mesh/cards";

/// A caller Pen proved: its node id and name (the host maps the node id to its device id, never replacing it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub node_id: String,
    pub name: String,
}

/// What a peer may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerCapability {
    ReadCards,
}

/// The one place that decides what a peer may do: today any other member of this mesh (same owner's devices,
/// pinned and proved by Pen) may read cards; this host never serves itself.
pub struct PeerAccess {
    self_id: String,
    members: watch::Sender<BTreeSet<String>>,
}

impl PeerAccess {
    pub fn new(self_id: impl Into<String>) -> Arc<Self> {
        Arc::new(PeerAccess {
            self_id: self_id.into(),
            members: watch::channel(BTreeSet::new()).0,
        })
    }

    /// The mesh's members now (from the Pen snapshot); open streams of a node that left close at once.
    pub fn set_members(&self, members: BTreeSet<String>) {
        self.members.send_if_modified(|m| {
            let changed = *m != members;
            *m = members;
            changed
        });
    }

    /// Nobody may read any more: every open stream closes (the service run that admitted them ended: this host left
    /// its mesh or joined another, or the host stops).
    pub fn close_all(&self) {
        self.set_members(BTreeSet::new());
    }

    pub fn peer_may(&self, node_id: &str, capability: PeerCapability) -> bool {
        match capability {
            PeerCapability::ReadCards => {
                node_id != self.self_id && self.members.borrow().contains(node_id)
            }
        }
    }
}

/// A delivered stream with the bytes the proof read past line 3 put back in front.
pub type PeerIo = Pin<Box<dyn PeerStream>>;

pub trait PeerStream: AsyncRead + AsyncWrite + Send {}
impl<T: AsyncRead + AsyncWrite + Send> PeerStream for T {}

struct Prefixed<S> {
    rest: Vec<u8>,
    at: usize,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.at < self.rest.len() {
            let n = (self.rest.len() - self.at).min(buf.remaining());
            let at = self.at;
            buf.put_slice(&self.rest[at..at + n]);
            self.at += n;
            return std::task::Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }
    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// A peer stream with the caller's first bytes (read with the proof) in front of it.
pub fn peer_io<S: AsyncRead + AsyncWrite + Send + Unpin + 'static>(
    rest: Vec<u8>,
    stream: S,
) -> PeerIo {
    Box::pin(Prefixed {
        rest,
        at: 0,
        inner: stream,
    })
}

/// A proved Pen delivery as a peer stream, or None (dropped: the connection closes) when this caller may not read
/// cards (this host itself, or not a member of the mesh now). The listener already proved it and holds its place.
pub fn accept_delivery(
    access: &PeerAccess,
    delivery: goat2_mesh::pen::Delivery,
) -> Option<(PeerIo, Peer)> {
    // a phone's or a pairing's delivery never reaches the peer router (it serves members only)
    let Some(caller) = delivery.identity.caller() else {
        tracing::info!("peer stream refused: not a member delivery");
        return None;
    };
    if !access.peer_may(&caller.node_id, PeerCapability::ReadCards) {
        tracing::info!(node = %caller.node_id, "peer stream refused: not a member of this mesh, or this host");
        return None;
    }
    let peer = Peer {
        node_id: caller.node_id.clone(),
        name: caller.name.clone(),
    };
    tracing::info!(node = %peer.node_id, "peer stream accepted");
    Some((peer_io(delivery.rest, delivery.stream), peer))
}

/// Peer streams as an axum listener: each accepted stream comes with the peer Pen proved.
struct PeerListener {
    rx: mpsc::Receiver<(PeerIo, Peer)>,
}

#[derive(Debug, Clone)]
struct PeerAddr(Arc<Peer>);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PeerListener>>
    for PeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PeerListener>) -> Self {
        stream.remote_addr().clone()
    }
}

impl axum::serve::Listener for PeerListener {
    type Io = PeerIo;
    type Addr = PeerAddr;

    async fn accept(&mut self) -> (PeerIo, PeerAddr) {
        match self.rx.recv().await {
            Some((io, peer)) => (io, PeerAddr(Arc::new(peer))),
            // no more streams: this listener stops accepting (its server runs until dropped)
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<PeerAddr> {
        Ok(PeerAddr(Arc::new(Peer {
            node_id: String::new(),
            name: String::new(),
        })))
    }
}

#[derive(Clone)]
struct PeerApp {
    host: Arc<dyn WsHost>,
    access: Arc<PeerAccess>,
    options: WsOptions,
}

/// The peer router (only ever served by [serve_peers]).
pub fn peer_router(host: Arc<dyn WsHost>, access: Arc<PeerAccess>, options: WsOptions) -> Router {
    Router::new()
        .route(PEER_CARDS_PATH, axum::routing::get(upgrade))
        .with_state(PeerApp {
            host,
            access,
            options,
        })
}

/// Serves peer streams (Pen deliveries that passed [accept_delivery]) with [peer_router] until dropped.
pub async fn serve_peers(streams: mpsc::Receiver<(PeerIo, Peer)>, router: Router) {
    let listener = PeerListener { rx: streams };
    let _ = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PeerAddr>(),
    )
    .await;
}

async fn upgrade(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadCards)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| peer_connection(socket, app, peer))
}

async fn peer_connection(socket: WebSocket, app: PeerApp, peer: Arc<Peer>) {
    let (mut sink, mut stream) = socket.split();
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<super::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    // the first frame, exactly once: this host's mesh_hello (contract HostFrame::MeshHello); a host that does not
    // know its own machine yet serves no peer
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(node = %peer.node_id, "peer stream closed: this host's machine id is not known yet");
        let _ = sink.close().await;
        return;
    };
    send(
        &tx,
        HostFrame::MeshHello {
            hello: this_hello(),
            machine,
        },
    );
    let mut subs: HashMap<String, super::Sub> = HashMap::new();
    let mut members = app.access.members.subscribe();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeCards { sub_id, .. })
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS =>
                        {
                            error(&tx, Some(sub_id), None, "bad_frame", "too many card subscriptions on this stream");
                        }
                        Ok(ClientFrame::SubscribeCards { sub_id, after, .. }) => {
                            tracing::info!(node = %peer.node_id, sub = %sub_id, "peer subscribed to cards");
                            // The old subscription's task stops and its queued frames are skipped.
                            subs.remove(&sub_id);
                            let (host, sub_tx, id) = (app.host.clone(), tx.for_subscription(), sub_id.clone());
                            let live = sub_tx.live.clone();
                            // includeRemote is forced off: a peer gets this host's own cards only
                            let handle = tokio::spawn(async move { cards(host, sub_tx, id, after, None).await });
                            subs.insert(sub_id, super::Sub::new(handle, None, live));
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => {
                            if subs.remove(&sub_id).is_some() {
                                tracing::info!(node = %peer.node_id, sub = %sub_id, "peer unsubscribed");
                            }
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                // the UI's backfill signal; a peer's cards do not start host work
                if out.is(AFTER_CARDS_SENT) {
                    continue;
                }
                let len = out.len();
                // An ended subscription's frame is not written.
                if out.retired() {
                    tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                    tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                let sent = sink.send(Message::Text(out.into_text().into())).await;
                tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                if sent.is_err() {
                    break;
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::ReadCards) {
                    tracing::info!(node = %peer.node_id, "peer left the mesh: its stream is closed");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                send(&tx, HostFrame::Ping { at: crate::util::now_rfc3339() });
            }
        }
    }
    // Every subscription's task stops with the stream.
    drop(subs);
    let _ = sink.close().await;
}
