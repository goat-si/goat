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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{CardCursor, ClientFrame, Epoch, HostFrame, MachineRef};
use goat2_host_peer::cards_zstd;
use goat2_mesh::connect::{DialGate, DialRank};
use goat2_mesh::link::{
    CardConn, CardSource, LinkError, LinkStats, RetryWake, SourceFrame, run_link_with_retry,
};
use goat2_mesh::remote::{AttachError, MAX_REMOTE_MACHINES, RemoteCards};
use goat2_thread_store::remote_card_cache::RemoteCardCache;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest};

// The peer hello check and the peer stream config live in goat2-host-peer (PART_HOT Wave 2 W2-boot).
pub use goat2_host_peer::hello::{HelloCheck, HelloError, PeerHello, read_hello, ws_config};

/// Cards held per remote machine (the most recently active; the client learns of the rest through
/// `remotesTruncated`).
pub const REMOTE_CARDS_CAP: usize = 1_500;

/// The remote card cache in a host's data dir (FLEET-WIRE-2 Plane ②).
pub const REMOTE_CARDS_FILE: &str = "remote_cards.sqlite";

/// The subscription id this host uses on a remote host's socket.
const SUB_ID: &str = "mesh-cards";

/// The test-only remotes file (debug builds only): a JSON array of `{nodeId, name, url, token}`.
pub const TEST_REMOTES_ENV: &str = "GOAT2_MESH_REMOTES";

/// Every remote machine's card link.
pub struct RemoteLinks {
    hub: Arc<RemoteCards>,
    gate: DialGate,
    links: Mutex<BTreeMap<String, Link>>,
    writer: Option<Arc<crate::remote_card_mirror::Writer>>,
}

struct Link {
    machine: MachineRef,
    task: JoinHandle<()>,
    stats: Arc<Mutex<LinkStats>>,
    wake: Arc<tokio::sync::Notify>,
    retry: RetryWake,
}

impl RemoteLinks {
    pub fn new() -> Arc<Self> {
        Arc::new(RemoteLinks {
            hub: RemoteCards::new(NonZeroUsize::new(REMOTE_CARDS_CAP).expect("non-zero cap")),
            gate: DialGate::default(),
            links: Mutex::new(BTreeMap::new()),
            writer: None,
        })
    }

    /// Keep the host available if the persistent mirror cannot be opened.
    pub fn with_cache_or_default(path: &std::path::Path) -> Arc<Self> {
        match Self::with_cache(path) {
            Ok(links) => links,
            Err(error) => {
                tracing::warn!(%error, "remote card cache unavailable; remote cards will not persist");
                Self::new()
            }
        }
    }

    /// [Self::with_cache_or_default] on this host's [REMOTE_CARDS_FILE] in `data_dir`.
    pub fn with_data_dir(data_dir: &std::path::Path) -> Arc<Self> {
        Self::with_cache_or_default(&data_dir.join(REMOTE_CARDS_FILE))
    }

    /// Open the persistent mirror and hydrate before any link can start.
    pub fn with_cache(
        path: &std::path::Path,
    ) -> Result<Arc<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let cache = RemoteCardCache::open(path)?;
        let mut machines = cache.list_machines()?;
        machines.sort_by_key(|m| {
            m.cursor
                .detached_at_ms
                .unwrap_or(m.cursor.last_synced_at_ms)
        });
        let mut restored = Vec::new();
        // Load the most recently detached machines first, bounding cold-start memory by the hub cap.
        for machine in machines.into_iter().rev() {
            let cursor = &machine.cursor;
            if cursor.remote_epoch.is_empty()
                || cursor.generation.as_deref().is_none_or(str::is_empty)
            {
                tracing::warn!(
                    node_id = machine.node_id,
                    "remote card cache has no usable source generation; skipping hydration"
                );
                continue;
            }
            if restored.len() == MAX_REMOTE_MACHINES {
                continue;
            }
            match cache.load_machine_cards(&machine.node_id) {
                Ok(cards) if cards.iter().all(|card| card.card_seq <= cursor.remote_seq) => {
                    restored.push((machine, cards))
                }
                Ok(_) => tracing::warn!(
                    node_id = machine.node_id,
                    "remote card cache contains a card ahead of its cursor; skipping hydration"
                ),
                Err(error) => {
                    tracing::warn!(node_id = machine.node_id, %error, "could not load cached remote cards")
                }
            }
        }
        restored.reverse();
        let writer = crate::remote_card_mirror::Writer::start(cache)?;
        let hub = RemoteCards::with_mirror(
            NonZeroUsize::new(REMOTE_CARDS_CAP).expect("non-zero cap"),
            MAX_REMOTE_MACHINES,
            Some(writer.clone()),
        );
        for (saved, cards) in restored {
            let machine = MachineRef {
                node_id: saved.node_id.clone(),
                name: saved.name.unwrap_or(saved.node_id),
            };
            if let Err(error) = hub.hydrate_detached_with_omitted(
                machine,
                Epoch::new(saved.cursor.remote_epoch),
                saved.cursor.remote_seq,
                cards,
                saved.cursor.omitted_count,
            ) {
                tracing::warn!(%error, "could not hydrate remote card cache");
            }
        }
        Ok(Arc::new(RemoteLinks {
            hub,
            gate: DialGate::default(),
            links: Mutex::new(BTreeMap::new()),
            writer: Some(writer),
        }))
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
        let retry = RetryWake::default();
        let task = tokio::spawn(run_link_with_retry(
            feed,
            source,
            self.gate.clone(),
            rank,
            stats.clone(),
            wake.clone(),
            retry.clone(),
        ));
        links.insert(
            machine.node_id.clone(),
            Link {
                machine,
                task,
                stats,
                wake,
                retry,
            },
        );
        Ok(())
    }

    /// Left: stop the machine's link and forget its cards synchronously (so an immediate reattach never races the
    /// aborted task's drop); every includeRemote subscription gets that machine's one scoped reset. Only for a
    /// machine that is no longer a member (forget, unpair, disabled, removed from Pen, identity rotated); a link this
    /// host's resource policy closes uses [Self::detach]. A detached machine (no link, cards kept) is forgotten too.
    /// False when this host neither linked nor held the machine.
    pub fn remove(&self, node_id: &str) -> bool {
        self.remove_inner(node_id, true)
    }

    pub(crate) fn remove_preserving_cache(&self, node_id: &str) -> bool {
        self.remove_inner(node_id, false)
    }

    fn remove_inner(&self, node_id: &str, purge: bool) -> bool {
        let mut links = self.lock();
        // the hub first: the aborted task's feed must not own the machine when it drops (review r1 P1 1)
        let forgotten = self.hub.forget(node_id);
        if purge {
            self.hub.purge_mirror(node_id);
        }
        let link = links.remove(node_id);
        let removed = link.map(|l| l.task.abort()).is_some();
        removed || forgotten
    }

    /// Detached: stop the machine's link (its live card stream and retries) and keep its cards, generation and saved
    /// remote cursor in the hub, so a later [Self::add] resumes from that cursor with no reset and no card lost.
    /// For the active-link cap's LRU eviction, a working machine's grace running out, a summary demotion and idle
    /// eviction. False when no such link.
    pub fn detach(&self, node_id: &str) -> bool {
        let mut links = self.lock();
        let Some(link) = links.remove(node_id) else {
            return false;
        };
        // Ownership goes first, under the links lock: a feed dropped by the aborting task on another worker then owns
        // nothing and cannot purge the machine (review r1 P1 1).
        self.hub.detach(node_id);
        link.task.abort();
        true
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

    /// Wake only an active retry wait; never retain a wake for a future wait.
    pub fn request_retry(&self, node_id: &str) -> bool {
        self.lock()
            .get(node_id)
            .is_some_and(|link| link.retry.request())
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
    /// Stop every link (host shutdown); every machine leaves, detached ones included (lane E P3 on e48d507bd3; review
    /// r1 P2).
    pub fn stop_all(&self) {
        let mut links = self.lock();
        self.hub.forget_all();
        for (_, link) in std::mem::take(&mut *links) {
            link.task.abort();
        }
        drop(links);
        if let Some(writer) = &self.writer {
            writer.flush();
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

/// One open card stream: frames are read here; answers to the remote's pings go out through the writer task.
pub struct WsConn<S = tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    read: futures_util::stream::SplitStream<tokio_tungstenite::WebSocketStream<S>>,
    out: mpsc::UnboundedSender<String>,
    writer: JoinHandle<()>,
    /// Frame types this build cannot decode that were already logged (each once).
    unknown: std::collections::HashSet<String>,
    /// The stream ends when nothing at all arrives before this (PEER_SILENCE_TIMEOUT after the last message). Kept
    /// across calls, so a [CardConn::next] that a batch window cancels does not restart the wait.
    silent_at: tokio::time::Instant,
    ask: CardsAsk,
}

/// A peer stream (cards or mux) that receives nothing at all for this long is dead and ends (PERF-P1-08): the serving
/// host pings every [goat2_contracts::limits::PING_INTERVAL_SECS] on every peer stream (since the first peer router)
/// and itself drops a caller silent for three intervals; this is the same rule from the caller's side, and the TS
/// client's `HOST_SILENCE_TIMEOUT_MS`. Pen's own keepalives only cover Pen's sockets, so without it a remote host that
/// stopped serving behind live Pen daemons, or a half-open stream, held the link open until the process restarted.
pub const PEER_SILENCE_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(3 * goat2_contracts::limits::PING_INTERVAL_SECS);

/// The frame types a card link reads; any other type is skipped (a newer peer's additive frame).
const PEER_FRAMES_READ: [&str; 8] = [
    "group_rollups",
    "card_changed",
    "card_removed",
    "cards_reset",
    "cards_caught_up",
    "ping",
    "error",
    "mesh_hello",
];

/// Subscribes to the remote's own cards on an open socket and starts the writer (pong answers go through it).
pub async fn start_cards<S>(
    socket: tokio_tungstenite::WebSocketStream<S>,
    after: Option<(Epoch, u64)>,
) -> Result<WsConn<S>, LinkError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    start_cards_with(socket, after, CardsAsk::default()).await
}

/// What a card subscription asks for besides the cards. Only of a peer whose hello offers it: an older one
/// refuses the whole subscription for a field or a frame it does not know.
#[derive(Debug, Clone, Default)]
pub struct CardsAsk {
    /// The peer's group rows ([goat2_contracts::CardsOptions::group_rollups]).
    pub group_rollups: bool,
    /// Compressed cards ([goat2_host_peer::cards_zstd]).
    pub compressed: bool,
    /// Set when a compressed card did not decode: the next connection of this link asks for text, or the
    /// same card would end it again.
    pub text_only: Arc<AtomicBool>,
}

impl CardsAsk {
    pub fn of(hello: &goat2_contracts::MeshHello, text_only: &Arc<AtomicBool>) -> Self {
        Self {
            group_rollups: hello
                .capabilities
                .iter()
                .any(|c| c == goat2_host_peer::peer::MESH_CAP_GROUP_ROLLUPS),
            compressed: cards_zstd::offered(hello) && !text_only.load(Ordering::SeqCst),
            text_only: Arc::clone(text_only),
        }
    }
}

/// [start_cards] with everything the peer offers ([CardsAsk::of]).
pub async fn start_cards_with<S>(
    socket: tokio_tungstenite::WebSocketStream<S>,
    after: Option<(Epoch, u64)>,
    ask: CardsAsk,
) -> Result<WsConn<S>, LinkError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, read) = socket.split();
    let subscribe = ClientFrame::SubscribeCards {
        include_remote: None,
        sub_id: SUB_ID.to_owned(),
        after: after.map(|(epoch, seq)| CardCursor::local(epoch, seq)),
        options: ask.group_rollups.then(|| goat2_contracts::CardsOptions {
            group_rollups: true,
            ..Default::default()
        }),
        project_page: None,
        event_log_id: None,
    };
    let text = serde_json::to_string(&subscribe).map_err(|_| LinkError::Refused)?;
    if ask.compressed {
        sink.send(Message::Text(cards_zstd::opt_in().into()))
            .await
            .map_err(|_| LinkError::Unreachable)?;
    }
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
        silent_at: tokio::time::Instant::now() + PEER_SILENCE_TIMEOUT,
        ask,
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
    fn reports_rollups(&self) -> bool {
        self.ask.group_rollups
    }

    /// Cancel safe: it only awaits the stream's next message, and the pong is queued without waiting. Each frame is
    /// read as JSON first: a type this build cannot decode (from a newer peer) is skipped and logged once per type,
    /// so the next additive frame does not tear the link down (contract HostFrame::MeshHello doc); a second
    /// mesh_hello ends the link.
    async fn next(&mut self) -> Option<SourceFrame> {
        loop {
            let msg = match tokio::time::timeout_at(self.silent_at, self.read.next()).await {
                Err(_) => {
                    tracing::info!(
                        "a peer card stream sent nothing within the silence timeout: closing it"
                    );
                    return None;
                }
                Ok(msg) => msg?,
            };
            self.silent_at = tokio::time::Instant::now() + PEER_SILENCE_TIMEOUT;
            let value: Result<serde_json::Value, _> = match msg {
                Ok(Message::Text(text)) => serde_json::from_str(&text),
                // Decoded here and not on the blocking pool, so a cancelled call loses no frame.
                Ok(Message::Binary(bytes)) if self.ask.compressed => {
                    let card = cards_zstd::decode(&bytes)
                        .map_err(|err| err.to_string())
                        .and_then(|text| {
                            serde_json::from_str(&text).map_err(|err| err.to_string())
                        });
                    match card {
                        Ok(value) => Ok(value),
                        Err(err) => {
                            tracing::warn!(%err, "a compressed peer card did not decode: the link opens again with text");
                            self.ask.text_only.store(true, Ordering::SeqCst);
                            return None;
                        }
                    }
                }
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => continue,
            };
            let Ok(value) = value else {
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
        // Only invalidate the owning machine's roster. A peer profile must never
        // enter the local bot map, even when the two main bots share an id.
        HostFrame::BotChanged { sub_id, .. } if sub_id == SUB_ID => Some(SourceFrame::BotsChanged),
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
        HostFrame::GroupRollups {
            sub_id,
            node_id: None,
            epoch,
            seq,
            reset,
            rows,
            totals,
            group_count,
            unread_pending,
            ..
        } if sub_id == SUB_ID => Some(SourceFrame::Rollups(Box::new(
            goat2_mesh::rollups::RollupFrame {
                epoch,
                seq,
                reset,
                rows,
                totals,
                group_count,
                unread_pending,
            },
        ))),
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
