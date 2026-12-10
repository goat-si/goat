//! The Pool main bot's replica (W2-Pool Step 4, `GOAT2_POOL=1`): copies the main bot's
//! conversation and memory to the other desktops of the Pool, so the desktop that takes the brain
//! over while the main bot's machine sleeps answers live with them.
//!
//! - **Publish** ([`sync_once`]): the machine that holds the brain ([`super::pool_brain`]) builds a
//!   bounded [`PoolReplica`] of the bot it answers with (the Pool's main bot on its own machine,
//!   or the stand-in below): the person's messages and what the bot sent them (newest
//!   [`POOL_REPLICA_MAX_MESSAGES`]), its notes file (`memory/bots/<botId>/MEMORY.md`) and its
//!   profile, live secret values redacted. It sends it under its held fence to every other
//!   desktop of the record that advertises `pool.replica/1`, again whenever it changes.
//! - **Receive** ([`receive`]): a desktop keeps a replica only when (1) it is within its bounds,
//!   names the Pen-proved sender and the main bot this machine's journal names; (2) it is newer
//!   than every replica this machine took and every brain lease it held (`floor` and `(fence,
//!   seq)` in `<dataDir>/pool/replica.json`), so a stale or fenced primary never overwrites a
//!   newer primary's state; and (3) a quorum of this machine's own Pool record confirms the fence
//!   is the sender's live lease (`check_brain_fence`). Anything else is refused and nothing is
//!   written; a kept replica replaces the file in one atomic rename.
//! - **Stand-in** ([`sync_once`]): a desktop whose journal names the main bot on another machine
//!   and which now holds the brain answers with a local stand-in bot ([`STANDIN_BOT_ID`], role
//!   main while it stands in). It is seeded from the replica it holds (profile, notes file) once
//!   per replica, which also starts its next engine session afresh, and its session brief carries
//!   the replicated conversation before its own ([`replicated_tail`]). The brain fences it by its
//!   id whatever its role ([`super::pool_brain::main_bot_of`]). Without a replica of the Pool's
//!   main bot no stand-in answers. When the brain moves away it becomes an archived member
//!   again (its runs stop, its queue is held), so this machine's Bot home shows the main bot's
//!   machine again.
//!
//! Off unless `GOAT2_POOL=1`: nothing here runs, a push is refused (`pool_off`) and no file is
//! written.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::pool_replica::{
    POOL_REPLICA_MAX_CONVERSATION_BYTES, POOL_REPLICA_MAX_MEMORY_BYTES,
    POOL_REPLICA_MAX_MESSAGE_BYTES, POOL_REPLICA_MAX_MESSAGES, POOL_REPLICA_VERSION, PoolReplica,
    PoolReplicaAck, PoolReplicaMessage, PoolReplicaProfile, PoolReplicaRole,
};
use goat2_contracts::{BotFace, BotId, BotProfile, BotRole, InputId, LogEvent, ThreadId};
use goat2_host_peer::rpc::PeerBrainFence;
use serde::{Deserialize, Serialize};

use super::brief::Said;
use super::mcp::NOTES_LOCK;
use super::pool::{JoinJournal, MainRef, PoolRole, read_journal};
use super::pool_brain::{self, BrainRecord, HeldBrain, NodeBrain, PeerFenceRefusal};
use super::{notes, registry};
use crate::api::ErrorCode;
use crate::core::Host;

/// The stand-in bot's fixed id on every desktop.
pub const STANDIN_BOT_ID: &str = "pool-standin";
const FILE_VERSION: u32 = 1;
/// Lines read per page of a bot thread, newest first.
const SCAN_PAGE: usize = 400;
/// The most lines one snapshot reads of a bot thread.
const SCAN_CAP: usize = 20_000;
/// How long one push may take, dial to answer.
const PUSH_WAIT: Duration = Duration::from_secs(10);

/// Whether `bot_id` is the stand-in.
pub fn is_standin(bot_id: &BotId) -> bool {
    bot_id.as_str() == STANDIN_BOT_ID
}

/// The (fence, seq) of a replica.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub fence: u64,
    pub seq: u64,
}

impl Mark {
    fn of(r: &PoolReplica) -> Self {
        Self {
            fence: r.fence,
            seq: r.seq,
        }
    }
}

/// `<dataDir>/pool/replica.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplicaFile {
    #[serde(default)]
    pub v: u32,
    /// The newest fence this machine has seen, from a replica it kept or a brain lease it held:
    /// a replica under an older fence is refused.
    #[serde(default)]
    pub floor: u64,
    /// The newest replica of the Pool's main bot this machine kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replica: Option<PoolReplica>,
    /// The replica the stand-in was last seeded from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seeded: Option<Mark>,
    /// On the main bot's own machine: the stand-in replica whose conversation and notes the main
    /// bot took in when this machine took the brain back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorbed: Option<Mark>,
}

pub fn replica_path(data_dir: &Path) -> PathBuf {
    data_dir.join("pool").join("replica.json")
}

/// The file; a missing one is empty. An unreadable one is an error (never taken as empty: its
/// floor would be lost).
pub fn read_file(data_dir: &Path) -> std::io::Result<ReplicaFile> {
    match std::fs::read(replica_path(data_dir)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ReplicaFile::default()),
        Err(e) => Err(e),
    }
}

/// Writes the file durably: a synced temporary file renamed over the old one, then the folder
/// synced, so a crash leaves the old or the new file whole.
fn write_file(data_dir: &Path, file: &ReplicaFile) -> std::io::Result<()> {
    let path = replica_path(data_dir);
    let dir = path.parent().expect("replica file has a folder");
    std::fs::create_dir_all(dir)?;
    let mut file = file.clone();
    file.v = FILE_VERSION;
    let bytes = serde_json::to_vec(&file).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!("replica.{}.json.tmp", crate::util::new_id("w")));
    let written = (|| {
        let mut out = std::fs::File::create(&tmp)?;
        out.write_all(&bytes)?;
        out.sync_all()?;
        std::fs::rename(&tmp, &path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written?;
    if let Ok(folder) = std::fs::File::open(dir) {
        let _ = folder.sync_all();
    }
    Ok(())
}

/// Why a pushed replica is not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplicaRefusal {
    /// The Pool is off here.
    PoolOff,
    /// Outside the replica's bounds.
    Invalid(String),
    /// The replica names another machine than the Pen-proved sender.
    Mismatch { claimed: String },
    /// This machine's journal names no Pool main bot yet.
    NoMain,
    /// The replica is of another bot than the Pool's main bot this machine knows.
    WrongBot { expected: String },
    /// Older than a fence this machine has seen (a newer primary answered since, maybe this one).
    Fenced { floor: u64 },
    /// Not newer than the replica this machine holds.
    Stale { held: Mark },
    /// The record does not confirm the fence is the sender's live lease.
    NotLive { holder: Option<String> },
    /// No quorum answered or the control record is not running (retryable).
    Unverified(String),
    /// The replica file cannot be read or written here.
    Io(String),
}

impl ReplicaRefusal {
    /// The wire error of the refusal: code, reason, retryable.
    pub fn wire(&self) -> (ErrorCode, &'static str, bool) {
        match self {
            Self::PoolOff => (ErrorCode::FailedPrecondition, "pool_off", false),
            Self::Invalid(_) => (ErrorCode::InvalidRequest, "invalid_replica", false),
            Self::Mismatch { .. } => (ErrorCode::PermissionDenied, "replica_mismatch", false),
            Self::NoMain => (ErrorCode::FailedPrecondition, "pool_main_unknown", true),
            Self::WrongBot { .. } => (ErrorCode::FailedPrecondition, "replica_wrong_bot", false),
            Self::Fenced { .. } | Self::NotLive { .. } => {
                (ErrorCode::FailedPrecondition, "brain_fenced", false)
            }
            Self::Stale { .. } => (ErrorCode::FailedPrecondition, "replica_stale", false),
            Self::Unverified(_) => (ErrorCode::Unavailable, "brain_unverified", true),
            Self::Io(_) => (ErrorCode::Internal, "replica_unwritten", true),
        }
    }
}

impl std::fmt::Display for ReplicaRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PoolOff => write!(f, "not kept: the Pool is off on this machine"),
            Self::Invalid(why) => write!(f, "not kept: {why}"),
            Self::Mismatch { claimed } => write!(
                f,
                "not kept: the replica names {claimed}, not the machine that sent it"
            ),
            Self::NoMain => write!(
                f,
                "not kept: this machine does not know the Pool's main bot yet"
            ),
            Self::WrongBot { expected } => write!(
                f,
                "not kept: the replica is not of the Pool's main bot ({expected})"
            ),
            Self::Fenced { floor } => write!(
                f,
                "not kept: this machine has seen a newer brain lease (fence {floor}) than the replica's"
            ),
            Self::Stale { held } => write!(
                f,
                "not kept: this machine holds a replica as new or newer (fence {}, seq {})",
                held.fence, held.seq
            ),
            Self::NotLive { holder: Some(h) } => write!(
                f,
                "not kept: the sender's brain lease is no longer live; {h} answers for the Pool's main bot now"
            ),
            Self::NotLive { holder: None } => {
                write!(f, "not kept: the sender's brain lease is no longer live")
            }
            Self::Unverified(why) => write!(
                f,
                "not kept: this machine could not confirm the sender's brain lease ({why})"
            ),
            Self::Io(why) => write!(f, "not kept: the replica file failed here ({why})"),
        }
    }
}

/// What [`admit`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admit {
    /// Newer than everything here: keep it.
    Apply,
    /// The very replica this machine holds: nothing to write.
    Duplicate,
}

/// The local half of the receiver's check (pure): `incoming` must be newer than every fence this
/// machine has seen (`file.floor`, the brain lease it holds now, `held`) and than the replica it
/// holds.
pub(crate) fn admit(
    file: &ReplicaFile,
    held: Option<u64>,
    incoming: &PoolReplica,
) -> Result<Admit, ReplicaRefusal> {
    if let Some(h) = held
        && incoming.fence <= h
    {
        // This machine answers for the main bot under fence h: nothing older replaces its state.
        return Err(ReplicaRefusal::Fenced { floor: h });
    }
    if incoming.fence < file.floor {
        return Err(ReplicaRefusal::Fenced { floor: file.floor });
    }
    if let Some(current) = &file.replica {
        let (have, next) = (Mark::of(current), Mark::of(incoming));
        if next == have && current == incoming {
            return Ok(Admit::Duplicate);
        }
        if next <= have {
            return Err(ReplicaRefusal::Stale { held: have });
        }
    }
    Ok(Admit::Apply)
}

fn ack(applied: bool, mark: Mark) -> PoolReplicaAck {
    PoolReplicaAck {
        applied,
        fence: mark.fence,
        seq: mark.seq,
    }
}

/// Hook (`/mesh/rpc` `pool_replica_push`, after the peer's access was checked): keeps the replica
/// `peer` (the Pen-proved sender) pushed, or refuses it with nothing written.
pub(crate) async fn receive(
    host: &Host,
    peer: &str,
    replica: PoolReplica,
) -> Result<PoolReplicaAck, ReplicaRefusal> {
    let pool_on = host.inner.bot.state().pool_on.load(Ordering::Relaxed);
    let record = if pool_on {
        let cp = host.control_plane();
        cp.is_active().then(|| cp.node()).flatten().map(NodeBrain)
    } else {
        None
    };
    let verdict = receive_with(host, record.as_ref(), pool_on, peer, replica).await;
    if let Err(refusal) = &verdict {
        tracing::info!(%peer, %refusal, "pool replica refused");
    }
    verdict
}

/// [`receive`] against a record (tests pass their own).
pub(crate) async fn receive_with(
    host: &Host,
    record: Option<&impl BrainRecord>,
    pool_on: bool,
    peer: &str,
    replica: PoolReplica,
) -> Result<PoolReplicaAck, ReplicaRefusal> {
    if !pool_on {
        return Err(ReplicaRefusal::PoolOff);
    }
    replica
        .validate()
        .map_err(|e| ReplicaRefusal::Invalid(e.to_string()))?;
    if replica.machine != peer {
        return Err(ReplicaRefusal::Mismatch {
            claimed: replica.machine.clone(),
        });
    }
    let data_dir = host.options().data_dir.clone();
    let journal = read_journal(&data_dir).map_err(|e| ReplicaRefusal::Io(e.to_string()))?;
    let main = journal.main.as_ref().ok_or(ReplicaRefusal::NoMain)?;
    if main.bot_id != replica.bot_id {
        return Err(ReplicaRefusal::WrongBot {
            expected: main.bot_id.clone(),
        });
    }
    let _one = host.inner.bot.state().pool_sync.lock().await;
    let held = || pool_brain::held(host).map(|h| h.fence);
    let file = read_file(&data_dir).map_err(|e| ReplicaRefusal::Io(e.to_string()))?;
    if admit(&file, held(), &replica)? == Admit::Duplicate {
        return Ok(ack(false, Mark::of(&replica)));
    }
    let fence = PeerBrainFence {
        bot_id: replica.bot_id.clone(),
        machine: peer.to_owned(),
        fence: replica.fence,
    };
    let permit = pool_brain::verify_fence_with(record, pool_on, peer, &fence)
        .await
        .map_err(|refusal| match refusal {
            PeerFenceRefusal::Mismatch { claimed } => ReplicaRefusal::Mismatch { claimed },
            PeerFenceRefusal::PoolOff => ReplicaRefusal::PoolOff,
            PeerFenceRefusal::Unverified(why) => ReplicaRefusal::Unverified(why),
            PeerFenceRefusal::Fenced { holder } => ReplicaRefusal::NotLive { holder },
        })?;
    // Checked again after the quorum's answer: this machine may have taken the brain meanwhile.
    let mut file = read_file(&data_dir).map_err(|e| ReplicaRefusal::Io(e.to_string()))?;
    if admit(&file, held(), &replica)? == Admit::Duplicate {
        return Ok(ack(false, Mark::of(&replica)));
    }
    let mark = Mark::of(&replica);
    file.floor = file.floor.max(replica.fence);
    file.replica = Some(replica);
    // The confirmation is good only until its permit ends: a pause since then may have outlived
    // the sender's lease.
    if !permit.valid_at(std::time::Instant::now(), now_ms()) {
        return Err(ReplicaRefusal::Unverified(
            "the Pool's confirmation ran out before the replica was kept".into(),
        ));
    }
    write_file(&data_dir, &file).map_err(|e| ReplicaRefusal::Io(e.to_string()))?;
    if journal.machine.as_deref() == Some(main.machine.as_str()) {
        // The main bot's own machine kept a stand-in's replica: its main bot writes nothing until
        // it took it in.
        *host
            .inner
            .bot
            .state()
            .pool_absorb_pending
            .lock()
            .expect("pool absorb pending") = Some(true);
    }
    tracing::debug!(%peer, fence = mark.fence, seq = mark.seq, "pool replica kept");
    Ok(ack(true, mark))
}

// ------------------------------------------------------------------ Snapshot

/// The person's messages and what the bot sent them on `thread` (newest `max_messages` and
/// `max_bytes`, oldest first, each cut to [`POOL_REPLICA_MAX_MESSAGE_BYTES`]; inputs in
/// `exclude` left out), and how many older ones the bounds left out. The same messages the
/// session brief's recent conversation reads (`brief::tail`).
pub(crate) fn read_messages(
    host: &Host,
    thread: &ThreadId,
    exclude: &[InputId],
    max_messages: usize,
    max_bytes: usize,
) -> (Vec<PoolReplicaMessage>, u32) {
    let store = host.store();
    let Some(last) = store.last_seq(thread) else {
        return (Vec::new(), 0);
    };
    let values = host.inner.secrets.approval_values();
    let mut newest_first = Vec::new();
    let mut used = 0usize;
    let mut omitted = 0u32;
    let mut scanned = 0usize;
    let mut before = last + 1;
    while before > 1 && scanned < SCAN_CAP {
        let Ok((lines, _)) = store.read_page(thread, before, SCAN_PAGE) else {
            break;
        };
        let Some(first) = lines.first() else {
            break;
        };
        before = first.seq;
        scanned += lines.len();
        for line in lines.into_iter().rev() {
            let (role, text) = match line.event {
                LogEvent::InputAccepted(i)
                    if i.from.is_human() && !exclude.contains(&i.input_id) =>
                {
                    (PoolReplicaRole::Person, i.text)
                }
                // The watchdog's stall notice is the host's, not the bot's words.
                LogEvent::UserNotified(n)
                    if n.source == Some(goat2_contracts::NotificationSource::Watchdog) =>
                {
                    continue;
                }
                LogEvent::UserNotified(n) => (PoolReplicaRole::Bot, n.text),
                _ => continue,
            };
            if newest_first.len() >= max_messages || used >= max_bytes {
                omitted = omitted.saturating_add(1);
                continue;
            }
            let text = goat2_contracts::text::clamp_bytes(
                &values.redact(&text),
                POOL_REPLICA_MAX_MESSAGE_BYTES.min(max_bytes - used),
            );
            used += text.len();
            newest_first.push(PoolReplicaMessage {
                role,
                text,
                at: line.at,
            });
        }
    }
    newest_first.reverse();
    (newest_first, omitted)
}

/// `older` then `newer`, each oldest first: one message said in both counts once, ordered by
/// time; the newest that fit the replica's bounds are kept. Returns them and how many were left
/// out.
fn merge_messages(
    older: &[PoolReplicaMessage],
    newer: Vec<PoolReplicaMessage>,
) -> (Vec<PoolReplicaMessage>, u32) {
    let mut seen = HashSet::new();
    let mut all: Vec<PoolReplicaMessage> = older
        .iter()
        .cloned()
        .chain(newer)
        .filter(|m| seen.insert((m.role, m.text.clone(), m.at.clone())))
        .collect();
    // Stable: messages with the same time keep their order.
    all.sort_by(|a, b| a.at.cmp(&b.at));
    let mut kept = Vec::new();
    let mut used = 0usize;
    let mut omitted = 0u32;
    for m in all.into_iter().rev() {
        if kept.len() >= POOL_REPLICA_MAX_MESSAGES
            || used + m.text.len() > POOL_REPLICA_MAX_CONVERSATION_BYTES
        {
            omitted = omitted.saturating_add(1);
            continue;
        }
        used += m.text.len();
        kept.push(m);
    }
    kept.reverse();
    (kept, omitted)
}

/// The revision of a notes file's text (`""` for no file), as [`PoolReplica::memory_rev`] carries it.
fn memory_rev_of(text: Option<&str>) -> String {
    text.map(notes::revision_of).unwrap_or_default()
}

/// The bot's notes file as it is (redacted; None when it has none) and its revision before
/// redaction; Err(()) when it is too large to carry or cannot be read.
fn read_memory(host: &Host, bot_id: &BotId) -> Result<(Option<String>, String), ()> {
    let path = notes::resolved_notes_path(&host.options().data_dir, bot_id.as_str());
    match std::fs::read(&path) {
        Ok(bytes) if bytes.len() > POOL_REPLICA_MAX_MEMORY_BYTES => Err(()),
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let rev = memory_rev_of(Some(&text));
            Ok((
                Some(host.inner.secrets.approval_values().redact(&text)),
                rev,
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((None, memory_rev_of(None))),
        Err(err) => {
            tracing::warn!(bot = %bot_id, %err, "pool replica: the notes file cannot be read");
            Err(())
        }
    }
}

fn profile_of(host: &Host, bot: &BotProfile) -> PoolReplicaProfile {
    let values = host.inner.secrets.approval_values();
    PoolReplicaProfile {
        name: values.redact(&bot.name),
        purpose: values.redact(&bot.purpose),
        instructions: bot.instructions.as_deref().map(|t| values.redact(t)),
        face: Some(bot.face.clone()),
    }
}

/// A snapshot of `source` (the bot this machine answers with) as the Pool's main bot
/// `main_bot_id`, from `machine` under `fence`. A stand-in's conversation continues the replica
/// it was seeded from (`base`), and its notes started from `memory_base`. Reads the store and the
/// notes file (blocking).
#[allow(clippy::too_many_arguments)] // reason: one snapshot's every input, all needed
pub(crate) fn build_replica(
    host: &Host,
    source: &BotProfile,
    base: Option<&PoolReplica>,
    memory_base: Option<String>,
    main_bot_id: &str,
    machine: &str,
    fence: u64,
    seq: u64,
) -> PoolReplica {
    let (local, local_omitted) = read_messages(
        host,
        &source.session_thread_id,
        &[],
        POOL_REPLICA_MAX_MESSAGES,
        POOL_REPLICA_MAX_CONVERSATION_BYTES,
    );
    let (conversation, omitted) = match base {
        Some(base) => {
            let (merged, dropped) = merge_messages(&base.conversation, local);
            (
                merged,
                dropped
                    .saturating_add(base.omitted_messages)
                    .saturating_add(local_omitted),
            )
        }
        None => (local, local_omitted),
    };
    let (memory, memory_omitted, memory_rev) = match read_memory(host, &source.bot_id) {
        Ok((memory, rev)) => (memory, false, Some(rev)),
        Err(()) => (None, true, None),
    };
    PoolReplica {
        v: POOL_REPLICA_VERSION,
        bot_id: main_bot_id.to_owned(),
        machine: machine.to_owned(),
        fence,
        seq,
        profile: profile_of(host, source),
        conversation,
        omitted_messages: omitted,
        memory,
        memory_omitted,
        memory_rev,
        memory_base,
    }
}

// ------------------------------------------------------------------ Publish

/// Why a push did not reach or was not kept by a desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushError {
    /// The desktop does not advertise `pool.replica/1`.
    TooOld,
    /// It refused the replica ([`ReplicaRefusal::wire`] reason).
    Refused {
        reason: String,
        message: String,
        retryable: bool,
    },
    /// No answer.
    Unreachable(String),
}

/// The desktops a replica goes to, and the way there.
pub(crate) trait ReplicaLink: Send + Sync {
    /// The other desktops of the Pool record (no worker, not this machine).
    fn targets(&self, me: &str) -> impl Future<Output = Vec<String>> + Send;
    fn push(
        &self,
        machine: &str,
        replica: &PoolReplica,
    ) -> impl Future<Output = Result<PoolReplicaAck, PushError>> + Send;
}

/// The host's mesh: the record's members, `pool_replica_push` over Pen 2.
pub(crate) struct MeshLink(pub Host);

impl ReplicaLink for MeshLink {
    async fn targets(&self, me: &str) -> Vec<String> {
        let cp = self.0.control_plane();
        let Some(node) = cp.is_active().then(|| cp.node()).flatten() else {
            return Vec::new();
        };
        let machines: Vec<String> = cp
            .health_snapshot()
            .await
            .members
            .into_iter()
            .map(|m| m.machine.to_string())
            .filter(|m| m != me && !m.is_empty())
            .collect();
        node.read(move |s| {
            machines
                .into_iter()
                .filter(|m| !s.pool_is_worker(m))
                .collect()
        })
        .await
    }

    async fn push(
        &self,
        machine: &str,
        replica: &PoolReplica,
    ) -> Result<PoolReplicaAck, PushError> {
        crate::mcp::remote_dispatch::pool_replica_push_rpc(&self.0, machine, replica, PUSH_WAIT)
            .await
    }
}

/// What this machine last built and which desktops have it.
#[derive(Debug, Default)]
pub(crate) struct PublishMemo {
    /// What the last snapshot was built from: source bot, thread length, notes, profile, base.
    key: Option<String>,
    built: Option<PoolReplica>,
    last_seq: u64,
    /// Per desktop, the snapshot it took or refused for good.
    settled: HashMap<String, Mark>,
}

/// What a sync did, for logs and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SyncReport {
    /// The stand-in answers on this machine after this sync.
    pub standing_in: bool,
    /// The snapshot sent, if any.
    pub published: Option<Mark>,
    /// Desktops that took it (or already had it).
    pub delivered: Vec<String>,
    /// Desktops that refused it or could not be reached, with why.
    pub failed: Vec<(String, PushError)>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The bot this machine answers with while it holds the brain; for a stand-in, the replica it
/// continues and the notes revision it was seeded from (None when unknown: not seeded from that
/// replica, or its notes were not carried).
fn answering_bot(
    host: &Host,
    journal: &JoinJournal,
    main: &MainRef,
    me: &str,
) -> Option<(BotProfile, Option<PoolReplica>, Option<String>)> {
    if main.machine == me {
        let bot = host.bot(&BotId::new(main.bot_id.clone()))?;
        return (bot.role == BotRole::Main).then(|| (bot, absorbed_base(host, main, me), None));
    }
    if !journal.main_elsewhere() {
        return None;
    }
    let bot = host
        .bot(&BotId::new(STANDIN_BOT_ID))
        .filter(|b| b.role == BotRole::Main && b.archived_at.is_none())?;
    let file = read_file(&host.options().data_dir).ok()?;
    let base = file.replica.filter(|r| r.bot_id == main.bot_id);
    let memory_base = base
        .as_ref()
        .filter(|r| file.seeded == Some(Mark::of(r)) && !r.memory_omitted)
        .and_then(|r| r.memory_rev.clone());
    Some((bot, base, memory_base))
}

/// On the main bot's own machine: the stand-in replica it took in, whose conversation its own
/// continues (None when it took in none).
fn absorbed_base(host: &Host, main: &MainRef, me: &str) -> Option<PoolReplica> {
    let file = read_file(&host.options().data_dir).ok()?;
    let replica = file.replica?;
    (replica.bot_id == main.bot_id
        && replica.machine != me
        && file.absorbed == Some(Mark::of(&replica)))
    .then_some(replica)
}

/// The main bot's notes after a stand-in's: the stand-in's whole when the notes here are still
/// the ones the stand-in started from (`base`, the revision of what it was seeded with), else
/// every stand-in line not here yet added to them (a line withdrawn on only one side stays).
fn merged_notes(current: &str, current_rev: &str, base: Option<&str>, theirs: &str) -> String {
    if base == Some(current_rev) {
        return theirs.to_owned();
    }
    let have: HashSet<&str> = current.lines().map(str::trim).collect();
    let mut next = current.to_owned();
    for line in theirs.lines() {
        if line.trim().is_empty() || have.contains(line.trim()) {
            continue;
        }
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(line);
        next.push('\n');
    }
    next
}

/// The main bot's own machine holds the brain again: what a stand-in said and noted meanwhile
/// (the newest replica this machine kept from another machine) becomes the main bot's, once per
/// replica. Its notes are merged ([`merged_notes`]; notes the stand-in did not carry stay), its
/// conversation continues in the main bot's brief and replicas ([`replicated_tail`],
/// [`absorbed_base`]), and its next message starts a fresh session briefed with both.
async fn absorb(host: &Host, main: &MainRef, me: &str) -> Result<(), String> {
    let data_dir = host.options().data_dir.clone();
    let _one = host.inner.bot.state().pool_sync.lock().await;
    let mut file = read_file(&data_dir).map_err(|e| e.to_string())?;
    let Some(replica) = file
        .replica
        .clone()
        .filter(|r| r.bot_id == main.bot_id && r.machine != me)
    else {
        set_absorb_pending(host, false);
        return Ok(());
    };
    let mark = Mark::of(&replica);
    if file.absorbed == Some(mark) {
        set_absorb_pending(host, false);
        return Ok(());
    }
    let bot = host
        .bot(&BotId::new(main.bot_id.clone()))
        .ok_or("the main bot is not on this machine")?;
    if !replica.memory_omitted {
        let path = notes::resolved_notes_path(&data_dir, bot.bot_id.as_str());
        let _writer = NOTES_LOCK.lock().expect("notes lock");
        let current = match std::fs::read(&path) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("the main bot's notes cannot be read: {e}")),
        };
        let current_rev = memory_rev_of(path.exists().then_some(current.as_str()));
        let next = merged_notes(
            &current,
            &current_rev,
            replica.memory_base.as_deref(),
            replica.memory.as_deref().unwrap_or(""),
        );
        if next != current {
            let expected = notes::list(&path).map_err(|e| e.to_string())?.revision;
            notes::write(&path, &next, expected.as_deref()).map_err(|e| format!("{e:?}"))?;
        }
    }
    super::brief::forget_record(host, &bot).map_err(|e| e.to_string())?;
    file.absorbed = Some(mark);
    write_file(&data_dir, &file).map_err(|e| e.to_string())?;
    set_absorb_pending(host, false);
    tracing::info!(from = %replica.machine, fence = mark.fence, "pool: the main bot took in what its stand-in said and noted");
    Ok(())
}

fn set_absorb_pending(host: &Host, pending: bool) {
    *host
        .inner
        .bot
        .state()
        .pool_absorb_pending
        .lock()
        .expect("pool absorb pending") = Some(pending);
}

/// Hook (the brain gate, `pool_brain::output_allowed`): on the main bot's own machine, a
/// stand-in's replica this machine kept and has not taken in yet ([`absorb`]). The main bot
/// (its session thread, chat tabs and channel conversations) writes nothing until it has, so it
/// never answers without what the stand-in said and noted. Read from the replica file once, then
/// kept up to date by [`receive_with`] and [`absorb`].
pub(crate) fn failback_pending(host: &Host, bot: &BotProfile) -> bool {
    if bot.role != BotRole::Main || is_standin(&bot.bot_id) {
        return false;
    }
    let data_dir = host.options().data_dir.clone();
    let Ok(journal) = read_journal(&data_dir) else {
        return true;
    };
    let (Some(main), Some(me)) = (journal.main, journal.machine) else {
        return false;
    };
    if main.machine != me || main.bot_id != bot.bot_id.as_str() {
        return false;
    }
    let state = host.inner.bot.state();
    let mut cached = state
        .pool_absorb_pending
        .lock()
        .expect("pool absorb pending");
    if let Some(pending) = *cached {
        return pending;
    }
    let pending = match read_file(&data_dir) {
        Ok(file) => file.replica.is_some_and(|r| {
            r.bot_id == main.bot_id && r.machine != me && file.absorbed != Some(Mark::of(&r))
        }),
        // Unreadable: it may hold a stand-in's replica.
        Err(_) => true,
    };
    *cached = Some(pending);
    pending
}

/// Hook (the brain keeper, right after a tick): the main bot's own machine that holds the brain
/// takes in a stand-in's replica at once, before anything else runs.
pub(crate) async fn absorb_now(host: &Host) {
    if !host.inner.bot.state().pool_on.load(Ordering::Relaxed) {
        return;
    }
    let Ok(journal) = read_journal(&host.options().data_dir) else {
        return;
    };
    let (Some(main), Some(me)) = (journal.main, journal.machine) else {
        return;
    };
    if main.machine != me || pool_brain::held(host).is_none_or(|h| h.machine != me) {
        return;
    }
    if let Err(err) = absorb(host, &main, &me).await {
        tracing::warn!(%err, "pool: the stand-in's replica was not taken in; the main bot waits");
    }
}

/// The snapshot to send now: rebuilt only when what it is built from changed.
fn snapshot(
    host: &Host,
    source: &BotProfile,
    base: Option<&PoolReplica>,
    memory_base: Option<String>,
    main: &MainRef,
    held: &HeldBrain,
) -> PoolReplica {
    let memory_rev = std::fs::read(notes::canonical_notes_path(
        &host.options().data_dir,
        source.bot_id.as_str(),
    ))
    .map(|b| notes::revision_of(&String::from_utf8_lossy(&b)))
    .unwrap_or_default();
    let key = format!(
        "{}|{}|{:?}|{}|{}|{:?}|{:?}|{}",
        source.bot_id,
        source.session_thread_id,
        host.store().last_seq(&source.session_thread_id),
        memory_rev,
        serde_json::to_string(&profile_of(host, source)).unwrap_or_default(),
        base.map(Mark::of),
        memory_base,
        held.fence,
    );
    let mut memo = host
        .inner
        .bot
        .state()
        .pool_publish
        .lock()
        .expect("pool publish");
    if memo.key.as_deref() == Some(key.as_str())
        && let Some(built) = &memo.built
    {
        return built.clone();
    }
    let seq = now_ms().max(memo.last_seq + 1);
    let built = build_replica(
        host,
        source,
        base,
        memory_base,
        &main.bot_id,
        &held.machine,
        held.fence,
        seq,
    );
    memo.last_seq = seq;
    memo.key = Some(key);
    memo.built = Some(built.clone());
    built
}

/// One replication step (the brain keeper runs it after each tick, [`kick`]): the stand-in
/// starts or stops as this machine took or lost the brain, then the brain holder sends its
/// snapshot to every desktop that does not have it yet.
pub(crate) async fn sync_once(host: &Host, link: &impl ReplicaLink) -> SyncReport {
    let mut report = SyncReport::default();
    if !host.inner.bot.state().pool_on.load(Ordering::Relaxed) {
        return report;
    }
    let data_dir = host.options().data_dir.clone();
    let journal = match read_journal(&data_dir) {
        Ok(j) => j,
        Err(err) => {
            tracing::warn!(%err, "pool replica: pool/join.json unreadable");
            return report;
        }
    };
    let (Some(main), Some(me)) = (journal.main.clone(), journal.machine.clone()) else {
        return report;
    };
    let held = pool_brain::held(host).filter(|h| h.machine == me);
    match standin_step(host, &journal, &main, held.as_ref()).await {
        Ok(on) => report.standing_in = on,
        Err(err) => tracing::warn!(%err, "pool replica: the stand-in did not change"),
    }
    let Some(held) = held else {
        return report;
    };
    if main.machine == me
        && let Err(err) = absorb(host, &main, &me).await
    {
        // Not sent until it is taken in: a replica without it would replace the stand-in's.
        tracing::warn!(%err, "pool replica: the stand-in's replica was not taken in");
        return report;
    }
    let Some((source, base, memory_base)) = answering_bot(host, &journal, &main, &me) else {
        return report;
    };
    let replica = {
        let host = host.clone();
        let main = main.clone();
        let held = held.clone();
        match tokio::task::spawn_blocking(move || {
            snapshot(&host, &source, base.as_ref(), memory_base, &main, &held)
        })
        .await
        {
            Ok(r) => r,
            Err(err) => {
                tracing::warn!(%err, "pool replica: snapshot failed");
                return report;
            }
        }
    };
    let mark = Mark::of(&replica);
    report.published = Some(mark);
    for target in link.targets(&me).await {
        let settled = host
            .inner
            .bot
            .state()
            .pool_publish
            .lock()
            .expect("pool publish")
            .settled
            .get(&target)
            .copied();
        if settled == Some(mark) {
            continue;
        }
        let outcome = link.push(&target, &replica).await;
        let settle = match &outcome {
            Ok(_) => true,
            Err(PushError::TooOld) => true,
            Err(PushError::Refused { retryable, .. }) => !retryable,
            Err(PushError::Unreachable(_)) => false,
        };
        if settle {
            host.inner
                .bot
                .state()
                .pool_publish
                .lock()
                .expect("pool publish")
                .settled
                .insert(target.clone(), mark);
        }
        match outcome {
            Ok(_) => report.delivered.push(target),
            Err(err) => {
                tracing::debug!(%target, ?err, "pool replica not delivered");
                report.failed.push((target, err));
            }
        }
    }
    report
}

/// Hook (the brain keeper, after each tick): runs [`sync_once`] in its own task unless one still
/// runs, so a slow desktop never holds up the brain lease's renewal.
pub(crate) fn kick(host: &Host) {
    let state = host.inner.bot.state();
    if !state.pool_on.load(Ordering::Relaxed)
        || state.pool_sync_running.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let h = host.clone();
    let task = tokio::spawn(async move {
        let report = sync_once(&h, &MeshLink(h.clone())).await;
        if !report.failed.is_empty() {
            tracing::debug!(?report, "pool replica sync");
        }
        h.inner
            .bot
            .state()
            .pool_sync_running
            .store(false, Ordering::Release);
    });
    host.track(&task);
}

// ------------------------------------------------------------------ Stand-in

fn default_face() -> BotFace {
    BotFace {
        shape: "goat".to_owned(),
        color: "#0169CC".to_owned(),
        goat: false,
    }
}

/// Replaces the stand-in's notes file with the replica's (an empty file when the main bot has
/// none: notes the person withdrew there never stay here). Notes the replica does not carry
/// (`memoryOmitted`: too large or unreadable there) are unknown, so the stand-in keeps its own.
fn seed_memory(host: &Host, replica: &PoolReplica) -> Result<(), String> {
    if replica.memory_omitted {
        tracing::warn!(
            "pool: the replica does not carry the main bot's notes; the stand-in keeps its own"
        );
        return Ok(());
    }
    let path = notes::resolved_notes_path(&host.options().data_dir, STANDIN_BOT_ID);
    let text = replica.memory.clone().unwrap_or_default();
    if replica.memory.is_none() && !path.exists() {
        return Ok(());
    }
    let _writer = NOTES_LOCK.lock().expect("notes lock");
    let current = notes::list(&path).map_err(|e| e.to_string())?.revision;
    notes::write(&path, &text, current.as_deref()).map_err(|e| format!("{e:?}"))
}

/// Starts (`held`: this machine holds the brain while the main bot lives elsewhere) or stops the
/// stand-in. Answers whether it stands in now.
async fn standin_step(
    host: &Host,
    journal: &JoinJournal,
    main: &MainRef,
    held: Option<&HeldBrain>,
) -> Result<bool, String> {
    let stands_in =
        journal.main_elsewhere() && pool_brain::brain_role(journal) == PoolRole::Desktop;
    match held {
        Some(h) if stands_in => activate(host, main, h.fence).await,
        _ => {
            deactivate(host).await?;
            Ok(false)
        }
    }
}

async fn activate(host: &Host, main: &MainRef, fence: u64) -> Result<bool, String> {
    let data_dir = host.options().data_dir.clone();
    let _one = host.inner.bot.state().pool_sync.lock().await;
    let mut file = read_file(&data_dir).map_err(|e| e.to_string())?;
    let mut dirty = false;
    if file.floor < fence {
        // From now on no replica under an older lease replaces what this machine answers with.
        file.floor = fence;
        dirty = true;
    }
    let Some(replica) = file.replica.clone().filter(|r| r.bot_id == main.bot_id) else {
        if dirty {
            write_file(&data_dir, &file).map_err(|e| e.to_string())?;
        }
        drop(_one);
        deactivate(host).await?;
        tracing::warn!(
            main = %main.bot_id,
            "pool: this machine holds the brain but has no replica of the main bot; no stand-in answers"
        );
        return Ok(false);
    };
    let id = BotId::new(STANDIN_BOT_ID);
    let mark = Mark::of(&replica);
    let profile = &replica.profile;
    let face = profile.face.clone().unwrap_or_else(default_face);
    let existing = host.bot(&id);
    if existing.is_none() {
        registry::create_bot_with_id(
            host,
            id.clone(),
            profile.name.clone(),
            profile.purpose.clone(),
            face.clone(),
            registry::initial_main_bot_selection(host),
            BotRole::Main,
            profile.instructions.clone(),
        )
        .map_err(|e| e.to_string())?;
    }
    if file.seeded != Some(mark) {
        seed_memory(host, &replica)?;
        let seeded = registry::update_bot_if(host, &id, |b| {
            b.name = profile.name.clone();
            b.purpose = profile.purpose.clone();
            b.instructions = profile.instructions.clone();
            b.face = registry::face_for(&BotRole::Main, face.clone());
            true
        })
        .map_err(|e| e.to_string())?
        .ok_or("the stand-in vanished")?;
        // Its next message starts a fresh session briefed with this replica.
        super::brief::forget_record(host, &seeded).map_err(|e| e.to_string())?;
        file.seeded = Some(mark);
        dirty = true;
    }
    if dirty {
        write_file(&data_dir, &file).map_err(|e| e.to_string())?;
    }
    drop(_one);
    let bot = host.bot(&id).ok_or("the stand-in vanished")?;
    if bot.role != BotRole::Main {
        // Main while archived first: it is fenced by its id either way, and sends wait for the
        // restore below.
        registry::update_bot_if(host, &id, |b| {
            let change = b.role != BotRole::Main;
            b.role = BotRole::Main;
            change
        })
        .map_err(|e| e.to_string())?;
    }
    if bot.archived_at.is_some() {
        super::commands::restore_bot(host, &id)
            .await
            .map_err(|e| e.message)?;
    }
    if existing.as_ref().is_none_or(|b| b.archived_at.is_some()) {
        tracing::info!(main = %main.bot_id, fence, "pool: the stand-in answers for the main bot");
    }
    Ok(true)
}

/// The stand-in becomes an archived member: its runs stop and its queue is held.
async fn deactivate(host: &Host) -> Result<(), String> {
    let id = BotId::new(STANDIN_BOT_ID);
    let Some(bot) = host.bot(&id) else {
        return Ok(());
    };
    if bot.role != BotRole::Main && bot.archived_at.is_some() {
        return Ok(());
    }
    if bot.role == BotRole::Main {
        registry::update_bot_if(host, &id, |b| {
            let change = b.role == BotRole::Main;
            b.role = BotRole::Member;
            change
        })
        .map_err(|e| e.to_string())?;
    }
    super::commands::archive_bot(host, &id)
        .await
        .map_err(|e| e.message)?;
    tracing::info!("pool: the stand-in stopped answering; the brain is elsewhere");
    Ok(())
}

/// Hook (host start with the Pool off): a stand-in an earlier run left answering becomes an
/// archived member (its writes are refused meanwhile, `pool_brain::output_allowed`). A machine
/// that never stood in has none, so nothing runs.
pub(crate) fn retire_when_off(host: &Host) {
    let active = host
        .bot(&BotId::new(STANDIN_BOT_ID))
        .is_some_and(|b| b.role == BotRole::Main || b.archived_at.is_none());
    if !active {
        return;
    }
    let h = host.clone();
    let task = tokio::spawn(async move {
        if let Err(err) = deactivate(&h).await {
            tracing::warn!(%err, "pool: the stand-in was not retired with the Pool off");
        }
    });
    host.track(&task);
}

/// Hook (the session brief's recent conversation): for the stand-in, the replicated
/// conversation followed by its own; for the Pool main bot on its own machine after it took in a
/// stand-in's replica, that replica's conversation merged with its own. Oldest first (the brief
/// keeps the newest that fit its budget). None for any other bot, a chat tab, or the Pool off.
pub(crate) fn replicated_tail(
    host: &Host,
    bot: &BotProfile,
    exclude: &[InputId],
) -> Option<Vec<Said>> {
    let primary_chat = || {
        host.bot(&bot.bot_id)
            .is_some_and(|b| b.session_thread_id == bot.session_thread_id)
    };
    // A chat tab has its own conversation: only the primary chat continues the replicated one.
    if !primary_chat() {
        return None;
    }
    let replicated = if is_standin(&bot.bot_id) {
        read_file(&host.options().data_dir)
            .ok()
            .and_then(|f| f.replica)
            .map(|r| r.conversation)
            .unwrap_or_default()
    } else if bot.role == BotRole::Main && host.inner.bot.state().pool_on.load(Ordering::Relaxed) {
        let journal = read_journal(&host.options().data_dir).ok()?;
        let (main, me) = (journal.main?, journal.machine?);
        if main.machine != me || main.bot_id != bot.bot_id.as_str() {
            return None;
        }
        absorbed_base(host, &main, &me)?.conversation
    } else {
        return None;
    };
    let (own, _) = read_messages(
        host,
        &bot.session_thread_id,
        exclude,
        POOL_REPLICA_MAX_MESSAGES,
        POOL_REPLICA_MAX_CONVERSATION_BYTES,
    );
    let (merged, _) = merge_messages(&replicated, own);
    Some(
        merged
            .into_iter()
            .map(|m| match m.role {
                PoolReplicaRole::Person => Said::Person(m.text),
                PoolReplicaRole::Bot => Said::Bot(m.text),
            })
            .collect(),
    )
}

#[cfg(test)]
#[path = "pool_sync_tests.rs"]
mod tests;
