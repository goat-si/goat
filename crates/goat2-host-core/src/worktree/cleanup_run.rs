//! The storage cleanup run for worktrees (C5-37 `run_storage_cleanup`,
//! `respond_worktree_cleanup_preview`; P5-W A2b).
//!
//! Lifted from v1 `apps/server/src/storageCleanup.ts` @ `916b5ccc1b2` (`cleanWorktrees` :470-820),
//! `storageCleanupRetention.ts` (`rankWorktrees`, `retentionReason`, `storageCleanupActivityAt`),
//! `storageCleanupPolicy.ts` (`worktreeCleanupEnabled`) and the first-run preview of
//! `worktreeSnapshots/WorktreeCleanupPreviewState*.ts`, with the owner's GOAT 2 decisions
//! (PRD part5/parallel-worktrees, decisions 2026-12-01): dirty worktrees are removed after a
//! verified snapshot (the removal core, `worktree/removal.rs`); pinned threads, threads in progress
//! and worktrees no thread uses that are younger than 1 hour are always kept; candidates beyond the
//! keep count are ranked by their threads' last activity (worktrees no thread uses by their folder's
//! age); the first run (and any run whose planned set grows) is a preview that removes nothing
//! until a person saw it a day ago or confirmed it.
//!
//! Differences from v1, also in `docs/PROVENANCE.md`: PR merge status is not wired into
//! `worktree_on_merge` yet, so `worktree_on_merge` fails closed (never matching a fresh zero-commit
//! branch via `merge-base --is-ancestor`, which belongs to `worktree_unchanged`); no terminal or
//! other-GOAT-home bindings yet; `bytes` stays null until the size measurement slice.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use goat2_contracts::storage_cleanup::{
    CleanupPath, CleanupPreviewId, CleanupPreviewResponse, CleanupRunId, CleanupText,
    StorageCleanupCounts, StorageCleanupKind, StorageCleanupOutcome, StorageCleanupReport,
    StorageCleanupReportEntry, StorageCleanupRun, StorageCleanupRunState, StorageCleanupTrigger,
    WorktreeCleanup, WorktreeCleanupPreview, WorktreeCleanupRules, WorktreeKeepWhen,
};
use goat2_contracts::{IsoDateTime, ThreadCard};
use serde::{Deserialize, Serialize};

use futures_util::{StreamExt, stream};

use super::git::Git;
use super::inventory::{
    InventoryContext, WorktreeFacts, contains_project, host_context, saved_by, scan_with,
    threads_within, with_ahead,
};
use super::removal::{RemovalInput, RemovalOutcome, remove};
use super::storage::{Begin, FollowUp, RunOutcome, WhenActive};

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
/// The report keeps at most this many entries (C5-37); the rest are counted in omittedCount.
const MAX_ENTRIES: usize = 200;
/// Retained trash is kept 7 days, never removed younger than 1 hour (owner, removal decision).
const TRASH_DAYS_MS: i64 = 7 * DAY_MS;
/// Run progress is published at most this often (PRD R3: about twice a second).
const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_millis(500);
/// What a run that stopped without finishing (aborted at shutdown, or a panic) reports.
const STOPPED: &str = "the cleanup stopped before it finished";

/// One run's progress on the `storage_cleanup_run` feed (lane WC R3). `checked` and `total`
/// add up over the run's passes; removed and failed are summed, kept is the current pass's. A
/// change is published at once when the last publish is older than [PROGRESS_EVERY], otherwise by
/// the run's ticker; nothing is published after the run's end state.
pub(crate) struct Progress {
    host: crate::core::Host,
    state: std::sync::Mutex<ProgressState>,
}

struct ProgressState {
    run: StorageCleanupRun,
    dirty: bool,
    last: Option<std::time::Instant>,
    ended: bool,
}

impl Progress {
    fn new(host: crate::core::Host, run: StorageCleanupRun) -> Self {
        Self {
            host,
            state: std::sync::Mutex::new(ProgressState {
                run,
                dirty: false,
                last: Some(std::time::Instant::now()),
                ended: false,
            }),
        }
    }

    fn publish(&self, s: &mut ProgressState, force: bool) {
        if s.ended || !(s.dirty || force) {
            return;
        }
        if !force && s.last.is_some_and(|t| t.elapsed() < PROGRESS_EVERY) {
            return;
        }
        s.dirty = false;
        s.last = Some(std::time::Instant::now());
        self.host
            .inner
            .forge
            .storage_cleanup()
            .publish_run(s.run.clone());
    }

    fn update(&self, change: impl FnOnce(&mut StorageCleanupRun)) {
        let mut s = self.state.lock().expect("cleanup progress");
        change(&mut s.run);
        s.dirty = true;
        self.publish(&mut s, false);
    }

    /// Publishes a pending change (the ticker), or now whatever the interval (`force`).
    fn flush(&self, force: bool) {
        let mut s = self.state.lock().expect("cleanup progress");
        self.publish(&mut s, force);
    }

    fn add_total(&self, n: usize) {
        self.update(|r| r.total = r.total.saturating_add(n as u64));
    }

    fn new_pass(&self, trigger: StorageCleanupTrigger) {
        self.update(|r| {
            r.trigger = trigger;
            r.counts.kept = 0;
        });
    }

    fn checked(&self, outcome: &StorageCleanupOutcome) {
        self.update(|r| {
            r.checked = r.checked.saturating_add(1);
            match outcome {
                StorageCleanupOutcome::Removed => r.counts.removed += 1,
                StorageCleanupOutcome::Kept => r.counts.kept += 1,
                _ => r.counts.failed += 1,
            }
        });
    }

    /// The run's end state; after it nothing more is published. Its counts are the report's.
    fn finished(
        &self,
        report: Option<&StorageCleanupReport>,
        error: Option<&str>,
    ) -> StorageCleanupRun {
        let mut s = self.state.lock().expect("cleanup progress");
        s.ended = true;
        s.run.state = StorageCleanupRunState::Finished;
        s.run.finished_at = Some(iso(now_ms()));
        if let Some(report) = report {
            s.run.counts = report.counts.clone();
        }
        s.run.error = error.map(text);
        s.run.clone()
    }
}

fn first_run(
    id: &str,
    number: u64,
    trigger: StorageCleanupTrigger,
    started: i64,
) -> StorageCleanupRun {
    StorageCleanupRun {
        run_id: CleanupRunId(id.to_string()),
        number,
        state: StorageCleanupRunState::Running,
        trigger,
        started_at: iso(started),
        finished_at: None,
        checked: 0,
        total: 0,
        counts: StorageCleanupCounts {
            removed: 0,
            kept: 0,
            failed: 0,
        },
        error: None,
    }
}

/// Tests: per data dir, a one-shot pause right after a pass's gate (`reached` is notified, then the
/// pass waits for `release`), and how many passes ran.
#[cfg(test)]
pub(crate) type GateHook = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);
#[cfg(test)]
pub(crate) static AFTER_GATE: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, GateHook>>> =
    std::sync::LazyLock::new(Default::default);
/// Tests: preview responses that reached a run (started or joined), per data dir.
#[cfg(test)]
pub(crate) static RESPONSES: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, usize>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
pub(crate) static PASSES: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, usize>>> =
    std::sync::LazyLock::new(Default::default);
/// Tests: every run's end state, per data dir.
#[cfg(test)]
pub(crate) static FINISHED: std::sync::LazyLock<
    std::sync::Mutex<HashMap<PathBuf, Vec<StorageCleanupRun>>>,
> = std::sync::LazyLock::new(Default::default);

/// How a preview response landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// No preview, or another preview's id: nothing changed.
    Stale,
    /// The preview took it, but it was already in that state (a resent "seen").
    Repeat,
    /// The preview changed.
    Changed,
}

fn now_ms() -> i64 {
    super::snapshot::now_ms()
}

fn iso(ms: i64) -> IsoDateTime {
    IsoDateTime(
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap_or_default()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
}

fn ms_of(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.timestamp_millis())
}

fn text(s: impl Into<String>) -> CleanupText {
    let mut s: String = s.into();
    while s.encode_utf16().count() > 1024 {
        s.pop();
    }
    CleanupText(s)
}

/// v1 `resolveWorktreeCleanup` without per-project overrides (GOAT 2 has none yet): None when off.
pub fn rules(settings: &goat2_contracts::HostSettings) -> Option<WorktreeCleanupRules> {
    let rules = match &settings.worktree_cleanup {
        Some(WorktreeCleanup::Off) => return None,
        Some(WorktreeCleanup::Custom { rules }) => rules.clone(),
        None => WorktreeCleanupRules::from(&settings.storage_cleanup),
    };
    // v1 worktreeCleanupEnabled.
    let enabled = rules.worktree_after_days.is_some()
        || rules.worktree_settled_after_days.is_some()
        || rules.worktree_on_merge
        || rules.worktree_on_delete
        || rules.worktree_unchanged
        || rules.worktree_on_archive
        || rules.worktree_keep_recent.is_some();
    enabled.then_some(rules)
}

/// v1 `storageCleanupActivityAt`: the latest of the thread's creation, input, run start and end.
fn activity_at(card: &ThreadCard) -> i64 {
    [
        card.created_at.as_ref().map(|t| t.0.as_str()),
        card.last_activity_at.as_deref(),
        card.active_run_started_at.as_ref().map(|t| t.0.as_str()),
        card.latest_run_completed_at.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(ms_of)
    .max()
    .unwrap_or(0)
}

/// One planned or decided worktree.
#[derive(Debug, Clone)]
pub struct Decision {
    pub facts: WorktreeFacts,
    pub owner: Option<ThreadCard>,
    /// Some(reason) to remove; None to keep with `keep`.
    pub remove: Option<String>,
    pub keep: String,
}

/// How long ago a worktree no thread names was last used. The newest change time among the
/// folder itself, its Git admin files (HEAD, index, logs/HEAD: any checkout, commit or add), and
/// its entries a few levels down (a file edited in a subfolder changes neither the root's mtime
/// nor Git's files; cc-03 P3 on 1c79b2e9ec9). The walk is bounded (depth and entries), skips
/// symlinks and the usual build/dependency folders, and only ever makes the worktree look newer,
/// which keeps it (the safe side).
fn folder_age_ms(path: &Path, now: i64) -> Option<i64> {
    const DEPTH: usize = 3;
    const ENTRIES: usize = 5_000;
    const SKIP: &[&str] = &[".git", "node_modules", "target", ".venv", "dist", "build"];
    fn ms(meta: &std::fs::Metadata) -> Option<i64> {
        let at = meta.modified().ok()?;
        Some(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64)
    }
    let root = std::fs::symlink_metadata(path).ok()?;
    let mut newest = ms(&root)?;
    // The admin dir named by the worktree's `.git` file (`gitdir: <common>/worktrees/<id>`).
    if let Ok(text) = std::fs::read_to_string(path.join(".git"))
        && let Some(dir) = text.trim().strip_prefix("gitdir:")
    {
        let admin = path.join(dir.trim());
        for f in ["HEAD", "index", "logs/HEAD"] {
            if let Some(at) = std::fs::metadata(admin.join(f)).ok().as_ref().and_then(ms) {
                newest = newest.max(at);
            }
        }
    }
    let mut seen = 0usize;
    let mut stack = vec![(path.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > ENTRIES {
                return Some(now - newest);
            }
            // DirEntry::metadata does not follow symlinks.
            let Ok(meta) = entry.metadata() else { continue };
            if let Some(at) = ms(&meta) {
                newest = newest.max(at);
            }
            let name = entry.file_name();
            if meta.is_dir()
                && depth + 1 < DEPTH
                && !SKIP.iter().any(|s| name == std::ffi::OsStr::new(s))
            {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    Some(now - newest)
}

/// Contract rule (`goat2-contracts/src/storage_cleanup.rs:2`): an unknown keep policy from a newer
/// build reads as `any-local-files` (fail closed).
fn keep_any_local_files(keep_when: &WorktreeKeepWhen) -> bool {
    matches!(
        keep_when,
        WorktreeKeepWhen::AnyLocalFiles | WorktreeKeepWhen::Unknown(_)
    )
}

/// v1 `localChangesReason` (storageCleanup.ts:398-437), the GOAT 2 way for any-local-files: build
/// output folders and `.worktreeinclude` copies are not "local files" (PRD decision).
async fn local_changes(git: &Git, path: &Path, keep_when: &WorktreeKeepWhen) -> Option<String> {
    let untracked = if matches!(keep_when, WorktreeKeepWhen::TrackedChanges) {
        "--untracked-files=no"
    } else {
        "--untracked-files=all"
    };
    let status = super::remove_host::line(
        git,
        path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--ignore-submodules=none",
            untracked,
        ],
        30,
    )
    .await;
    let Some(status) = status else {
        return Some("its status could not be read".into());
    };
    let records: Vec<&str> = status.split('\0').filter(|r| !r.is_empty()).collect();
    let mut count = 0;
    let mut i = 0;
    while i < records.len() {
        count += 1;
        let b = records[i].as_bytes();
        if matches!(b.first(), Some(b'R' | b'C')) || matches!(b.get(1), Some(b'R' | b'C')) {
            i += 1;
        }
        i += 1;
    }
    if count > 0 {
        return Some(format!(
            "has uncommitted changes ({count} {})",
            if count == 1 { "file" } else { "files" }
        ));
    }
    if !keep_any_local_files(keep_when) {
        return None;
    }
    // Fail closed if ignored local files cannot be read (never assume clean on git failure).
    let Some(ignored) = super::remove_host::line(
        git,
        path,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
        30,
    )
    .await
    else {
        return Some("its local files could not be read".into());
    };
    let build = super::include::REFUSED_FOLDERS;
    let configured_outputs = super::symlinks::load_project_build_outputs(path).paths;
    let local = ignored.split('\0').filter(|e| !e.is_empty()).any(|e| {
        let trimmed = e.trim_end_matches('/');
        let first = trimmed.split('/').next().unwrap_or("");
        let is_builtin = build.iter().any(|b| b.eq_ignore_ascii_case(first));
        let is_configured =
            super::symlinks::matches_configured_build_output(trimmed, &configured_outputs)
                .is_some();
        !is_builtin && !is_configured
    });
    local.then(|| "has local files git ignores".to_string())
}

/// Whether HEAD is already in the default branch (used strictly by `worktree_unchanged` on settled
/// or archived threads, matching v1 `storageCleanupShipping.ts:34-43`): `Some(true)` when in the
/// remote's default branch, `Some(false)` when the repo has no remotes and HEAD is in the project
/// checkout's current branch, and `None` when not integrated or unreadable (fail closed). The
/// ref to compare with is read once per repository and pass (lane WC R4); the ancestry check stays
/// one exact `merge-base --is-ancestor` per worktree.
async fn integrated_with_default(
    git: &Git,
    repo: Option<&RepoFacts>,
    facts: &WorktreeFacts,
) -> Option<bool> {
    let repository = &facts.entry.repository;
    let head = facts.head.as_deref()?;
    let (target, remote) = match repo {
        Some(r) => r
            .default_target
            .get_or_init(|| default_target(git, repository))
            .await
            .clone()?,
        None => default_target(git, repository).await?,
    };
    super::remove_host::line(
        git,
        repository,
        &["merge-base", "--is-ancestor", head, &target],
        15,
    )
    .await
    .map(|_| remote)
}

/// The ref `worktree_unchanged` compares HEAD with: the primary remote's default branch, or the
/// project checkout's current branch when the repository has no remotes (false), or `None` when
/// unreadable.
async fn default_target(git: &Git, repo: &Path) -> Option<(String, bool)> {
    let raw_remotes = super::remove_host::line(git, repo, &["remote"], 10).await?;
    let remotes: Vec<String> = raw_remotes
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .collect();
    if remotes.is_empty() {
        let project_ref =
            super::remove_host::line(git, repo, &["symbolic-ref", "--quiet", "HEAD"], 10).await?;
        let project_ref = project_ref.trim();
        if project_ref.is_empty() {
            return None;
        }
        return Some((project_ref.to_string(), false));
    }
    let remote = super::create::primary_remote(&remotes)?;
    let default = super::remove_host::remote_default_branch(git, repo, &remote).await?;
    Some((format!("refs/remotes/{remote}/{default}"), true))
}

/// Computes `folder_age_ms` for a batch of worktree paths on a blocking thread so the async runtime
/// never stalls walking directories.
async fn folder_ages(paths: Vec<PathBuf>, now: i64) -> HashMap<PathBuf, i64> {
    if paths.is_empty() {
        return HashMap::new();
    }
    tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .filter_map(|p| folder_age_ms(&p, now).map(|age| (p, age)))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Last-used timestamps (epoch ms) for scanned worktrees: newest bound-thread activity when a
/// thread owns it, otherwise the worktree folder's newest change time (non-missing only).
pub(crate) async fn last_used_times(
    facts: &[WorktreeFacts],
    ctx: &InventoryContext,
    cards: &[ThreadCard],
    now: i64,
) -> HashMap<PathBuf, i64> {
    let by_id: HashMap<&str, &ThreadCard> = cards.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut out = HashMap::new();
    let mut ownerless = Vec::new();
    for f in facts {
        let holders = threads_within(&ctx.threads, &f.entry.path);
        let thread_at = holders
            .iter()
            .filter_map(|t| by_id.get(t.thread_id.as_str()).copied())
            .map(activity_at)
            .max()
            .filter(|&ms| ms > 0);
        if let Some(at) = thread_at {
            out.insert(f.entry.path.clone(), at);
        } else if !f.entry.missing {
            ownerless.push(f.entry.path.clone());
        }
    }
    for (path, age) in folder_ages(ownerless, now).await {
        out.insert(path, now - age);
    }
    out
}

/// Plans every managed linked worktree in `facts` (v1 `cleanWorktrees`'s decision part) without
/// re-scanning git: used by both [`plan`] and `inventory::host_list_worktrees`.
/// With `progress` (a cleanup run) the candidates join the run's total and each kept decision
/// counts as checked as soon as it is made.
pub(crate) async fn plan_facts(
    host: &crate::core::Host,
    git: &Git,
    ctx: &InventoryContext,
    facts: &[WorktreeFacts],
    rules: &WorktreeCleanupRules,
    now: i64,
    progress: Option<&Progress>,
) -> Vec<Decision> {
    let cards = host.inner.store.cards();
    let by_id: HashMap<&str, &ThreadCard> = cards.iter().map(|c| (c.id.as_str(), c)).collect();
    let live = live_threads(host);
    let candidates: Vec<&WorktreeFacts> = facts
        .iter()
        .filter(|f| !f.entry.main && f.entry.managed && !f.entry.missing)
        .collect();
    if let Some(p) = progress {
        p.add_total(candidates.len());
    }
    let ownerless_paths: Vec<PathBuf> = candidates
        .iter()
        .filter(|f| {
            threads_within(&ctx.threads, &f.entry.path)
                .iter()
                .all(|t| !by_id.contains_key(t.thread_id.as_str()))
        })
        .map(|f| f.entry.path.clone())
        .collect();
    let ages = folder_ages(ownerless_paths, now).await;
    // v1 rankWorktrees: newest activity first; a worktree no thread uses ranks by its folder's age.
    let mut ranked: Vec<(PathBuf, i64)> = candidates
        .iter()
        .map(|f| {
            let holders = threads_within(&ctx.threads, &f.entry.path);
            let at = holders
                .iter()
                .filter_map(|t| by_id.get(t.thread_id.as_str()).copied())
                .map(activity_at)
                .max()
                .unwrap_or_else(|| now - ages.get(&f.entry.path).copied().unwrap_or(0));
            (f.entry.path.clone(), at)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let rank_of: HashMap<PathBuf, usize> = ranked
        .iter()
        .enumerate()
        .map(|(i, (p, _))| (p.clone(), i))
        .collect();
    let snapshot_covers =
        rules.worktree_snapshot_changes && !keep_any_local_files(&rules.worktree_keep_when);
    // Step 1 (lane WC R5): every rule that needs no git, in candidate order. A worktree a rule
    // reaches waits for step 2 with its reason, or with the default-branch check it still needs.
    enum Slot<'a> {
        Done(Box<Decision>),
        Pending(Box<PendingCheck<'a>>),
    }
    let mut slots: Vec<Slot> = Vec::with_capacity(candidates.len());
    for facts in candidates {
        let holders = threads_within(&ctx.threads, &facts.entry.path);
        let owners: Vec<&ThreadCard> = holders
            .iter()
            .filter_map(|t| by_id.get(t.thread_id.as_str()).copied())
            .collect();
        let owner = owners.first().map(|c| (*c).clone());
        let keep = |why: &str| {
            Slot::Done(Box::new(Decision {
                facts: facts.clone(),
                owner: owner.clone(),
                remove: None,
                keep: why.to_string(),
            }))
        };
        if owners.len() > 1 {
            slots.push(keep(&format!("shared by {} threads", owners.len())));
            continue;
        }
        if owners.iter().any(|c| c.pinned_at.is_some()) {
            slots.push(keep("thread is pinned"));
            continue;
        }
        if holders.iter().any(|t| t.busy) || holders.iter().any(|t| live.contains(&t.thread_id)) {
            slots.push(keep("thread is running or has pending work"));
            continue;
        }
        if facts.holds_project {
            slots.push(keep("contains a project checkout"));
            continue;
        }
        let rank = rank_of.get(&facts.entry.path).copied();
        // Why it stays when no rule reaches it (or the default-branch check answers no).
        let no_rule = || match (owners.first(), rules.worktree_after_days) {
            (Some(card), Some(d)) => format!(
                "inactive for {} of {d} days",
                (now - activity_at(card)).max(0) / DAY_MS
            ),
            (Some(card), None)
                if rules.worktree_unchanged
                    && card.settled_at.is_none()
                    && card.archived_at.is_none() =>
            {
                "not settled".into()
            }
            _ => "no rule applies".into(),
        };
        let reason: Option<Reason> = match owners.first() {
            // No thread uses it (its thread was deleted, or made by hand): never younger than 1 h.
            None => {
                let age = ages.get(&facts.entry.path).copied().unwrap_or(0);
                if age < HOUR_MS {
                    slots.push(keep("made less than an hour ago and no thread uses it"));
                    continue;
                }
                if rules.worktree_on_delete {
                    Some(Reason::Rule("no thread uses it".into()))
                } else if rules
                    .worktree_keep_recent
                    .is_some_and(|k| rank.is_some_and(|r| r >= k as usize))
                {
                    Some(Reason::Rule(format!(
                        "beyond the most recent {} worktrees",
                        rules.worktree_keep_recent.unwrap_or(0)
                    )))
                } else {
                    None
                }
            }
            Some(card) => {
                let activity = activity_at(card);
                let old = rules
                    .worktree_after_days
                    .is_some_and(|d| activity < now - i64::from(d) * DAY_MS);
                let settled_for = card
                    .settled_at
                    .as_deref()
                    .and_then(ms_of)
                    .map(|s| now - s.max(activity));
                let settled = settled_for.is_some_and(|f| {
                    rules
                        .worktree_settled_after_days
                        .is_some_and(|d| f >= i64::from(d) * DAY_MS)
                });
                let unchanged_applies = rules.worktree_unchanged
                    && (card.settled_at.is_some() || card.archived_at.is_some());
                if old {
                    Some(Reason::Rule(format!(
                        "inactive for {} days",
                        (now - activity) / DAY_MS
                    )))
                } else if settled {
                    Some(Reason::Rule(format!(
                        "settled for {} days",
                        settled_for.unwrap_or(0) / DAY_MS
                    )))
                } else if card.archived_at.is_some() && rules.worktree_on_archive {
                    Some(Reason::Rule("thread was archived".into()))
                } else if let Some(k) = rules.worktree_keep_recent
                    && rank.is_some_and(|r| r >= k as usize)
                {
                    Some(Reason::Rule(format!(
                        "beyond the most recent {k} worktrees"
                    )))
                } else if unchanged_applies {
                    // `worktree_on_merge` fails closed until PR merge status is wired from Forge:
                    // plain `merge-base --is-ancestor` matches brand-new zero-commit worktrees
                    // branched from origin/<default> and belongs strictly to `worktree_unchanged`
                    // (v1 storageCleanup.ts:681-724). Checked in step 2.
                    Some(Reason::Unchanged)
                } else {
                    None
                }
            }
        };
        match reason {
            None => slots.push(keep(&no_rule())),
            Some(reason) => slots.push(Slot::Pending(Box::new(PendingCheck {
                facts,
                owner,
                reason,
                no_rule: no_rule(),
            }))),
        }
    }
    if let Some(p) = progress {
        for slot in &slots {
            if matches!(slot, Slot::Done(_)) {
                p.checked(&StorageCleanupOutcome::Kept);
            }
        }
    }
    // Step 2 (R4, R6): what each repository says once, then the checks of each worktree a rule
    // reached, at most two at once (one while the host is under pressure), in candidate order.
    let pending: Vec<&PendingCheck> = slots
        .iter()
        .filter_map(|s| match s {
            Slot::Pending(p) => Some(p.as_ref()),
            Slot::Done(_) => None,
        })
        .collect();
    let repos = RepoFacts::read_all(git, &pending).await;
    let concurrency = if matches!(host.pressure().level, crate::pressure::Level::Ok) {
        2
    } else {
        1
    };
    // Built up front as boxed futures: a stream adapter's closure trips the async-fn Send check.
    type Check<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Decision> + Send + 'a>>;
    let checks: Vec<Check> = pending
        .into_iter()
        .map(|p| {
            let repo = repos.get(&p.facts.entry.repository);
            let keep_when = &rules.worktree_keep_when;
            Box::pin(async move {
                let decision = p.check(git, repo, keep_when, snapshot_covers).await;
                if let Some(progress) = progress
                    && decision.remove.is_none()
                {
                    progress.checked(&StorageCleanupOutcome::Kept);
                }
                decision
            }) as Check
        })
        .collect();
    let checked: Vec<Decision> = stream::iter(checks).buffered(concurrency).collect().await;
    let mut checked = checked.into_iter();
    slots
        .into_iter()
        .filter_map(|slot| match slot {
            Slot::Done(d) => Some(*d),
            Slot::Pending(_) => checked.next(),
        })
        .collect()
}

/// Why a rule reaches a worktree (step 1 of the plan).
enum Reason {
    Rule(String),
    /// `worktree_unchanged`: removed only when HEAD is in the default branch (step 2).
    Unchanged,
}

/// A worktree a rule reached, waiting for its git checks (step 2 of the plan).
struct PendingCheck<'a> {
    facts: &'a WorktreeFacts,
    owner: Option<ThreadCard>,
    reason: Reason,
    /// Why it stays when the default-branch check answers no.
    no_rule: String,
}

impl PendingCheck<'_> {
    /// The checks of the old plan loop, in its order: the default-branch check, commits held
    /// elsewhere, then local changes (only when a snapshot does not cover them).
    async fn check(
        &self,
        git: &Git,
        repo: Option<&RepoFacts>,
        keep_when: &WorktreeKeepWhen,
        snapshot_covers: bool,
    ) -> Decision {
        let facts = self.facts;
        let keep = |why: String| Decision {
            facts: facts.clone(),
            owner: self.owner.clone(),
            remove: None,
            keep: why,
        };
        let reason = match &self.reason {
            Reason::Rule(r) => r.clone(),
            Reason::Unchanged => match integrated_with_default(git, repo, facts).await {
                Some(true) => "no commits beyond the default branch".into(),
                Some(false) => "no commits beyond the project branch".into(),
                None => return keep(self.no_rule.clone()),
            },
        };
        // Only commits held elsewhere may go (v1: proof that the commits shipped).
        if commits_saved(git, repo, facts).await.is_none() {
            return keep("has commits on no remote or other branch".into());
        }
        // A snapshot covers local changes: no status read is needed to decide (the removal
        // still reads it before it snapshots and moves the worktree).
        if !snapshot_covers
            && let Some(changes) = local_changes(git, &facts.entry.path, keep_when).await
        {
            return keep(changes);
        }
        Decision {
            facts: facts.clone(),
            owner: self.owner.clone(),
            remove: Some(reason),
            keep: String::new(),
        }
    }
}

/// What one pass reads once per repository and every worktree check of it shares (lane WC R4).
/// `None` fields could not be read: each worktree then reads its own answer, as before.
#[derive(Default)]
struct RepoFacts {
    /// Branch tips (`refs/heads`): commit -> branch names.
    tips: Option<HashMap<String, Vec<String>>>,
    /// The pass's worktree HEADs whose commits are not all on a remote-tracking ref.
    not_on_remote: Option<std::collections::HashSet<String>>,
    /// The ref `worktree_unchanged` compares with and whether it is the remote's default branch.
    default_target: tokio::sync::OnceCell<Option<(String, bool)>>,
}

impl RepoFacts {
    async fn read_all(git: &Git, pending: &[&PendingCheck<'_>]) -> HashMap<PathBuf, RepoFacts> {
        let mut heads: HashMap<PathBuf, Vec<String>> = HashMap::new();
        for p in pending {
            let entry = heads.entry(p.facts.entry.repository.clone()).or_default();
            if let Some(head) = &p.facts.head
                && !entry.contains(head)
            {
                entry.push(head.clone());
            }
        }
        let mut out = HashMap::new();
        for (repository, heads) in heads {
            let facts = RepoFacts::read(git, &repository, &heads).await;
            out.insert(repository, facts);
        }
        out
    }

    /// Two or three git calls: the branch tips, the remote-tracking tips, and (when there are
    /// any) which of `heads` have commits on no remote.
    async fn read(git: &Git, repository: &Path, heads: &[String]) -> RepoFacts {
        let tips = super::remove_host::line(
            git,
            repository,
            &[
                "for-each-ref",
                "--format=%(objectname) %(refname:short)",
                "refs/heads",
            ],
            30,
        )
        .await
        .map(|out| {
            let mut tips: HashMap<String, Vec<String>> = HashMap::new();
            for line in out.lines() {
                if let Some((sha, name)) = line.split_once(' ') {
                    tips.entry(sha.to_string())
                        .or_default()
                        .push(name.to_string());
                }
            }
            tips
        });
        let remote_tips = super::remove_host::line(
            git,
            repository,
            &["for-each-ref", "--format=%(objectname)", "refs/remotes"],
            30,
        )
        .await;
        let not_on_remote = match remote_tips {
            None => None,
            // No remote-tracking ref: no commit is on a remote.
            Some(r) if r.trim().is_empty() => Some(heads.iter().cloned().collect()),
            // `rev-list --count <head> --not --remotes` is 0 exactly when <head> is not among the
            // commits reachable from the heads but from no remote-tracking ref.
            Some(r) => {
                let mut stdin: String = heads.iter().map(|h| format!("{h}\n")).collect();
                for tip in r.lines().map(str::trim).filter(|t| !t.is_empty()) {
                    stdin.push_str(&format!("^{tip}\n"));
                }
                rev_list_stdin(git, repository, stdin).await.map(|out| {
                    let listed: std::collections::HashSet<&str> =
                        out.lines().map(str::trim).collect();
                    heads
                        .iter()
                        .filter(|h| listed.contains(h.as_str()))
                        .cloned()
                        .collect()
                })
            }
        };
        RepoFacts {
            tips,
            not_on_remote,
            default_target: tokio::sync::OnceCell::new(),
        }
    }
}

/// `git rev-list --stdin` (revisions and `^` exclusions on stdin), complete or `None`.
async fn rev_list_stdin(git: &Git, repository: &Path, stdin: String) -> Option<String> {
    let out = git
        .run(
            "worktree.cleanup",
            repository,
            &["rev-list", "--stdin"],
            super::git::GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(std::time::Duration::from_secs(60)),
                stdin: Some(stdin),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if !out.success() {
        return None;
    }
    super::git::complete("worktree.cleanup", repository, &out).ok()?;
    Some(out.stdout)
}

/// `inventory::saved_by(with_ahead(..))`, answered from the repository's facts when they
/// decide it: every commit on a remote (HEAD reachable from a remote-tracking ref), or HEAD is the
/// tip of another branch. Anything else reads what that worktree needs, as before.
async fn commits_saved(
    git: &Git,
    repo: Option<&RepoFacts>,
    facts: &WorktreeFacts,
) -> Option<String> {
    let Some(repo) = repo else {
        return saved_by(git, &with_ahead(git, facts).await).await;
    };
    let mut known = facts.clone();
    if known.entry.ahead_count.is_none()
        && let (Some(head), Some(not_on_remote)) = (&facts.head, &repo.not_on_remote)
        && !not_on_remote.contains(head)
    {
        known.entry.ahead_count = Some(0);
    }
    if known.entry.ahead_count == Some(0) {
        return saved_by(git, &known).await;
    }
    if let (Some(head), Some(tips)) = (&facts.head, &repo.tips)
        && let Some(other) = tips.get(head).and_then(|names| {
            names
                .iter()
                .filter(|n| Some(n.as_str()) != facts.entry.branch.as_deref())
                .min()
        })
    {
        return Some(format!("its commits are on branch {other}"));
    }
    // The commits on no remote were read for the pass: `saved_by` needs no count, only the
    // branches that contain HEAD.
    if repo.not_on_remote.is_some() {
        return saved_by(git, &known).await;
    }
    saved_by(git, &with_ahead(git, facts).await).await
}

/// Plans every managed linked worktree of the projects' repositories (v1 `cleanWorktrees`'s
/// decision part): which would be removed now and why, and why the others stay.
/// The scan reads no worktree's status (GOAT 1 #3757 / PR #4032): the rules decide from the
/// threads and folder ages, and only a worktree they reach reads its commits and local changes.
pub async fn plan(
    host: &crate::core::Host,
    rules: &WorktreeCleanupRules,
    now: i64,
) -> Result<Vec<Decision>, String> {
    plan_with(host, rules, now, None).await
}

async fn plan_with(
    host: &crate::core::Host,
    rules: &WorktreeCleanupRules,
    now: i64,
    progress: Option<&Progress>,
) -> Result<Vec<Decision>, String> {
    let git = Git::default();
    let ctx = host_context(host).map_err(|e| e.to_string())?;
    let facts = scan_with(&git, &ctx, None, false)
        .await
        .map_err(|e| e.to_string())?;
    Ok(plan_facts(host, &git, &ctx, &facts, rules, now, progress).await)
}

/// The first-run preview's state (v1 WorktreeCleanupPreviewState), kept in
/// `<data dir>/worktree-cleanup-preview.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewState {
    pub id: String,
    pub planned: Vec<String>,
    pub started_at: i64,
    pub seen_at: Option<i64>,
    pub confirmed: bool,
}

fn preview_file(data_dir: &Path) -> PathBuf {
    data_dir.join("worktree-cleanup-preview.json")
}

fn read_preview(data_dir: &Path) -> Option<PreviewState> {
    std::fs::read(preview_file(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

fn write_preview(data_dir: &Path, state: &PreviewState) -> Result<(), String> {
    use std::io::Write;
    let file = preview_file(data_dir);
    let tmp = file.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    super::snapshot::sync_dir_after_rename(data_dir);
    Ok(())
}

fn preview_wire(state: &PreviewState) -> WorktreeCleanupPreview {
    WorktreeCleanupPreview {
        id: CleanupPreviewId(state.id.clone()),
        planned_count: state.planned.len() as u64,
        started_at: iso(state.started_at),
        seen_at: state.seen_at.map(iso),
        // v1: a day after the preview was seen.
        activates_at: state.seen_at.map(|s| iso(s + DAY_MS)),
        requires_confirmation: false,
    }
}

/// Whether the preview lets these planned removals go now, and the preview to show otherwise.
fn gate(
    data_dir: &Path,
    planned: &[String],
    now: i64,
) -> Result<Option<WorktreeCleanupPreview>, String> {
    let current = read_preview(data_dir);
    if let Some(state) = &current {
        // A planned set the preview already covers: allowed once confirmed or a day after seen.
        let covered = planned.iter().all(|p| state.planned.contains(p));
        if covered && (state.confirmed || state.seen_at.is_some_and(|s| now >= s + DAY_MS)) {
            return Ok(None);
        }
        if covered {
            return Ok(Some(preview_wire(state)));
        }
    }
    // A first or larger planned set starts a new preview.
    let mut sorted = planned.to_vec();
    sorted.sort();
    let id = {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(sorted.join("\n").as_bytes());
        digest
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let state = PreviewState {
        id,
        planned: sorted,
        started_at: now,
        seen_at: None,
        confirmed: false,
    };
    write_preview(data_dir, &state)?;
    Ok(Some(preview_wire(&state)))
}

/// v1 `respondPreview`: "seen" starts the one-day wait, "confirm" allows removal now. A response
/// for another preview id is ignored (the planned set changed since). Holds the preview file's
/// lock while it reads and writes the file (never the pass lock, so a running pass does not delay
/// the answer) and bumps `generation` when it changed the preview; returns the generation after
/// the response. Call it on a blocking thread.
pub fn respond(
    data_dir: &Path,
    preview_lock: &std::sync::Mutex<()>,
    generation: &AtomicU64,
    preview_id: &str,
    response: &CleanupPreviewResponse,
) -> Result<(Answer, u64), String> {
    let _preview = preview_lock
        .lock()
        .map_err(|_| "cleanup preview lock".to_string())?;
    let current = generation.load(Ordering::SeqCst);
    let Some(mut state) = read_preview(data_dir) else {
        return Ok((Answer::Stale, current));
    };
    if state.id != preview_id {
        return Ok((Answer::Stale, current));
    }
    match response {
        CleanupPreviewResponse::Seen => {
            if state.seen_at.is_some() {
                return Ok((Answer::Repeat, current));
            }
            state.seen_at = Some(now_ms());
        }
        CleanupPreviewResponse::Confirm => {
            if state.confirmed {
                return Ok((Answer::Repeat, current));
            }
            state.confirmed = true;
        }
    }
    write_preview(data_dir, &state)?;
    Ok((
        Answer::Changed,
        generation.fetch_add(1, Ordering::SeqCst) + 1,
    ))
}

/// What a cleanup command answers: the latest finished report and the run it started or joined.
pub type CommandAnswer = (Option<StorageCleanupReport>, Option<StorageCleanupRun>);

/// The `respond_worktree_cleanup_preview` command (v1 StorageCleanup.respondPreview,
/// storageCleanup.ts:1078-1096 @916b5ccc1b2). While the preview setting is off a response changes
/// nothing (a preview left from when it was on can't approve or start anything). An answered
/// "confirm" runs now (a repeated one too: the person asked for the run). A first "seen" runs a
/// sweep that republishes the preview with its new start time (it removes nothing unless the
/// preview already allows it, as v1's requestSweep); a repeated "seen" changes nothing and runs
/// nothing (lane E P3: no extra scans). A run already going is joined; a response that changed
/// the preview asks it for one more pass (lane WC). With `background` the answer comes as soon
/// as the run is accepted (the latest finished report and the run); without it, after that run
/// with its report (a seen's failed sweep answers the latest report, as before).
pub async fn respond_and_publish(
    host: &crate::core::Host,
    preview_id: String,
    response: CleanupPreviewResponse,
    background: bool,
) -> Result<CommandAnswer, String> {
    let latest = || {
        host.inner
            .forge
            .storage_cleanup()
            .latest()
            .map(|r| (*r).clone())
    };
    if !host
        .inner
        .settings
        .get()
        .storage_cleanup
        .worktree_cleanup_preview
    {
        return Ok((latest(), None));
    }
    let confirm = matches!(response, CleanupPreviewResponse::Confirm);
    let data_dir = host.inner.opts.data_dir.clone();
    let lock = host.inner.forge.storage_cleanup().preview_lock();
    let generation = host.inner.forge.storage_cleanup().preview_generation();
    let (answer, generation) = tokio::task::spawn_blocking(move || {
        respond(&data_dir, &lock, &generation, &preview_id, &response)
    })
    .await
    .map_err(|e| e.to_string())??;
    if answer == Answer::Stale || (answer == Answer::Repeat && !confirm) {
        return Ok((latest(), None));
    }
    let follow_up = (answer == Answer::Changed).then_some(FollowUp {
        generation,
        manual: confirm,
        force: false,
    });
    let trigger = if confirm {
        StorageCleanupTrigger::Manual
    } else {
        StorageCleanupTrigger::Automatic
    };
    let Some((run, done)) = accept(host, trigger, WhenActive::Join(follow_up)) else {
        return Ok((latest(), None));
    };
    #[cfg(test)]
    {
        *RESPONSES
            .lock()
            .unwrap()
            .entry(host.inner.opts.data_dir.clone())
            .or_default() += 1;
    }
    if background {
        return Ok((latest(), Some(run)));
    }
    match wait_for(done).await {
        Ok(report) => Ok((Some((*report).clone()), finished_run(host, &run))),
        // "seen" is saved; a failed republish only leaves the older report showing.
        Err(e) if !confirm => {
            tracing::warn!(error = %e, "cleanup sweep after a seen preview failed");
            Ok((latest(), finished_run(host, &run)))
        }
        Err(e) => Err(e),
    }
}

/// The `run_storage_cleanup` command (v1 runNow): starts a run or joins the active one. With
/// `background` it answers at once (the latest finished report and the run); without it, after
/// that run with its report or its error (the meaning older clients rely on).
pub async fn run_command(
    host: &crate::core::Host,
    background: bool,
) -> Result<CommandAnswer, String> {
    let latest = || {
        host.inner
            .forge
            .storage_cleanup()
            .latest()
            .map(|r| (*r).clone())
    };
    let Some((run, done)) = accept(host, StorageCleanupTrigger::Manual, WhenActive::Join(None))
    else {
        return Ok((latest(), None));
    };
    if background {
        return Ok((latest(), Some(run)));
    }
    let report = wait_for(done).await?;
    Ok((Some((*report).clone()), finished_run(host, &run)))
}

/// The run's latest published state when it is still the latest run, else what the caller had.
fn finished_run(host: &crate::core::Host, run: &StorageCleanupRun) -> Option<StorageCleanupRun> {
    Some(
        host.inner
            .forge
            .storage_cleanup()
            .latest_run()
            .filter(|r| r.run_id == run.run_id)
            .map(|r| (*r).clone())
            .unwrap_or_else(|| run.clone()),
    )
}

/// Retained trash older than 7 days goes (never younger than 1 hour).
fn expire_trash(trash_root: &Path, now: i64) {
    let Ok(entries) = std::fs::read_dir(trash_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Aged by the move time in the name (removal.rs move_aside: <name>-<UTC stamp>-<id>), never
        // by the folder's mtime: a rename keeps it, so an inactive worktree would look weeks old the
        // moment it was moved (cc-03 P1 on 1c79b2e9ec9). A name without a stamp is never removed.
        let Some(moved_at) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(moved_at_ms)
        else {
            continue;
        };
        if now - moved_at > TRASH_DAYS_MS.max(HOUR_MS)
            && let Err(e) = std::fs::remove_dir_all(&path)
        {
            tracing::warn!(path = %path.display(), error = %e, "could not remove expired worktree trash");
        }
    }
}

/// The move time in a trash entry's name: `<name>-<YYYYMMDDTHHMMSSZ>-<8 hex>`.
fn moved_at_ms(name: &str) -> Option<i64> {
    let mut parts = name.rsplitn(3, '-');
    let id = parts.next()?;
    let stamp = parts.next()?;
    parts.next()?;
    if id.len() != 8 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let at = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ").ok()?;
    Some(at.and_utc().timestamp_millis())
}

/// Threads whose agent may still use a folder: busy, an active run, live subagents, or an open
/// agent session (plan and the last check before each move use the same set).
fn live_threads(host: &crate::core::Host) -> Vec<String> {
    host.inner
        .runtime
        .lock()
        .expect("runtime")
        .iter()
        .filter(|(_, rt)| {
            rt.busy || rt.active_run.is_some() || rt.live_subagents > 0 || rt.session_alive
        })
        .map(|(id, _)| id.as_str().to_string())
        .collect()
}

/// Priority order for report entries before truncating to [`MAX_ENTRIES`] (v1
/// `storageCleanup.ts:1060-1067`): failures first, then removals, then planned or ownerless kept
/// worktrees, then other kept worktrees.
fn entry_priority(entry: &StorageCleanupReportEntry) -> u8 {
    match entry.outcome {
        StorageCleanupOutcome::Failed => 0,
        StorageCleanupOutcome::Removed => 1,
        StorageCleanupOutcome::Kept => {
            if entry.planned == Some(true) || entry.thread_id.is_none() {
                2
            } else {
                3
            }
        }
        StorageCleanupOutcome::Unknown(_) => 0,
    }
}

/// Start the automatic storage cleanup schedule (v1 `Schedule.spaced("1 hour")` + coalesced
/// `requestSweep` worker, `storageCleanup.ts:1110-1155`). Never sweeps at `t = 0` so startup stays
/// fast and tests are not raced; stops cleanly when the host drops or shuts down.
pub(crate) fn start_schedule(host: &crate::core::Host) {
    let weak: Weak<crate::core::Inner> = Arc::downgrade(&host.inner);
    let every = host.inner.opts.storage_cleanup_sweep;
    let wake = host.inner.forge.storage_cleanup().wake();
    let task = tokio::spawn(async move {
        let mut tick = every.map(|d| {
            let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + d, d);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval
        });
        loop {
            // An interval tick while a run is active is skipped (PRD G2: never a queued second
            // run); a sweep request (a thread was deleted or archived) asks the active run for one
            // more pass (GOAT 1 capacity-1 requestSweep). The loop never waits for a run, so no
            // tick or wake piles up behind one.
            let requested = tokio::select! {
                _ = async {
                    match tick.as_mut() {
                        Some(interval) => {
                            interval.tick().await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                } => false,
                _ = wake.notified() => true,
            };
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let host = crate::core::Host { inner };
            if host.is_shutting_down() {
                return;
            }
            let settings = host.inner.settings.get();
            let active = rules(&settings).is_some()
                || settings.storage_cleanup.worktree_snapshot_days.is_some();
            if active {
                let when_active = if requested {
                    WhenActive::Join(Some(FollowUp {
                        force: true,
                        ..FollowUp::default()
                    }))
                } else {
                    WhenActive::Skip
                };
                let _ = accept(&host, StorageCleanupTrigger::Automatic, when_active);
            }
            drop(host);
        }
    });
    host.track(&task);
}

/// Starts a run in the background, or joins (or skips, per `when_active`) the active one: the
/// run's state now and a receiver for how it ends. `None` when skipped.
pub(crate) fn accept(
    host: &crate::core::Host,
    trigger: StorageCleanupTrigger,
    when_active: WhenActive,
) -> Option<(
    StorageCleanupRun,
    tokio::sync::watch::Receiver<Option<RunOutcome>>,
)> {
    let started = now_ms();
    let mut first = None;
    let begun = host
        .inner
        .forge
        .storage_cleanup()
        .begin(when_active, |id, number| {
            let run = first_run(id, number, trigger.clone(), started);
            first = Some(run.clone());
            run
        });
    match begun {
        Begin::Skipped => None,
        Begin::Joined { id, number, done } => {
            let run = host
                .inner
                .forge
                .storage_cleanup()
                .latest_run()
                .filter(|r| r.run_id.0 == id)
                .or_else(|| host.inner.forge.storage_cleanup().ended_run(&id))
                .map(|r| (*r).clone())
                .unwrap_or_else(|| first_run(&id, number, trigger, started));
            Some((run, done))
        }
        Begin::Started {
            id,
            number,
            done,
            done_tx,
        } => {
            let run = first.unwrap_or_else(|| first_run(&id, number, trigger.clone(), started));
            let progress = Arc::new(Progress::new(host.clone(), run.clone()));
            // The guard exists before the task: an abort before its first poll (host shutdown right
            // after this) drops it with the unpolled future and still ends the run.
            let guard = FlightGuard {
                host: host.clone(),
                id,
                progress: progress.clone(),
                armed: true,
            };
            let task = tokio::spawn(Box::pin(drive(
                host.clone(),
                guard,
                trigger,
                started,
                progress,
                done_tx,
            )));
            host.track(&task);
            Some((run, done))
        }
    }
}

/// How the run behind `done` ended; an error when it stopped without an outcome.
async fn wait_for(mut done: tokio::sync::watch::Receiver<Option<RunOutcome>>) -> RunOutcome {
    loop {
        if let Some(outcome) = done.borrow_and_update().clone() {
            return outcome;
        }
        if done.changed().await.is_err() {
            return done.borrow().clone().unwrap_or_else(|| Err(STOPPED.into()));
        }
    }
}

/// One cleanup run, started or joined, waited for: its report (tests, internal callers).
pub async fn run(
    host: &crate::core::Host,
    trigger: StorageCleanupTrigger,
) -> Result<StorageCleanupReport, String> {
    let Some((_, done)) = accept(host, trigger, WhenActive::Join(None)) else {
        return Err("no cleanup run".into());
    };
    wait_for(done).await.map(|r| (*r).clone())
}

/// Clears the flight and ends the run's state if its task stops without finishing (aborted at
/// host shutdown, or a panic); dropping `done` with it tells every waiter.
struct FlightGuard {
    host: crate::core::Host,
    id: String,
    progress: Arc<Progress>,
    armed: bool,
}

impl Drop for FlightGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let progress = self.progress.clone();
        self.host
            .inner
            .forge
            .storage_cleanup()
            .abandon(&self.id, |s| {
                s.publish_run(progress.finished(None, Some(STOPPED)))
            });
    }
}

/// Aborts the progress ticker when the run ends (or its task is dropped).
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The run task: passes until no follow-up is pending, then one merged report and the end state,
/// published together under the flight lock.
async fn drive(
    host: crate::core::Host,
    mut guard: FlightGuard,
    mut trigger: StorageCleanupTrigger,
    started: i64,
    progress: Arc<Progress>,
    done_tx: tokio::sync::watch::Sender<Option<RunOutcome>>,
) {
    let id = guard.id.clone();
    let ticker = {
        let progress = Arc::downgrade(&progress);
        tokio::spawn(async move {
            let mut every = tokio::time::interval(PROGRESS_EVERY);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                let Some(progress) = progress.upgrade() else {
                    return;
                };
                progress.flush(false);
            }
        })
    };
    let _ticker = AbortOnDrop(ticker.abort_handle());
    let mut merged: Option<Pass> = None;
    let mut outcome: Option<RunOutcome> = None;
    loop {
        progress.new_pass(trigger.clone());
        let (result, generation) = Box::pin(run_pass(&host, trigger.clone(), &progress)).await;
        let failed = match result {
            Ok(pass) => {
                merged = Some(match merged.take() {
                    Some(earlier) => earlier.then(pass),
                    None => pass,
                });
                None
            }
            Err(e) => {
                tracing::warn!(error = %e, "storage cleanup pass failed");
                Some(e)
            }
        };
        let next =
            host.inner
                .forge
                .storage_cleanup()
                .next_pass_or_finish(&id, generation, |storage| {
                    let report = merged.as_ref().map(|m| m.report(started, &id));
                    if let Some(report) = &report {
                        storage.publish(report.clone());
                    }
                    let end = progress.finished(report.as_ref(), failed.as_deref());
                    #[cfg(test)]
                    FINISHED
                        .lock()
                        .unwrap()
                        .entry(host.inner.opts.data_dir.clone())
                        .or_default()
                        .push(end.clone());
                    storage.publish_run(end);
                    outcome = Some(match (failed.clone(), report) {
                        (Some(e), _) => Err(e),
                        (None, Some(report)) => Ok(Arc::new(report)),
                        (None, None) => Err(STOPPED.into()),
                    });
                });
        match next {
            Some(follow_up) => {
                if follow_up.manual {
                    trigger = StorageCleanupTrigger::Manual;
                }
            }
            None => break,
        }
    }
    guard.armed = outcome.is_none();
    drop(guard);
    done_tx.send_replace(Some(outcome.unwrap_or_else(|| Err(STOPPED.into()))));
}

/// One pass's result before the run's report is made: every entry (not yet cut to
/// [MAX_ENTRIES]) and the preview it showed.
struct Pass {
    trigger: StorageCleanupTrigger,
    entries: Vec<StorageCleanupReportEntry>,
    preview: Option<WorktreeCleanupPreview>,
}

impl Pass {
    /// This pass after `self`, an earlier pass of the same run: the later pass decides every
    /// worktree it saw again (one entry per path, the later one wins); removals and failures of the
    /// earlier pass for worktrees it did not see again stay (a removed worktree is gone).
    fn then(self, later: Pass) -> Pass {
        let key = |e: &StorageCleanupReportEntry| e.path.as_ref().map(|p| p.0.clone());
        let seen: std::collections::HashSet<Option<String>> =
            later.entries.iter().map(key).collect();
        let mut entries: Vec<StorageCleanupReportEntry> = self
            .entries
            .into_iter()
            .filter(|e| e.outcome != StorageCleanupOutcome::Kept && !seen.contains(&key(e)))
            .collect();
        entries.extend(later.entries);
        Pass {
            trigger: later.trigger,
            entries,
            preview: later.preview,
        }
    }

    /// The run's report: counts from every entry, then the entries ordered and cut.
    fn report(&self, started: i64, run_id: &str) -> StorageCleanupReport {
        let mut counts = StorageCleanupCounts {
            removed: 0,
            kept: 0,
            failed: 0,
        };
        for e in &self.entries {
            match e.outcome {
                StorageCleanupOutcome::Removed => counts.removed += 1,
                StorageCleanupOutcome::Kept => counts.kept += 1,
                _ => counts.failed += 1,
            }
        }
        let mut entries = self.entries.clone();
        entries.sort_by_key(entry_priority);
        let omitted = entries.len().saturating_sub(MAX_ENTRIES) as u64;
        entries.truncate(MAX_ENTRIES);
        StorageCleanupReport {
            trigger: self.trigger.clone(),
            started_at: iso(started),
            finished_at: iso(now_ms()),
            entries,
            counts,
            omitted_count: omitted,
            bytes_freed: 0,
            worktree_preview: self.preview.clone(),
            run_id: Some(CleanupRunId(run_id.to_string())),
        }
    }
}

/// One cleanup pass: plan, then (when the preview allows) remove each planned worktree with the
/// snapshot + rename-to-trash core. Returns the pass and the preview generation it gated with.
async fn run_pass(
    host: &crate::core::Host,
    trigger: StorageCleanupTrigger,
    progress: &Progress,
) -> (Result<Pass, String>, u64) {
    let generation_now = || {
        host.inner
            .forge
            .storage_cleanup()
            .preview_generation()
            .load(Ordering::SeqCst)
    };
    let mut generation = generation_now();
    #[cfg(test)]
    {
        *PASSES
            .lock()
            .unwrap()
            .entry(host.inner.opts.data_dir.clone())
            .or_default() += 1;
    }
    let result = run_pass_inner(host, trigger, progress, &mut generation).await;
    (result, generation)
}

async fn run_pass_inner(
    host: &crate::core::Host,
    trigger: StorageCleanupTrigger,
    progress: &Progress,
    generation: &mut u64,
) -> Result<Pass, String> {
    let lock = host.inner.forge.storage_cleanup().run_lock();
    let _run = lock.lock().await;
    let started = now_ms();
    let settings = host.inner.settings.get();
    let preview_setting = settings.storage_cleanup.worktree_cleanup_preview;
    let data_dir = host.inner.opts.data_dir.clone();
    let trash_root = data_dir.join("trash").join("worktrees");
    let git = Git::default();
    if let Some(days) = settings.storage_cleanup.worktree_snapshot_days {
        host.inner
            .forge
            .worktree_snapshots()
            .expire(&git, started, days)
            .await;
    }
    let trash_for_expire = trash_root.clone();
    let _ = tokio::task::spawn_blocking(move || expire_trash(&trash_for_expire, started)).await;
    let mut entries = Vec::new();
    let mut preview = None;
    if let Some(rules) = rules(&settings) {
        let snapshot_covers =
            rules.worktree_snapshot_changes && !keep_any_local_files(&rules.worktree_keep_when);
        let decisions = plan_with(host, &rules, started, Some(progress)).await?;
        let planned: Vec<String> = decisions
            .iter()
            .filter(|d| d.remove.is_some())
            .map(|d| d.facts.entry.path.to_string_lossy().into_owned())
            .collect();
        // The gate reads and writes the preview file under the preview lock, and the generation
        // read in the same section says which responses this pass saw (later ones ask the run for
        // another pass).
        let gating = preview_setting && !planned.is_empty();
        let dir = data_dir.clone();
        let p = planned.clone();
        let lock = host.inner.forge.storage_cleanup().preview_lock();
        let counter = host.inner.forge.storage_cleanup().preview_generation();
        let (gated, seen) = tokio::task::spawn_blocking(move || {
            let _preview = lock
                .lock()
                .map_err(|_| "cleanup preview lock".to_string())?;
            let seen = counter.load(Ordering::SeqCst);
            let gated = if gating {
                gate(&dir, &p, started)?
            } else {
                None
            };
            Ok::<_, String>((gated, seen))
        })
        .await
        .map_err(|e| e.to_string())??;
        *generation = seen;
        preview = gated;
        #[cfg(test)]
        {
            let hook = AFTER_GATE.lock().unwrap().remove(&data_dir);
            if let Some((reached, release)) = hook {
                reached.notify_one();
                release.notified().await;
            }
        }
        for d in decisions {
            let entry =
                |outcome: StorageCleanupOutcome, reason: String| StorageCleanupReportEntry {
                    kind: StorageCleanupKind::Worktree,
                    outcome,
                    reason: text(reason),
                    path: Some(CleanupPath(
                        d.facts.entry.path.to_string_lossy().into_owned(),
                    )),
                    project_path: Some(CleanupPath(
                        d.facts.entry.repository.to_string_lossy().into_owned(),
                    )),
                    thread_id: d.owner.as_ref().map(|c| c.id.clone()),
                    thread_title: d.owner.as_ref().map(|c| text(c.title.clone())),
                    bytes: None,
                    files: None,
                    snapshot_ref: None,
                    planned: None,
                };
            let Some(reason) = d.remove.clone() else {
                entries.push(entry(StorageCleanupOutcome::Kept, d.keep.clone()));
                continue;
            };
            if preview.is_some() {
                progress.checked(&StorageCleanupOutcome::Kept);
                let mut e = entry(
                    StorageCleanupOutcome::Kept,
                    format!("Will be cleaned up once cleanup starts: {reason}"),
                );
                e.planned = Some(true);
                entries.push(e);
                continue;
            }
            let path = d.facts.entry.path.clone();
            let expected_managed = match super::managed_record::load(&host.inner.opts.data_dir) {
                Ok(records) => records
                    .into_iter()
                    .find(|r| super::managed_record::matches_path(r, &path)),
                Err(_) => {
                    progress.checked(&StorageCleanupOutcome::Kept);
                    entries.push(entry(
                        StorageCleanupOutcome::Kept,
                        "cannot read managed worktree ownership".into(),
                    ));
                    continue;
                }
            };
            let expected_head = d.facts.head.clone();
            let expected_owner = d.owner.as_ref().map(|c| c.id.as_str().to_string());
            let input = RemovalInput {
                thread_id: d
                    .owner
                    .as_ref()
                    .map(|c| c.id.as_str().to_string())
                    .unwrap_or_else(|| "worktree".into()),
                project_id: d
                    .owner
                    .as_ref()
                    .and_then(|c| c.project_id.as_ref().map(|p| p.as_str().to_string())),
                worktree_path: path.clone(),
                branch: d.facts.entry.branch.clone(),
                base_ref: d
                    .owner
                    .as_ref()
                    .and_then(|c| c.workspace.as_ref().and_then(|w| w.base_ref.clone())),
                reason: reason.clone(),
                trash_root: trash_root.clone(),
                // A GOAT-made worktree: the folder that moves must still be the recorded one.
                moved_check: expected_managed
                    .as_ref()
                    .and_then(super::managed_record::moved_check),
            };
            let outcome = remove(
                &git,
                host.inner.forge.worktree_snapshots(),
                &input,
                None,
                async || {
                    if expected_managed
                        .as_ref()
                        .is_some_and(|r| !super::managed_record::owns(r, &path))
                    {
                        return Some("managed worktree identity changed".into());
                    }
                    // Fresh facts under the exclusive workspace lease right before the move (v1
                    // blockedSinceCheck / removalSettingsChanged): settings, threads (busy, live
                    // session, pinned, shared or new owner), project roots, HEAD commit, and local
                    // changes when snapshot coverage is off.
                    let current = host.inner.settings.get();
                    if crate::worktree::cleanup_run::rules(&current).as_ref() != Some(&rules)
                        || current.storage_cleanup.worktree_cleanup_preview != preview_setting
                    {
                        return Some("settings changed since check".into());
                    }
                    let Ok(ctx) = host_context(host) else {
                        return Some("its threads could not be read".into());
                    };
                    if !matches!(
                        super::inventory::still_listed(
                            &git,
                            &ctx,
                            &path,
                            Some(&d.facts.entry.repository)
                        )
                        .await,
                        Ok(Some(_))
                    ) {
                        return Some("worktree ownership changed".into());
                    }
                    if contains_project(&ctx.project_roots, &path) {
                        return Some("contains a project checkout".into());
                    }
                    let live = live_threads(host);
                    let holders = threads_within(&ctx.threads, &path);
                    if holders.len() > 1 {
                        return Some("a thread started using it".into());
                    }
                    if holders
                        .iter()
                        .any(|t| t.busy || live.contains(&t.thread_id))
                    {
                        return Some("a thread started using it".into());
                    }
                    let current_owner = holders.first().map(|t| t.thread_id.as_str());
                    if current_owner != expected_owner.as_deref() {
                        return Some("a thread started using it".into());
                    }
                    if let Some(owner_id) = current_owner {
                        let cards = host.inner.store.cards();
                        match cards.iter().find(|c| c.id.as_str() == owner_id) {
                            None => return Some("a thread changed since check".into()),
                            Some(c) if c.pinned_at.is_some() => {
                                return Some("thread is pinned".into());
                            }
                            Some(c)
                                if d.owner.as_ref().is_some_and(|prev| {
                                    activity_at(c) != activity_at(prev)
                                        || c.archived_at != prev.archived_at
                                        || c.settled_at != prev.settled_at
                                }) =>
                            {
                                return Some("thread activity changed since check".into());
                            }
                            Some(_) => {}
                        }
                    }
                    let current_head = super::remove_host::line(
                        &git,
                        &path,
                        &["rev-parse", "--verify", "HEAD"],
                        10,
                    )
                    .await
                    .map(|s| s.trim().to_string());
                    if expected_head.is_none() || current_head != expected_head {
                        return Some("commit changed since check".into());
                    }
                    if !snapshot_covers
                        && let Some(why) =
                            local_changes(&git, &path, &rules.worktree_keep_when).await
                    {
                        return Some(why);
                    }
                    None
                },
            )
            .await;
            match outcome {
                RemovalOutcome::Removed { snapshot_ref, .. } => {
                    if let Err(error) =
                        super::managed_record::retire(&host.inner.opts.data_dir, &path)
                    {
                        tracing::warn!(%error, "could not retire managed worktree ownership");
                    }
                    let mut e = entry(StorageCleanupOutcome::Removed, reason);
                    e.snapshot_ref = Some(text(snapshot_ref));
                    entries.push(e);
                }
                RemovalOutcome::Kept { reason } => {
                    entries.push(entry(StorageCleanupOutcome::Kept, reason));
                }
                RemovalOutcome::Retained {
                    snapshot_ref,
                    recoverable_path,
                    reason,
                    ..
                } => {
                    let mut e = entry(
                        StorageCleanupOutcome::Failed,
                        format!("{reason}; it is at {}", recoverable_path.display()),
                    );
                    e.snapshot_ref = Some(text(snapshot_ref));
                    entries.push(e);
                }
                RemovalOutcome::Unknown { reason, .. } => {
                    entries.push(entry(StorageCleanupOutcome::Failed, reason));
                }
            }
            if let Some(last) = entries.last() {
                progress.checked(&last.outcome);
            }
        }
    }
    Ok(Pass {
        trigger,
        entries,
        preview,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2025-01-01 00:00 UTC: an mtime far older than any age limit.
    fn long_ago() -> std::time::SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_735_689_600)
    }

    /// Sets the mtime of one file or folder with std, so the tests need no Unix `touch`/`find`.
    fn set_mtime(path: &Path, at: std::time::SystemTime) {
        let mut open = std::fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES; FILE_FLAG_BACKUP_SEMANTICS lets a folder be opened.
            open.access_mode(0x0100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        open.read(true);
        open.open(path)
            .and_then(|f| f.set_modified(at))
            .unwrap_or_else(|e| panic!("set mtime of {}: {e}", path.display()));
    }

    /// `path` and everything under it get `at` as mtime (what `find -exec touch` did).
    fn set_mtime_tree(path: &Path, at: std::time::SystemTime) {
        if std::fs::symlink_metadata(path).unwrap().is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                set_mtime_tree(&entry.unwrap().path(), at);
            }
        }
        set_mtime(path, at);
    }

    // cc-03 P1 on 1c79b2e9ec9: trash is aged by the move time in its name, not by mtime.
    #[test]
    fn trash_is_aged_by_its_move_stamp_and_unstamped_names_stay() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("trash");
        let now = now_ms();
        let stamp = |ms: i64| {
            chrono::DateTime::from_timestamp_millis(ms)
                .unwrap()
                .format("%Y%m%dT%H%M%SZ")
                .to_string()
        };
        let fresh = trash.join(format!("wt-a-{}-0a1b2c3d", stamp(now - 60_000)));
        let old = trash.join(format!("wt-b-{}-0a1b2c3d", stamp(now - 8 * DAY_MS)));
        let odd = trash.join("hand-made");
        for p in [&fresh, &old, &odd] {
            std::fs::create_dir_all(p.join("sub")).unwrap();
            // An old root mtime (a rename keeps it) must not make a fresh entry expire.
            set_mtime(p, long_ago());
        }
        expire_trash(&trash, now);
        assert!(fresh.exists(), "moved a minute ago");
        assert!(!old.exists(), "moved eight days ago");
        assert!(odd.exists(), "no stamp: never removed");
        assert_eq!(moved_at_ms("x-20260101T000000Z-zzzzzzzz"), None);
    }

    // cc-03 P3 on 1c79b2e9ec9: a file edited in a subfolder makes a worktree "in use" even though
    // the root's mtime is old.
    #[test]
    fn a_worktree_is_aged_by_its_newest_change_a_few_levels_down() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(wt.join("src/deep")).unwrap();
        std::fs::write(wt.join("src/deep/main.rs"), "fn main() {}").unwrap();
        std::fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
        let old = |p: &Path| set_mtime_tree(p, long_ago());
        let now = now_ms();
        old(&wt);
        assert!(folder_age_ms(&wt, now).unwrap() > 300 * DAY_MS, "all old");
        // Rewriting an existing file changes only that file's mtime, not its folders'.
        std::fs::write(wt.join("src/deep/main.rs"), "fn main() { edited() }").unwrap();
        assert!(
            folder_age_ms(&wt, now_ms()).unwrap() < HOUR_MS,
            "an edit two levels down counts"
        );
        // Build and dependency folders are not walked: a fresh file there alone doesn't count.
        old(&wt);
        std::fs::write(wt.join("node_modules/pkg/index.js"), "x").unwrap();
        set_mtime(&wt.join("node_modules"), long_ago());
        set_mtime(&wt.join("node_modules/pkg"), long_ago());
        assert!(
            folder_age_ms(&wt, now_ms()).unwrap() > 300 * DAY_MS,
            "node_modules skipped"
        );
    }

    #[tokio::test]
    async fn unknown_keep_when_policy_fails_closed_as_any_local_files() {
        let unknown = WorktreeKeepWhen::Unknown("future-policy".into());
        assert!(keep_any_local_files(&unknown));
        assert!(keep_any_local_files(&WorktreeKeepWhen::AnyLocalFiles));
        assert!(!keep_any_local_files(&WorktreeKeepWhen::UncommittedChanges));
        assert!(!keep_any_local_files(&WorktreeKeepWhen::TrackedChanges));

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run_git = |args: &[&str]| {
            let status = goat2_host_testkit::git()
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@goat.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), ".env.local\ntarget/\n").unwrap();
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-q", "-m", "init"]);

        // Ignored build output alone does not count as a local file.
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/bin"), "x").unwrap();
        let git = Git::default();
        assert_eq!(local_changes(&git, &repo, &unknown).await, None);

        // An ignored non-build file keeps the worktree under Unknown(_) just like AnyLocalFiles.
        std::fs::write(repo.join(".env.local"), "SECRET=1\n").unwrap();
        assert_eq!(
            local_changes(&git, &repo, &unknown).await.as_deref(),
            Some("has local files git ignores")
        );
        assert_eq!(
            local_changes(&git, &repo, &WorktreeKeepWhen::UncommittedChanges).await,
            None
        );

        // Non-git path fails closed.
        let not_repo = dir.path().join("not-a-repo");
        std::fs::create_dir_all(&not_repo).unwrap();
        assert!(local_changes(&git, &not_repo, &unknown).await.is_some());
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@goat.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(dir: &Path, file: &str) -> String {
        std::fs::write(dir.join(file), file).unwrap();
        git_in(dir, &["add", file]);
        git_in(dir, &["commit", "-q", "-m", file]);
        git_in(dir, &["rev-parse", "HEAD"])
    }

    /// `git worktree add -q <options> <wts>/<name> [<start>]` in `repo`.
    fn add_worktree(
        repo: &Path,
        wts: &Path,
        name: &str,
        options: &[&str],
        start: Option<&str>,
    ) -> PathBuf {
        let path = wts.join(name);
        let path_text = path.to_string_lossy().into_owned();
        let mut args = vec!["worktree", "add", "-q"];
        args.extend_from_slice(options);
        args.push(&path_text);
        args.extend(start);
        git_in(repo, &args);
        path
    }

    /// A repository (with or without a pushed remote) and five linked worktrees: on main's tip,
    /// on a commit another branch has as tip, on a commit another branch contains, on a commit
    /// only it has, and detached on a commit two branches have as tip.
    fn five_worktrees(dir: &Path, with_remote: bool) -> (PathBuf, PathBuf) {
        let repo = dir.join("project");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        commit(&repo, "base.txt");
        if with_remote {
            let bare = dir.join("origin.git");
            let bare_text = bare.to_string_lossy().into_owned();
            git_in(dir, &["init", "-q", "--bare", &bare_text]);
            git_in(&repo, &["remote", "add", "origin", &bare_text]);
            git_in(&repo, &["push", "-q", "origin", "main"]);
            git_in(&repo, &["fetch", "-q", "origin"]);
            git_in(&repo, &["remote", "set-head", "origin", "main"]);
        }
        let wts = dir.join("wts");
        add_worktree(&repo, &wts, "pushed", &["-b", "pushed"], None);
        let tip = add_worktree(&repo, &wts, "tip", &["-b", "tip-a"], None);
        let c1 = commit(&tip, "c1.txt");
        git_in(&repo, &["branch", "tip-b", &c1]);
        let contained = add_worktree(&repo, &wts, "contained", &["-b", "contained"], Some(&c1));
        let c2 = commit(&contained, "c2.txt");
        let c3 = git_in(
            &repo,
            &[
                "commit-tree",
                &format!("{c2}^{{tree}}"),
                "-p",
                &c2,
                "-m",
                "desc",
            ],
        );
        git_in(&repo, &["branch", "desc", &c3]);
        let lonely = add_worktree(&repo, &wts, "lonely", &["-b", "lonely"], None);
        commit(&lonely, "lonely.txt");
        add_worktree(&repo, &wts, "detached", &["--detach"], Some(&c1));
        (repo, wts)
    }

    // Lane WC R4 + plan review P2: what a pass reads once per repository decides only what the
    // per-worktree git calls would decide (on a remote, the tip of another branch, contained in
    // another branch, alone, detached; with and without remotes), and the default-branch check
    // compares with the same ref (a remote default, the project branch, a detached project HEAD:
    // none).
    #[tokio::test]
    async fn repository_facts_answer_as_the_per_worktree_checks_do() {
        use super::super::inventory::{InventoryContext, scan_with};

        for with_remote in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (repo, wts) = five_worktrees(dir.path(), with_remote);
            let ctx = InventoryContext {
                threads: vec![],
                project_roots: vec![repo.clone()],
                managed_roots: vec![wts.clone()],
                managed_records: vec![],
            };
            let git = Git::default();
            let facts = scan_with(&git, &ctx, None, false).await.unwrap();
            let linked: Vec<&WorktreeFacts> = facts.iter().filter(|f| !f.entry.main).collect();
            assert_eq!(linked.len(), 5, "{facts:?}");
            let heads: Vec<String> = linked.iter().filter_map(|f| f.head.clone()).collect();
            let repository = linked[0].entry.repository.clone();
            let shared = RepoFacts::read(&git, &repository, &heads).await;
            let mut saved = Vec::new();
            for f in &linked {
                let old = saved_by(&git, &with_ahead(&git, f).await).await;
                let new = commits_saved(&git, Some(&shared), f).await;
                assert_eq!(
                    old.is_some(),
                    new.is_some(),
                    "{:?}: {old:?} vs {new:?}",
                    f.entry.path
                );
                if old.as_deref() == Some("every commit is on a remote") {
                    assert_eq!(new, old);
                }
                if new.is_some() {
                    saved.push(
                        f.entry
                            .path
                            .file_name()
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
                assert_eq!(
                    integrated_with_default(&git, Some(&shared), f).await,
                    integrated_with_default(&git, None, f).await,
                    "{:?}",
                    f.entry.path
                );
            }
            saved.sort();
            assert_eq!(
                saved,
                ["contained", "detached", "pushed", "tip"],
                "with_remote={with_remote}"
            );
            let pushed = linked
                .iter()
                .find(|f| f.entry.path.ends_with("pushed"))
                .unwrap();
            assert_eq!(
                integrated_with_default(&git, Some(&shared), pushed).await,
                Some(with_remote)
            );
            if !with_remote {
                // No project branch to compare with: both fail closed.
                git_in(&repo, &["checkout", "-q", "--detach"]);
                let fresh = RepoFacts::read(&git, &repository, &heads).await;
                assert_eq!(
                    integrated_with_default(&git, Some(&fresh), pushed).await,
                    None
                );
                assert_eq!(integrated_with_default(&git, None, pushed).await, None);
            }
        }
    }

    // Lane WC R4/R7: the check right before a removal finds the same worktree as scan_one with two
    // git calls when its repository is a registered project (the hint), and takes the full check
    // otherwise: a root the fresh context no longer has, or a hint that is no project.
    #[tokio::test]
    async fn still_listed_matches_scan_one_with_fewer_git_calls() {
        use super::super::git::spawn_log;
        use super::super::inventory::{InventoryContext, scan_one, still_listed};

        let dir = tempfile::tempdir().unwrap();
        let (repo, wts) = five_worktrees(dir.path(), false);
        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        git_in(&other, &["init", "-q", "-b", "main"]);
        commit(&other, "o.txt");
        let ctx = InventoryContext {
            threads: vec![],
            project_roots: vec![other.clone(), repo.clone()],
            managed_roots: vec![wts.clone()],
            managed_records: vec![],
        };
        let git = Git::default();
        let target = wts.join("lonely");
        let before = spawn_log::under(dir.path()).len();
        let slow = scan_one(&git, &ctx, &target)
            .await
            .unwrap()
            .expect("listed");
        let slow_calls = spawn_log::under(dir.path()).len() - before;
        let before = spawn_log::under(dir.path()).len();
        let fast = still_listed(&git, &ctx, &target, Some(&repo))
            .await
            .unwrap()
            .expect("listed");
        let fast_calls = spawn_log::under(dir.path()).len() - before;
        assert_eq!(
            (
                &fast.entry.path,
                &fast.entry.branch,
                &fast.head,
                fast.entry.managed
            ),
            (
                &slow.entry.path,
                &slow.entry.branch,
                &slow.head,
                slow.entry.managed
            )
        );
        assert_eq!(fast_calls, 2, "worktree list + the hinted root");
        assert!(slow_calls >= 5, "{slow_calls}");
        // A hint that is no project of the context: the full check, same answer.
        assert!(matches!(
            still_listed(&git, &ctx, &target, Some(&other)).await,
            Ok(Some(_))
        ));
        // The project is gone from the fresh context: refused, as scan_one refuses.
        let gone = InventoryContext {
            project_roots: vec![other.clone()],
            ..ctx
        };
        assert!(scan_one(&git, &gone, &target).await.is_err());
        assert!(
            still_listed(&git, &gone, &target, Some(&repo))
                .await
                .is_err()
        );
    }

    #[test]
    fn entry_priority_orders_failures_and_removals_ahead_of_kept() {
        let mk = |outcome: StorageCleanupOutcome,
                  planned: Option<bool>,
                  owner: Option<&str>|
         -> StorageCleanupReportEntry {
            StorageCleanupReportEntry {
                kind: StorageCleanupKind::Worktree,
                outcome,
                reason: text("r"),
                path: None,
                project_path: None,
                thread_id: owner.map(goat2_contracts::ThreadId::new),
                thread_title: None,
                bytes: None,
                files: None,
                snapshot_ref: None,
                planned,
            }
        };
        let mut entries = [
            mk(StorageCleanupOutcome::Kept, None, Some("t1")),
            mk(StorageCleanupOutcome::Kept, Some(true), Some("t2")),
            mk(StorageCleanupOutcome::Removed, None, Some("t3")),
            mk(StorageCleanupOutcome::Failed, None, Some("t4")),
            mk(StorageCleanupOutcome::Kept, None, None),
        ];
        entries.sort_by_key(entry_priority);
        assert_eq!(entries[0].outcome, StorageCleanupOutcome::Failed);
        assert_eq!(entries[1].outcome, StorageCleanupOutcome::Removed);
        assert_eq!(entries[2].planned, Some(true));
        assert!(entries[3].thread_id.is_none());
        assert_eq!(
            entries[4].thread_id.as_ref().map(|t| t.as_str()),
            Some("t1")
        );
    }
}
