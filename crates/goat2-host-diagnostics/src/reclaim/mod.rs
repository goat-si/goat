//! Automatic and requested removal of what agents leave behind in GOAT's data folder: their temp
//! folders, build caches in their scratch folders, the provider's own logs, and provider conversations
//! nothing names.
//!
//! **What may go.** An entry goes when nothing in it was written, changed or read for its area's
//! limit, or earlier (oldest first, never within a day) while the area is above its high mark or the
//! disk is low, down to the low mark. An entry that is in use, holds a Git checkout, a socket or
//! another file system, or cannot be read completely, stays. Each is moved aside and checked again
//! before it is deleted ([tree]).
//!
//! **It always gets there.** What a pass did is kept in `storage-reclaim.json`, so a restart goes on
//! where the last host stopped. Load holds a pass back at most [MAX_HELD] times in a row, and not at
//! all above the high mark or on a low disk. Memory, heat and stalls hold it longer, but not for ever. An area with work left and no progress for
//! [STALLED_AFTER] passes is a warning in the host diagnostics.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod areas;
mod in_use;
mod refs;
mod schedule;
mod tree;

pub use in_use::{Holder, holder_within, holders};
pub use schedule::{Gate, spawn};

use tree::{NotRemoved, Reads, Tree};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const MIB: u64 = 1024 * 1024;
const STATE_FILE: &str = "storage-reclaim.json";
/// Passes in a row that load may hold back.
pub const MAX_HELD: u32 = 4;
/// Passes in a row with work left and nothing removed before the diagnostics warn.
pub const STALLED_AFTER: u32 = 3;
/// Reading everything that could name a conversation is a scan of many gigabytes: at most this
/// often, and only for this many bytes, unless a person asked. One that failed is tried again sooner.
const REFERENCE_SCAN_EVERY: Duration = DAY;
const REFERENCE_SCAN_RETRY: Duration = DAY;
/// Minimum interval between `in_use` open-file refreshes inside a single deletion loop.
const OPEN_REFRESH_EVERY: Duration = Duration::from_secs(10);
/// Why conversations stay after a scan that could not read everything.
const UNREADABLE: &str = "references_unreadable";
/// An area above its high mark for this long is a warning, whatever keeps it there.
const HIGH_FOR_LONG: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// A thread is tried once a day, so this is the third failure.
const STUCK_FOR_LONG: Duration = Duration::from_secs(2 * 24 * 60 * 60);
/// Where entries came from while they are checked again ([Moves]).
const MOVES_FILE: &str = "storage-reclaim-moves.json";
const REFERENCE_SCAN_MIN_BYTES: u64 = 64 * MIB;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    AgentTemp,
    AgentCaches,
    AgentLogs,
    AgentConversations,
}

/// When entries of an area go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    pub max_idle: Duration,
    /// Never within this time, whatever the sizes.
    pub min_idle: Duration,
    pub high_bytes: u64,
    pub low_bytes: u64,
}

impl Area {
    pub const ALL: [Self; 4] = [
        Self::AgentTemp,
        Self::AgentCaches,
        Self::AgentLogs,
        Self::AgentConversations,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentTemp => "agent_temp",
            Self::AgentCaches => "agent_caches",
            Self::AgentLogs => "agent_logs",
            Self::AgentConversations => "agent_conversations",
        }
    }

    /// The reference scan reads every conversation; its database and write-ahead log show its use.
    fn reads(self) -> Reads {
        if self == Self::AgentConversations {
            Reads::Ignore
        } else {
            Reads::Count
        }
    }

    pub fn rules(self) -> Rules {
        let (high, low) = match self {
            Self::AgentTemp => (1024 * MIB, 512 * MIB),
            Self::AgentCaches => (8192 * MIB, 4096 * MIB),
            Self::AgentLogs => (100 * MIB, 50 * MIB),
            Self::AgentConversations => (8192 * MIB, 4096 * MIB),
        };
        Rules {
            max_idle: 7 * DAY,
            min_idle: DAY,
            high_bytes: high,
            low_bytes: low,
        }
    }
}

/// How a thread uses the provider conversation it runs in.
#[derive(Debug, Clone, Copy)]
pub struct ThreadUse {
    /// A run is active or an engine session is live.
    pub active: bool,
    pub updated: SystemTime,
}

/// What only the host knows. `conversations` must hold the conversation of every thread card.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub conversations: HashMap<String, ThreadUse>,
}

/// What the passes over one area did, kept on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AreaReport {
    /// Unix seconds.
    pub last_pass_at: Option<u64>,
    pub last_progress_at: Option<u64>,
    /// Bytes of the entries that may be removed at some time, before and after the last pass.
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub bytes_reclaimed: u64,
    pub removed: u64,
    /// Entries that should have gone in the last pass and are still there.
    pub remaining: u64,
    /// Why entries stayed, with how many each.
    pub skipped: BTreeMap<String, u64>,
    /// Passes in a row that host pressure held back.
    pub consecutive_skips: u32,
    /// Passes in a row that left work and removed nothing.
    pub consecutive_stalls: u32,
    /// The area was above its high mark after the last pass.
    pub over_high_mark: bool,
    /// Since when, without a break.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over_high_mark_since: Option<u64>,
    /// Threads only: since when some could not be compacted, at least every other day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stuck_since: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_stuck_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_reference_scan_at: Option<u64>,
    /// That scan could not read everything, so nothing is known.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reference_scan_failed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl AreaReport {
    /// Entries past their limit that are actionable now (excluding entries merely waiting for the
    /// next scheduled reference scan cadence or minimum byte threshold).
    pub(super) fn actionable_remaining(&self) -> u64 {
        let deferred = self
            .skipped
            .get("reference_scan_not_due")
            .copied()
            .unwrap_or(0);
        self.remaining.saturating_sub(deferred)
    }

    fn warn(&mut self, area: &str) {
        let why: Vec<String> = self
            .skipped
            .iter()
            .map(|(k, n)| format!("{k}: {n}"))
            .collect();
        self.warning = if self.consecutive_stalls >= STALLED_AFTER {
            Some(format!(
                "{area}: {} bytes and {} entries past their limit{}, but {} passes in a row removed \
                 nothing ({}).",
                self.bytes_after,
                self.actionable_remaining(),
                if self.over_high_mark {
                    ", above the high mark"
                } else {
                    ""
                },
                self.consecutive_stalls,
                why.join(", ")
            ))
        } else if let (Some(since), Some(now)) = (self.over_high_mark_since, self.last_pass_at)
            && now.saturating_sub(since) >= HIGH_FOR_LONG.as_secs()
        {
            Some(format!(
                "{area}: above the high mark for {} days with {} bytes; the rest was used too lately or \
                 stayed for a reason ({}).",
                now.saturating_sub(since) / DAY.as_secs(),
                self.bytes_after,
                why.join(", ")
            ))
        } else if let (Some(since), Some(now)) = (self.stuck_since, self.last_pass_at)
            && now.saturating_sub(since) >= STUCK_FOR_LONG.as_secs()
        {
            Some(format!(
                "{area}: some could not be compacted for {} days; the host log names them.",
                now.saturating_sub(since) / DAY.as_secs()
            ))
        } else if self.consecutive_skips > 4 * MAX_HELD {
            Some(format!(
                "{area}: host pressure held back {} passes in a row.",
                self.consecutive_skips
            ))
        } else {
            None
        };
    }
}

/// Every area by name; `threads` is the compaction of idle threads.
pub type ReclaimReport = BTreeMap<String, AreaReport>;

type InUseFn = Arc<dyn Fn() -> in_use::OpenPaths + Send + Sync>;
type ContextFn = Arc<dyn Fn() -> Option<Context> + Send + Sync>;

/// What a person can have removed now.
#[derive(Debug, Clone, Default)]
pub(crate) struct Offer {
    pub bytes: u64,
    pub files: u64,
    pub entries: u64,
    /// The exact entries, their identity and size; the same for as long as they are unused.
    pub token: String,
}

#[derive(Debug, Clone, Copy, Default)]
struct Pass {
    /// The disk is low: reclaim down to the low mark as above the high mark.
    disk_low: bool,
    /// A person asked for this now.
    asked: bool,
}

pub struct Reclaimer {
    data_dir: PathBuf,
    report: Mutex<ReclaimReport>,
    /// One pass or request at a time.
    running: Mutex<()>,
    /// Held while worktree trash is moved aside and checked, and while a pass clears what is aside. Not
    /// `running`: a person does not wait for a whole pass to empty the trash.
    trash: Mutex<()>,
    context: std::sync::OnceLock<ContextFn>,
    /// Conversations the last look for names kept because something names them. The look runs once a day,
    /// and the passes until the next one go on with these.
    still_named: Mutex<Vec<(PathBuf, String)>>,
    in_use: InUseFn,
    rules: fn(Area) -> Rules,
}

impl std::fmt::Debug for Reclaimer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reclaimer").finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn unix(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What a look for names said.
#[derive(Debug, Default)]
struct Scan {
    /// When it ran, None when it did not.
    at: Option<u64>,
    /// True only when `refs::mentioned` itself failed to read everything (I/O error).
    failed: bool,
    /// Conversations it could say nothing about (unreadable, used_meanwhile, out_of_time, etc.).
    unknown: u64,
    /// Conversations past their limit deferred until the next reference scan is due.
    deferred: u64,
    /// Bytes of conversations proven `still_named` (protected; excluded from `over_high_mark`).
    still_named_bytes: u64,
    /// Those conversations, each with its profile; None when the names were not read.
    still_named: Option<Vec<(PathBuf, String)>>,
    /// What was open last, read again after the look.
    open: in_use::OpenPaths,
    /// When `open` was last read from `self.in_use`.
    open_at: Option<Instant>,
}

struct Found {
    candidate: areas::Candidate,
    trees: Vec<Tree>,
    bytes: u64,
    last_used: SystemTime,
    /// How many conversations go together here, else one.
    count: u64,
}

impl Found {
    fn join(&mut self, other: Self) {
        self.candidate.parts.extend(other.candidate.parts);
        self.candidate
            .guard_paths
            .extend(other.candidate.guard_paths);
        self.trees.extend(other.trees);
        self.bytes += other.bytes;
        self.last_used = self.last_used.max(other.last_used);
        self.count += other.count;
    }

    /// The profile and id of a conversation that may go only when nothing names it.
    fn conversation(&self) -> Option<(PathBuf, String)> {
        let areas::CandidateKind::Conversation(id) = &self.candidate.kind else {
            return None;
        };
        let (_, folder) = self.candidate.parts.first()?;
        Some((folder.parent()?.to_path_buf(), id.clone()))
    }

    fn is_open(&self, open: &BTreeSet<PathBuf>) -> bool {
        self.candidate
            .parts
            .iter()
            .any(|(path, _)| in_use::holds(open, path))
            || self
                .candidate
                .guard_paths
                .iter()
                .any(|path| in_use::holds(open, path))
    }
}

/// Where the parts of the entry being checked came from, on disk before the first is moved. A host
/// that stops during the check leaves this file, and the next pass puts them back; whatever is aside
/// without it was checked and goes.
struct Moves(PathBuf);

impl Moves {
    fn write(&self, moves: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
        // An earlier note still says where something belongs.
        if std::fs::symlink_metadata(&self.0).is_ok() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        goat2_host_kit::durable_fs::write_file_atomic(&self.0, &serde_json::to_vec(moves)?)
    }

    fn clear(&self) -> std::io::Result<()> {
        std::fs::remove_file(&self.0)
    }

    /// Puts back what an earlier host was still checking. False when that is not done: then what is
    /// aside may be unchecked, and must stay.
    fn undo(&self) -> bool {
        let raw = match std::fs::read(&self.0) {
            Ok(raw) => raw,
            Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
        };
        let done = serde_json::from_slice::<Vec<(PathBuf, PathBuf)>>(&raw)
            .map_err(std::io::Error::other)
            .and_then(|moves| {
                for (aside, path) in &moves {
                    if is_there(aside) {
                        tree::put_back_creating_parents(aside, path)?;
                    }
                }
                if moves.iter().any(|(aside, _)| is_there(aside)) {
                    return Err(std::io::Error::other("an entry could not go back"));
                }
                self.clear()
            });
        if let Err(error) = &done {
            tracing::warn!(%error, "the storage cleanup could not close an earlier check");
        }
        done.is_ok()
    }
}

fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

impl Reclaimer {
    pub fn open(data_dir: PathBuf) -> Self {
        Self::with(data_dir, Arc::new(in_use::open_paths), Area::rules)
    }

    fn with(data_dir: PathBuf, in_use: InUseFn, rules: fn(Area) -> Rules) -> Self {
        // A missing or unreadable file only loses counters; nothing is removed because of it.
        let report = std::fs::read(data_dir.join(STATE_FILE))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        Self {
            data_dir,
            report: Mutex::new(report),
            running: Mutex::new(()),
            trash: Mutex::new(()),
            context: std::sync::OnceLock::new(),
            still_named: Mutex::new(Vec::new()),
            in_use,
            rules,
        }
    }

    /// At a host start: what the last one was checking when it stopped goes back at once.
    fn recover(&self) -> bool {
        let _one = lock(&self.running);
        Moves(self.data_dir.join(MOVES_FILE)).undo()
    }

    /// Where requests read what the threads use; without it only temp folders and logs are offered.
    pub fn set_context(&self, context: impl Fn() -> Option<Context> + Send + Sync + 'static) {
        let _ = self.context.set(Arc::new(context));
    }

    pub fn report(&self) -> ReclaimReport {
        lock(&self.report).clone()
    }

    fn update(&self, area: &str, change: impl FnOnce(&mut AreaReport)) {
        let mut report = lock(&self.report);
        let entry = report.entry(area.to_owned()).or_default();
        change(entry);
        entry.warn(area);
        if let Some(warning) = &entry.warning {
            tracing::warn!(area, %warning, "storage cleanup makes no progress");
        }
        let saved = serde_json::to_vec_pretty(&*report)
            .map_err(std::io::Error::other)
            .and_then(|raw| {
                goat2_host_kit::durable_fs::write_file_atomic(&self.data_dir.join(STATE_FILE), &raw)
            });
        if let Err(error) = saved {
            tracing::warn!(%error, "storage cleanup progress not saved");
        }
    }

    /// Records a pass of the thread compaction, so the diagnostics show and warn about it as well.
    pub fn record_threads(&self, change: impl FnOnce(&mut AreaReport)) {
        self.update("threads", |report| {
            report.last_pass_at = Some(unix(SystemTime::now()));
            change(report);
        });
    }

    /// Every entry of `area` that may be removed, oldest first, and whether the list is complete. It
    /// has no time limit: a list cut short at the same place each time would never reach the rest.
    fn find(
        &self,
        area: Area,
        ctx: &Context,
        skipped: &mut BTreeMap<String, u64>,
        stop: &dyn Fn() -> bool,
    ) -> (Vec<Found>, bool) {
        let candidates = areas::candidates(area, &self.data_dir, ctx, stop);
        Self::read(candidates, area, skipped, stop)
    }

    /// Reads "candidates": those that may be removed, oldest first, and whether that is all of them.
    fn read(
        candidates: Vec<areas::Candidate>,
        area: Area,
        skipped: &mut BTreeMap<String, u64>,
        stop: &dyn Fn() -> bool,
    ) -> (Vec<Found>, bool) {
        let mut found = Vec::new();
        for candidate in candidates {
            if stop() {
                return (found, false);
            }
            let mut skip = |why: &str| *skipped.entry(why.to_owned()).or_default() += 1;
            if candidate.active {
                skip("active_session");
                continue;
            }
            let trees: std::io::Result<Vec<Tree>> = candidate
                .parts
                .iter()
                .map(|(path, _)| tree::inspect(path, false, area.reads()))
                .collect();
            let Ok(trees) = trees else {
                // Gone since it was listed.
                continue;
            };
            if let Some(keep) = trees.iter().find_map(|tree| tree.keep) {
                skip(keep.as_str());
                continue;
            }
            found.push(Found {
                bytes: trees.iter().map(|tree| tree.bytes).sum(),
                last_used: trees
                    .iter()
                    .map(|tree| tree.last_used)
                    .fold(candidate.used, SystemTime::max),
                candidate,
                trees,
                count: 1,
            });
        }
        // Oldest first.
        found.sort_by(|a, b| {
            (a.last_used, &a.candidate.parts).cmp(&(b.last_used, &b.candidate.parts))
        });
        // The listing itself stops early as well.
        let complete = !stop();
        (found, complete)
    }

    /// One pass over `area` at `now`. Deleting takes at most `budget` (an entry begun is finished).
    fn pass(
        &self,
        area: Area,
        ctx: &Context,
        how: Pass,
        budget: Duration,
        now: SystemTime,
        stop: &dyn Fn() -> bool,
    ) -> AreaReport {
        let _one = lock(&self.running);
        let rules = (self.rules)(area);
        let mut skipped = BTreeMap::new();
        let moves = Moves(self.data_dir.join(MOVES_FILE));
        let (mut remaining, mut removed, mut reclaimed) = (0u64, 0u64, 0u64);
        if moves.undo() {
            let _trash = lock(&self.trash);
            for (aside, root) in areas::left_aside(area, &self.data_dir) {
                if let Err(error) = tree::delete_aside(&aside, &root) {
                    tracing::warn!(%error, area = area.as_str(), "an entry left aside was not deleted");
                }
            }
        } else {
            remaining += 1;
            skipped.insert("earlier_check_unfinished".to_owned(), 1);
        }
        let (mut found, complete) = self.find(area, ctx, &mut skipped, stop);
        // Consent UI (`how.asked`) describes `AgentConversations` as conversations without a
        // thread, so exclude referenced `BrainEphemera` there; also exclude `< max_idle`
        // `BrainEphemera` so recent threads never inflate `before` / `forced` / `over_high_mark`.
        found.retain(|entry| match &entry.candidate.kind {
            areas::CandidateKind::BrainEphemera { .. } => {
                !how.asked
                    && now.duration_since(entry.last_used).unwrap_or_default() > rules.max_idle
            }
            _ => true,
        });
        let before: u64 = found.iter().map(|f| f.bytes).sum();
        // A person approved exactly what is past its limit, nothing younger.
        let forced = !how.asked && (how.disk_low || before > rules.high_bytes);
        let mut left = before;
        let mut due = Vec::new();
        for entry in found {
            let idle = now.duration_since(entry.last_used).unwrap_or_default();
            let goes = match &entry.candidate.kind {
                areas::CandidateKind::BrainEphemera { .. } => idle > rules.max_idle,
                areas::CandidateKind::OneOff => {
                    idle > rules.max_idle || (!how.asked && idle > rules.min_idle)
                }
                areas::CandidateKind::Standard | areas::CandidateKind::Conversation(_) => {
                    let early = forced && left > rules.low_bytes;
                    idle > rules.max_idle || (early && idle > rules.min_idle)
                }
            };
            if goes {
                left -= entry.bytes;
                due.push(entry);
            }
        }
        let mut scan = if due.is_empty() {
            Scan {
                open: Some(BTreeSet::new()),
                ..Scan::default()
            }
        } else {
            Scan {
                open: (self.in_use)(),
                open_at: Some(Instant::now()),
                ..Scan::default()
            }
        };
        if area == Area::AgentConversations {
            // One that is open stays, so what it names stays as well.
            if let Some(open) = &scan.open {
                due.retain(|entry| {
                    let needs_scan =
                        matches!(entry.candidate.kind, areas::CandidateKind::Conversation(_));
                    let goes = !needs_scan || !entry.is_open(open);
                    if !goes {
                        *skipped.entry("in_use".to_owned()).or_default() += 1;
                    }
                    goes
                });
            }
            due = self.unnamed(due, how.asked, &mut skipped, &mut scan, now, stop);
            remaining += scan.unknown + scan.deferred;
            // Re-evaluate high-mark early eviction after excluding protected `still_named`
            // conversations so subagents kept by live threads never trigger premature eviction
            // of <7d unnamed conversations.
            if scan.still_named_bytes > 0 && forced {
                let effective_before = before.saturating_sub(scan.still_named_bytes);
                let effective_forced = how.disk_low || effective_before > rules.high_bytes;
                let mut effective_left = effective_before;
                due.retain(|entry| {
                    let idle = now.duration_since(entry.last_used).unwrap_or_default();
                    let keep = match &entry.candidate.kind {
                        areas::CandidateKind::Conversation(_) => {
                            let early = effective_forced && effective_left > rules.low_bytes;
                            idle > rules.max_idle || (early && idle > rules.min_idle)
                        }
                        _ => true,
                    };
                    if keep {
                        effective_left = effective_left.saturating_sub(entry.bytes);
                    }
                    keep
                });
            }
            // What stays because something names it gives back its tool output, as the conversation of a
            // thread does. A person approved conversations nothing names, not parts of others.
            let mut still_named = lock(&self.still_named);
            if let Some(names) = scan.still_named.take() {
                *still_named = names;
            }
            let still_named = still_named.clone();
            if !how.asked {
                let output = still_named
                    .iter()
                    // One a thread runs in now is in the list of [Self::find] already.
                    .filter(|(_, id)| !areas::has_conversation(ctx, id))
                    .flat_map(|(profile, id)| areas::brain_ephemera(profile, id, ctx))
                    .collect();
                let (output, _) = Self::read(output, area, &mut skipped, stop);
                due.extend(output.into_iter().filter(|entry| {
                    now.duration_since(entry.last_used).unwrap_or_default() > rules.max_idle
                }));
            }
        }
        let started = Instant::now();
        for entry in due {
            let late = started.elapsed() >= budget || stop();
            if !late
                && scan
                    .open_at
                    .is_none_or(|at| at.elapsed() >= OPEN_REFRESH_EVERY)
            {
                scan.open = (self.in_use)();
                scan.open_at = Some(Instant::now());
            }
            // Asking the host reads every thread: not for what this pass does not reach any more.
            let ephemera_blocked = if let areas::CandidateKind::BrainEphemera {
                profile,
                conversation_id,
                on_card,
            } = &entry.candidate.kind
                && !late
            {
                let fresh_ctx = self.context.get().map(|context| context());
                match &fresh_ctx {
                    Some(None) => Some("used_meanwhile"),
                    Some(Some(fresh)) => {
                        if *on_card && !areas::has_conversation(fresh, conversation_id) {
                            Some("used_meanwhile")
                        } else {
                            let (used, active) =
                                areas::conversation_use(profile, conversation_id, fresh);
                            if active {
                                Some("active_session")
                            } else if used > entry.last_used
                                || now.duration_since(used).unwrap_or_default() <= rules.max_idle
                            {
                                Some("used_meanwhile")
                            } else {
                                None
                            }
                        }
                    }
                    None => {
                        let (used, active) = areas::conversation_use(profile, conversation_id, ctx);
                        if active {
                            Some("active_session")
                        } else if used > entry.last_used
                            || now.duration_since(used).unwrap_or_default() <= rules.max_idle
                        {
                            Some("used_meanwhile")
                        } else {
                            None
                        }
                    }
                }
            } else {
                None
            };
            let why = match &scan.open {
                None => Some("cannot_tell_what_is_in_use"),
                Some(_) if late => Some("out_of_time"),
                Some(_) if ephemera_blocked.is_some() => ephemera_blocked,
                Some(open) if entry.is_open(open) => Some("in_use"),
                Some(_) => remove_all(&entry, area.reads(), &moves).err(),
            };
            match why {
                None => {
                    removed += entry.count;
                    reclaimed += entry.bytes;
                    if matches!(
                        entry.candidate.kind,
                        areas::CandidateKind::BrainEphemera { on_card: false, .. }
                    ) {
                        scan.still_named_bytes = scan.still_named_bytes.saturating_sub(entry.bytes);
                    }
                }
                Some(why) => {
                    remaining += entry.count;
                    *skipped.entry(why.to_owned()).or_default() += entry.count;
                }
            }
        }
        let after = before.saturating_sub(reclaimed);
        let reclaimable_after = after.saturating_sub(scan.still_named_bytes);
        self.update(area.as_str(), |report| {
            report.last_pass_at = Some(unix(now));
            report.bytes_before = before;
            report.bytes_after = after;
            report.bytes_reclaimed = reclaimed;
            report.removed = removed;
            report.remaining = remaining;
            report.skipped = skipped;
            report.consecutive_skips = 0;
            // Inside the 24h reference-scan cooldown after a completed scan, `still_named_bytes`
            // is unknown (0); preserve a prior `false` instead of flipping `over_high_mark` back
            // to `true` and triggering hourly busy-bypassing `find()` passes.
            let in_scan_cooldown =
                scan.at.is_none() && scan.deferred > 0 && report.last_reference_scan_at.is_some();
            report.over_high_mark = if in_scan_cooldown {
                report.over_high_mark && reclaimable_after > rules.high_bytes
            } else {
                reclaimable_after > rules.high_bytes
            };
            report.over_high_mark_since = report
                .over_high_mark
                .then(|| report.over_high_mark_since.unwrap_or(unix(now)));
            if removed > 0 {
                report.last_progress_at = Some(unix(now));
            }
            let work = report.actionable_remaining() > 0 || !complete;
            report.consecutive_stalls = if removed == 0 && work {
                report.consecutive_stalls.saturating_add(1)
            } else {
                0
            };
            if scan.at.is_some() {
                report.last_reference_scan_at = scan.at;
                report.reference_scan_failed = scan.failed;
            }
        });
        if removed > 0 {
            tracing::info!(
                area = area.as_str(),
                bytes_before = before,
                bytes_after = after,
                bytes_reclaimed = reclaimed,
                removed,
                remaining,
                "storage cleanup pass"
            );
        }
        lock(&self.report)
            .get(area.as_str())
            .cloned()
            .unwrap_or_default()
    }

    /// Leaves out conversations something names, or that could not be checked. The others come back by
    /// family, so that a conversation and the agents it started go together or not at all.
    fn unnamed(
        &self,
        due: Vec<Found>,
        asked: bool,
        skipped: &mut BTreeMap<String, u64>,
        scan: &mut Scan,
        now: SystemTime,
        stop: &dyn Fn() -> bool,
    ) -> Vec<Found> {
        let ids: HashSet<(PathBuf, String)> = due.iter().filter_map(Found::conversation).collect();
        if ids.is_empty() {
            return due;
        }
        let bytes: u64 = due
            .iter()
            .filter(|entry| matches!(entry.candidate.kind, areas::CandidateKind::Conversation(_)))
            .map(|entry| entry.bytes)
            .sum();
        let (last, failed) = lock(&self.report)
            .get(Area::AgentConversations.as_str())
            .map_or((None, false), |report| {
                (report.last_reference_scan_at, report.reference_scan_failed)
            });
        let wait = if failed {
            REFERENCE_SCAN_RETRY
        } else {
            REFERENCE_SCAN_EVERY
        };
        // A clock set back must not put the scan off.
        let since = last.and_then(|at| unix(now).checked_sub(at));
        let soon = since.is_some_and(|since| since < wait.as_secs());
        let named = if !asked && failed && soon {
            Err(UNREADABLE)
        } else if !asked && (soon || bytes < REFERENCE_SCAN_MIN_BYTES) {
            Err("reference_scan_not_due")
        } else {
            let profiles = areas::profiles(&self.data_dir);
            refs::mentioned(&self.data_dir, &profiles, &ids, stop)
                .inspect(|_| scan.at = Some(unix(now)))
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        return "out_of_time";
                    }
                    scan.at = Some(unix(now));
                    scan.failed = true;
                    tracing::warn!(%error, "provider conversations not checked; all are kept");
                    UNREADABLE
                })
        };
        let mut touched_ids: HashSet<String> = HashSet::new();
        let named = named.and_then(|names| {
            // The look can take many minutes. Re-read open files and live thread cards:
            // - If we cannot read either, fail closed on all unnamed conversations.
            // - If any `due` conversation newly appeared in `threads.conversations` (e.g. a
            //   thread was restored from `deleted-threads/` mid-scan, which could also bring back
            //   retired sessions in disjoint families), fail closed on all unnamed conversations.
            // - If only specific conversations became open or locked meanwhile, exclude ONLY their
            //   connected family(ies) so disjoint untouched idle conversations still reclaim safely.
            scan.open = (self.in_use)();
            scan.open_at = Some(Instant::now());
            let Some(open) = scan.open.as_ref() else {
                scan.at = None;
                return Err("cannot_tell_what_is_in_use");
            };
            let threads = match self.context.get() {
                Some(context) => match context() {
                    Some(t) => Some(t),
                    None => {
                        scan.at = None;
                        return Err("used_meanwhile");
                    }
                },
                None => None,
            };
            for entry in &due {
                let areas::CandidateKind::Conversation(id) = &entry.candidate.kind else {
                    continue;
                };
                if threads
                    .as_ref()
                    .is_some_and(|t| areas::has_conversation(t, id))
                {
                    scan.at = None;
                    return Err("used_meanwhile");
                }
                if entry.is_open(open) || entry.candidate.is_locked_now() {
                    touched_ids.insert(id.clone());
                }
            }
            Ok(names)
        });
        let mut families: HashMap<String, usize> = HashMap::new();
        let mut tainted_ids: HashSet<String> = touched_ids.clone();
        let mut excluded_by_touch: u64 = 0;
        if let Ok(names) = &named {
            scan.still_named = Some(Vec::new());
            for (at, family) in names.families.iter().enumerate() {
                if family.iter().any(|id| touched_ids.contains(id)) {
                    excluded_by_touch += 1;
                    tainted_ids.extend(family.iter().cloned());
                } else {
                    families.extend(family.iter().map(|id| (id.clone(), at)));
                }
            }
        }
        // Only discard `scan.at` when concurrent open/lock actually blocked every removable family.
        if excluded_by_touch > 0 && families.is_empty() {
            scan.at = None;
        }
        let mut out: Vec<Found> = Vec::new();
        let mut place: HashMap<usize, usize> = HashMap::new();
        for entry in due {
            let areas::CandidateKind::Conversation(id) = &entry.candidate.kind else {
                out.push(entry);
                continue;
            };
            let why = match (&named, families.get(id)) {
                (Ok(_), Some(family)) => {
                    match place.get(family) {
                        Some(at) => out[*at].join(entry),
                        None => {
                            place.insert(*family, out.len());
                            out.push(entry);
                        }
                    }
                    continue;
                }
                (Ok(_), None) if tainted_ids.contains(id) => "used_meanwhile",
                (Ok(_), None) => {
                    scan.still_named_bytes += entry.bytes;
                    if let Some(names) = &mut scan.still_named {
                        names.extend(entry.conversation());
                    }
                    "still_named"
                }
                (Err(why), _) => why,
            };
            *skipped.entry(why.to_owned()).or_default() += 1;
            if why == "reference_scan_not_due" {
                scan.deferred += 1;
            } else if why != "still_named" {
                scan.unknown += 1;
            }
        }
        out
    }

    /// What of `area` has been unused for its limit, to the day, so that the answer stays the same
    /// while a person looks at it. None when nothing is, when the host cannot say what is in
    /// use, or when `stop` ended the look early.
    pub(crate) fn offer(
        &self,
        area: Area,
        now: SystemTime,
        stop: &dyn Fn() -> bool,
    ) -> Option<Offer> {
        let ctx = self.request_context(area)?;
        let (found, complete) = self.find(area, &ctx, &mut BTreeMap::new(), stop);
        let cutoff = cutoff(now, (self.rules)(area).max_idle);
        let mut offer = Offer::default();
        let mut hash = Sha256::new();
        hash.update(b"storage-reclaim:v1\0");
        let mut entries: Vec<&Found> = found
            .iter()
            .filter(|f| {
                !matches!(f.candidate.kind, areas::CandidateKind::BrainEphemera { .. })
                    && f.last_used < cutoff
            })
            .collect();
        entries.sort_by(|a, b| a.candidate.parts.cmp(&b.candidate.parts));
        if !complete || entries.is_empty() {
            return None;
        }
        for entry in entries {
            offer.entries += 1;
            offer.bytes += entry.bytes;
            for ((path, _), tree) in entry.candidate.parts.iter().zip(&entry.trees) {
                offer.files += tree.files;
                let path = path.as_os_str().as_encoded_bytes();
                hash.update((path.len() as u64).to_le_bytes());
                hash.update(path);
                for part in [tree.id.0, tree.id.1, tree.bytes, tree.files] {
                    hash.update(part.to_le_bytes());
                }
            }
        }
        offer.token = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Some(offer)
    }

    fn request_context(&self, area: Area) -> Option<Context> {
        match (self.context.get(), area) {
            (Some(context), _) => context(),
            (None, Area::AgentTemp | Area::AgentLogs) => Some(Context::default()),
            (None, _) => None,
        }
    }

    /// Removes what [Reclaimer::offer] listed, when `token` still names exactly that.
    pub(crate) fn remove_offered(
        &self,
        area: Area,
        token: &str,
        now: SystemTime,
    ) -> Option<AreaReport> {
        if self.offer(area, now, &|| false)?.token != token {
            return None;
        }
        let ctx = self.request_context(area)?;
        let how = Pass {
            asked: true,
            ..Pass::default()
        };
        // The same day-exact limit as the offer: entries that got old enough since are left.
        let at = cutoff(now, Duration::ZERO);
        Some(self.pass(area, &ctx, how, Duration::from_secs(30 * 60), at, &|| false))
    }

    /// Removes one entry of worktree trash a person chose, whatever its age. `same` says whether the
    /// entry is still the one they saw; it is asked again once nothing can reach the entry by its name.
    pub(crate) fn remove_chosen(
        &self,
        path: &Path,
        root: &Path,
        same: impl Fn(&Path) -> bool,
    ) -> Result<(u64, u64), String> {
        const CHANGED: &str = "changed";
        let _trash = lock(&self.trash);
        if !same(path) {
            return Err(CHANGED.to_owned());
        }
        let tree = tree::inspect_chosen(path).map_err(|e| e.to_string())?;
        if let Some(keep) = tree.keep {
            return Err(format!("not deleted: {}", keep.as_str()));
        }
        let aside = tree::aside_name(root);
        std::fs::rename(path, &aside).map_err(|e| e.to_string())?;
        if !same(&aside) {
            tree::put_back(&aside, path);
            return Err(CHANGED.to_owned());
        }
        tree::delete_aside(&aside, root).map_err(|e| e.to_string())?;
        Ok((tree.bytes, tree.files))
    }
}

/// The start of `now`'s day (UTC), `idle` earlier.
fn cutoff(now: SystemTime, idle: Duration) -> SystemTime {
    let day = unix(now) / DAY.as_secs() * DAY.as_secs();
    (SystemTime::UNIX_EPOCH + Duration::from_secs(day))
        .checked_sub(idle)
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// All parts of one entry, or why it stays. Every part is moved aside and checked before the first is
/// deleted: a conversation used meanwhile gets all of its files back.
fn remove_all(entry: &Found, reads: Reads, moves: &Moves) -> Result<(), &'static str> {
    let parts = &entry.candidate.parts;
    let planned: Vec<(PathBuf, PathBuf)> = parts
        .iter()
        .map(|(path, root)| (tree::aside_name(root), path.clone()))
        .collect();
    if let Err(error) = moves.write(&planned) {
        tracing::warn!(%error, "a storage cleanup entry stays: its place could not be noted");
        return Err("failed");
    }
    let checked = check_aside(&planned, &entry.trees, reads);
    if checked.is_err() && planned.iter().any(|(aside, _)| is_there(aside)) {
        // One could not go back. The note stays, so that it is tried again and never deleted.
        return Err("failed");
    }
    if let Err(error) = moves.clear() {
        // The next pass would put back what this one deletes.
        tracing::warn!(%error, "a storage cleanup entry stays");
        if checked.is_ok() {
            for (aside, path) in &planned {
                tree::put_back(aside, path);
            }
        }
        return Err("failed");
    }
    checked?;
    let mut result = Ok(());
    for ((aside, _), (_, root)) in planned.iter().zip(parts) {
        // What is left keeps its private name, and the next pass deletes it.
        if let Err(error) = tree::delete_aside(aside, root) {
            tracing::warn!(%error, "a storage cleanup entry was not deleted completely");
            result = Err("failed");
        }
    }
    result
}

/// Moves every part to its private name and checks it there; all go back when one cannot stay.
fn check_aside(
    planned: &[(PathBuf, PathBuf)],
    trees: &[Tree],
    reads: Reads,
) -> Result<(), &'static str> {
    for (at, ((aside, path), tree)) in planned.iter().zip(trees).enumerate() {
        let why = match tree::set_aside(path, aside, tree, reads) {
            Ok(()) => continue,
            Err(NotRemoved::Changed) => "used_meanwhile",
            Err(NotRemoved::Failed(error)) => {
                tracing::warn!(%error, "a storage cleanup entry could not be moved aside");
                "failed"
            }
        };
        for (aside, path) in &planned[..at] {
            tree::put_back(aside, path);
        }
        return Err(why);
    }
    Ok(())
}

/// Raises its flag when dropped, so an aborted task stops the blocking pass it waits for.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[cfg(all(test, unix))]
mod tests;
