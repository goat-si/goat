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
//! age); preview gating tracks each worktree individually so already-seen (after a day) or
//! confirmed worktrees clean up without being reset when newly planned worktrees join.
//!
//! Differences from v1, also in `docs/PROVENANCE.md`: `worktree_on_merge` reaches a worktree only
//! when a linked pull request of its thread from that branch merged (never a fresh zero-commit
//! branch via `merge-base --is-ancestor`, which belongs to `worktree_unchanged`), and the commit and
//! local-change checks still apply (P5-07); other GOAT homes on this machine keep what they bind
//! (`other_homes`, checked in the plan and again before each move, as are live terminals and the
//! merged pull request); `bytes` is the measured size (`disk_usage`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::ThreadCard;
use goat2_contracts::storage_cleanup::{
    CleanupPreviewResponse, StorageCleanupOutcome, StorageCleanupReport, StorageCleanupReportEntry,
    StorageCleanupRun, StorageCleanupRunState, StorageCleanupTrigger, WorktreeCleanupRules,
};

use futures_util::{StreamExt, stream};

use super::cleanup_fs::{expire_trash, folder_ages};
use super::git::Git;
use super::inventory::{
    InventoryContext, ThreadPaths, WorktreeFacts, contains_project, host_context, scan_with,
    threads_within,
};
use super::removal::{RemovalInput, RemovalOutcome};
use super::storage::{Begin, FollowUp, RunOutcome, WhenActive};
use super::{disk_usage, other_homes};

mod plan;

pub use super::cleanup_core::*;
pub use plan::plan;
pub(crate) use plan::plan_facts;
use plan::plan_with;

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
            .forge_state()
            .storage_cleanup()
            .publish_run(s.run.clone());
    }

    fn update(&self, change: impl FnOnce(&mut StorageCleanupRun)) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        change(&mut s.run);
        s.dirty = true;
        self.publish(&mut s, false);
    }

    /// Publishes a pending change (the ticker), or now whatever the interval (`force`).
    fn flush(&self, force: bool) {
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut s = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        host.forge_state()
            .storage_cleanup()
            .latest()
            .map(|r| (*r).clone())
    };
    if !host
        .settings_store()
        .get()
        .storage_cleanup
        .worktree_cleanup_preview
    {
        return Ok((latest(), None));
    }
    let confirm = matches!(response, CleanupPreviewResponse::Confirm);
    let storage = host.forge_state().storage_cleanup();
    let (answer, generation) =
        respond_async(&host.options().data_dir, storage, preview_id, response).await?;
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
            .entry(host.options().data_dir.clone())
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
        host.forge_state()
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
        host.forge_state()
            .storage_cleanup()
            .latest_run()
            .filter(|r| r.run_id == run.run_id)
            .map(|r| (*r).clone())
            .unwrap_or_else(|| run.clone()),
    )
}

/// Threads whose agent may still use a folder: busy, an active run, live subagents, or an open
/// agent session (plan and the last check before each move use the same set).
fn live_threads(host: &crate::core::Host) -> Vec<String> {
    host.live_thread_ids_for_cleanup()
}

/// Whether the automatic cleanups wait because they would read an external volume that macOS has not allowed or that does
/// not answer ([InventoryContext::waits_for_volume]). A cleanup a person asks for never waits.
pub(crate) async fn waits_for_volume(host: &crate::core::Host) -> bool {
    let of = host.clone();
    let folder = tokio::task::spawn_blocking(move || {
        host_context(&of)
            .ok()?
            .waits_for_volume(&of.options().data_dir)
    })
    .await
    .ok()
    .flatten();
    if let Some(folder) = &folder {
        tracing::info!(
            folder = %folder.display(),
            "automatic worktree cleanup waits: macOS has not allowed this external volume, or it does not answer"
        );
    }
    folder.is_some()
}

/// Start the automatic storage cleanup schedule (v1 `Schedule.spaced("1 hour")` + coalesced
/// `requestSweep` worker, `storageCleanup.ts:1110-1155`). Never sweeps at `t = 0` so startup stays
/// fast and tests are not raced; stops cleanly when the host drops or shuts down.
pub(crate) fn start_schedule(host: &crate::core::Host) {
    let weak = host.downgrade();
    let every = host.options().storage_cleanup_sweep;
    let wake = host.forge_state().storage_cleanup().wake();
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
            let Some(host) = weak.upgrade() else {
                return;
            };
            if host.is_shutting_down() {
                return;
            }
            let settings = host.settings_store().get();
            let active = rules(&settings).is_some()
                || settings.storage_cleanup.worktree_snapshot_days.is_some();
            if active && !waits_for_volume(&host).await {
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
pub fn accept(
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
        .forge_state()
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
                .forge_state()
                .storage_cleanup()
                .latest_run()
                .filter(|r| r.run_id.0 == id)
                .or_else(|| host.forge_state().storage_cleanup().ended_run(&id))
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
            .forge_state()
            .storage_cleanup()
            .abandon(&self.id, |s| {
                s.publish_run(progress.finished(None, Some(STOPPED)))
            });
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
            host.forge_state()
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
                        .entry(host.options().data_dir.clone())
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

/// One cleanup pass: plan, then (when the preview allows) remove each planned worktree with the
/// snapshot + rename-to-trash core. Returns the pass and the preview generation it gated with.
async fn run_pass(
    host: &crate::core::Host,
    trigger: StorageCleanupTrigger,
    progress: &Progress,
) -> (Result<Pass, String>, u64) {
    let generation_now = || {
        host.forge_state()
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
            .entry(host.options().data_dir.clone())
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
    let lock = host.forge_state().storage_cleanup().run_lock();
    let _run = lock.lock().await;
    let started = now_ms();
    let settings = host.settings_store().get();
    let preview_setting = settings.storage_cleanup.worktree_cleanup_preview;
    let data_dir = host.options().data_dir.clone();
    let trash_root = data_dir.join("trash").join("worktrees");
    let git = Git::default();
    if let Some(days) = settings.storage_cleanup.worktree_snapshot_days {
        host.forge_state()
            .worktree_snapshots()
            .expire(&git, started, days)
            .await;
    }
    let trash_for_expire = trash_root.clone();
    let _ = tokio::task::spawn_blocking(move || expire_trash(&trash_for_expire, started)).await;
    let mut entries = Vec::new();
    let mut preview = None;
    let storage = host.forge_state().storage_cleanup();
    if let Some(rules) = rules(&settings) {
        let snapshot_covers =
            rules.worktree_snapshot_changes && !keep_any_local_files(&rules.worktree_keep_when);
        let decisions = plan_with(host, &rules, started, Some(progress)).await?;
        if crate::worktree::cleanup_run::rules(&host.settings_store().get()).is_none() {
            clear_preview_async(&data_dir, storage).await;
            return Ok(Pass {
                trigger,
                entries,
                preview,
            });
        }
        let planned: Vec<String> = decisions
            .iter()
            .filter(|d| d.remove.is_some())
            .map(|d| d.facts.entry.path.to_string_lossy().into_owned())
            .collect();
        let (gated, seen) =
            gate_async(preview_setting, &data_dir, planned, started, storage).await?;
        *generation = seen;
        preview = gated.preview.clone();
        let mut removed = Vec::new();
        #[cfg(test)]
        {
            let hook = AFTER_GATE.lock().unwrap().remove(&data_dir);
            if let Some((reached, release)) = hook {
                reached.notify_one();
                release.notified().await;
            }
        }
        for d in decisions {
            let entry = |outcome: StorageCleanupOutcome, reason: String| d.entry(outcome, reason);
            let Some(reason) = d.remove.clone() else {
                entries.push(entry(StorageCleanupOutcome::Kept, d.keep.clone()));
                continue;
            };
            let only_planned = gated.holds(&d.facts.entry.path);
            // What it holds on disk: what removing it frees (P5-07; null when not measured).
            let size = if only_planned {
                disk_usage::measure_for_preview(d.facts.entry.path.clone()).await
            } else {
                disk_usage::measure_for_report(d.facts.entry.path.clone()).await
            };
            let sized = |mut e: StorageCleanupReportEntry| {
                e.bytes = size.map(|u| u.bytes);
                e.files = size.map(|u| u.files);
                e
            };
            if only_planned {
                progress.checked(&StorageCleanupOutcome::Kept);
                let mut e = sized(entry(
                    StorageCleanupOutcome::Kept,
                    format!("Will be cleaned up once cleanup starts: {reason}"),
                ));
                e.planned = Some(true);
                entries.push(e);
                continue;
            }
            let path = d.facts.entry.path.clone();
            let expected_managed = match super::managed_record::load(&host.options().data_dir) {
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
            let scoped_git = goat2_host_worktree::managed_repo::git_for_verified_root(
                &git,
                &data_dir,
                &d.facts.entry.repository,
            );
            let expected_checkout_id = match d
                .facts
                .entry
                .checkout_id
                .as_deref()
                .map(goat2_host_worktree::checkout_id::CheckoutId::new)
            {
                Some(id) => Some(id),
                None if !d.facts.entry.main && !d.facts.entry.missing => {
                    match goat2_host_worktree::checkout_id::probe_checkout_id(
                        &path,
                        goat2_host_worktree::checkout_id::CheckoutIdProbeKind::DeleteVerify,
                    )
                    .await
                    {
                        Ok(id) => Some(id),
                        Err(
                            goat2_host_worktree::checkout_id::CheckoutIdProbeError::NotLinkedWorktree,
                        ) => None,
                        Err(err) => {
                            progress.checked(&StorageCleanupOutcome::Kept);
                            entries.push(sized(entry(
                                StorageCleanupOutcome::Kept,
                                format!("could not verify checkout identity: {err}"),
                            )));
                            continue;
                        }
                    }
                }
                None => None,
            };
            let checked = goat2_host_worktree::checkout_id::CheckedDeleteRequest::new(
                input,
                expected_checkout_id,
            );
            let outcome = match goat2_host_worktree::checkout_id::remove_checked(
                &scoped_git,
                host.forge_state().worktree_snapshots(),
                &checked,
                None,
                async || Ok(()),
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
                    let current = host.settings_store().get();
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
                    let homes = other_homes::read_async(host.options().data_dir.clone()).await;
                    let open = host.files_state().terminals().open_terminals().await;
                    if let Some(why) = homes.reason(&path).or_else(|| open.reason(&path)) {
                        return Some(why);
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
                        let cards = host.store().cards();
                        match cards.iter().find(|c| c.id.as_str() == owner_id) {
                            None => return Some("a thread changed since check".into()),
                            Some(c) if c.pinned_at.is_some() => {
                                return Some("thread is pinned".into());
                            }
                            Some(c)
                                if d.merged_pr.is_some_and(|n| {
                                    let branch = d.facts.entry.branch.as_deref();
                                    let pr = host.forge().merged_pr_for_card(c, &path, branch);
                                    pr.map(|pr| pr.number) != Some(n)
                                }) =>
                            {
                                return Some("pull request changed since check".into());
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
            .await
            {
                Ok(outcome) => outcome,
                Err(refusal) => RemovalOutcome::Kept {
                    reason: refusal.to_string(),
                },
            };
            let e = record_removal_outcome(&data_dir, &d, reason, size, outcome, &mut removed);
            if e.outcome != StorageCleanupOutcome::Removed {
                // The report lives in memory only; without this line nobody could tell later.
                let path = d.facts.entry.path.display();
                tracing::info!(%path, reason = %e.reason.0, "a worktree due for cleanup stayed");
            }
            progress.checked(&e.outcome);
            entries.push(e);
        }
        retire_preview_async(&data_dir, storage, removed).await;
    } else {
        clear_preview_async(&data_dir, storage).await;
    }
    Ok(Pass {
        trigger,
        entries,
        preview,
    })
}
