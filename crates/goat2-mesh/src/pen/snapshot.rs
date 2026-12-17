//! `watch.snapshot`: the node's member list, one complete line now and one per change
//! (CONTRACT "Snapshot watch"). Ported from v1 `packages/pen-protocol/src/snapshot.ts:1-167` @
//! 916b5ccc1b2; adds the v1.3 `relays` list, which v1's reader ignored.
//!
//! The list proposes, it never authorizes. A gap in `gen`, a closed socket or a bad line means the
//! list is stale: drop it and watch again (a dead watch is not a departure; only `left` is).

use serde_json::Value;
use tokio::io::AsyncBufReadExt as _;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;

use super::control::{ControlError, connect_with};
use super::home::PenNode;
use super::impl_select::{PenImpl, impl_selection, marked_rust};

/// One snapshot line at most 1 MiB (snapshot.ts:5).
pub const SNAPSHOT_LINE_CAP: usize = 1 << 20;
const MAX_ENTRIES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotMember {
    pub node_id: String,
    pub noise_pub: String,
    pub name: String,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRevoked {
    pub node_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRelay {
    pub url: String,
    /// `connecting`, `up` or `replaced`; kept as text so a newer state reads through.
    pub uplink: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub generation: u64,
    pub mesh: String,
    pub self_id: String,
    pub members: Vec<SnapshotMember>,
    pub revoked: Vec<SnapshotRevoked>,
    /// Empty from a node older than v1.3, which sends none.
    pub relays: Vec<SnapshotRelay>,
    /// The direct listener (v1.12): "off", "failed" or its address; None from an older node.
    pub direct: Option<String>,
    /// Why the listener failed, when direct is "failed" (v1.12).
    pub direct_error: Option<String>,
    /// The direct listener's mode in force (v1.16): off, tailnet or lan; None from an older node or for a mode this
    /// build does not know.
    pub direct_mode: Option<goat2_contracts::DirectMode>,
    /// The node's advice for connections on this network (v1.12): "off" or "lan"; None while undecided or from an
    /// older node (docs/design/pen-lan-off.md rule 5).
    pub lan_advice: Option<String>,
}

/// Why a watch ended (snapshot.ts:20, `PenWatchStale`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchStale {
    Connect,
    Refused(String),
    Closed,
    Gap {
        after: u64,
        got: u64,
    },
    Line,
    /// This reader fell 16 lines behind, as the node itself would drop it (CONTRACT "Snapshot watch").
    Lagged,
    /// A default-path (Go) host read a frame that carries the Rust implementation marker (`impl` other than go): the
    /// node is a Rust leftover, the frame was not published, and the watch ended.
    ImplMismatch,
}

fn is_id(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        s.len() == 26
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
    })
}
fn is_name(v: &Value) -> Option<&str> {
    // v1 measures JavaScript string length, in UTF-16 units (review of 211cd9fa2b9, P3 3)
    v.as_str().filter(|s| s.encode_utf16().count() <= 64)
}
fn is_key(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 128)
}

/// snapshot.ts:30-74. Unknown members are ignored; a missing `online` reads false.
pub fn parse_snapshot(line: &str) -> Option<Snapshot> {
    let v: Value = serde_json::from_str(line).ok()?;
    let o = v.as_object()?;
    if o.get("t")?.as_str()? != "snapshot" {
        return None;
    }
    // Number.isSafeInteger and >= 0
    let generation = o.get("gen")?.as_u64().filter(|g| *g < (1u64 << 53))?;
    let mesh = is_id(o.get("mesh")?)?.to_owned();
    let self_id = is_id(o.get("self")?)?.to_owned();
    let members_v = o
        .get("members")?
        .as_array()
        .filter(|a| a.len() <= MAX_ENTRIES)?;
    let revoked_v = o
        .get("revoked")?
        .as_array()
        .filter(|a| a.len() <= MAX_ENTRIES)?;
    let mut members = Vec::with_capacity(members_v.len());
    for m in members_v {
        let m = m.as_object()?;
        let online = match m.get("online") {
            None => false,
            Some(x) => x.as_bool()?,
        };
        members.push(SnapshotMember {
            node_id: is_id(m.get("nodeId")?)?.to_owned(),
            noise_pub: is_key(m.get("noisePub")?)?.to_owned(),
            name: is_name(m.get("name")?)?.to_owned(),
            online,
        });
    }
    let mut revoked = Vec::with_capacity(revoked_v.len());
    for r in revoked_v {
        let r = r.as_object()?;
        revoked.push(SnapshotRevoked {
            node_id: is_id(r.get("nodeId")?)?.to_owned(),
            name: is_name(r.get("name")?)?.to_owned(),
        });
    }
    let mut relays = Vec::new();
    if let Some(rs) = o.get("relays") {
        for r in rs.as_array().filter(|a| a.len() <= MAX_ENTRIES)? {
            let r = r.as_object()?;
            relays.push(SnapshotRelay {
                url: r.get("url")?.as_str()?.to_owned(),
                uplink: r.get("uplink")?.as_str()?.to_owned(),
            });
        }
    }
    let text = |key: &str| match o.get(key) {
        None => Some(None),
        Some(v) => v.as_str().map(|s| Some(s.to_owned())),
    };
    let direct = text("direct")?;
    let direct_error = text("directError")?;
    let direct_mode = text("directMode")?
        .as_deref()
        .and_then(goat2_contracts::DirectMode::parse);
    let lan_advice = text("lanAdvice")?;
    Some(Snapshot {
        generation,
        mesh,
        self_id,
        members,
        revoked,
        relays,
        direct,
        direct_error,
        direct_mode,
        lan_advice,
    })
}

/// A running watch. Dropping it closes the watch socket (one of the node's 8 watcher places).
pub struct SnapshotWatch {
    pub snapshots: mpsc::Receiver<Snapshot>,
    /// Set once, when the watch ends; snapshots received before it stay valid until then.
    pub stale: tokio::sync::oneshot::Receiver<WatchStale>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for SnapshotWatch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Opens `watch.snapshot` on `node` (its channel record checked first) (snapshot.ts:98-167). The node's lines are read as
/// they come, each checked for a consecutive `gen` (the first may start anywhere), so the node never finds this watcher
/// behind. Every snapshot is the whole state, so a consumer that is busy gets only the newest one when it reads again
/// (lane D G1c: 200 members coming online while the host registered lagged the watch out).
pub async fn watch_snapshots(node: &PenNode) -> Result<SnapshotWatch, ControlError> {
    let implementation = impl_selection().requested;
    let (stream, _) = connect_with(node, implementation).await?;
    let (tx, snapshots) = mpsc::channel(16);
    let (stale_tx, stale) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let reason = run_watch_as(stream, tx, implementation).await;
        let _ = stale_tx.send(reason);
    });
    Ok(SnapshotWatch {
        snapshots,
        stale,
        task,
    })
}

#[cfg(test)]
async fn run_watch<S>(stream: S, tx: mpsc::Sender<Snapshot>) -> WatchStale
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    run_watch_as(stream, tx, impl_selection().requested).await
}

/// True when a raw frame of a default-path watch carries the Rust marker at its top level. Frames without the bytes
/// `"impl"` (every Go frame but one that names a member so) are not parsed a second time.
fn frame_marked_rust(frame: &[u8]) -> bool {
    frame.windows(6).any(|w| w == b"\"impl\"")
        && serde_json::from_slice::<Value>(frame).is_ok_and(|v| marked_rust(&v))
}

async fn run_watch_as<S>(
    stream: S,
    tx: mpsc::Sender<Snapshot>,
    implementation: PenImpl,
) -> WatchStale
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut r = tokio::io::BufReader::new(stream);
    if r.get_mut()
        .write_all(b"{\"op\":\"watch.snapshot\"}\n")
        .await
        .is_err()
    {
        return WatchStale::Connect;
    }
    let mut previous: Option<u64> = None;
    let mut line = Vec::new();
    // the newest snapshot the consumer has not taken yet (an older one it never took is replaced: each is whole)
    let mut pending: Option<Snapshot> = None;
    loop {
        // read_until is cancel-safe: bytes read before the other branch won stay in line, and the next call goes on
        let limit = (SNAPSHOT_LINE_CAP + 1).saturating_sub(line.len()) as u64;
        let mut limited = (&mut r).take(limit);
        let read = tokio::select! {
            permit = tx.reserve(), if pending.is_some() => {
                match permit {
                    Ok(permit) => {
                        if let Some(value) = pending.take() {
                            permit.send(value);
                        }
                    }
                    Err(_) => return WatchStale::Closed,
                }
                continue;
            }
            read = limited.read_until(b'\n', &mut line) => read,
        };
        match read {
            Err(_) => return WatchStale::Closed,
            Ok(0) if line.is_empty() => {
                // the newest snapshot still goes to the consumer before the watch ends
                if let Some(last) = pending.take() {
                    let _ = tx.send(last).await;
                }
                return WatchStale::Closed;
            }
            Ok(_) => {}
        }
        // The cap counts the LF, as v1 does (snapshot.ts:133-139; review of 211cd9fa2b9, P3 2).
        if line.len() > SNAPSHOT_LINE_CAP {
            return WatchStale::Line;
        }
        if line.last() != Some(&b'\n') {
            return WatchStale::Closed; // EOF in the middle of a line
        }
        // the marker is checked on the raw frame before it is parsed or published (the Snapshot struct stays as is); a
        // Rust-selected watch runs on a connection that passed the check, where every frame carries it
        if implementation == PenImpl::Go && frame_marked_rust(&line[..line.len() - 1]) {
            return WatchStale::ImplMismatch;
        }
        let text = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
        line.clear();
        let Some(snapshot) = parse_snapshot(&text) else {
            let refused = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned));
            return refused.map_or(WatchStale::Line, WatchStale::Refused);
        };
        if let Some(p) = previous
            && snapshot.generation != p + 1
        {
            return WatchStale::Gap {
                after: p,
                got: snapshot.generation,
            };
        }
        previous = Some(snapshot.generation);
        if pending.is_some() {
            pending = Some(snapshot);
            continue;
        }
        match tx.try_send(snapshot) {
            Ok(()) => {}
            // the consumer is busy: keep only this newest one until it reads again (never Lagged)
            Err(mpsc::error::TrySendError::Full(s)) => pending = Some(s),
            Err(mpsc::error::TrySendError::Closed(_)) => return WatchStale::Closed,
        }
    }
}

use tokio::io::AsyncReadExt as _;

#[cfg(test)]
#[path = "snapshot_impl_tests.rs"]
mod impl_tests;
#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
