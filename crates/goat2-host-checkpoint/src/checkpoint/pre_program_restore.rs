//! Listing and restoring isolated pre-program-call dirty worktree snapshots.

use std::path::Path;

use tokio::time::Instant;

use super::{
    MAX_LIST_OUTPUT_BYTES, PRE_PROGRAM_FALLBACK_TOOL, PRE_PROGRAM_REF_PREFIX,
    PRE_PROGRAM_TOOL_TRAILER, PreProgramSnapshot, RestoredPreProgramSnapshot, capture_dirty_commit,
    parse_pre_program_ref_key, resolve_real_commit, resolve_real_toplevel, sanitize_tool_label,
};
use crate::checkpoint::capture;
use crate::checkpoint::git::{Git, Overflow};
use crate::checkpoint::restore::{self, RestoreCheckpointError, now_unix_ms};
use crate::checkpoint::{CheckpointService, RestoringGuard, folder_key, overlaps_key, shadow};

fn parse_tool_from_body(body: &str) -> String {
    if let Some(trailer) = body.lines().find_map(|line| {
        line.strip_prefix(PRE_PROGRAM_TOOL_TRAILER)?
            .strip_prefix(": ")
            .map(str::trim)
    }) {
        return sanitize_tool_label(trailer);
    }
    if let Some(first) = body.lines().next()
        && let Some(label) = first.strip_prefix("goat pre-program snapshot tool=")
    {
        return sanitize_tool_label(label.trim());
    }
    PRE_PROGRAM_FALLBACK_TOOL.to_owned()
}

impl CheckpointService {
    /// List isolated pre-program snapshots for the real git repository containing `cwd`, newest first.
    pub async fn list_pre_program_snapshots(
        &self,
        cwd: &Path,
    ) -> Result<Vec<PreProgramSnapshot>, RestoreCheckpointError> {
        let Some(repo_root) =
            resolve_real_toplevel(cwd, crate::checkpoint::git::DEFAULT_TIMEOUT).await?
        else {
            return Err(RestoreCheckpointError::NotRepository);
        };
        let out = Git::new(
            &repo_root,
            [
                "for-each-ref",
                "--format=%(refname)%00%(objectname)%00%(contents)%00%00",
                PRE_PROGRAM_REF_PREFIX,
            ],
        )
        .real_only()
        .allow_nonzero()
        .max_output(MAX_LIST_OUTPUT_BYTES, Overflow::Truncate)
        .run()
        .await?;
        if out.code != 0 || out.stdout.is_empty() {
            return Ok(Vec::new());
        }
        let mut entries: Vec<(u64, u32, PreProgramSnapshot)> = Vec::new();
        for record in out.text().split("\0\0") {
            let record = record.trim_start_matches('\n');
            let mut fields = record.splitn(3, '\0');
            let (Some(ref_name), Some(commit), Some(body)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Some(suffix) = ref_name.strip_prefix(PRE_PROGRAM_REF_PREFIX) else {
                continue;
            };
            let Some((captured_at_ms, seq)) = parse_pre_program_ref_key(suffix) else {
                continue;
            };
            if commit.is_empty() {
                continue;
            }
            entries.push((
                captured_at_ms,
                seq,
                PreProgramSnapshot {
                    repo_root: repo_root.clone(),
                    ref_name: ref_name.to_owned(),
                    commit: commit.to_owned(),
                    tool_name: parse_tool_from_body(body),
                    captured_at_ms,
                },
            ));
        }
        entries.sort_by_key(|b| std::cmp::Reverse((b.0, b.1)));
        Ok(entries.into_iter().map(|(_, _, snap)| snap).collect())
    }

    /// Restore `cwd` (bounded inside `expected_root`) to an isolated pre-program snapshot ref.
    /// Captures a rescue snapshot of the current worktree first under `refs/goat/revert-rescue/`
    /// and never mutates turn-boundary checkpoint refs or `index.json`.
    pub async fn restore_pre_program_snapshot(
        &self,
        cwd: &Path,
        expected_root: &Path,
        snapshot_ref: &str,
    ) -> Result<RestoredPreProgramSnapshot, RestoreCheckpointError> {
        let valid_ref = snapshot_ref
            .strip_prefix(PRE_PROGRAM_REF_PREFIX)
            .and_then(parse_pre_program_ref_key)
            .is_some();
        if !valid_ref {
            return Err(RestoreCheckpointError::MissingCheckpoint(format!(
                "Invalid pre-program snapshot ref '{snapshot_ref}'."
            )));
        }

        restore::validate_restore_directory_bounded(cwd, expected_root).await?;

        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        let restore_key = folder_key(cwd).await.ok_or_else(|| {
            RestoreCheckpointError::Unsupported(
                "Cannot restore files because this workspace folder is not responding.".into(),
            )
        })?;
        let starts: Vec<tokio::sync::watch::Receiver<bool>> = {
            let mut restoring = self.restoring.lock().unwrap_or_else(|e| e.into_inner());
            restoring.insert(restore_key.clone(), done_rx);
            self.starting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|(_, folder, _)| overlaps_key(folder.as_deref(), Some(&restore_key)))
                .map(|(_, _, rx)| rx.clone())
                .collect()
        };
        let _restoring_guard = RestoringGuard {
            svc: self,
            key: restore_key,
            done: done_tx,
        };
        for mut start in starts {
            let _ = start.wait_for(|done| *done).await;
        }

        let lock = self.lock_for(cwd).await;
        let _guard = lock.lock().await;

        let _folder_claim = match self.folder_claim.get() {
            Some(claim) => Some(claim(cwd).map_err(RestoreCheckpointError::Busy)?),
            None => None,
        };

        if self.fenced() {
            return Err(RestoreCheckpointError::Busy(
                "Host is shutting down; restore cancelled.".into(),
            ));
        }

        let Some(repo_root) =
            resolve_real_toplevel(cwd, crate::checkpoint::git::DEFAULT_TIMEOUT).await?
        else {
            return Err(RestoreCheckpointError::NotRepository);
        };
        shadow::detach(&repo_root);

        let Some(target_commit) = resolve_real_commit(
            &repo_root,
            snapshot_ref,
            crate::checkpoint::git::DEFAULT_TIMEOUT,
        )
        .await?
        else {
            return Err(RestoreCheckpointError::MissingCheckpoint(format!(
                "Pre-program snapshot '{snapshot_ref}' was not found."
            )));
        };

        // Preserve current state in revert-rescue before overwriting files so restore is lossless.
        let now_ms = now_unix_ms();
        let rescue_deadline = Instant::now() + crate::checkpoint::git::DEFAULT_TIMEOUT;
        let rescue_commit =
            capture_dirty_commit(&repo_root, "pre_program_restore", rescue_deadline)
                .await
                .ok();
        let rescue_ref = if let Some(ref safety_oid) = rescue_commit {
            match restore::write_rescue_ref(&repo_root, safety_oid, now_ms).await {
                Ok(r) => {
                    restore::prune_expired_rescue_refs(&repo_root, now_ms).await;
                    Some(r)
                }
                Err(err) => {
                    tracing::warn!(
                        target: "goat2_host_checkpoint::checkpoint",
                        error = %err,
                        "pre-program restore rescue ref write failed"
                    );
                    None
                }
            }
        } else {
            None
        };

        let restore_result =
            restore_worktree_including_unborn(cwd, expected_root, &repo_root, &target_commit).await;
        if let Err(err) = restore_result {
            if let Some(ref safety_oid) = rescue_commit
                && let Err(rec_err) =
                    restore_worktree_including_unborn(cwd, expected_root, &repo_root, safety_oid)
                        .await
            {
                tracing::warn!(
                    target: "goat2_host_checkpoint::checkpoint",
                    error = %rec_err,
                    "pre-program restore recovery to safety snapshot also failed"
                );
            }
            return Err(err);
        }

        self.live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.restore_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        Ok(RestoredPreProgramSnapshot {
            repo_root,
            snapshot_ref: snapshot_ref.to_owned(),
            commit: target_commit,
            rescue_ref,
        })
    }
}

/// Restores `cwd` to `commit_oid`, supporting both normal repositories and unborn branches
/// (where `git reset -- .` fails because `HEAD` does not exist yet).
async fn restore_worktree_including_unborn(
    cwd: &Path,
    expected_root: &Path,
    repo_root: &Path,
    commit_oid: &str,
) -> Result<(), RestoreCheckpointError> {
    let has_head = capture::resolve_head(repo_root).await?.is_some();
    if has_head {
        return restore::restore_worktree_to_commit(cwd, expected_root, commit_oid).await;
    }
    restore::validate_restore_directory_bounded(cwd, expected_root).await?;
    let mut restore_args = if cfg!(windows) {
        vec!["-c".to_owned(), "core.longpaths=true".to_owned()]
    } else {
        Vec::new()
    };
    restore_args.extend([
        "restore".to_owned(),
        "--source".to_owned(),
        commit_oid.to_owned(),
        "--worktree".to_owned(),
        "--staged".to_owned(),
        "--".to_owned(),
        ".".to_owned(),
    ]);
    Git::new(cwd, restore_args).real_only().run().await?;

    let mut clean_args = if cfg!(windows) {
        vec!["-c".to_owned(), "core.longpaths=true".to_owned()]
    } else {
        Vec::new()
    };
    clean_args.extend([
        "clean".to_owned(),
        "-fd".to_owned(),
        "--".to_owned(),
        ".".to_owned(),
    ]);
    let _ = Git::new(cwd, clean_args)
        .real_only()
        .allow_nonzero()
        .run()
        .await?;

    // Unstage restored files so an unborn branch stays unborn with the restored working files.
    let _ = Git::new(
        cwd,
        ["rm", "--cached", "-r", "-q", "--ignore-unmatch", "--", "."],
    )
    .real_only()
    .allow_nonzero()
    .run()
    .await?;
    Ok(())
}
