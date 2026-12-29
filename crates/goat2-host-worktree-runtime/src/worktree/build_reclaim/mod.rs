//! The automatic cleanup of build output in idle worktrees (docs/design/devlog/2026-12-25-storage-diet-pen-wide.md):
//! what a debug build left in a managed worktree nobody uses goes after a set time, sooner while such
//! output is over its size limit or the disk is low. The worktree, its files, its branch and everything
//! no tool provably made stay ([producers]).
//!
//! A pass plans from this host's threads, the other GOAT homes and the open terminals, and reads all of
//! them again under the worktree's exclusive lease before it removes anything ([remove]). File work
//! runs on blocking threads. Whatever cannot be read keeps the output.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use goat2_contracts::{BUILD_OUTPUT_ROWS_MAX, BuildOutputCleanup, BuildOutputRow};
use goat2_host_core::core::Host;
use goat2_host_core::diagnostics::reclaim::{holder_within, holders};
use goat2_host_core::store::{ColdHold, StopOnDrop, cold_tick_held_by};
use serde::{Deserialize, Serialize};

use self::plan::{Item, MIN_IDLE, MIN_IDLE_RELEASE, MIN_IDLE_UNSEEN, Planner, Policy, Why};
use self::producers::{MANIFESTS, Output, Tool};
use self::remove::{Kept, Removal, Removed};
use super::cleanup_core::{activity_at, rules};
use super::git::{Git, GitOptions};
use super::inventory::{
    InventoryContext, ThreadPaths, WorktreeFacts, host_context, scan_with, still_listed,
};
#[cfg(not(test))]
use super::space;
use super::{build_artifacts, lease, managed_record, other_homes};

mod packages;
mod plan;
mod producers;
mod remove;

#[cfg(all(test, unix))]
mod host_tests;
#[cfg(all(test, unix))]
mod layout_tests;
#[cfg(all(test, unix))]
mod tests;

/// How often the loop looks whether a pass is due.
const LOOK_EVERY: Duration = Duration::from_secs(10 * 60);
/// A pass is due after this, or at every look while a disk is low.
const PASS_EVERY: Duration = Duration::from_secs(60 * 60);
/// Reading sizes takes at most this long in one pass; the rest is read by later passes.
const MEASURE_FOR: Duration = Duration::from_secs(60);
/// And at most this long for one output.
const MEASURE_ONE_FOR: Duration = Duration::from_secs(15);
/// How long a size counts while nothing in the output changed.
const SIZE_FOR: Duration = Duration::from_secs(6 * 60 * 60);
/// A request starts no removal after this.
const REQUEST_FOR: Duration = Duration::from_secs(40);
/// Its answer comes within this, also while a large removal is still under way.
const ANSWER_WITHIN: Duration = Duration::from_secs(50);
const AUTOMATIC_FOR: Duration = Duration::from_secs(10 * 60);
/// Looks in a row that memory, heat or a stalling host may put off: an hour of them.
const HELD_LOOKS: u32 = 6;
/// Less than this is not worth a rebuild (tests build less).
const AT_LEAST: u64 = if cfg!(test) { 1 } else { 64 } * 1024 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;
const SIZES_FILE: &str = "build-output-reclaim.json";

/// Sizes of earlier passes, so an output is only walked again after it changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Size {
    /// [producers::newest_change], in nanoseconds.
    changed: u64,
    /// None: the walk took too long.
    bytes: Option<u64>,
    /// When it was read, in seconds.
    at: u64,
}

type Sizes = BTreeMap<PathBuf, Size>;

/// Data folders with a pass under way: one at a time, automatic or requested.
static RUNNING: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

struct Running(PathBuf);

impl Running {
    fn begin(data_dir: &Path) -> Option<Self> {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running
            .insert(data_dir.to_path_buf())
            .then(|| Self(data_dir.to_path_buf()))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// Tests: folders whose volume counts as low.
#[cfg(test)]
static LOW: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

/// Tests: how far the clock of a data folder's passes runs ahead.
#[cfg(test)]
static AHEAD: LazyLock<Mutex<std::collections::HashMap<PathBuf, Duration>>> =
    LazyLock::new(Default::default);

fn clock(_data_dir: &Path) -> SystemTime {
    #[cfg(test)]
    if let Some(ahead) = AHEAD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(_data_dir)
    {
        return SystemTime::now() + *ahead;
    }
    SystemTime::now()
}

/// Whether the volume that holds "path" is low on space.
#[cfg(not(test))]
fn disk_low(path: &Path) -> bool {
    space::disk_space(path).is_some_and(|at| space::level(at) != space::SpaceLevel::Ok)
}

/// Tests say which folders are on a low volume; the test machine's own disk does not matter.
#[cfg(test)]
fn disk_low(path: &Path) -> bool {
    let low = LOW.lock().unwrap_or_else(PoisonError::into_inner);
    low.iter().any(|folder| path.starts_with(folder))
}

async fn still_low(path: &Path) -> bool {
    let path = path.to_path_buf();
    blocking(move || disk_low(&path)).await.unwrap_or(false)
}

/// How a pass runs.
#[derive(Debug, Clone, Copy)]
struct Ask {
    dry_run: bool,
    /// A person asked: the cleanup may be off, and only the set time counts.
    asked: bool,
    work: Duration,
}

/// One output of an idle worktree.
struct Found {
    facts: WorktreeFacts,
    /// The worktree's real path.
    worktree: PathBuf,
    output: Output,
    changed: SystemTime,
    bytes: Option<u64>,
    /// The last thread activity the plan saw.
    last: Option<i64>,
    idle: Duration,
    disk_low: bool,
    /// Why it cannot go now, whatever its age.
    held: Option<String>,
}

/// What this host and its neighbours say about who uses a worktree.
struct Users {
    ctx: InventoryContext,
    paths: ThreadPaths,
    live: Vec<String>,
    homes: other_homes::OtherHomeBindings,
    terminals: goat2_host_terminal::OpenTerminals,
    cards: Vec<goat2_contracts::ThreadCard>,
}

/// File work off the async workers.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Kept::Stopped.reason())
}

impl Users {
    async fn read(host: &Host) -> Result<Self, String> {
        let of = host.clone();
        let ctx = blocking(move || host_context(&of))
            .await?
            .map_err(|e| e.to_string())?;
        Ok(Self {
            paths: ThreadPaths::resolve(&ctx.threads).await,
            live: host.live_thread_ids_for_cleanup(),
            homes: other_homes::read_async(host.options().data_dir.clone()).await,
            terminals: host.files_state().terminals().open_terminals().await,
            cards: host.store().cards(),
            ctx,
        })
    }

    /// When a thread last did something there (epoch milliseconds, None without a thread), or why
    /// the worktree counts as used. Reads folders: not for an async worker.
    fn last_use(&self, facts: &WorktreeFacts) -> Result<Option<i64>, String> {
        let entry = &facts.entry;
        if entry.main || !entry.managed || entry.missing || facts.holds_project {
            return Err("not a worktree this cleanup may change".into());
        }
        if !self
            .ctx
            .managed_records
            .iter()
            .any(|record| managed_record::owns(record, &entry.path))
        {
            return Err("GOAT did not make this folder".into());
        }
        if facts.unfinished.is_some() {
            return Err("its thread has not finished a run".into());
        }
        let mut last = None;
        for thread in self.paths.within(&self.ctx.threads, &entry.path) {
            if thread.busy || self.live.contains(&thread.thread_id) {
                return Err("its thread is running or has pending work".into());
            }
            let card = self
                .cards
                .iter()
                .find(|card| card.id.as_str() == thread.thread_id)
                .ok_or("its thread could not be read")?;
            if card.pinned_at.is_some() {
                return Err("its thread is pinned".into());
            }
            last = last.max(Some(activity_at(card)));
        }
        match self
            .homes
            .reason(&entry.path)
            .or_else(|| self.terminals.reason(&entry.path))
        {
            Some(why) => Err(why),
            None => Ok(last),
        }
    }
}

fn nanos(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
}

/// The tracked manifests of a worktree; none when git cannot list them completely.
async fn manifests(git: &Git, worktree: &Path) -> Vec<String> {
    let mut args = vec!["ls-files", "-z", "--"];
    args.extend(MANIFESTS);
    let listed = git
        .run(
            "worktree.buildReclaim",
            worktree,
            &args,
            GitOptions::default(),
        )
        .await;
    match listed {
        Ok(out) if super::git::complete("worktree.buildReclaim", worktree, &out).is_ok() => out
            .stdout
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// The outputs of one worktree whose top folder git ignores, with nothing tracked in it.
async fn outputs(git: &Git, worktree: &Path) -> Vec<Output> {
    let names = manifests(git, worktree).await;
    if names.is_empty() {
        return Vec::new();
    }
    let at = worktree.to_path_buf();
    let mut found = blocking(move || producers::find(&at, &names))
        .await
        .unwrap_or_default();
    let mut roots: Vec<String> = found.iter().map(|output| output.root.clone()).collect();
    roots.dedup();
    let (ignored, _) = build_artifacts::eligible(git, worktree, &roots).await;
    found.retain(|output| ignored.contains(&output.root));
    found
}

/// How long a pass may take.
#[derive(Debug, Clone, Copy)]
struct Time {
    /// Reading sizes, at most.
    sizes: Duration,
    /// Everything.
    end: Instant,
}

impl Time {
    /// When reading sizes ends if it starts at "now": git and the open files took their own time
    /// before it, and half of what is left stays for the removals.
    fn sizes_end(&self, now: Instant) -> Instant {
        now + self.sizes.min(self.end.saturating_duration_since(now) / 2)
    }
}

/// The git to use in "repository", which may be one GOAT keeps without a work tree.
async fn git_for(git: &Git, data_dir: &Path, repository: &Path) -> Result<Git, String> {
    let (git, data_dir) = (git.clone(), data_dir.to_path_buf());
    let repository = repository.to_path_buf();
    blocking(move || {
        goat2_host_worktree::managed_repo::git_for_verified_root(&git, &data_dir, &repository)
    })
    .await
}

/// Reads when each output changed, what holds it, and how much it would free: from "sizes" while
/// that is recent, else by walking it, the ones waiting longest first and none for long, so one
/// huge folder cannot keep the others from being measured.
fn measure(found: &mut Vec<Found>, sizes: &mut Sizes, now: SystemTime, time: Time) {
    let seconds = nanos(now) / 1_000_000_000;
    let open = if found.is_empty() {
        Some(Vec::new())
    } else {
        holders()
    };
    let deadline = time.sizes_end(Instant::now());
    let mut kept = Sizes::new();
    found.retain_mut(|item| {
        let Some(changed) = producers::newest_change(&item.output) else {
            return false;
        };
        item.changed = changed;
        item.idle = item
            .idle
            .min(now.duration_since(changed).unwrap_or_default());
        item.disk_low = disk_low(&item.worktree);
        item.held = match &open {
            None => Some(Kept::UseUnknown.reason()),
            Some(open) => holder_within(open, &item.worktree, &[]).map(|_| Kept::InUse.reason()),
        };
        if let Some(size) = sizes.get(&item.output.folder)
            && size.changed == nanos(changed)
        {
            // A compiler cache can let go of its copy without a trace here: only good for a while.
            if seconds.saturating_sub(size.at) < SIZE_FOR.as_secs() {
                item.bytes = size.bytes;
            }
            kept.insert(item.output.folder.clone(), *size);
        }
        true
    });
    let mut unknown: Vec<&mut Found> = found
        .iter_mut()
        .filter(|item| item.bytes.is_none())
        .collect();
    unknown.sort_by_key(|item| kept.get(&item.output.folder).map(|size| size.at));
    for item in unknown {
        let start = Instant::now();
        if start >= deadline {
            break;
        }
        let limit = deadline.min(start + MEASURE_ONE_FOR);
        let read = remove::bytes(&item.output, Some(limit)).ok();
        item.bytes = read.map(|bytes| bytes.frees);
        let size = Size {
            changed: nanos(item.changed),
            bytes: item.bytes,
            at: seconds,
        };
        kept.insert(item.output.folder.clone(), size);
    }
    *sizes = kept;
}

/// Everything idle worktrees hold, measured as far as "time" allows.
async fn find(host: &Host, git: &Git, now: SystemTime, time: Time) -> Result<Vec<Found>, String> {
    let users = Users::read(host).await?;
    let facts = scan_with(git, &users.ctx, None, false)
        .await
        .map_err(|e| e.to_string())?;
    let data_dir = host.options().data_dir.clone();
    let idle = blocking(move || {
        // Worktrees the pass does not even look into: without this line nobody could tell why.
        let mut left_alone: BTreeMap<String, u64> = BTreeMap::new();
        let mut unused = Vec::new();
        for facts in facts {
            match users.last_use(&facts) {
                Err(why) => *left_alone.entry(why).or_default() += 1,
                Ok(last) => unused.extend(
                    std::fs::canonicalize(&facts.entry.path)
                        .ok()
                        .map(|worktree| (facts, worktree, last)),
                ),
            }
        }
        tracing::info!(
            idle = unused.len(),
            ?left_alone,
            "worktrees for the build output cleanup"
        );
        unused
    })
    .await?;
    let mut found = Vec::new();
    for (facts, worktree, last) in idle {
        let repo_git = git_for(git, &data_dir, &facts.entry.repository).await?;
        let idle = last
            .and_then(|at| u64::try_from(at).ok())
            .map_or(Duration::MAX, |at| {
                let at = SystemTime::UNIX_EPOCH + Duration::from_millis(at);
                now.duration_since(at).unwrap_or_default()
            });
        for output in outputs(&repo_git, &worktree).await {
            found.push(Found {
                facts: facts.clone(),
                worktree: worktree.clone(),
                output,
                changed: now,
                bytes: None,
                last,
                idle,
                disk_low: false,
                held: None,
            });
        }
    }
    blocking(move || {
        let file = data_dir.join(SIZES_FILE);
        crate::worktree::disk_usage::watch_reclaim_file(data_dir.clone(), file.clone());
        // A missing or damaged file only costs another walk.
        let existing_raw = std::fs::read(&file).ok();
        let mut sizes: Sizes = existing_raw
            .as_deref()
            .and_then(|raw| serde_json::from_slice(raw).ok())
            .unwrap_or_default();
        measure(&mut found, &mut sizes, now, time);
        match serde_json::to_vec(&sizes) {
            Ok(raw) if existing_raw.as_deref() == Some(raw.as_slice()) => {}
            Ok(raw) => {
                if let Err(error) = goat2_host_kit::durable_fs::write_file_atomic(&file, &raw) {
                    tracing::warn!(%error, "sizes of build output not saved");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "sizes of build output not saved");
            }
        }
        found
    })
    .await
}

/// Removes one output: its worktree's lease first, then everything the plan read is read again.
async fn remove(
    host: &Host,
    git: &Git,
    found: &Found,
    stop: Arc<AtomicBool>,
) -> Result<Removed, String> {
    let entry = &found.facts.entry;
    let path = entry.path.clone();
    let Some(lease) = blocking(move || lease::try_lease(&path)).await? else {
        return Err("its thread is running or has pending work".into());
    };
    if let Err(why) = still_planned(host, git, found).await {
        // Giving a lease back can remove its file.
        blocking(move || drop(lease)).await?;
        return Err(why);
    }
    let (worktree, output, planned) = (found.worktree.clone(), found.output.clone(), found.changed);
    blocking(move || {
        Removal {
            worktree: &worktree,
            output: &output,
            planned,
            at_least: AT_LEAST,
            holders: &holders,
            stop: &|| stop.load(Ordering::SeqCst),
        }
        // Held until the parts have private names, also when the caller went away: a run that
        // waits for the worktree need not wait for the deletion.
        .run(move || drop(lease))
    })
    .await?
    .map_err(|kept| kept.reason())
}

/// Whether all the plan read is still so; the caller holds the worktree's lease.
async fn still_planned(host: &Host, git: &Git, found: &Found) -> Result<(), String> {
    let entry = &found.facts.entry;
    let users = Users::read(host).await?;
    let facts = still_listed(git, &users.ctx, &entry.path, Some(&entry.repository))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("the worktree is gone")?;
    if blocking(move || users.last_use(&facts)).await?? != found.last {
        return Err(Kept::Changed.reason());
    }
    let repo_git = git_for(git, &host.options().data_dir, &entry.repository).await?;
    // Still the same parts of a folder git ignores, reached through real folders only.
    if !outputs(&repo_git, &found.worktree)
        .await
        .contains(&found.output)
    {
        return Err(Kept::Changed.reason());
    }
    Ok(())
}

/// What a removal would free now, for a dry run; None when that took too long to read.
async fn would_free(found: &Found, deadline: Instant) -> Result<Option<u64>, String> {
    // Only a small size can be out of date in a way that matters here ([measure]).
    if found.bytes.is_some_and(|bytes| bytes >= AT_LEAST) {
        return Ok(found.bytes);
    }
    let output = found.output.clone();
    let limit = deadline.min(Instant::now() + MEASURE_ONE_FOR);
    match blocking(move || remove::bytes(&output, Some(limit))).await? {
        Ok(bytes) if bytes.holds < AT_LEAST && found.output.leftovers.is_empty() => {
            Err(Kept::Small.reason())
        }
        Ok(bytes) => Ok(Some(bytes.frees)),
        Err(Kept::TooSlow) => Ok(None),
        Err(kept) => Err(kept.reason()),
    }
}

/// One pass. "stop" ends it between two outputs.
async fn pass(host: &Host, ask: Ask, stop: Arc<AtomicBool>) -> Result<BuildOutputCleanup, String> {
    let settings = host.settings_store().get();
    let set = settings.storage_cleanup.worktree_build_output_hours;
    if !ask.asked && (set.is_none() || rules(&settings).is_none()) {
        return Ok(BuildOutputCleanup::default());
    }
    let hours = set.unwrap_or(goat2_contracts::limits::DEFAULT_WORKTREE_BUILD_OUTPUT_HOURS);
    let budget = settings
        .storage_cleanup
        .worktree_build_output_budget_gib
        .filter(|_| !ask.asked);
    let _one = Running::begin(&host.options().data_dir)
        .ok_or("a cleanup of build output is already running")?;
    let deadline = Instant::now() + ask.work;
    let git = Git::default();
    let now = clock(&host.options().data_dir);
    let time = Time {
        sizes: MEASURE_FOR.min(ask.work / 2),
        end: deadline,
    };
    let found = find(host, &git, now, time).await?;
    let items = found.iter().map(|item| {
        item.held.is_none().then_some(Item {
            idle: item.idle,
            bytes: item.bytes,
            floor: match item.output.tool {
                Tool::Cargo => MIN_IDLE,
                Tool::CargoRelease => MIN_IDLE_RELEASE,
                Tool::SwiftPm => MIN_IDLE_UNSEEN,
            },
            disk_low: !ask.asked && item.disk_low,
        })
    });
    let policy = Policy {
        after: Duration::from_secs(u64::from(hours) * 60 * 60),
        budget: budget.map(|gib| u64::from(gib).saturating_mul(GIB)),
    };
    let mut planner = Planner::new(items.collect(), policy);
    let mut report = BuildOutputCleanup::default();
    let mut waiting: Vec<Option<String>> = found
        .iter()
        .map(|item| {
            let recent = || "used too recently".to_owned();
            Some(item.held.clone().unwrap_or_else(recent))
        })
        .collect();
    while let Some((at, why)) = planner.next() {
        let item = &found[at];
        let out_of_time = stop.load(Ordering::SeqCst) || Instant::now() >= deadline;
        let result = if out_of_time {
            report.remaining += 1;
            Err("not reached in this pass".into())
        } else if ask.dry_run {
            would_free(item, deadline).await.map(|bytes| (bytes, None))
        } else if why == Why::DiskLow && !still_low(&item.worktree).await {
            Err("the disk has space again".into())
        } else {
            let removed = remove(host, &git, item, stop.clone()).await;
            removed.map(|done| (Some(done.freed), done.rest))
        };
        waiting[at] = match result {
            Ok((bytes, rest)) => {
                if !ask.dry_run {
                    crate::worktree::disk_usage::forget(&item.worktree);
                }
                report.removed += 1;
                report.bytes_freed = report.bytes_freed.saturating_add(bytes.unwrap_or(0));
                let reason = match rest {
                    None => why.reason().to_owned(),
                    Some(rest) => format!("{}; some of it later: {}", why.reason(), rest.reason()),
                };
                report.rows.push(row(item, true, bytes, &reason));
                None
            }
            Err(reason) => {
                planner.refused();
                Some(reason)
            }
        };
    }
    for (item, reason) in found.iter().zip(waiting) {
        if let Some(reason) = reason {
            report.kept += 1;
            report.rows.push(row(item, false, item.bytes, &reason));
        }
    }
    report
        .rows
        .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    report.truncated = report.rows.len() > BUILD_OUTPUT_ROWS_MAX;
    report.rows.truncate(BUILD_OUTPUT_ROWS_MAX);
    if !ask.dry_run {
        tracing::info!(
            removed = report.removed,
            bytes_freed = report.bytes_freed,
            kept = report.kept,
            remaining = report.remaining,
            asked = ask.asked,
            "build output cleanup"
        );
    }
    Ok(report)
}

fn row(found: &Found, removed: bool, bytes: Option<u64>, reason: &str) -> BuildOutputRow {
    BuildOutputRow {
        path: found.output.folder.to_string_lossy().into_owned(),
        removed,
        bytes,
        reason: reason.to_owned(),
    }
}

/// A pass a person asked for ("goat2 storage reclaim --build-outputs"). It goes by the set time, or by
/// the default one while the automatic cleanup is off, and never by size or space.
pub async fn requested(host: &Host, dry_run: bool) -> Result<BuildOutputCleanup, String> {
    let ask = Ask {
        dry_run,
        asked: true,
        work: REQUEST_FOR,
    };
    let (answer, done) = tokio::sync::oneshot::channel();
    let of = host.clone();
    let task = tokio::spawn(async move {
        // Dropped with this task, which the host ends at shutdown.
        let (_stop_on_drop, stop) = StopOnDrop::new();
        let result = Box::pin(pass(&of, ask, stop)).await;
        // Nobody waits any more after [ANSWER_WITHIN]; the host log has the totals.
        let _ = answer.send(result);
    });
    host.track(&task);
    match tokio::time::timeout(ANSWER_WITHIN, done).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(Kept::Stopped.reason()),
        Err(_) => Err(late(dry_run).into()),
    }
}

/// What an answer after [ANSWER_WITHIN] says.
fn late(dry_run: bool) -> &'static str {
    if dry_run {
        "reading the build output takes long: ask again in a minute"
    } else {
        "a large removal is still under way: ask again in a minute"
    }
}

/// Whether a look waits. A pass needs little memory and frees disk, so pressure puts it off for
/// [HELD_LOOKS] in a row and, while the disk is low, not at all: a machine that is always short of memory
/// would fill its disk otherwise.
fn waits(held: &mut u32, is_blocked: bool, is_disk_low: bool) -> bool {
    let is_waiting = is_blocked && !is_disk_low && *held < HELD_LOOKS;
    *held = if is_waiting { *held + 1 } else { 0 };
    is_waiting
}

/// Starts the automatic cleanup. It ends with the host, and does not start where the storage
/// cleanup's schedule is off or where open files cannot be read. Answers whether it started.
pub(crate) fn start(host: &Host) -> bool {
    let Some(sweep) = host.options().storage_cleanup_sweep else {
        return false;
    };
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return false;
    }
    let weak = host.downgrade();
    let every = LOOK_EVERY.min(sweep);
    let task = tokio::spawn(async move {
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last: Option<Instant> = None;
        let mut held = 0;
        loop {
            tick.tick().await;
            let Some(host) = weak.upgrade() else { return };
            if host.is_shutting_down() {
                return;
            }
            // First, and whatever the reasons for a pass: nothing below may touch such a volume.
            if super::cleanup_run::waits_for_volume(&host).await {
                continue;
            }
            let folder = host.options().data_dir.join("worktrees");
            let is_disk_low = still_low(&folder).await;
            let is_blocked = cold_tick_held_by(&host.pressure().reasons) == ColdHold::Always;
            if waits(&mut held, is_blocked, is_disk_low) {
                continue;
            }
            let due = last.is_none_or(|at| at.elapsed() >= PASS_EVERY.min(sweep));
            if !due && !is_disk_low {
                continue;
            }
            last = Some(Instant::now());
            // Dropped with this task at shutdown: the removal under way then stops at its next part.
            let (_stop_on_drop, stop) = StopOnDrop::new();
            let ask = Ask {
                dry_run: false,
                asked: false,
                work: AUTOMATIC_FOR,
            };
            if let Err(error) = Box::pin(pass(&host, ask, stop)).await {
                tracing::warn!(%error, "build output cleanup did not run");
            }
        }
    });
    host.track(&task);
    true
}
