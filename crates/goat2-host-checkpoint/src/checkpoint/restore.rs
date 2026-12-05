//! Restoring a working folder to a checkpoint commit (port of GOAT v1
//! `apps/server/src/vcs/GitVcsDriver.ts:1519-1580` `restoreCheckpoint` and
//! `apps/server/src/vcs/checkpointSkipWorktreeRestore.ts` @ 916b5ccc1b2).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_contracts::CheckpointRestoreSafety;

use super::capture::{self, CaptureError};
use super::git::{Git, GitError, Overflow};

/// Max output bytes for workspace file listings.
const WORKSPACE_FILES_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// Prefix for 30-day rescue refs preserving pre-revert trees across undo invalidation and GC.
pub const RESCUE_REF_PREFIX: &str = "refs/goat/revert-rescue/";
/// Retention window for revert rescue refs (30 days in milliseconds).
pub const RESCUE_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// Maximum external-edit paths included inline in `CheckpointRestoreSafety`.
pub const RESTORE_SAFETY_MAX_PATHS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredCheckpoint {
    pub commit: String,
    pub undo_available: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum RestoreCheckpointError {
    #[error("This thread's folder is not a git repository.")]
    NotRepository,
    /// The thread was deleted (its folder under `threads/` is gone): nothing is restored.
    #[error("This thread was deleted.")]
    ThreadGone,
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    MissingCheckpoint(String),
    #[error("{0}")]
    MissingUndo(String),
    #[error("{0}")]
    Unsupported(String),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("checkpoint restore i/o: {0}")]
    Io(#[from] std::io::Error),
}

impl From<CaptureError> for RestoreCheckpointError {
    fn from(err: CaptureError) -> Self {
        match err {
            CaptureError::Git(e) => Self::Git(e),
            CaptureError::Unsupported(m) => Self::Unsupported(m),
            CaptureError::Io(e) => Self::Io(e),
            CaptureError::RefExists(_, detail) => Self::Git(GitError::Exit {
                command: "update-ref".into(),
                code: 1,
                detail,
            }),
        }
    }
}

fn long_paths() -> Vec<String> {
    if cfg!(windows) {
        vec!["-c".into(), "core.longpaths=true".into()]
    } else {
        Vec::new()
    }
}

/// Update (or create) the thread's undo ref to point at `commit` using durable writes and a
/// reflog so prior snapshots remain recoverable if overwritten.
pub async fn update_undo_ref(
    cwd: &Path,
    undo_ref_name: &str,
    commit: &str,
) -> Result<(), GitError> {
    let mut args = capture::durable_write();
    args.extend([
        "update-ref".to_owned(),
        "--create-reflog".to_owned(),
        "--no-deref".to_owned(),
        undo_ref_name.to_owned(),
        commit.to_owned(),
    ]);
    Git::new(cwd, args).run().await?;
    Ok(())
}

/// Delete the thread's undo ref (e.g. when a new turn starts so stale undo cannot wipe later work).
pub async fn delete_undo_ref(cwd: &Path, undo_ref_name: &str) {
    let _ = Git::new(cwd, ["update-ref", "-d", "--no-deref", undo_ref_name])
        .allow_nonzero()
        .run()
        .await;
}

/// Current wall-clock time as Unix milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Parse the leading Unix timestamp from a rescue ref suffix (`<ts>` or `<ts>-<seq>`),
/// accepting both Unix seconds and Unix milliseconds. Returns `None` for unparseable suffixes.
fn parse_rescue_ref_ts_ms(suffix: &str) -> Option<u64> {
    let ts_part = match suffix.split_once('-') {
        Some((ts, seq)) if !seq.is_empty() && seq.bytes().all(|b| b.is_ascii_digit()) => ts,
        Some(_) => return None,
        None => suffix,
    };
    if ts_part.is_empty() || !ts_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let raw: u64 = ts_part.parse().ok()?;
    // Values below 1e11 represent Unix seconds (through year 5138); convert to milliseconds.
    Some(if raw < 100_000_000_000 {
        raw.saturating_mul(1_000)
    } else {
        raw
    })
}

/// Persist a create-only rescue ref `refs/goat/revert-rescue/<unix_ms>` (or `<unix_ms>-<seq>` on
/// millisecond collision) pointing to `commit`, using durable writes and a reflog.
pub async fn write_rescue_ref(cwd: &Path, commit: &str, now_ms: u64) -> Result<String, GitError> {
    let durable = capture::durable_write();
    for seq in 0u32..=1_000 {
        let ref_name = if seq == 0 {
            format!("{RESCUE_REF_PREFIX}{now_ms}")
        } else {
            format!("{RESCUE_REF_PREFIX}{now_ms}-{seq}")
        };
        let mut args = durable.clone();
        args.extend([
            "update-ref".to_owned(),
            "--create-reflog".to_owned(),
            "--no-deref".to_owned(),
            ref_name.clone(),
            commit.to_owned(),
            String::new(),
        ]);
        let out = Git::new(cwd, args).allow_nonzero().run().await?;
        if out.code == 0 {
            return Ok(ref_name);
        }
        // Only retry with a sequence suffix when the ref already exists (same-ms collision).
        if matches!(capture::resolve_commit(cwd, &ref_name).await, Ok(Some(_))) {
            continue;
        }
        return Err(GitError::Exit {
            command: "update-ref".into(),
            code: out.code,
            detail: out.stderr.trim().to_owned(),
        });
    }
    Err(GitError::Exit {
        command: "update-ref".into(),
        code: 1,
        detail: "exhausted rescue ref collision retries".into(),
    })
}

/// True if any existing `refs/goat/revert-rescue/*` ref already points to `commit`.
pub async fn has_rescue_ref_for_commit(cwd: &Path, commit: &str) -> bool {
    let Ok(out) = Git::new(
        cwd,
        ["for-each-ref", "--format=%(objectname)", RESCUE_REF_PREFIX],
    )
    .allow_nonzero()
    .run()
    .await
    else {
        return false;
    };
    if out.code != 0 {
        return false;
    }
    out.text().lines().any(|line| line.trim() == commit)
}

/// Preserve `undo_ref_name`'s target commit under `refs/goat/revert-rescue/<ts>` if it is not
/// already rescued, then delete `undo_ref_name` so active Undo expires on the new turn while the
/// pre-revert tree stays reachable for 30 days.
pub async fn archive_and_delete_undo_ref(cwd: &Path, undo_ref_name: &str) {
    if let Ok(Some(commit)) = capture::resolve_commit(cwd, undo_ref_name).await
        && !has_rescue_ref_for_commit(cwd, &commit).await
        && let Err(err) = write_rescue_ref(cwd, &commit, now_unix_ms()).await
    {
        tracing::warn!(
            cwd = %cwd.display(),
            undo_ref = undo_ref_name,
            error = %err,
            "failed to preserve undo snapshot into revert-rescue ref before deleting undo ref"
        );
    }
    delete_undo_ref(cwd, undo_ref_name).await;
}

/// Best-effort pruning of `refs/goat/revert-rescue/*` refs strictly older than 30 days.
/// Never deletes unexpired or unparseable refs. Returns the number of pruned refs.
pub async fn prune_expired_rescue_refs(cwd: &Path, now_ms: u64) -> usize {
    let Ok(out) = Git::new(
        cwd,
        ["for-each-ref", "--format=%(refname)", RESCUE_REF_PREFIX],
    )
    .allow_nonzero()
    .run()
    .await
    else {
        return 0;
    };
    if out.code != 0 {
        return 0;
    }
    let mut pruned = 0usize;
    for raw in out.text().lines() {
        let ref_name = raw.trim();
        let Some(suffix) = ref_name.strip_prefix(RESCUE_REF_PREFIX) else {
            continue;
        };
        let Some(ts_ms) = parse_rescue_ref_ts_ms(suffix) else {
            continue;
        };
        if now_ms.saturating_sub(ts_ms) <= RESCUE_RETENTION_MS {
            continue;
        }
        let deleted = Git::new(cwd, ["update-ref", "-d", "--no-deref", ref_name])
            .allow_nonzero()
            .run()
            .await;
        if matches!(deleted, Ok(res) if res.code == 0) {
            pruned += 1;
        }
    }
    pruned
}

/// Compare the working folder against `baseline_commit` using a private temporary index and build
/// the bounded `CheckpointRestoreSafety` summary.
pub async fn compute_restore_safety(
    cwd: &Path,
    baseline_commit: &str,
) -> Result<CheckpointRestoreSafety, RestoreCheckpointError> {
    let (mut paths, output_truncated) =
        capture::diff_working_tree_paths(cwd, baseline_commit).await?;
    paths.sort();
    paths.dedup();
    let external_edit_count = u32::try_from(paths.len()).unwrap_or(u32::MAX);
    let truncated = output_truncated || paths.len() > RESTORE_SAFETY_MAX_PATHS;
    if paths.len() > RESTORE_SAFETY_MAX_PATHS {
        paths.truncate(RESTORE_SAFETY_MAX_PATHS);
    }
    Ok(CheckpointRestoreSafety {
        external_edit_count,
        external_edit_paths: paths,
        truncated,
    })
}

/// Resolve the tree OID of `commit` (used to reuse unchanged live mid-turn snapshot commits).
pub async fn commit_tree_oid(cwd: &Path, commit: &str) -> Option<String> {
    let out = Git::new(
        cwd,
        ["rev-parse", "--verify", &format!("{commit}^{{tree}}")],
    )
    .allow_nonzero()
    .run()
    .await
    .ok()?;
    let oid = out.line();
    (out.code == 0 && !oid.is_empty()).then_some(oid)
}

/// Finds hand-flagged `skip-worktree` paths inside a sparse checkout that the sparse rules still
/// select (v1 `checkpointSkipWorktreeRestore.ts:37-115`).
async fn sparse_manual_skip_worktree_paths(cwd: &Path) -> Result<Vec<String>, GitError> {
    let mut skipped: Vec<String> = Vec::new();
    let mut skipped_bytes: usize = 0;
    let mut record_start = true;
    let mut keep = false;
    let mut record: Vec<u8> = Vec::new();
    let mut on_chunk = |chunk: &[u8]| -> bool {
        let mut start = 0;
        while start < chunk.len() && skipped_bytes <= WORKSPACE_FILES_MAX_OUTPUT_BYTES {
            let end = chunk[start..]
                .iter()
                .position(|&b| b == 0)
                .map(|i| start + i);
            if record_start {
                keep = matches!(chunk[start], b'S' | b's');
                record.clear();
            }
            if keep {
                let piece = match end {
                    Some(end) => &chunk[start..end],
                    None => &chunk[start..],
                };
                skipped_bytes =
                    skipped_bytes.saturating_add(piece.len() + usize::from(end.is_some()));
                if skipped_bytes > WORKSPACE_FILES_MAX_OUTPUT_BYTES {
                    return false;
                }
                record.extend_from_slice(piece);
                if end.is_some() {
                    if record.len() > 2 {
                        let entry = &record[2..];
                        // Sparse directory entries end in '/' (exclusions); stdin needs UTF-8.
                        if !entry.ends_with(b"/")
                            && let Ok(path) = std::str::from_utf8(entry)
                        {
                            skipped.push(path.to_owned());
                        }
                    }
                    record.clear();
                }
            }
            record_start = end.is_some();
            let Some(end) = end else {
                break;
            };
            start = end + 1;
        }
        true
    };
    let listing = Git::new(
        cwd,
        ["ls-files", "--full-name", "--sparse", "-v", "-z", "--", "."],
    )
    .max_output(4_096, Overflow::Truncate)
    .scan(&mut on_chunk)
    .await;
    if skipped_bytes > WORKSPACE_FILES_MAX_OUTPUT_BYTES {
        return Err(GitError::OutputTooLarge {
            command: "ls-files".into(),
            limit: WORKSPACE_FILES_MAX_OUTPUT_BYTES,
        });
    }
    if let Err(err) = listing {
        tracing::warn!(
            cwd = %cwd.display(),
            error = %err,
            "checkpoint restore left hand-flagged sparse files as they were (ls-files --sparse failed)"
        );
        return Ok(Vec::new());
    }
    if skipped.is_empty() {
        return Ok(Vec::new());
    }
    let stdin = format!("{}\0", skipped.join("\0"));
    match Git::new(cwd, ["sparse-checkout", "check-rules", "-z"])
        .stdin(stdin.as_bytes().to_vec())
        .max_output(stdin.len(), Overflow::Error)
        .run()
        .await
    {
        Ok(rules) => Ok(rules.nul_records()),
        Err(err @ GitError::OutputTooLarge { .. }) => Err(err),
        Err(err) => {
            tracing::warn!(
                cwd = %cwd.display(),
                error = %err,
                "checkpoint restore left hand-flagged sparse files as they were (sparse-checkout check-rules failed)"
            );
            Ok(Vec::new())
        }
    }
}

/// Restores tracked files of `commit_oid`, handling `core.sparseCheckout` and
/// `--ignore-skip-worktree-bits` (v1 `checkpointSkipWorktreeRestore.ts`).
async fn restore_checkpoint_files(
    cwd: &Path,
    commit_oid: &str,
) -> Result<(), RestoreCheckpointError> {
    let sparse_config = Git::new(cwd, ["config", "--bool", "core.sparseCheckout"])
        .allow_nonzero()
        .run()
        .await?;
    let sparse_checkout = sparse_config.line() == "true";
    let manual = if sparse_checkout {
        sparse_manual_skip_worktree_paths(cwd).await?
    } else {
        Vec::new()
    };

    let mut base_args = long_paths();
    base_args.extend([
        "restore".to_owned(),
        "--source".to_owned(),
        commit_oid.to_owned(),
        "--worktree".to_owned(),
        "--staged".to_owned(),
    ]);

    let mut args = base_args.clone();
    if !sparse_checkout {
        args.push("--ignore-skip-worktree-bits".to_owned());
    }
    args.extend(["--".to_owned(), ".".to_owned()]);
    Git::new(cwd, args).run().await?;

    if !manual.is_empty() {
        let mut manual_args = base_args;
        manual_args.extend([
            "--ignore-skip-worktree-bits".to_owned(),
            "--pathspec-from-file=-".to_owned(),
            "--pathspec-file-nul".to_owned(),
        ]);
        let stdin: String = manual
            .iter()
            .map(|entry| format!(":(top,literal){entry}\0"))
            .collect();
        Git::new(cwd, manual_args)
            .stdin(stdin.into_bytes())
            .run()
            .await?;
    }
    Ok(())
}

/// Lowest-level directory boundary check for checkpoint file restore and cleanup (`git restore`
/// and `git clean -fd`). Refuses to modify or delete files unless `cwd` resolves to `expected_root`
/// or a subfolder inside it using canonical component-wise path matching (never string prefixes).
pub fn validate_restore_directory(
    cwd: &Path,
    expected_root: &Path,
) -> Result<(), RestoreCheckpointError> {
    if expected_root.as_os_str().is_empty() || cwd.as_os_str().is_empty() {
        return Err(RestoreCheckpointError::Unsupported(
            "Cannot restore files because this thread's workspace folder is unavailable. Rewinding the conversation still works; only files are not restored."
                .into(),
        ));
    }
    let canon_expected = std::fs::canonicalize(expected_root).map_err(|_| {
        RestoreCheckpointError::Unsupported(
            "Cannot restore files because this thread's workspace folder is no longer available. Rewinding the conversation still works; only files are not restored."
                .into(),
        )
    })?;
    let canon_cwd = std::fs::canonicalize(cwd).map_err(|_| {
        RestoreCheckpointError::Unsupported(
            "Cannot restore files because this thread's workspace folder is no longer available. Rewinding the conversation still works; only files are not restored."
                .into(),
        )
    })?;
    if !canon_cwd.starts_with(&canon_expected) {
        return Err(RestoreCheckpointError::Unsupported(
            "Refused to restore files outside this thread's workspace folder. Rewinding the conversation still works; only files are not restored."
                .into(),
        ));
    }
    Ok(())
}

/// `create_dir_all(cwd)` off the runtime workers and bounded (fs_gate): a folder that stops
/// answering mid-restore fails the restore instead of parking a worker.
async fn ensure_folder(cwd: &Path) -> Result<(), RestoreCheckpointError> {
    let probe_cwd = cwd.to_path_buf();
    goat2_engine_api::fs_gate::probe(cwd, move || std::fs::create_dir_all(&probe_cwd))
        .await
        .map_err(|err| RestoreCheckpointError::Unsupported(err.to_string()))??;
    Ok(())
}

/// [validate_restore_directory] off the runtime workers and bounded (fs_gate): a folder that does
/// not answer refuses the restore (fail closed) instead of parking a worker.
pub async fn validate_restore_directory_bounded(
    cwd: &Path,
    expected_root: &Path,
) -> Result<(), RestoreCheckpointError> {
    let (probe_cwd, probe_root) = (cwd.to_path_buf(), expected_root.to_path_buf());
    goat2_engine_api::fs_gate::probe(cwd, move || {
        validate_restore_directory(&probe_cwd, &probe_root)
    })
    .await
    .unwrap_or_else(|err| {
        Err(RestoreCheckpointError::Unsupported(format!(
            "{err} Rewinding the conversation still works; only files are not restored."
        )))
    })
}

/// Restores `cwd` to the exact tree of `commit_oid` (v1 `GitVcsDriver.ts:1519-1580`).
pub async fn restore_worktree_to_commit(
    cwd: &Path,
    expected_root: &Path,
    commit_oid: &str,
) -> Result<(), RestoreCheckpointError> {
    validate_restore_directory_bounded(cwd, expected_root).await?;

    let tracked = Git::new(
        cwd,
        [
            "ls-files".to_owned(),
            "--cached".to_owned(),
            format!("--with-tree={commit_oid}"),
            "-z".to_owned(),
            "--".to_owned(),
            ".".to_owned(),
        ],
    )
    .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Truncate)
    .run()
    .await?;

    // An empty index and checkpoint have nothing for `git restore`'s pathspec to match.
    if !tracked.stdout.is_empty() {
        restore_checkpoint_files(cwd, commit_oid).await?;
    }

    ensure_folder(cwd).await?;

    let mut clean_args = long_paths();
    clean_args.extend([
        "clean".to_owned(),
        "-fd".to_owned(),
        "--".to_owned(),
        ".".to_owned(),
    ]);
    let cleaned = Git::new(cwd, clean_args).allow_nonzero().run().await?;
    if cleaned.code != 0 {
        // Git can remove every child, then fail trying to remove './' itself.
        let stderr_trimmed = cleaned.stderr.trim();
        let is_empty_dot_warning = cleaned.code == 1
            && stderr_trimmed.starts_with("warning: failed to remove ./: ")
            && !stderr_trimmed.contains('\n');
        let emptied_workspace = is_empty_dot_warning && {
            let probe_cwd = cwd.to_path_buf();
            goat2_engine_api::fs_gate::probe(cwd, move || {
                std::fs::read_dir(&probe_cwd)
                    .map(|mut entries| entries.next().is_none())
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false)
        };
        if !emptied_workspace {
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

    // On Windows (and empty-dir clean) `./` may have been removed; ensure it exists before reset.
    ensure_folder(cwd).await?;
    let mut reset_args = long_paths();
    reset_args.extend([
        "reset".to_owned(),
        "--quiet".to_owned(),
        "--".to_owned(),
        ".".to_owned(),
    ]);
    Git::new(cwd, reset_args).run().await?;

    Ok(())
}
