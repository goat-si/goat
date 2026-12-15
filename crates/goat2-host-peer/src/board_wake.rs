//! Durable stores of remote board push wakes (Board W2 C05, P0-06), one pair per data dir under
//! `board-mesh/`. The sender's [BoardWakeOutbox] keeps a wake from before it is sent until the receiver
//! answers, with bounded retry, expiry and a dead-letter list; the receiver's [BoardWakeReceipts] keeps
//! the wakes it delivered (written before it answers), so a lost answer, a resend or a restart never
//! wakes a thread twice. Every call reads and rewrites its file under a per-file lock (an atomic
//! replace), so any handle, and the host after a restart, sees the same state. A file that cannot be
//! read is never overwritten: its calls fail until a person looks at it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use goat2_contracts::{BoardId, ThreadId};
use goat2_host_api::{ErrorCode, SurfaceResult};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::rpc::BoardPushWake;

/// Folder of the two files, under the host's data dir.
pub const BOARD_WAKE_DIR: &str = "board-mesh";
const OUTBOX_FILE: &str = "outbox.json";
const RECEIPTS_FILE: &str = "receipts.json";
const FORMAT: u32 = 1;
/// Sends of one wake before it is dead-lettered (about an hour at the longest backoff).
pub const MAX_ATTEMPTS: u32 = 64;
/// Wakes waiting to be sent; a full outbox refuses more (the store still holds them, so the next
/// reconciliation offers them again).
pub const MAX_PENDING: usize = 4096;
/// Dead letters kept for inspection (oldest go first).
pub const MAX_DEAD: usize = 512;
/// Receipts kept; past this the oldest go first.
pub const MAX_RECEIPTS: usize = 16_384;
/// How long a receipt outlives its wake's expiry.
pub const RECEIPT_HOLD_MS: u64 = 24 * 60 * 60 * 1000;
const BACKOFF_MS: [u64; 7] = [1_000, 2_000, 4_000, 8_000, 15_000, 30_000, 60_000];

fn file_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(path.to_path_buf())
        .or_default()
        .clone()
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn load<T: DeserializeOwned + Default + Versioned>(path: &Path) -> io::Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let value: T = serde_json::from_slice(&bytes)
                .map_err(|_| invalid("unreadable board wake file"))?;
            if value.version() > FORMAT {
                return Err(invalid("board wake file from a newer GOAT"));
            }
            Ok(value)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

fn save(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| invalid("board wake file has no folder"))?;
    std::fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec(value).map_err(|_| invalid("cannot encode board wakes"))?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

trait Versioned {
    fn version(&self) -> u32;
}

/// Why a wake left the outbox without reaching its thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeadReason {
    /// Its waiter or mention expired before an answer.
    Expired,
    /// The receiving machine lost the right to this machine's dispatch.
    Revoked,
    /// The receiver refused it for good (unknown thread, no launch binding).
    Refused,
    /// The receiver has seen a newer Hub authority for the board.
    Stale,
    /// The receiver does not serve boards; nothing was sent.
    Unsupported,
    /// [MAX_ATTEMPTS] sends without an answer.
    Attempts,
    /// The board no longer wants it (the waiter closed, the member left, the board was deleted).
    Withdrawn,
    /// This machine no longer holds the Hub authority for the board.
    Superseded,
}

/// One wake to send to the machine `node`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutboxEntry {
    pub node: String,
    pub wake: BoardPushWake,
    pub attempts: u32,
    pub next_at_ms: u64,
    pub queued_at_ms: u64,
}

/// A wake that left the outbox unanswered, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeadWake {
    pub node: String,
    pub wake: BoardPushWake,
    pub reason: DeadReason,
    pub attempts: u32,
    pub at_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OutboxFile {
    #[serde(default)]
    v: u32,
    #[serde(default)]
    pending: BTreeMap<String, OutboxEntry>,
    #[serde(default)]
    dead: Vec<DeadWake>,
}

impl Versioned for OutboxFile {
    fn version(&self) -> u32 {
        self.v
    }
}

impl OutboxFile {
    fn bury(&mut self, entry: OutboxEntry, reason: DeadReason, at_ms: u64) -> DeadWake {
        let dead = DeadWake {
            node: entry.node,
            wake: entry.wake,
            reason,
            attempts: entry.attempts,
            at_ms,
        };
        self.dead.push(dead.clone());
        let over = self.dead.len().saturating_sub(MAX_DEAD);
        self.dead.drain(..over);
        dead
    }
}

/// The sender's durable outbox of push wakes.
#[derive(Debug, Clone)]
pub struct BoardWakeOutbox {
    path: PathBuf,
}

impl BoardWakeOutbox {
    /// The outbox of the host whose data dir is `data_dir`. Touches nothing on disk.
    pub fn at(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(BOARD_WAKE_DIR).join(OUTBOX_FILE),
        }
    }

    fn edit<R>(&self, f: impl FnOnce(&mut OutboxFile) -> (R, bool)) -> io::Result<R> {
        let lock = file_lock(&self.path);
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut file: OutboxFile = load(&self.path)?;
        let (result, changed) = f(&mut file);
        if changed {
            file.v = FORMAT;
            save(&self.path, &file)?;
        }
        Ok(result)
    }

    /// Keeps `wake` for `node` (durable before this returns). False when it is already pending or
    /// dead-lettered, or invalid; an error when the outbox is full or cannot be written.
    pub fn enqueue(&self, node: &str, wake: BoardPushWake, now_ms: u64) -> io::Result<bool> {
        if !wake.valid() || node.is_empty() {
            return Ok(false);
        }
        self.edit(|file| {
            if file.pending.contains_key(&wake.wake_id)
                || file.dead.iter().any(|d| d.wake.wake_id == wake.wake_id)
            {
                return (Ok(false), false);
            }
            if file.pending.len() >= MAX_PENDING {
                return (Err(invalid("board wake outbox is full")), false);
            }
            let entry = OutboxEntry {
                node: node.to_owned(),
                wake,
                attempts: 0,
                next_at_ms: now_ms,
                queued_at_ms: now_ms,
            };
            file.pending.insert(entry.wake.wake_id.clone(), entry);
            (Ok(true), true)
        })?
    }

    /// Wakes whose next send is due, oldest first.
    pub fn due(&self, now_ms: u64) -> io::Result<Vec<OutboxEntry>> {
        let mut due: Vec<_> = self.edit(|file| {
            let due = file
                .pending
                .values()
                .filter(|e| e.next_at_ms <= now_ms)
                .cloned()
                .collect();
            (due, false)
        })?;
        due.sort_by_key(|e| (e.next_at_ms, e.queued_at_ms));
        Ok(due)
    }

    /// The receiver answered: the wake leaves the outbox. None when it was not pending.
    pub fn acked(&self, wake_id: &str) -> io::Result<Option<OutboxEntry>> {
        self.edit(|file| {
            let removed = file.pending.remove(wake_id);
            let changed = removed.is_some();
            (removed, changed)
        })
    }

    /// A send got no usable answer: the next one waits longer. After [MAX_ATTEMPTS] sends the wake is
    /// dead-lettered and its reason returned.
    pub fn retry(&self, wake_id: &str, now_ms: u64) -> io::Result<Option<DeadReason>> {
        self.edit(|file| {
            let Some(entry) = file.pending.get_mut(wake_id) else {
                return (None, false);
            };
            entry.attempts = entry.attempts.saturating_add(1);
            if entry.attempts >= MAX_ATTEMPTS {
                if let Some(entry) = file.pending.remove(wake_id) {
                    file.bury(entry, DeadReason::Attempts, now_ms);
                }
                return (Some(DeadReason::Attempts), true);
            }
            let step = BACKOFF_MS[(entry.attempts as usize - 1).min(BACKOFF_MS.len() - 1)];
            entry.next_at_ms = now_ms.saturating_add(step);
            (None, true)
        })
    }

    /// Moves a pending wake to the dead letters.
    pub fn dead_letter(
        &self,
        wake_id: &str,
        reason: DeadReason,
        now_ms: u64,
    ) -> io::Result<Option<DeadWake>> {
        self.edit(|file| match file.pending.remove(wake_id) {
            Some(entry) => (Some(file.bury(entry, reason, now_ms)), true),
            None => (None, false),
        })
    }

    /// Dead-letters every expired wake, then every wake `judge` gives a reason for.
    pub fn sweep(
        &self,
        now_ms: u64,
        mut judge: impl FnMut(&OutboxEntry) -> Option<DeadReason>,
    ) -> io::Result<Vec<DeadWake>> {
        self.edit(|file| {
            let verdicts: Vec<_> = file
                .pending
                .values()
                .filter_map(|e| {
                    if e.wake.expires_at_ms <= now_ms {
                        Some((e.wake.wake_id.clone(), DeadReason::Expired))
                    } else {
                        judge(e).map(|reason| (e.wake.wake_id.clone(), reason))
                    }
                })
                .collect();
            let mut dead = Vec::new();
            for (id, reason) in verdicts {
                if let Some(entry) = file.pending.remove(&id) {
                    dead.push(file.bury(entry, reason, now_ms));
                }
            }
            let changed = !dead.is_empty();
            (dead, changed)
        })
    }

    pub fn pending(&self) -> io::Result<Vec<OutboxEntry>> {
        self.edit(|file| (file.pending.values().cloned().collect(), false))
    }

    pub fn dead(&self) -> io::Result<Vec<DeadWake>> {
        self.edit(|file| (file.dead.clone(), false))
    }

    /// The pending wakes of these boards, for a Hub move (they stay here until the move commits).
    pub fn export(&self, boards: &BTreeSet<BoardId>) -> io::Result<Vec<OutboxEntry>> {
        Ok(self
            .pending()?
            .into_iter()
            .filter(|e| boards.contains(&e.wake.board_id))
            .collect())
    }

    /// Adds moved wakes that are not pending here, all or none: an invalid wake, or more than the
    /// outbox can hold, is an error and nothing is added (a replay of the same move adds nothing
    /// new). A moved wake this outbox once dead-lettered is pending again: the source still had
    /// it, so it leaves the dead letters. Returns how many were added.
    pub fn import(&self, entries: Vec<OutboxEntry>) -> io::Result<usize> {
        self.edit(|file| {
            let fresh: Vec<_> = entries
                .into_iter()
                .filter(|e| !file.pending.contains_key(&e.wake.wake_id))
                .collect();
            if fresh.iter().any(|e| !e.wake.valid()) {
                return (Err(invalid("invalid moved board wake")), false);
            }
            if file.pending.len() + fresh.len() > MAX_PENDING {
                return (
                    Err(invalid("board wake outbox cannot hold the moved wakes")),
                    false,
                );
            }
            let added = fresh.len();
            for entry in fresh {
                file.dead.retain(|d| d.wake.wake_id != entry.wake.wake_id);
                file.pending.insert(entry.wake.wake_id.clone(), entry);
            }
            (Ok(added), added > 0)
        })?
    }

    /// Drops the pending wakes of boards this machine handed to another Hub (as superseded dead letters).
    pub fn release(&self, boards: &BTreeSet<BoardId>, now_ms: u64) -> io::Result<usize> {
        self.sweep(now_ms, |e| {
            boards
                .contains(&e.wake.board_id)
                .then_some(DeadReason::Superseded)
        })
        .map(|dead| dead.len())
    }
}

/// What the receiver does with an arriving wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeAdmission {
    /// Not seen: deliver it, then [BoardWakeReceipts::record] it before answering.
    Fresh,
    /// Delivered before: answer again without delivering.
    Duplicate,
    /// Sent under an older Hub authority than one already seen for its scope: refuse it.
    Stale,
}

/// One delivered wake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeReceipt {
    pub thread_id: ThreadId,
    pub keep_until_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReceiptsFile {
    #[serde(default)]
    v: u32,
    #[serde(default)]
    seen: BTreeMap<String, WakeReceipt>,
    /// Highest Hub authority generation seen, by scope.
    #[serde(default)]
    authority: BTreeMap<String, u64>,
}

impl Versioned for ReceiptsFile {
    fn version(&self) -> u32 {
        self.v
    }
}

/// The receiver's durable record of delivered wakes.
#[derive(Debug, Clone)]
pub struct BoardWakeReceipts {
    path: PathBuf,
}

impl BoardWakeReceipts {
    pub fn at(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(BOARD_WAKE_DIR).join(RECEIPTS_FILE),
        }
    }

    fn edit<R>(&self, f: impl FnOnce(&mut ReceiptsFile) -> (R, bool)) -> io::Result<R> {
        let lock = file_lock(&self.path);
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut file: ReceiptsFile = load(&self.path)?;
        let (result, changed) = f(&mut file);
        if changed {
            file.v = FORMAT;
            save(&self.path, &file)?;
        }
        Ok(result)
    }

    pub fn check(&self, wake: &BoardPushWake) -> io::Result<WakeAdmission> {
        self.edit(|file| {
            let stale = wake.authority.as_ref().is_some_and(|a| {
                file.authority
                    .get(&a.scope)
                    .is_some_and(|seen| a.generation < *seen)
            });
            let admission = if stale {
                WakeAdmission::Stale
            } else if file.seen.contains_key(&wake.wake_id) {
                WakeAdmission::Duplicate
            } else {
                WakeAdmission::Fresh
            };
            (admission, false)
        })
    }

    /// Records a delivered wake and its authority (durable before this returns), dropping receipts
    /// past their hold.
    pub fn record(&self, wake: &BoardPushWake, now_ms: u64) -> io::Result<()> {
        self.edit(|file| {
            file.seen.retain(|_, r| r.keep_until_ms > now_ms);
            file.seen.insert(
                wake.wake_id.clone(),
                WakeReceipt {
                    thread_id: wake.thread_id.clone(),
                    keep_until_ms: wake
                        .expires_at_ms
                        .max(now_ms)
                        .saturating_add(RECEIPT_HOLD_MS),
                },
            );
            while file.seen.len() > MAX_RECEIPTS {
                let oldest = file
                    .seen
                    .iter()
                    .min_by_key(|(_, r)| r.keep_until_ms)
                    .map(|(k, _)| k.clone());
                match oldest {
                    Some(key) => file.seen.remove(&key),
                    None => break,
                };
            }
            if let Some(a) = &wake.authority {
                let seen = file.authority.entry(a.scope.clone()).or_default();
                *seen = (*seen).max(a.generation);
            }
            ((), true)
        })
    }

    pub fn len(&self) -> io::Result<usize> {
        self.edit(|file| (file.seen.len(), false))
    }

    pub fn is_empty(&self) -> io::Result<bool> {
        self.len().map(|n| n == 0)
    }

    /// The receipts of these threads, for a Hub move.
    pub fn export(&self, threads: &BTreeSet<ThreadId>) -> io::Result<Vec<(String, WakeReceipt)>> {
        self.edit(|file| {
            let rows = file
                .seen
                .iter()
                .filter(|(_, r)| threads.contains(&r.thread_id))
                .map(|(k, r)| (k.clone(), r.clone()))
                .collect();
            (rows, false)
        })
    }

    /// Adds moved receipts (already renamed for their new thread ids).
    pub fn import(&self, rows: Vec<(String, WakeReceipt)>) -> io::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        self.edit(|file| {
            for (key, receipt) in rows {
                file.seen.entry(key).or_insert(receipt);
            }
            ((), true)
        })
    }
}

/// One push wake at a time is checked, delivered and recorded on this machine, so a resend racing
/// its original can never pass the receipt check twice.
static RECEIVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn on_receipts<T: Send + 'static>(
    receipts: BoardWakeReceipts,
    op: impl FnOnce(&BoardWakeReceipts) -> io::Result<T> + Send + 'static,
) -> Result<T, SurfaceResult> {
    let failed =
        |message: String| SurfaceResult::err(ErrorCode::Internal, "internal", message, true);
    match tokio::task::spawn_blocking(move || op(&receipts)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(failed(format!("board wake receipts unavailable: {error}"))),
        Err(_) => Err(failed("board wake receipts interrupted".to_owned())),
    }
}

/// The receiving side of `board_push_wake` for the host whose data dir is `data_dir`. `bound`: the
/// Pen-proved sender may dispatch here and launched `wake.threadId`, which still exists here.
/// `deliver(key, notice)` puts the notice into the thread under `key` unless an input with that key
/// is already there, and answers whether one was. The receipt is written once the thread has the
/// wake and before the answer, so a lost answer, a resend or a restart never wakes it twice.
pub async fn receive_push_wake<F, Fut>(
    data_dir: &Path,
    wake: BoardPushWake,
    bound: bool,
    now_ms: u64,
    deliver: F,
) -> SurfaceResult
where
    F: FnOnce(String, String) -> Fut,
    Fut: Future<Output = Result<bool, SurfaceResult>>,
{
    let refuse =
        |code, reason: &str, message: &str| SurfaceResult::err(code, reason, message, false);
    if !wake.valid() {
        return refuse(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid board wake",
        );
    }
    if wake.expires_at_ms <= now_ms {
        return refuse(
            ErrorCode::InvalidRequest,
            "expired",
            "the board wake expired",
        );
    }
    if !bound {
        return refuse(
            ErrorCode::PermissionDenied,
            "not_authorized",
            "The asking machine did not launch that thread here",
        );
    }
    let _one = RECEIVE.lock().await;
    let receipts = BoardWakeReceipts::at(data_dir);
    let checked = wake.clone();
    match on_receipts(receipts.clone(), move |r| r.check(&checked)).await {
        Ok(WakeAdmission::Fresh) => {}
        Ok(WakeAdmission::Duplicate) => {
            // A resend may come from a newer Hub: its generation is kept before the answer, so a
            // late wake of the older one is refused from now on.
            if let Err(refusal) = on_receipts(receipts, move |r| r.record(&wake, now_ms)).await {
                return refusal;
            }
            return SurfaceResult::ok(json!({"delivered": true, "duplicate": true}));
        }
        Ok(WakeAdmission::Stale) => {
            return refuse(
                ErrorCode::Conflict,
                "stale_generation",
                "A newer Hub already holds this board",
            );
        }
        Err(refusal) => return refusal,
    }
    let key = format!("board-wake:{}", wake.wake_id);
    let already = match deliver(key, wake.notice()).await {
        Ok(already) => already,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) = on_receipts(receipts, move |r| r.record(&wake, now_ms)).await {
        return refusal;
    }
    SurfaceResult::ok(json!({"delivered": true, "duplicate": already}))
}

/// The receipt key of `wake_id` once its thread is renamed from `from` to `to` (a Hub move).
pub fn rethread_wake_id(wake_id: &str, from: &ThreadId, to: &ThreadId) -> Option<String> {
    let (kind, rest) = wake_id.split_once(':')?;
    let rest = rest.strip_prefix(from.as_str())?.strip_prefix(':')?;
    Some(format!("{kind}:{}:{rest}", to.as_str()))
}

#[cfg(test)]
#[path = "board_wake_tests.rs"]
mod tests;
