//! Remote machines' card links on this host (R-D slice S10; PRD perf.md #14 invariants 2-3).
//!
//! [RemoteLinks] holds the [RemoteCards] hub that `subscribe_cards` with `includeRemote` reads, the shared dial
//! gate (at most 4 remote setups at once) and one [run_link] task per remote machine. [WsCardSource] is the link's
//! transport: a WebSocket to the remote goat2-host's `/ws`, plain `ws://` only (no TLS stack), the same 8 MiB
//! frame and message caps the server applies, subscribing to the remote's own cards (no `includeRemote`: cards
//! never travel two hops). Remote addresses come only from the mesh (later slices: the fleet over Pen) or, in a
//! debug build, from the test-only `GOAT2_MESH_REMOTES` file ([test_remotes_from_env]); never from a UI frame.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{CardCursor, ClientFrame, Epoch, HostFrame, MachineRef};
use goat2_mesh::connect::{DialGate, DialRank};
use goat2_mesh::link::{
    CardConn, CardSource, LinkError, LinkStats, SourceFrame, run_link_with_wake,
};
use goat2_mesh::remote::{AttachError, RemoteCards};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest};

/// Cards held per remote machine (the most recently active; the client learns of the rest through
/// `remotesTruncated`).
pub const REMOTE_CARDS_CAP: usize = 5_000;

/// The subscription id this host uses on a remote host's socket.
const SUB_ID: &str = "mesh-cards";

/// The test-only remotes file (debug builds only): a JSON array of `{nodeId, name, url, token}`.
pub const TEST_REMOTES_ENV: &str = "GOAT2_MESH_REMOTES";

/// Every remote machine's card link.
pub struct RemoteLinks {
    hub: Arc<RemoteCards>,
    gate: DialGate,
    links: Mutex<BTreeMap<String, Link>>,
}

struct Link {
    machine: MachineRef,
    task: JoinHandle<()>,
    stats: Arc<Mutex<LinkStats>>,
    wake: Arc<tokio::sync::Notify>,
}

impl RemoteLinks {
    pub fn new() -> Arc<Self> {
        Arc::new(RemoteLinks {
            hub: RemoteCards::new(NonZeroUsize::new(REMOTE_CARDS_CAP).expect("non-zero cap")),
            gate: DialGate::default(),
            links: Mutex::new(BTreeMap::new()),
        })
    }

    pub fn hub(&self) -> Arc<RemoteCards> {
        self.hub.clone()
    }

    pub fn gate(&self) -> &DialGate {
        &self.gate
    }

    /// Start the machine's link (dials through the gate, jittered).
    /// Holds the links map lock across `hub.attach` and map insertion so `has_link`, `add`, and
    /// `remove` are atomic with respect to `RemoteCards`.
    pub fn add<S: CardSource>(
        &self,
        machine: MachineRef,
        source: S,
        rank: DialRank,
    ) -> Result<(), AttachError> {
        let mut links = self.lock();
        if links.contains_key(&machine.node_id) {
            return Err(AttachError::Attached);
        }
        let feed = self.hub.attach(machine.clone())?;
        let stats = Arc::new(Mutex::new(LinkStats::default()));
        let wake = Arc::new(tokio::sync::Notify::new());
        let task = tokio::spawn(run_link_with_wake(
            feed,
            source,
            self.gate.clone(),
            rank,
            stats.clone(),
            wake.clone(),
        ));
        links.insert(
            machine.node_id.clone(),
            Link {
                machine,
                task,
                stats,
                wake,
            },
        );
        Ok(())
    }

    /// Stop the machine's link and detach its feed synchronously so an immediate reattach never
    /// races the aborted task's drop; every includeRemote subscription gets that machine's one
    /// scoped reset. False when no such machine.
    pub fn remove(&self, node_id: &str) -> bool {
        let mut links = self.lock();
        let link = links.remove(node_id);
        let removed = link.map(|l| l.task.abort()).is_some();
        if removed {
            self.hub.detach(node_id);
        }
        removed
    }

    /// Wake a backing-off link to dial immediately without tearing down its feed or card cursor.
    pub fn nudge(&self, node_id: &str) -> bool {
        let guard = self.lock();
        if let Some(link) = guard.get(node_id) {
            link.wake.notify_one();
            true
        } else {
            false
        }
    }

    /// Whether a link task is currently registered for this remote machine device id.
    pub fn has_link(&self, node_id: &str) -> bool {
        self.lock().contains_key(node_id)
    }

    /// Whether this remote machine's card link is currently connected.
    pub fn is_connected(&self, node_id: &str) -> bool {
        self.lock()
            .get(node_id)
            .is_some_and(|l| l.stats.lock().unwrap_or_else(|p| p.into_inner()).connected)
    }

    /// Each link's machine and stats, sorted by node id.
    pub fn stats(&self) -> Vec<(MachineRef, LinkStats)> {
        self.lock()
            .values()
            .map(|l| {
                (
                    l.machine.clone(),
                    l.stats.lock().unwrap_or_else(|p| p.into_inner()).view(),
                )
            })
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Link>> {
        self.links.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl RemoteLinks {
    /// Stop every link (host shutdown); each machine leaves with its link (lane E P3 on e48d507bd3).
    pub fn stop_all(&self) {
        let mut links = self.lock();
        for (node_id, link) in std::mem::take(&mut *links) {
            link.task.abort();
            self.hub.detach(&node_id);
        }
    }
}

impl Drop for RemoteLinks {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// A remote goat2-host's card stream over a WebSocket. Test remotes only (GOAT2_MESH_REMOTES): it subscribes on the
/// remote's UI socket, which sends no mesh_hello; a peer router stream (Pen, [crate::pen_links::PenCardSource]) must
/// go through [read_hello] before [start_cards], or its first frame would read as a second hello (cc-03 on S15).
pub struct WsCardSource {
    url: String,
    token: String,
}

/// Why a remote address was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    #[error("a remote address must be a ws:// URL with a host")]
    NotWs,
}

impl WsCardSource {
    /// Only `ws://host[:port]/path` (no TLS stack on this side; Pen carries real remotes).
    pub fn new(url: &str, token: &str) -> Result<Self, AddressError> {
        let parsed = url
            .parse::<tungstenite::http::Uri>()
            .map_err(|_| AddressError::NotWs)?;
        if parsed.scheme_str() != Some("ws") || parsed.host().is_none_or(str::is_empty) {
            return Err(AddressError::NotWs);
        }
        Ok(WsCardSource {
            url: url.to_owned(),
            token: token.to_owned(),
        })
    }
}

pub fn ws_config() -> tungstenite::protocol::WebSocketConfig {
    tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES))
        .max_frame_size(Some(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES))
}

/// One open card stream: frames are read here; answers to the remote's pings go out through the writer task.
pub struct WsConn<S = tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    read: futures_util::stream::SplitStream<tokio_tungstenite::WebSocketStream<S>>,
    out: mpsc::UnboundedSender<String>,
    writer: JoinHandle<()>,
    /// Frame types this build cannot decode that were already logged (each once).
    unknown: std::collections::HashSet<String>,
}

/// The frame types a card link reads; any other type is skipped (a newer peer's additive frame).
const PEER_FRAMES_READ: [&str; 7] = [
    "card_changed",
    "card_removed",
    "cards_reset",
    "cards_caught_up",
    "ping",
    "error",
    "mesh_hello",
];

/// A peer's mesh_hello as the linking host checked it.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerHello {
    pub hello: goat2_contracts::MeshHello,
    pub machine: MachineRef,
}

/// What a peer stream's first frame must be: a mesh_hello whose protocol range overlaps this host's and, when known,
/// whose machine is the expected device id (the binding table decides that before the link is attached).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HelloCheck {
    pub expect_device: Option<String>,
}

/// Why a peer's hello refused the link.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HelloError {
    #[error("no mesh_hello within the wait")]
    Missing,
    #[error("the first frame was not mesh_hello")]
    NotFirst,
    #[error("no protocol version in common")]
    Version,
    #[error("the peer named another machine than the one bound to its Pen node")]
    Identity,
}

/// Reads and checks a peer stream's first frame (contract HostFrame::MeshHello): within MESH_HELLO_WAIT_SECS, a
/// mesh_hello, protocol ranges overlapping, the expected machine when one is known.
pub async fn read_hello<S>(
    socket: &mut tokio_tungstenite::WebSocketStream<S>,
    check: &HelloCheck,
) -> Result<PeerHello, HelloError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    // one deadline for the whole wait: a peer that only pings never holds it open (lane E P2 on 57cd487b04)
    let until = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let first = loop {
        match tokio::time::timeout_at(until, socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => break text,
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            Ok(_) | Err(_) => return Err(HelloError::Missing),
        }
    };
    let Ok(HostFrame::MeshHello { hello, machine }) = serde_json::from_str::<HostFrame>(&first)
    else {
        return Err(HelloError::NotFirst);
    };
    let ours = crate::ws::peer::MESH_MIN_PROTOCOL..=crate::ws::peer::MESH_PROTOCOL;
    let theirs = hello.min_protocol_version..=hello.protocol_version;
    if ours.start() > theirs.end() || theirs.start() > ours.end() {
        return Err(HelloError::Version);
    }
    if check
        .expect_device
        .as_ref()
        .is_some_and(|device| *device != machine.node_id)
    {
        return Err(HelloError::Identity);
    }
    Ok(PeerHello { hello, machine })
}

/// Subscribes to the remote's own cards on an open socket and starts the writer (pong answers go through it).
pub async fn start_cards<S>(
    socket: tokio_tungstenite::WebSocketStream<S>,
    after: Option<(Epoch, u64)>,
) -> Result<WsConn<S>, LinkError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, read) = socket.split();
    let subscribe = ClientFrame::SubscribeCards {
        include_remote: None,
        sub_id: SUB_ID.to_owned(),
        after: after.map(|(epoch, seq)| CardCursor::local(epoch, seq)),
    };
    let text = serde_json::to_string(&subscribe).map_err(|_| LinkError::Refused)?;
    sink.send(Message::Text(text.into()))
        .await
        .map_err(|_| LinkError::Unreachable)?;
    let (out, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if sink.send(Message::Text(text.into())).await.is_err() {
                return;
            }
        }
        let _ = sink.close().await;
    });
    Ok(WsConn {
        read,
        out,
        writer,
        unknown: std::collections::HashSet::new(),
    })
}

impl<S> Drop for WsConn<S> {
    fn drop(&mut self) {
        self.writer.abort();
    }
}

impl CardSource for WsCardSource {
    type Conn = WsConn;

    async fn open(&mut self, after: Option<(Epoch, u64)>) -> Result<WsConn, LinkError> {
        let mut request = self
            .url
            .as_str()
            .into_client_request()
            .map_err(|_| LinkError::Unreachable)?;
        let auth = format!("Bearer {}", self.token)
            .parse()
            .map_err(|_| LinkError::Refused)?;
        request
            .headers_mut()
            .insert(tungstenite::http::header::AUTHORIZATION, auth);
        let (socket, _) =
            tokio_tungstenite::connect_async_with_config(request, Some(ws_config()), false)
                .await
                .map_err(|e| match e {
                    tungstenite::Error::Http(_) => LinkError::Refused,
                    _ => LinkError::Unreachable,
                })?;
        start_cards(socket, after).await
    }
}

impl<S> CardConn for WsConn<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    /// Cancel safe: it only awaits the stream's next message, and the pong is queued without waiting. Each frame is
    /// read as JSON first: a type this build cannot decode (from a newer peer) is skipped and logged once per type,
    /// so the next additive frame does not tear the link down (contract HostFrame::MeshHello doc); a second
    /// mesh_hello ends the link.
    async fn next(&mut self) -> Option<SourceFrame> {
        loop {
            let text = match self.read.next().await? {
                Ok(Message::Text(text)) => text,
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => continue,
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let kind = value
                .get("type")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_owned();
            let frame = match serde_json::from_value::<HostFrame>(value) {
                Ok(frame) => frame,
                // a frame this link reads that fails to decode is a protocol error: end the link, so the reconnect's
                // catch-up restores the cards (lane E P2 on 57cd487b04); only types it does not read are skipped
                Err(_) if PEER_FRAMES_READ.contains(&kind.as_str()) => {
                    tracing::warn!(frame = %kind, "a peer frame failed to decode: closing the link");
                    return None;
                }
                Err(_) => {
                    if self.unknown.len() < 64 && self.unknown.insert(kind.clone()) {
                        tracing::info!(frame = %kind.chars().take(64).collect::<String>(), "skipped a peer frame this build cannot read");
                    }
                    continue;
                }
            };
            if matches!(frame, HostFrame::MeshHello { .. }) {
                tracing::warn!("a second mesh_hello on a peer link: closing it");
                return None;
            }
            if let Some(frame) = card_frame(frame, &self.out)? {
                return Some(frame);
            }
        }
    }
}

/// The remote's card frames for this host's subscription. Outer None: the stream must end (the remote refused the
/// subscription); inner None: not a card frame for us (pings are answered here).
fn card_frame(
    frame: HostFrame,
    out: &mpsc::UnboundedSender<String>,
) -> Option<Option<SourceFrame>> {
    Some(match frame {
        HostFrame::CardChanged { sub_id, card } if sub_id == SUB_ID && card.machine.is_none() => {
            Some(SourceFrame::Changed(card))
        }
        HostFrame::CardRemoved {
            machine: None,
            sub_id,
            thread_id,
            card_seq,
        } if sub_id == SUB_ID => Some(SourceFrame::Removed {
            thread_id,
            card_seq,
        }),
        HostFrame::CardsReset {
            machine: None,
            sub_id,
            epoch,
            ..
        } if sub_id == SUB_ID => Some(SourceFrame::Reset(epoch)),
        HostFrame::CardsCaughtUp { sub_id, cursor, .. } if sub_id == SUB_ID => {
            Some(SourceFrame::CaughtUp {
                epoch: cursor.epoch,
                card_seq: cursor.card_seq,
            })
        }
        HostFrame::Ping { .. } => {
            let pong = serde_json::to_string(&ClientFrame::Pong {
                at: crate::util::now_rfc3339(),
            })
            .ok()?;
            let _ = out.send(pong);
            None
        }
        HostFrame::Error {
            sub_id: Some(sub_id),
            ..
        } if sub_id == SUB_ID => return None,
        _ => None,
    })
}

/// One remote from the test-only remotes file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TestRemote {
    pub node_id: String,
    pub name: String,
    pub url: String,
    pub token: String,
}

/// The remotes of `GOAT2_MESH_REMOTES` (a JSON file path). Honoured only by a debug build (a packaged host is a
/// release build and ignores it, saying so in the log), so it can never point a real host at arbitrary URLs
/// (owner, 2026-11-30). Every use is logged. At most 256 remotes, each a valid MachineRef and a ws:// URL.
pub fn test_remotes_from_env() -> Result<Vec<(MachineRef, WsCardSource)>, String> {
    let Some(path) = std::env::var_os(TEST_REMOTES_ENV) else {
        return Ok(Vec::new());
    };
    if !cfg!(debug_assertions) {
        tracing::warn!(
            "{TEST_REMOTES_ENV} is set and ignored: only a debug build reads test remotes"
        );
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{TEST_REMOTES_ENV}: {e}"))?;
    let remotes = parse_test_remotes(&text)?;
    tracing::warn!(
        count = remotes.len(),
        "{TEST_REMOTES_ENV} in use (debug build): linking test remotes"
    );
    Ok(remotes)
}

fn parse_test_remotes(text: &str) -> Result<Vec<(MachineRef, WsCardSource)>, String> {
    let list: Vec<TestRemote> = serde_json::from_str(text)
        .map_err(|_| format!("{TEST_REMOTES_ENV}: not a list of remotes"))?;
    if list.len() > goat2_mesh::remote::MAX_REMOTE_MACHINES {
        return Err(format!("{TEST_REMOTES_ENV}: at most 256 remotes"));
    }
    list.into_iter()
        .enumerate()
        .map(|(i, r)| {
            let machine: MachineRef =
                serde_json::from_value(serde_json::json!({"nodeId": r.node_id, "name": r.name}))
                    .map_err(|_| {
                        format!("{TEST_REMOTES_ENV}: remote {i} has an invalid nodeId or name")
                    })?;
            let source = WsCardSource::new(&r.url, &r.token)
                .map_err(|e| format!("{TEST_REMOTES_ENV}: remote {i}: {e}"))?;
            Ok((machine, source))
        })
        .collect()
}

/// The mesh test switch: a debug build with `GOAT2_MESH_TEST=1` serves `/debug/mesh`, `/debug/overflow` and
/// `/debug/mesh/remove` (behind the UI token). A release build never does (the routes do not exist: 404), and a Dev
/// app does not set it (lane E condition 6).
pub const TEST_SWITCH_ENV: &str = "GOAT2_MESH_TEST";

pub fn test_switch() -> bool {
    let set = std::env::var(TEST_SWITCH_ENV).is_ok_and(|v| v == "1");
    if set && !cfg!(debug_assertions) {
        tracing::warn!(
            "{TEST_SWITCH_ENV} is set and ignored: only a debug build serves the mesh debug routes"
        );
        return false;
    }
    if set {
        tracing::warn!(
            "{TEST_SWITCH_ENV}=1 (debug build): serving /debug/mesh, /debug/overflow, /debug/mesh/remove"
        );
    }
    set
}

#[derive(Clone)]
struct DebugState {
    links: Arc<RemoteLinks>,
    token: String,
    overflow: Arc<crate::ws::OverflowTrigger>,
}

/// The mesh debug routes (only merged when [test_switch] is on).
pub fn debug_router(
    links: Arc<RemoteLinks>,
    token: String,
    overflow: Arc<crate::ws::OverflowTrigger>,
) -> axum::Router {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/debug/mesh", get(debug_mesh))
        .route("/debug/overflow", post(debug_overflow))
        .route("/debug/mesh/remove", post(debug_remove))
        .with_state(DebugState {
            links,
            token,
            overflow,
        })
}

fn authorized(state: &DebugState, headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .is_some_and(|s| crate::util::token_eq(s, &state.token))
}

/// Per link: machine, projection counters, dial history (Unix ms) and the cursor each dial sent; and the gate's
/// most dial slots ever held at once.
async fn debug_mesh(
    axum::extract::State(state): axum::extract::State<DebugState>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !authorized(&state, &headers) {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    let counters: BTreeMap<String, goat2_mesh::remote::MachineCounters> = state
        .links
        .hub()
        .counters()
        .into_iter()
        .map(|c| (c.node_id.clone(), c))
        .collect();
    let machines: Vec<serde_json::Value> = state
        .links
        .stats()
        .into_iter()
        .map(|(machine, stats)| {
            let c = counters.get(&machine.node_id);
            serde_json::json!({
                "nodeId": machine.node_id,
                "name": machine.name,
                "held": c.map(|c| c.held),
                "omitted": c.map(|c| c.omitted),
                "replays": c.map(|c| c.replays),
                "seq": c.map(|c| c.seq),
                "synced": c.map(|c| c.synced),
                "reachable": c.map(|c| c.reachable),
                "dials": stats.dials,
                "connected": stats.connected,
                "history": stats.history.iter().map(|d| serde_json::json!({
                    "startedMs": d.started_ms,
                    "startedSeq": d.started_seq,
                    "endedSeq": d.ended_seq,
                    "releasedSeq": d.released_seq,
                    "connectedMs": d.connected_ms,
                    "failedMs": d.failed_ms,
                    "cursor": d.cursor.as_ref().map(|(epoch, seq)| serde_json::json!({"epoch": epoch, "cardSeq": seq})),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    axum::Json(serde_json::json!({
        "maxDialsInFlight": state.links.gate().max_in_flight(),
        "dialsInFlight": state.links.gate().in_flight(),
        "machines": machines,
    }))
    .into_response()
}

async fn debug_overflow(
    axum::extract::State(state): axum::extract::State<DebugState>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !authorized(&state, &headers) {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    let marked = state.overflow.trigger();
    axum::Json(serde_json::json!({ "cardSubscriptions": marked })).into_response()
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoveBody {
    node_id: String,
}

/// Drop one remote at run time: its link stops and every includeRemote subscription gets that machine's one scoped
/// reset (lane D's remote-leave phase).
async fn debug_remove(
    axum::extract::State(state): axum::extract::State<DebugState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !authorized(&state, &headers) {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(body) = serde_json::from_slice::<RemoveBody>(&body) else {
        return axum::http::StatusCode::BAD_REQUEST.into_response();
    };
    if state.links.remove(&body.node_id) {
        axum::Json(serde_json::json!({ "removed": body.node_id })).into_response()
    } else {
        axum::http::StatusCode::NOT_FOUND.into_response()
    }
}

#[cfg(test)]
#[path = "remote_links_tests.rs"]
mod tests;
