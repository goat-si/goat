//! Listing and restoring per-worktree isolated pre-program-call dirty worktree snapshots.

use std::path::Path;
use std::time::Duration;

use tokio::time::Instant;

use super::{
    MAX_LIST_OUTPUT_BYTES, PRE_PROGRAM_FALLBACK_TOOL, PRE_PROGRAM_REF_PREFIX,
    PRE_PROGRAM_TOOL_TRAILER, PreProgramSnapshot, RestoredPreProgramSnapshot, capture_dirty_commit,
    parse_pre_program_ref_key, resolve_real_commit, resolve_real_worktree, sanitize_tool_label,
    worktree_ref_prefix,
};
use crate::checkpoint::capture;
use crate::checkpoint::git::{Git, GitError, Overflow};
use crate::checkpoint::restore::{self, RestoreCheckpointError, now_unix_ms};
use crate::checkpoint::{
    CheckpointService, RestoringGuard, classify_checkpoint_error, folder_key, overlaps_key, shadow,
};

/// Return `(ref_name, tree_oid)` of this worktree's newest pre-program snapshot, if any.
pub(super) async fn latest_worktree_snapshot_tree(
    repo_root: &Path,
    wt_prefix: &str,
    timeout: Duration,
) -> Option<(String, String)> {
    let out = Git::new(
        repo_root,
        ["for-each-ref", "--format=%(refname)%00%(tree)", wt_prefix],
    )
    .real_only()
    .allow_nonzero()
    .max_output(MAX_LIST_OUTPUT_BYTES, Overflow::Truncate)
    .timeout(timeout)
    .run()
    .await
    .ok()?;
    if out.code != 0 || out.stdout.is_empty() {
        return None;
    }
    out.text()
        .lines()
        .filter_map(|line| {
            let (ref_name, tree) = line.split_once('\0')?;
            let suffix = ref_name.strip_prefix(wt_prefix)?;
            let key = parse_pre_program_ref_key(suffix)?;
            (!tree.is_empty()).then(|| (key, ref_name.to_owned(), tree.to_owned()))
        })
        .max_by_key(|(key, _, _)| *key)
        .map(|(_, ref_name, tree)| (ref_name, tree))
}

/// Prune pre-program refs in a single batched `update-ref --stdin`: enforces `max_retained`
/// strictly within `wt_prefix` (so busy worktrees never evict each other) while applying the
/// `retention_ms` age TTL across all of `PRE_PROGRAM_REF_PREFIX` (so removed worktrees expire).
pub(super) async fn prune_worktree_pre_program_refs(
    repo_root: &Path,
    wt_prefix: &str,
    now_ms: u64,
    max_retained: usize,
    retention_ms: u64,
    keep_ref: Option<&str>,
    deadline: Instant,
) -> usize {
    let Some(list_rem) = super::remaining_budget(deadline) else {
        return 0;
    };
    let Ok(out) = Git::new(
        repo_root,
        [
            "for-each-ref",
            "--format=%(refname)",
            PRE_PROGRAM_REF_PREFIX,
        ],
    )
    .real_only()
    .allow_nonzero()
    .max_output(MAX_LIST_OUTPUT_BYTES, Overflow::Truncate)
    .timeout(list_rem)
    .run()
    .await
    else {
        return 0;
    };
    if out.code != 0 || out.stdout.is_empty() {
        return 0;
    }
    let mut own: Vec<(String, u64, u32)> = Vec::new();
    let mut to_delete: Vec<String> = Vec::new();
    for line in out.text().lines() {
        let ref_name = line.trim();
        let Some(rest) = ref_name.strip_prefix(PRE_PROGRAM_REF_PREFIX) else {
            continue;
        };
        if let Some(suffix) = ref_name.strip_prefix(wt_prefix) {
            if let Some((ts_ms, seq)) = parse_pre_program_ref_key(suffix) {
                own.push((ref_name.to_owned(), ts_ms, seq));
            }
            continue;
        }
        // Other (or removed) worktrees: apply age TTL only, never this worktree's count cap.
        let Some((_, suffix)) = rest.split_once('/') else {
            continue;
        };
        if let Some((ts_ms, _)) = parse_pre_program_ref_key(suffix)
            && now_ms.saturating_sub(ts_ms) > retention_ms
        {
            to_delete.push(ref_name.to_owned());
        }
    }
    own.sort_by_key(|b| std::cmp::Reverse((b.1, b.2)));
    for (idx, (ref_name, ts_ms, _)) in own.into_iter().enumerate() {
        if keep_ref.is_some_and(|keep| keep == ref_name) {
            continue;
        }
        if idx >= max_retained || now_ms.saturating_sub(ts_ms) > retention_ms {
            to_delete.push(ref_name);
        }
    }
    if to_delete.is_empty() {
        return 0;
    }
    let Some(delete_rem) = super::remaining_budget(deadline) else {
        return 0;
    };
    if delete_rem < super::MIN_PRUNE_BUDGET {
        return 0;
    }
    let count = to_delete.len();
    let mut script = String::new();
    for ref_name in &to_delete {
        script.push_str("delete ");
        script.push_str(ref_name);
        script.push('\n');
    }
    let deleted = Git::new(repo_root, ["update-ref", "--no-deref", "--stdin"])
        .real_only()
        .stdin(script)
        .allow_nonzero()
        .timeout(delete_rem)
        .run()
        .await;
    if matches!(deleted, Ok(res) if res.code == 0) {
        count
    } else {
        0
    }
}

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
    /// List isolated pre-program snapshots belonging to the worktree containing `cwd`, newest first.
    pub async fn list_pre_program_snapshots(
        &self,
        cwd: &Path,
    ) -> Result<Vec<PreProgramSnapshot>, RestoreCheckpointError> {
        let Some((repo_root, worktree_id)) =
            resolve_real_worktree(cwd, crate::checkpoint::git::DEFAULT_TIMEOUT).await?
        else {
            return Err(RestoreCheckpointError::NotRepository);
        };
        let wt_prefix = worktree_ref_prefix(&worktree_id);
        let out = Git::new(
            &repo_root,
            [
                "for-each-ref",
                "--format=%(refname)%00%(objectname)%00%(contents)%00%00",
                wt_prefix.as_str(),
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
            let Some(suffix) = ref_name.strip_prefix(&wt_prefix) else {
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

    /// Restore `cwd` (bounded inside `expected_root`) to a pre-program snapshot owned by this
    /// worktree. Fails closed if the pre-restore rescue snapshot cannot be captured or persisted,
    /// and never mutates turn-boundary checkpoint refs or `index.json`.
    pub async fn restore_pre_program_snapshot(
        &self,
        cwd: &Path,
        expected_root: &Path,
        snapshot_ref: &str,
    ) -> Result<RestoredPreProgramSnapshot, RestoreCheckpointError> {
        if !snapshot_ref.starts_with(PRE_PROGRAM_REF_PREFIX) {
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

        let Some((repo_root, worktree_id)) =
            resolve_real_worktree(cwd, crate::checkpoint::git::DEFAULT_TIMEOUT).await?
        else {
            return Err(RestoreCheckpointError::NotRepository);
        };
        shadow::detach(&repo_root);

        let wt_prefix = worktree_ref_prefix(&worktree_id);
        let belongs_to_worktree = snapshot_ref
            .strip_prefix(&wt_prefix)
            .and_then(parse_pre_program_ref_key)
            .is_some();
        if !belongs_to_worktree {
            return Err(RestoreCheckpointError::MissingCheckpoint(format!(
                "Pre-program snapshot '{snapshot_ref}' does not belong to this worktree."
            )));
        }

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

        // Fail closed before mutating any file if the pre-restore rescue snapshot cannot be saved.
        let now_ms = now_unix_ms();
        let rescue_deadline = Instant::now() + crate::checkpoint::git::DEFAULT_TIMEOUT;
        let safety_oid = capture_dirty_commit(
            &repo_root,
            "pre_program_restore",
            &worktree_id,
            rescue_deadline,
        )
        .await?;
        let rescue_ref = restore::write_rescue_ref(&repo_root, &safety_oid, now_ms).await?;
        restore::prune_expired_rescue_refs(&repo_root, now_ms).await;

        let restore_result =
            restore_worktree_including_unborn(cwd, expected_root, &repo_root, &target_commit).await;
        if let Err(err) = restore_result {
            if let Err(rec_err) =
                restore_worktree_including_unborn(cwd, expected_root, &repo_root, &safety_oid).await
            {
                let reason = classify_checkpoint_error(&rec_err.to_string());
                tracing::warn!(
                    target: "goat2_host_checkpoint::checkpoint",
                    reason,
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
            rescue_ref: Some(rescue_ref),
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
    let cleaned = Git::new(cwd, clean_args)
        .real_only()
        .allow_nonzero()
        .run()
        .await?;
    if cleaned.code != 0 {
        let stderr_trimmed = cleaned.stderr.trim();
        let is_empty_dot_warning = cleaned.code == 1
            && stderr_trimmed.starts_with("warning: failed to remove ./: ")
            && !stderr_trimmed.contains('\n');
        let emptied = is_empty_dot_warning && {
            let probe_cwd = cwd.to_path_buf();
            goat2_engine_api::fs_gate::probe(cwd, move || {
                std::fs::read_dir(&probe_cwd)
                    .map(|mut entries| entries.next().is_none())
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false)
        };
        if !emptied {
            return Err(RestoreCheckpointError::Git(GitError::Exit {
                command: "clean".into(),
                code: cleaned.code,
                detail: if stderr_trimmed.is_empty() {
                    "Could not clean the checkpoint workspace.".into()
                } else {
                    stderr_trimmed.to_owned()
                },
            }));
        }
    }

    // Unstage restored files so an unborn branch stays unborn with the restored working files.
    let unstaged = Git::new(
        cwd,
        ["rm", "--cached", "-r", "-q", "--ignore-unmatch", "--", "."],
    )
    .real_only()
    .allow_nonzero()
    .run()
    .await?;
    if unstaged.code != 0 {
        return Err(RestoreCheckpointError::Git(GitError::Exit {
            command: "rm".into(),
            code: unstaged.code,
            detail: unstaged.stderr.trim().to_owned(),
        }));
    }
    Ok(())
}
