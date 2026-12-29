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

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

mod areas;
mod in_use;
mod moves;
mod names;
mod offer;
mod pass;
mod refs;
mod report;
mod schedule;
mod tree;

pub use in_use::{Holder, holder_within, holders};
use moves::Moves;
use pass::Pass;
pub use report::{Area, AreaReport, MAX_HELD, ReclaimReport, Rules, STALLED_AFTER};
pub use schedule::{Gate, spawn};
use tree::Tree;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const STATE_FILE: &str = "storage-reclaim.json";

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

type InUseFn = Arc<dyn Fn() -> in_use::OpenPaths + Send + Sync>;
type ContextFn = Arc<dyn Fn() -> Option<Context> + Send + Sync>;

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
        Moves::of(&self.data_dir).undo()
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
