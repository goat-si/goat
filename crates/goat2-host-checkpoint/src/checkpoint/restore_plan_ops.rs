//! Checkpoint restore with a dry-run plan, redo, and the execution half of the restore safety gate
//! (part 2-02 §3.1-3.2). A restore and a redo publish the restoring mark and wait for overlapping
//! run starts without holding the thread lock (avoiding ABBA with `before_run_with`), then wait
//! for any pending seal, take the thread lock, folder lock and folder claim, re-run the caller's
//! gate, check the folder is the top of a linked worktree, and only then read, hash, record and
//! write.

use super::restore_apply::{self, Change, ObjectFormat, Record, State};
use super::restore_isolation::{self, RestoreGate, refusal};
use super::restore_plan::{self, CheckpointPlanError, MODE_LINK, unsupported};
use super::*;
use goat2_contracts::{
    CheckpointRedoPhase, CheckpointRestorePlan, CheckpointRestoreRefusalReason,
    checkpoint_restore_turn,
};
use std::collections::BTreeMap;

/// A restore or redo that ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRestoreApplied {
    /// The record that brings back the files from before.
    pub redo_id: String,
    /// The applied plan's hash (a restore only).
    pub plan_hash: Option<String>,
    pub created: u32,
    pub modified: u32,
    pub deleted: u32,
}

/// Held for a restore's whole rewrite; drops claim, folder, thread, restoring mark in that order
/// so waiting run starts wake only after all locks are released.
struct RestoreHold<'a> {
    _claim: Option<Box<dyn std::any::Any + Send>>,
    _folder: tokio::sync::OwnedMutexGuard<()>,
    _thread: tokio::sync::OwnedMutexGuard<()>,
    _restoring: RestoringGuard<'a>,
}

fn busy(message: &str) -> CheckpointPlanError {
    CheckpointPlanError::refused(refusal(CheckpointRestoreRefusalReason::Busy, message))
}

/// The refusal of a plan the working tree no longer matches.
pub fn stale_plan_refusal(
    expected: &str,
    actual: &str,
) -> goat2_contracts::CheckpointRestoreRefusal {
    let mut refused = refusal(
        CheckpointRestoreRefusalReason::StalePlan,
        "Files changed since the preview. Review the new plan before restoring.",
    );
    refused.alternatives.clear();
    refused.expected_plan_hash = Some(expected.to_owned());
    refused.actual_plan_hash = Some(actual.to_owned());
    refused
}

fn stale(expected: &str, actual: &str) -> CheckpointPlanError {
    CheckpointPlanError::refused(stale_plan_refusal(expected, actual))
}

fn changed_during() -> CheckpointPlanError {
    let mut refused = refusal(
        CheckpointRestoreRefusalReason::StalePlan,
        "Files changed while the restore was getting ready. Review the plan again before restoring.",
    );
    refused.alternatives.clear();
    CheckpointPlanError::refused(refused)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

async fn file_mode(cwd: &Path) -> Result<bool, CheckpointPlanError> {
    let out = restore_plan::read_only(cwd, ["config", "--bool", "core.fileMode"])
        .allow_nonzero()
        .run()
        .await?;
    Ok(out.line() != "false")
}

/// `cwd` is its repository's top level (plans name repository-relative paths).
async fn ensure_top(cwd: &Path) -> Result<(), CheckpointPlanError> {
    let out = restore_plan::read_only(
        cwd,
        ["rev-parse", "--path-format=absolute", "--show-toplevel"],
    )
    .run()
    .await?;
    let top = restore_isolation::canonical_folder(Path::new(&out.line())).await;
    if top.is_none() || top != restore_isolation::canonical_folder(cwd).await {
        return Err(unsupported(
            "A checkpoint file restore needs the thread's folder to be the top of its repository.",
        ));
    }
    Ok(())
}

/// Reads the raw state of `paths` off the runtime workers.
async fn read_states(
    cwd: &Path,
    paths: Vec<String>,
    format: ObjectFormat,
) -> Result<Vec<(String, State, Option<Vec<u8>>)>, CheckpointPlanError> {
    let root = cwd.to_path_buf();
    tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|p| {
                let (state, link) = restore_apply::read_state(&root, &p, format)?;
                Ok((p, state, link))
            })
            .collect::<std::io::Result<Vec<_>>>()
    })
    .await
    .map_err(std::io::Error::other)?
    .map_err(|_| changed_during())
}

/// Stores the bytes behind `states` as blobs (raw, durable) and checks git stored what was read.
async fn store_states(
    cwd: &Path,
    states: &[(String, State, Option<Vec<u8>>)],
) -> Result<BTreeMap<String, (u32, String)>, CheckpointPlanError> {
    let mut stored = BTreeMap::new();
    let files: Vec<&(String, State, Option<Vec<u8>>)> = states
        .iter()
        .filter(|(_, s, _)| s.as_ref().is_some_and(|(m, _)| *m != MODE_LINK))
        .collect();
    if !files.is_empty() {
        let mut args = capture::durable_write();
        args.extend(["hash-object", "-w", "--no-filters", "--stdin-paths"].map(str::to_owned));
        let stdin: Vec<u8> = files
            .iter()
            .flat_map(|(p, _, _)| format!("{p}\n").into_bytes())
            .collect();
        let out = Git::new(cwd, args)
            .stdin(stdin)
            .max_output(files.len() * 72 + 1024, git::Overflow::Error)
            .run()
            .await?;
        let text = out.text();
        let oids: Vec<&str> = text.lines().collect();
        if oids.len() != files.len() {
            return Err(changed_during());
        }
        for ((path, state, _), oid) in files.into_iter().zip(oids) {
            let Some((mode, read)) = state else { continue };
            if read != oid {
                return Err(changed_during());
            }
            stored.insert(path.clone(), (*mode, oid.to_owned()));
        }
    }
    for (path, state, link) in states {
        let (Some((mode, read)), Some(bytes)) = (state, link) else {
            continue;
        };
        let mut args = capture::durable_write();
        args.extend(["hash-object", "-w", "--no-filters", "--stdin"].map(str::to_owned));
        let oid = Git::new(cwd, args).stdin(bytes.clone()).run().await?.line();
        if &oid != read {
            return Err(changed_during());
        }
        stored.insert(path.clone(), (*mode, oid));
    }
    Ok(stored)
}

async fn restore_slot(cwd: &Path, slot: &str, previous: Option<&str>) {
    match previous {
        Some(commit) => {
            if let Err(err) = restore::update_undo_ref(cwd, slot, commit).await {
                tracing::warn!(
                    target: "goat2_host_checkpoint::checkpoint",
                    error = %err,
                    "checkpoint redo slot rollback failed"
                );
            }
        }
        None => restore::delete_undo_ref(cwd, slot).await,
    }
}

async fn is_work_tree_read_only(cwd: &Path) -> bool {
    restore_plan::read_only(cwd, ["rev-parse", "--is-inside-work-tree"])
        .allow_nonzero()
        .run()
        .await
        .is_ok_and(|out| out.code == 0 && out.line() == "true")
}

async fn resolve_commit_read_only(
    cwd: &Path,
    rev: &str,
) -> Result<Option<String>, CheckpointPlanError> {
    let out = restore_plan::read_only(cwd, ["rev-parse", "--verify", "-q", rev])
        .allow_nonzero()
        .run()
        .await?;
    Ok((out.code == 0 && !out.line().is_empty()).then(|| out.line()))
}

impl CheckpointService {
    async fn hold_for_restore(
        &self,
        thread: &ThreadId,
        cwd: &Path,
    ) -> Result<RestoreHold<'_>, CheckpointPlanError> {
        let Some(key) = folder_key(cwd).await else {
            return Err(busy(restore_isolation::UNRESPONSIVE_MESSAGE));
        };
        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        // Publish the restoring mark and wait for overlapping run starts WITHOUT holding
        // `thread_lock`: `before_run_with` holds a start mark across `baseline`, which takes
        // `thread_lock`, so holding `thread_lock` here would ABBA deadlock. Also wait out any
        // earlier overlapping restore before inserting so two concurrent restores cannot clobber
        // each other's mark in the map.
        let starts: Vec<tokio::sync::watch::Receiver<bool>> = loop {
            let existing = {
                let mut restoring = self.restoring.lock().unwrap_or_else(|e| e.into_inner());
                match restoring
                    .iter()
                    .find(|(held, _)| overlaps_key(Some(held), Some(&key)))
                {
                    Some((_, rx)) => Some(rx.clone()),
                    None => {
                        restoring.insert(key.clone(), done_rx.clone());
                        let starts = self
                            .starting
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .iter()
                            .filter(|(_, folder, _)| overlaps_key(folder.as_deref(), Some(&key)))
                            .map(|(_, _, rx)| rx.clone())
                            .collect();
                        break starts;
                    }
                }
            };
            if let Some(mut rx) = existing {
                let _ = rx.wait_for(|done| *done).await;
            }
        };
        let restoring = RestoringGuard {
            svc: self,
            key,
            done: done_tx,
        };
        for mut start in starts {
            let _ = start.wait_for(|done| *done).await;
        }
        self.wait_for_pending_seal(thread).await;
        let thread_guard = self.thread_lock(thread).lock_owned().await;
        let folder = self.lock_for(cwd).await.lock_owned().await;
        let claim = match self.folder_claim.get() {
            Some(claim) => Some(claim(cwd).map_err(|message| busy(&message))?),
            None => None,
        };
        Ok(RestoreHold {
            _claim: claim,
            _folder: folder,
            _thread: thread_guard,
            _restoring: restoring,
        })
    }

    /// The execution half of the gate, under the hold.
    async fn restore_preconditions(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        gate: &RestoreGate,
    ) -> Result<(), CheckpointPlanError> {
        if self.pending_run(thread).is_some() {
            return Err(busy("Checkpoint capture is still in progress."));
        }
        gate().await.map_err(CheckpointPlanError::refused)?;
        restore_isolation::check_linked_worktree_top(cwd)
            .await
            .map_err(CheckpointPlanError::refused)?;
        if !self.thread_dir(thread).is_dir() {
            return Err(RestoreCheckpointError::ThreadGone.into());
        }
        if !capture::is_work_tree(cwd).await {
            return Err(RestoreCheckpointError::NotRepository.into());
        }
        Ok(())
    }

    /// The commit `turn:<n>` names.
    async fn checkpoint_target(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        checkpoint_id: &str,
    ) -> Result<(u32, String), CheckpointPlanError> {
        let turn = checkpoint_restore_turn(checkpoint_id)
            .ok_or_else(|| unsupported("The checkpoint id is not turn:<n>."))?;
        let target = resolve_commit_read_only(cwd, &checkpoint_ref(thread.as_str(), turn))
            .await?
            .ok_or_else(|| {
                RestoreCheckpointError::MissingCheckpoint(format!(
                    "No checkpoint found for turn {turn}."
                ))
            })?;
        Ok((turn, target))
    }

    /// The thread's redo slot: the latest restore's (or redo's) record id, if any.
    pub async fn checkpoint_redo_id(&self, thread: &ThreadId, cwd: &str) -> Option<String> {
        self.checkpoint_redo_slot(thread, cwd)
            .await
            .map(|(id, _)| id)
    }

    /// The thread's redo slot commit id and toggle phase, if any.
    pub async fn checkpoint_redo_slot(
        &self,
        thread: &ThreadId,
        cwd: &str,
    ) -> Option<(String, CheckpointRedoPhase)> {
        if cwd.trim().is_empty() {
            return None;
        }
        restore_apply::read_redo_slot(Path::new(cwd), &redo_ref(thread.as_str())).await
    }

    /// `checkpoint_restore` with `dryRun: true`: the plan, written nowhere.
    pub async fn checkpoint_restore_plan(
        &self,
        thread: &ThreadId,
        cwd: &str,
        checkpoint_id: &str,
    ) -> Result<CheckpointRestorePlan, CheckpointPlanError> {
        let cwd = Path::new(cwd);
        if cwd.as_os_str().is_empty() || !is_work_tree_read_only(cwd).await {
            return Err(RestoreCheckpointError::NotRepository.into());
        }
        ensure_top(cwd).await?;
        let (_, target) = self.checkpoint_target(thread, cwd, checkpoint_id).await?;
        let scan = restore_plan::scan(cwd, &target).await?;
        let refs = (
            thread_refs_prefix(thread.as_str()),
            restored_ref(thread.as_str()),
        );
        restore_plan::build_plan(cwd, checkpoint_id, &target, &scan, (&refs.0, &refs.1)).await
    }

    /// `checkpoint_restore` with `dryRun: false`: applies a fresh plan whose hash is
    /// `expected_hash`, after recording what it replaces.
    pub async fn checkpoint_restore_apply(
        &self,
        thread: &ThreadId,
        (cwd, expected_dir): (&str, &str),
        checkpoint_id: &str,
        expected_hash: &str,
        gate: &RestoreGate,
    ) -> Result<CheckpointRestoreApplied, CheckpointPlanError> {
        let cwd = PathBuf::from(cwd);
        restore::validate_restore_directory_bounded(&cwd, Path::new(expected_dir)).await?;
        let _hold = self.hold_for_restore(thread, &cwd).await?;
        self.restore_preconditions(thread, &cwd, gate).await?;
        let (turn, target) = self.checkpoint_target(thread, &cwd, checkpoint_id).await?;
        let scan = restore_plan::scan(&cwd, &target).await?;
        let hash = restore_plan::plan_hash(checkpoint_id, &target, &scan.entries);
        if hash != expected_hash {
            return Err(stale(expected_hash, &hash));
        }
        let format = restore_apply::object_format(&cwd).await?;
        // What the restore writes: the checkpoint's blobs through the checkout filters.
        let wanted: Vec<(String, Option<String>)> = scan
            .entries
            .iter()
            .filter_map(|e| {
                let t = e.target.as_ref()?;
                Some((t.oid.clone(), (t.mode != MODE_LINK).then(|| e.path.clone())))
            })
            .collect();
        let mut contents = restore_apply::blob_bytes(&cwd, &wanted).await?.into_iter();
        let mut writes: BTreeMap<String, Option<(u32, Vec<u8>)>> = BTreeMap::new();
        for entry in &scan.entries {
            let write = match &entry.target {
                Some(t) => Some((t.mode, contents.next().ok_or_else(changed_during)?)),
                None => None,
            };
            writes.insert(entry.path.clone(), write);
        }
        // What it replaces: read once, stored raw, checked against the scan.
        let states = read_states(
            &cwd,
            scan.entries.iter().map(|e| e.path.clone()).collect(),
            format,
        )
        .await?;
        let before = store_states(&cwd, &states).await?;
        let clean: Vec<(String, String)> = scan
            .entries
            .iter()
            .filter_map(|e| {
                e.current
                    .as_ref()
                    .filter(|c| c.mode != MODE_LINK)
                    .map(|c| (e.path.clone(), c.oid.clone()))
            })
            .collect();
        let rehashed = restore_plan::hash_clean(
            &cwd,
            &clean.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
        )
        .await?;
        let scanned_matches_read =
            scan.entries
                .iter()
                .zip(states.iter())
                .all(|(entry, (_, state, _))| match (&entry.current, state) {
                    (None, None) => true,
                    (Some(c), Some((mode, raw_oid))) => {
                        let mode_ok =
                            if !scan.file_mode && c.mode != MODE_LINK && *mode != MODE_LINK {
                                true
                            } else {
                                c.mode == *mode
                            };
                        let link_ok = c.mode != MODE_LINK || c.oid == *raw_oid;
                        mode_ok && link_ok
                    }
                    _ => false,
                });
        if clean.iter().map(|(_, o)| o).ne(rehashed.iter()) || !scanned_matches_read {
            return Err(changed_during());
        }
        let record = Record {
            before: before.clone(),
            after: writes
                .iter()
                .map(|(p, w)| {
                    (
                        p.clone(),
                        w.as_ref()
                            .map(|(m, b)| (*m, restore_apply::raw_oid(format, b))),
                    )
                })
                .collect(),
            parent: capture::resolve_commit(&cwd, &restored_ref(thread.as_str())).await?,
            phase: CheckpointRedoPhase::Restored,
        };
        let slot = redo_ref(thread.as_str());
        let previous_slot = capture::resolve_commit(&cwd, &slot).await?;
        let redo_id = restore_apply::write_record(&cwd, &slot, &record).await?;
        self.restore_test_pause().await;
        if let Err(refused) = gate().await {
            restore_slot(&cwd, &slot, previous_slot.as_deref()).await;
            return Err(CheckpointPlanError::refused(refused));
        }
        let mut changes: Vec<Change> = states
            .into_iter()
            .map(|(path, expect, _)| {
                let write = writes.remove(&path).flatten();
                Change {
                    path,
                    expect,
                    write,
                }
            })
            .collect();
        let counts = (
            changes.iter().filter(|c| c.expect.is_none()).count(),
            changes
                .iter()
                .filter(|c| c.expect.is_some() && c.write.is_some())
                .count(),
            changes.iter().filter(|c| c.write.is_none()).count(),
        );
        self.apply_or_recover(
            &cwd,
            &mut changes,
            &before,
            format,
            &slot,
            previous_slot.as_deref(),
        )
        .await?;
        restore::archive_and_delete_undo_ref(&cwd, &undo_ref(thread.as_str())).await;
        self.after_files_written(thread, &cwd, Some(&target)).await;
        let last_turn = self
            .index(thread, &cwd)
            .await
            .turns
            .iter()
            .map(|t| t.turn)
            .max()
            .unwrap_or(0);
        self.update_reverts(thread, |markers| {
            markers.apply(
                reverts::Change::Revert { target_turn: turn },
                last_turn,
                restore::now_unix_ms(),
            );
            true
        });
        Ok(CheckpointRestoreApplied {
            redo_id,
            plan_hash: Some(hash),
            created: count(counts.0),
            modified: count(counts.1),
            deleted: count(counts.2),
        })
    }

    /// `checkpoint_redo`: writes back what the record `redo_id` holds, after recording what it
    /// replaces (so a second redo returns to the restore).
    pub async fn checkpoint_redo(
        &self,
        thread: &ThreadId,
        (cwd, expected_dir): (&str, &str),
        redo_id: &str,
        gate: &RestoreGate,
    ) -> Result<CheckpointRestoreApplied, CheckpointPlanError> {
        let cwd = PathBuf::from(cwd);
        restore::validate_restore_directory_bounded(&cwd, Path::new(expected_dir)).await?;
        let _hold = self.hold_for_restore(thread, &cwd).await?;
        self.restore_preconditions(thread, &cwd, gate).await?;
        let slot = redo_ref(thread.as_str());
        if capture::resolve_commit(&cwd, &slot).await?.as_deref() != Some(redo_id) {
            return Err(CheckpointPlanError::refused(refusal(
                CheckpointRestoreRefusalReason::RedoUnavailable,
                "This is no longer the latest restore of this thread, or a turn ran since, so it cannot be brought back.",
            )));
        }
        let record = restore_apply::read_record(&cwd, redo_id).await?;
        let format = restore_apply::object_format(&cwd).await?;
        let file_mode = file_mode(&cwd).await?;
        let states = read_states(&cwd, record.after.keys().cloned().collect(), format).await?;
        let mut conflicts = Vec::new();
        for (path, now, _) in &states {
            let after = record.after.get(path).cloned().flatten();
            let before: State = record.before.get(path).cloned();
            if !restore_apply::same_state(now, &after, file_mode)
                && !restore_apply::same_state(now, &before, file_mode)
            {
                conflicts.push(path.clone());
            }
        }
        if !conflicts.is_empty() {
            let mut refused = refusal(
                CheckpointRestoreRefusalReason::RedoConflict,
                "Files the restore wrote were changed since, so bringing back the earlier files would overwrite those changes.",
            );
            conflicts.truncate(restore_isolation::CONFLICTING_PATHS_MAX);
            refused.conflicting_paths = conflicts;
            return Err(CheckpointPlanError::refused(refused));
        }
        let wanted: Vec<(String, Option<String>)> = record
            .before
            .values()
            .map(|(_, oid)| (oid.clone(), None))
            .collect();
        let mut contents = restore_apply::blob_bytes(&cwd, &wanted).await?.into_iter();
        let mut writes: BTreeMap<String, (u32, Vec<u8>)> = BTreeMap::new();
        for (path, (mode, _)) in &record.before {
            writes.insert(
                path.clone(),
                (*mode, contents.next().ok_or_else(changed_during)?),
            );
        }
        let before_now = store_states(&cwd, &states).await?;
        let next_phase = match record.phase {
            CheckpointRedoPhase::Restored => CheckpointRedoPhase::Undone,
            CheckpointRedoPhase::Undone => CheckpointRedoPhase::Restored,
        };
        let new_record = Record {
            before: before_now.clone(),
            after: record
                .after
                .keys()
                .map(|p| (p.clone(), record.before.get(p).cloned()))
                .collect(),
            parent: capture::resolve_commit(&cwd, &restored_ref(thread.as_str())).await?,
            phase: next_phase,
        };
        let new_id = restore_apply::write_record(&cwd, &slot, &new_record).await?;
        self.restore_test_pause().await;
        if let Err(refused) = gate().await {
            restore_slot(&cwd, &slot, Some(redo_id)).await;
            return Err(CheckpointPlanError::refused(refused));
        }
        let mut changes: Vec<Change> = states
            .into_iter()
            .filter(|(path, now, _)| {
                !restore_apply::same_state(now, &record.before.get(path).cloned(), file_mode)
            })
            .map(|(path, expect, _)| {
                let write = writes.remove(&path);
                Change {
                    path,
                    expect,
                    write,
                }
            })
            .collect();
        let counts = (
            changes.iter().filter(|c| c.expect.is_none()).count(),
            changes
                .iter()
                .filter(|c| c.expect.is_some() && c.write.is_some())
                .count(),
            changes.iter().filter(|c| c.write.is_none()).count(),
        );
        self.apply_or_recover(
            &cwd,
            &mut changes,
            &before_now,
            format,
            &slot,
            Some(redo_id),
        )
        .await?;
        self.after_files_written(thread, &cwd, record.parent.as_deref())
            .await;
        self.update_reverts(thread, |markers| {
            markers.apply(reverts::Change::Undo, 0, restore::now_unix_ms());
            true
        });
        Ok(CheckpointRestoreApplied {
            redo_id: new_id,
            plan_hash: None,
            created: count(counts.0),
            modified: count(counts.1),
            deleted: count(counts.2),
        })
    }

    /// Writes `changes`; on a failure puts back what was already changed (best effort, from the
    /// stored `before` blobs). If nothing was written or every touched file was restored back to
    /// its pre-apply state, restores `slot` to `previous_slot`; if recovery is incomplete, leaves
    /// the new `slot` in place so `checkpoint_redo` can still finish bringing `before/` back.
    async fn apply_or_recover(
        &self,
        cwd: &Path,
        changes: &mut Vec<Change>,
        before: &BTreeMap<String, (u32, String)>,
        format: ObjectFormat,
        slot: &str,
        previous_slot: Option<&str>,
    ) -> Result<(), CheckpointPlanError> {
        let file_mode = file_mode(cwd).await?;
        let root = cwd.to_path_buf();
        let mut owned = std::mem::take(changes);
        let (owned, result) = tokio::task::spawn_blocking(move || {
            let result = restore_apply::apply_changes(&root, &mut owned, format, file_mode, true);
            (owned, result)
        })
        .await
        .map_err(std::io::Error::other)?;
        let Err((done, err)) = result else {
            *changes = owned;
            return Ok(());
        };
        if done == 0 {
            restore_slot(cwd, slot, previous_slot).await;
            return Err(RestoreCheckpointError::Io(err).into());
        }
        // Only the changes written in full: the one that failed may hold someone's newer edit.
        let touched: Vec<&Change> = owned.iter().take(done).collect();
        let wanted: Vec<(String, Option<String>)> = touched
            .iter()
            .filter_map(|c| before.get(&c.path).map(|(_, oid)| (oid.clone(), None)))
            .collect();
        let mut recovered_all = false;
        match restore_apply::blob_bytes(cwd, &wanted).await {
            Ok(contents) => {
                let mut contents = contents.into_iter();
                let mut back: Vec<Change> = touched
                    .iter()
                    .map(|c| Change {
                        path: c.path.clone(),
                        expect: None,
                        write: before
                            .get(&c.path)
                            .and_then(|(mode, _)| Some((*mode, contents.next()?))),
                    })
                    .collect();
                let root = cwd.to_path_buf();
                let recovered = tokio::task::spawn_blocking(move || {
                    restore_apply::apply_changes(&root, &mut back, format, file_mode, false)
                })
                .await;
                if matches!(recovered, Ok(Ok(()))) {
                    recovered_all = true;
                } else {
                    tracing::warn!(target: "goat2_host_checkpoint::checkpoint", "checkpoint restore could not put back every file after a failed write; keeping redo slot for recovery");
                }
            }
            Err(error) => {
                tracing::warn!(target: "goat2_host_checkpoint::checkpoint", %error, "checkpoint restore could not read the files to put back; keeping redo slot for recovery");
            }
        }
        if recovered_all {
            restore_slot(cwd, slot, previous_slot).await;
        }
        Err(RestoreCheckpointError::Io(err).into())
    }

    /// After a restore or redo wrote the files: the index back to HEAD (as the existing restore),
    /// the restored baseline, and the caches a list reads.
    async fn after_files_written(&self, thread: &ThreadId, cwd: &Path, baseline: Option<&str>) {
        if let Err(err) = Git::new(cwd, ["reset", "--quiet", "--", "."]).run().await {
            tracing::warn!(target: "goat2_host_checkpoint::checkpoint", error = %err, "checkpoint restore left the index as it was");
        }
        let name = restored_ref(thread.as_str());
        match baseline {
            Some(commit) => {
                if let Err(err) = restore::update_undo_ref(cwd, &name, commit).await {
                    tracing::warn!(target: "goat2_host_checkpoint::checkpoint", error = %err, "checkpoint restored baseline ref write failed");
                }
                self.last_restored
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(thread.clone(), commit.to_owned());
            }
            None => {
                restore::delete_undo_ref(cwd, &name).await;
                self.last_restored
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(thread);
            }
        }
        self.issued
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.restore_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// The test barrier `arm_restore_pause` arms (a no-op otherwise).
    async fn restore_test_pause(&self) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_restore_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered_tx, release_rx)) = pause {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
        }
    }
}
