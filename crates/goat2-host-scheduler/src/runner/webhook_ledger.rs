//! Durable webhook intake state of one task: open coalescing windows, retry counts and claimed
//! replay keys. It lives in two owner-only files under <dataDir>/webhook-intake, and only the worker
//! that currently serves the task writes them.
//!
//! Request bodies are never stored here: they stay in the gateway outbox until a delivery settles, so
//! a lost state file costs a burst its summary and never an event.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use goat2_host_kit::durable_fs::{sync_file_durable, sync_parent_dir, write_file_atomic_with_mode};
use goat2_host_ports::scheduled_tasks::digest_webhook_secret as sha256_hex;
use serde::{Deserialize, Serialize};

use super::HELD_RETRY_MS;
use crate::ScheduleError;

const STATE_DIR: &str = "webhook-intake";
const PRIVATE_FILE: u32 = 0o600;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// How long a replay key is remembered (GOAT 1 parity).
pub(super) const REPLAY_RETENTION_MS: i64 = 7 * DAY_MS;
/// Replay keys remembered per task: seven days at the 60 requests a minute every routine's endpoint
/// is registered with. Past it the oldest go early, which beats refusing new events.
const MAX_REPLAY_KEYS: usize = 7 * 24 * 60 * 60;
/// Expired keys are dropped each time a task's key count reaches a multiple of this.
const PRUNE_EVERY: usize = 1_000;
/// Events of one burst kept with their time and payload summary; the rest are only counted.
pub(super) const MAX_BURST_EVENTS: usize = 20;
/// Failed attempts before a delivery is given up.
pub(super) const MAX_ATTEMPTS: u32 = 5;
/// How long a failing delivery is retried when the task sets no maxDeliveryAgeMinutes.
pub(super) const DEFAULT_RETRY_WINDOW_MS: i64 = 15 * 60 * 1000;
const RETRY_BASE_MS: i64 = if cfg!(test) { 5 } else { 1_000 };
const MAX_RETRY_MS: i64 = 60_000;
/// A wall clock this far behind a window's start was moved back: the window fires instead of
/// waiting for the clock to catch up.
const CLOCK_STEP_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BurstEvent {
    pub(super) id: String,
    pub(super) received_at_ms: i64,
    pub(super) summary: String,
}

/// Deliveries with one coalesce key, waiting to run as one. The first one (holder) gives the run its
/// identity, the latest one its request; both outbox rows stay until the run was handed over.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Window {
    pub(super) holder: String,
    pub(super) latest: String,
    pub(super) opened_at_ms: i64,
    pub(super) due_at_ms: i64,
    pub(super) last_at_ms: i64,
    pub(super) count: u64,
    pub(super) events: Vec<BurstEvent>,
}

impl Window {
    pub(super) fn open(event: BurstEvent, window_ms: i64) -> Self {
        Self {
            holder: event.id.clone(),
            latest: event.id.clone(),
            opened_at_ms: event.received_at_ms,
            due_at_ms: event.received_at_ms.saturating_add(window_ms),
            last_at_ms: event.received_at_ms,
            count: 1,
            events: vec![event],
        }
    }

    fn join(&mut self, event: BurstEvent) {
        self.latest.clone_from(&event.id);
        self.last_at_ms = event.received_at_ms;
        self.count += 1;
        self.events.push(event);
        if self.events.len() > MAX_BURST_EVENTS {
            self.events.remove(0);
        }
    }

    pub(super) fn is_due(&self, now_ms: i64) -> bool {
        now_ms >= self.due_at_ms || now_ms.saturating_add(CLOCK_STEP_MS) < self.opened_at_ms
    }
}

/// Failures of one delivery so far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Retry {
    /// Failed attempts. Waiting for another run of the same task is not one.
    pub(super) attempts: u32,
    pub(super) first_at_ms: i64,
    pub(super) next_at_ms: i64,
    pub(super) limit_ms: i64,
    pub(super) error: String,
}

impl Retry {
    pub(super) fn exhausted(&self, now_ms: i64) -> bool {
        self.attempts >= MAX_ATTEMPTS || now_ms.saturating_sub(self.first_at_ms) >= self.limit_ms
    }

    /// Why the delivery was given up, for its log row.
    pub(super) fn reason(&self, now_ms: i64) -> String {
        let seconds = now_ms.saturating_sub(self.first_at_ms).max(0) / 1000;
        let tried = match self.attempts {
            0 => String::new(),
            n => format!("{n} attempts over "),
        };
        format!("gave up after {tried}{seconds} s: {}", self.error)
    }
}

/// What a try says about its delivery when it started nothing.
#[derive(Debug, Clone, Copy)]
pub(super) enum Miss {
    Failed,
    /// The task was busy, which only uses up time.
    Busy,
    /// A person has to answer macOS first, which can take days. The time counts from since_ms, when the delivery could
    /// have run: if each one had a wait of its own, those behind it would fill the outbox that every task shares.
    Held {
        since_ms: i64,
    },
}

/// Delay after failed attempt number attempts: 1, 5, 25 and 60 seconds.
fn backoff_ms(attempts: u32) -> i64 {
    RETRY_BASE_MS
        .saturating_mul(5_i64.saturating_pow(attempts.saturating_sub(1)))
        .min(MAX_RETRY_MS)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct State {
    windows: BTreeMap<String, Window>,
    retries: BTreeMap<String, Retry>,
}

/// One claimed replay key: the delivery that brought it and, for an event that joined a burst, the
/// delivery whose run it counts for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Claim {
    #[serde(rename = "d")]
    pub(super) delivery: String,
    #[serde(rename = "o", default, skip_serializing_if = "Option::is_none")]
    pub(super) joined: Option<String>,
    #[serde(rename = "t")]
    pub(super) at_ms: i64,
}

impl Claim {
    fn owner(&self) -> &str {
        self.joined.as_deref().unwrap_or(&self.delivery)
    }
}

/// A line of the append-only replay journal.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum JournalLine {
    Claim {
        k: String,
        #[serde(flatten)]
        claim: Claim,
    },
    Release {
        release: String,
    },
}

pub(super) struct Ledger {
    dir: PathBuf,
    stem: String,
    state: State,
    replay: HashMap<String, Claim>,
    journal_lines: usize,
    /// The journal ends in a torn or failed write: rewrite it whole instead of appending.
    journal_torn: bool,
    /// A state file exists and could not be read. Dedupe decisions are refused until it can be.
    unreadable: Option<String>,
}

fn io_error(what: &str, err: &std::io::Error) -> ScheduleError {
    ScheduleError::Internal(format!("webhook intake state: cannot {what}: {err}"))
}

fn read_optional(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn stem(task_id: &str) -> String {
    sha256_hex(task_id)[..32].to_owned()
}

impl Ledger {
    pub(super) fn load(data_dir: &Path, task_id: &str) -> Self {
        let mut ledger = Self {
            dir: data_dir.join(STATE_DIR),
            stem: stem(task_id),
            state: State::default(),
            replay: HashMap::new(),
            journal_lines: 0,
            journal_torn: false,
            unreadable: None,
        };
        match read_optional(&ledger.state_path()) {
            Ok(None) => {}
            Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
                Ok(state) => ledger.state = state,
                // The held rows are still in the outbox and open their windows again.
                Err(err) => tracing::warn!(%err, "webhook intake state is damaged; starting over"),
            },
            Err(err) => ledger.unreadable = Some(err.to_string()),
        }
        match read_optional(&ledger.journal_path()) {
            Ok(None) => {}
            Ok(Some(bytes)) => ledger.read_journal(&bytes),
            Err(err) => ledger.unreadable = Some(err.to_string()),
        }
        ledger
    }

    /// Loads the files again after they could not be read, keeping what is only in memory.
    pub(super) fn reload(self, data_dir: &Path, task_id: &str) -> Self {
        let mut fresh = Self::load(data_dir, task_id);
        for (id, retry) in self.state.retries {
            fresh.state.retries.entry(id).or_insert(retry);
        }
        fresh
    }

    fn read_journal(&mut self, bytes: &[u8]) {
        self.journal_torn = bytes.last().is_some_and(|last| *last != b'\n');
        for line in String::from_utf8_lossy(bytes).lines() {
            self.journal_lines += 1;
            match serde_json::from_str(line) {
                Ok(JournalLine::Claim { k, claim }) => {
                    self.replay.insert(k, claim);
                }
                Ok(JournalLine::Release { release }) => {
                    self.replay.retain(|_, claim| claim.owner() != release);
                }
                Err(_) => self.journal_torn = true,
            }
        }
    }

    fn state_path(&self) -> PathBuf {
        self.dir.join(format!("{}.json", self.stem))
    }

    fn journal_path(&self) -> PathBuf {
        self.dir.join(format!("{}.replay.jsonl", self.stem))
    }

    /// Whether the files could not be read; the next use loads them again.
    pub(super) fn is_unreadable(&self) -> bool {
        self.unreadable.is_some()
    }

    /// Fails when a state file could not be read: a dedupe answer would be a guess.
    pub(super) fn readable(&self) -> Result<(), ScheduleError> {
        match &self.unreadable {
            None => Ok(()),
            Some(err) => Err(ScheduleError::Internal(format!(
                "webhook intake state is unreadable: {err}"
            ))),
        }
    }

    fn ensure_dir(&self) -> std::io::Result<()> {
        if self.dir.is_dir() {
            return Ok(());
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.dir)?;
        self.dir.parent().map_or(Ok(()), sync_parent_dir)
    }

    /// Applies change to the windows and retries and stores them; a failed write undoes it.
    fn update(&mut self, change: impl FnOnce(&mut State)) -> Result<(), ScheduleError> {
        self.readable()?;
        let before = self.state.clone();
        change(&mut self.state);
        let written = if self.state.windows.is_empty() && self.state.retries.is_empty() {
            match std::fs::remove_file(self.state_path()) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
                _ => Ok(()),
            }
        } else {
            self.ensure_dir().and_then(|()| {
                let bytes = serde_json::to_vec(&self.state).map_err(std::io::Error::other)?;
                write_file_atomic_with_mode(&self.state_path(), &bytes, PRIVATE_FILE)
            })
        };
        written.map_err(|err| {
            self.state = before;
            io_error("store windows and retries", &err)
        })
    }

    pub(super) fn windows(&self) -> &BTreeMap<String, Window> {
        &self.state.windows
    }

    /// Whether delivery id waits in the outbox for its window.
    pub(super) fn holds(&self, id: &str) -> bool {
        self.state
            .windows
            .values()
            .any(|w| w.holder == id || w.latest == id)
    }

    /// Whether a later event of its burst already replaced delivery id.
    pub(super) fn superseded(&self, id: &str) -> bool {
        !self.holds(id)
            && self
                .state
                .windows
                .values()
                .any(|w| w.events.iter().any(|event| event.id == id))
    }

    pub(super) fn open_window(&mut self, key: &str, window: Window) -> Result<(), ScheduleError> {
        self.update(|state| {
            state.windows.insert(key.to_owned(), window);
        })
    }

    pub(super) fn join_window(
        &mut self,
        key: &str,
        event: BurstEvent,
    ) -> Result<(), ScheduleError> {
        self.update(|state| {
            if let Some(window) = state.windows.get_mut(key) {
                window.join(event);
            }
        })
    }

    pub(super) fn close_window(&mut self, key: &str) -> Result<(), ScheduleError> {
        if !self.state.windows.contains_key(key) {
            return Ok(());
        }
        self.update(|state| {
            state.windows.remove(key);
        })
    }

    pub(super) fn retry(&self, id: &str) -> Option<&Retry> {
        self.state.retries.get(id)
    }

    pub(super) fn has_retries(&self) -> bool {
        !self.state.retries.is_empty()
    }

    /// Counts one failure of delivery id.
    pub(super) fn note_failure(
        &mut self,
        id: &str,
        error: &str,
        miss: Miss,
        limit_ms: i64,
        now_ms: i64,
    ) {
        let mut retry = self.retry(id).cloned().unwrap_or(Retry {
            attempts: 0,
            first_at_ms: now_ms,
            next_at_ms: now_ms,
            limit_ms,
            error: String::new(),
        });
        let was_exhausted = retry.exhausted(now_ms);
        retry.limit_ms = limit_ms;
        error.clone_into(&mut retry.error);
        let delay = match miss {
            Miss::Failed => {
                retry.attempts = retry.attempts.saturating_add(1);
                backoff_ms(retry.attempts)
            }
            Miss::Busy => RETRY_BASE_MS,
            Miss::Held { since_ms } => {
                retry.first_at_ms = retry.first_at_ms.min(since_ms);
                HELD_RETRY_MS
            }
        };
        // The last failure is settled at once; a settlement that fails itself waits.
        let settle_now = retry.exhausted(now_ms) && !was_exhausted;
        retry.next_at_ms = now_ms.saturating_add(if settle_now { 0 } else { delay });
        let kept = retry.clone();
        if let Err(err) = self.update(|state| {
            state.retries.insert(id.to_owned(), retry);
        }) {
            tracing::warn!(%err, "webhook retry count kept in memory only");
            self.state.retries.insert(id.to_owned(), kept);
        }
    }

    pub(super) fn clear_retry(&mut self, id: &str) {
        if self.state.retries.contains_key(id)
            && let Err(err) = self.update(|state| {
                state.retries.remove(id);
            })
        {
            tracing::warn!(%err, "webhook retry count not removed from disk");
            self.state.retries.remove(id);
        }
    }

    /// The live claim on replay key key, if any.
    pub(super) fn claimed(&self, key: &str, now_ms: i64) -> Option<&Claim> {
        self.replay
            .get(key)
            .filter(|claim| now_ms.saturating_sub(claim.at_ms) < REPLAY_RETENTION_MS)
    }

    pub(super) fn claim(&mut self, key: &str, claim: Claim) -> Result<(), ScheduleError> {
        self.readable()?;
        if self.replay.len() % PRUNE_EVERY == PRUNE_EVERY - 1 {
            self.forget_old(claim.at_ms);
        }
        let line = JournalLine::Claim {
            k: key.to_owned(),
            claim: claim.clone(),
        };
        let before = self.replay.insert(key.to_owned(), claim);
        self.record(&line).map_err(|err| {
            match before {
                Some(before) => self.replay.insert(key.to_owned(), before),
                None => self.replay.remove(key),
            };
            io_error("store a replay key", &err)
        })
    }

    /// Gives back every key claimed for the run of delivery owner, which never started.
    pub(super) fn release(&mut self, owner: &str) -> Result<(), ScheduleError> {
        if !self.replay.values().any(|claim| claim.owner() == owner) {
            return Ok(());
        }
        self.record(&JournalLine::Release {
            release: owner.to_owned(),
        })
        .map_err(|err| io_error("release a replay key", &err))?;
        self.replay.retain(|_, claim| claim.owner() != owner);
        Ok(())
    }

    fn forget_old(&mut self, now_ms: i64) {
        self.replay
            .retain(|_, claim| now_ms.saturating_sub(claim.at_ms) < REPLAY_RETENTION_MS);
        if self.replay.len() >= MAX_REPLAY_KEYS {
            tracing::warn!("webhook replay keys over the limit; the oldest are forgotten early");
            let mut times: Vec<i64> = self.replay.values().map(|claim| claim.at_ms).collect();
            times.sort_unstable();
            let cut = times[times.len() / 10];
            self.replay.retain(|_, claim| claim.at_ms > cut);
        }
    }

    /// Appends one line, or rewrites the journal when it is torn or mostly dead lines.
    fn record(&mut self, line: &JournalLine) -> std::io::Result<()> {
        self.ensure_dir()?;
        let path = self.journal_path();
        if self.journal_torn || self.journal_lines > self.replay.len() * 2 + 1_000 {
            let mut bytes = Vec::new();
            let mut lines = 0;
            for (k, claim) in &self.replay {
                let line = JournalLine::Claim {
                    k: k.clone(),
                    claim: claim.clone(),
                };
                serde_json::to_writer(&mut bytes, &line)?;
                bytes.push(b'\n');
                lines += 1;
            }
            // A release is not in the map yet, so its line still follows; a repeated claim is harmless.
            serde_json::to_writer(&mut bytes, line)?;
            bytes.push(b'\n');
            write_file_atomic_with_mode(&path, &bytes, PRIVATE_FILE)?;
            self.journal_torn = false;
            self.journal_lines = lines + 1;
            return Ok(());
        }
        let mut bytes = serde_json::to_vec(line)?;
        bytes.push(b'\n');
        let created = !path.exists();
        let mut options = std::fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, PRIVATE_FILE);
        let written = options.open(&path).and_then(|mut file| {
            file.write_all(&bytes)?;
            sync_file_durable(&file)?;
            if created {
                sync_parent_dir(&self.dir)
            } else {
                Ok(())
            }
        });
        match written {
            Ok(()) => self.journal_lines += 1,
            Err(_) => self.journal_torn = true,
        }
        written
    }

    /// Removes the files of tasks that no longer exist.
    pub(super) fn sweep<'a>(data_dir: &Path, live_tasks: impl Iterator<Item = &'a str>) {
        let live: HashSet<String> = live_tasks.map(stem).collect();
        let Ok(entries) = std::fs::read_dir(data_dir.join(STATE_DIR)) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let owner = name.trim_start_matches('.').split('.').next();
            if owner.is_some_and(|owner| !live.contains(owner))
                && let Err(err) = std::fs::remove_file(entry.path())
            {
                tracing::warn!(%err, "webhook intake state of a deleted task not removed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(delivery: &str, owner: &str, at_ms: i64) -> Claim {
        Claim {
            delivery: delivery.into(),
            joined: (owner != delivery).then(|| owner.into()),
            at_ms,
        }
    }

    fn event(id: &str, at: i64) -> BurstEvent {
        BurstEvent {
            id: id.into(),
            received_at_ms: at,
            summary: format!("payload {id}"),
        }
    }

    #[test]
    fn replay_keys_last_seven_days_and_a_release_survives_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::load(dir.path(), "t");
        ledger.claim("a", claim("d1", "d1", 0)).unwrap();
        ledger.claim("b", claim("d2", "d1", 0)).unwrap();
        ledger.claim("c", claim("d3", "d3", 0)).unwrap();
        ledger.release("d1").unwrap();
        let ledger = Ledger::load(dir.path(), "t");
        assert_eq!(ledger.claimed("a", 1), None);
        assert_eq!(ledger.claimed("b", 1), None);
        assert!(ledger.claimed("c", REPLAY_RETENTION_MS - 1).is_some());
        assert_eq!(ledger.claimed("c", REPLAY_RETENTION_MS), None);
        assert_eq!(Ledger::load(dir.path(), "other").claimed("c", 1), None);
    }

    #[test]
    fn a_torn_journal_line_loses_neither_older_nor_later_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::load(dir.path(), "t");
        ledger.claim("a", claim("d1", "d1", 0)).unwrap();
        let path = ledger.journal_path();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(br#"{"k":"half","d":"#);
        std::fs::write(&path, bytes).unwrap();
        let mut ledger = Ledger::load(dir.path(), "t");
        ledger.claim("b", claim("d2", "d2", 0)).unwrap();
        let ledger = Ledger::load(dir.path(), "t");
        assert!(ledger.claimed("a", 1).is_some() && ledger.claimed("b", 1).is_some());
    }

    #[test]
    fn a_window_keeps_count_and_times_but_only_the_newest_summaries() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::load(dir.path(), "t");
        ledger
            .open_window("k", Window::open(event("e0", 1_000), 10_000))
            .unwrap();
        for n in 1..=25 {
            ledger
                .join_window("k", event(&format!("e{n}"), 1_000 + n))
                .unwrap();
        }
        let mut ledger = Ledger::load(dir.path(), "t");
        let window = &ledger.windows()["k"];
        assert_eq!((window.count, window.events.len()), (26, MAX_BURST_EVENTS));
        assert_eq!((window.due_at_ms, window.last_at_ms), (11_000, 1_025));
        assert!(ledger.holds("e0") && ledger.holds("e25") && ledger.superseded("e24"));
        ledger.close_window("k").unwrap();
        assert!(Ledger::load(dir.path(), "t").windows().is_empty());
    }

    #[test]
    fn retries_are_bounded_by_attempts_and_a_busy_task_only_by_time() {
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::load(dir.path(), "t");
        for n in 0..MAX_ATTEMPTS {
            assert!(!ledger.retry("d").is_some_and(|r| r.exhausted(0)), "{n}");
            ledger.note_failure("d", "down", Miss::Failed, DEFAULT_RETRY_WINDOW_MS, 0);
        }
        // The count survives a restart.
        let mut ledger = Ledger::load(dir.path(), "t");
        assert!(ledger.retry("d").unwrap().exhausted(0));
        for _ in 0..50 {
            ledger.note_failure("busy", "busy", Miss::Busy, DEFAULT_RETRY_WINDOW_MS, 0);
        }
        let busy = ledger.retry("busy").unwrap();
        assert!(!busy.exhausted(DEFAULT_RETRY_WINDOW_MS - 1));
        assert!(busy.exhausted(DEFAULT_RETRY_WINDOW_MS));
        assert_eq!(busy.reason(900_000), "gave up after 900 s: busy");
    }

    #[test]
    fn a_sweep_keeps_only_the_files_of_live_tasks() {
        let dir = tempfile::tempdir().unwrap();
        for task in ["live", "deleted"] {
            let mut ledger = Ledger::load(dir.path(), task);
            ledger.claim("a", claim("d", "d", 0)).unwrap();
            ledger.note_failure("d", "x", Miss::Failed, 1, 0);
        }
        Ledger::sweep(dir.path(), ["live"].into_iter());
        assert!(Ledger::load(dir.path(), "live").claimed("a", 1).is_some());
        assert_eq!(Ledger::load(dir.path(), "deleted").claimed("a", 1), None);
        assert_eq!(
            std::fs::read_dir(dir.path().join(STATE_DIR))
                .unwrap()
                .count(),
            2
        );
    }

    #[cfg(unix)]
    #[test]
    fn state_files_are_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::load(dir.path(), "t");
        ledger.claim("a", claim("d", "d", 0)).unwrap();
        ledger.note_failure("d", "x", Miss::Failed, 1, 0);
        for path in [ledger.state_path(), ledger.journal_path()] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
