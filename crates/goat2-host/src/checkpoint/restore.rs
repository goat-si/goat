//! Restoring a working folder to a checkpoint commit (port of GOAT v1
//! `apps/server/src/vcs/GitVcsDriver.ts:1519-1580` `restoreCheckpoint` and
//! `apps/server/src/vcs/checkpointSkipWorktreeRestore.ts` @ 916b5ccc1b2).

use std::path::Path;

use super::capture::{self, CaptureError};
use super::git::{Git, GitError, Overflow};

/// v1 `gitStdoutPaths.ts:3`.
const WORKSPACE_FILES_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredCheckpoint {
    pub commit: String,
    pub undo_available: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum RestoreCheckpointError {
    #[error("This thread's folder is not a git repository.")]
    NotRepository,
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
pub(crate) async fn update_undo_ref(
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
pub(crate) async fn delete_undo_ref(cwd: &Path, undo_ref_name: &str) {
    let _ = Git::new(cwd, ["update-ref", "-d", "--no-deref", undo_ref_name])
        .allow_nonzero()
        .run()
        .await;
}

/// Resolve the tree OID of `commit` (used to reuse unchanged live mid-turn snapshot commits).
pub(crate) async fn commit_tree_oid(cwd: &Path, commit: &str) -> Option<String> {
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

/// Restores `cwd` to the exact tree of `commit_oid` (v1 `GitVcsDriver.ts:1519-1580`).
pub(crate) async fn restore_worktree_to_commit(
    cwd: &Path,
    commit_oid: &str,
) -> Result<(), RestoreCheckpointError> {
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

    std::fs::create_dir_all(cwd)?;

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
        let emptied_workspace = is_empty_dot_warning
            && std::fs::read_dir(cwd)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false);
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
    std::fs::create_dir_all(cwd)?;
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
