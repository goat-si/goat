//! Automatic pre-program-call dirty worktree snapshots stored under per-worktree isolated refs
//! (`refs/goat/pre-program/<worktree_id>/<unix_ms>[-<seq>]`), completely separate from
//! turn-boundary checkpoints and revert markers.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::time::Instant;

use super::capture::{
    CaptureError, TempIndex, cat, durable_write, index_config, reuse_index,
    stage_folder_into_temp_index, strings,
};
use super::capture_probe::{git_common_and_index, resolve_head_and_tree};
use super::git::{Git, GitError, Overflow};
use super::index_files::IndexFiles;
use super::restore::now_unix_ms;
use super::{CheckpointService, folder_key, shadow, until_stopped};
use restore_ops::{latest_worktree_snapshot_tree, prune_worktree_pre_program_refs};

#[path = "pre_program_restore.rs"]
mod restore_ops;

/// Isolated ref prefix for pre-program-call dirty worktree snapshots.
pub const PRE_PROGRAM_REF_PREFIX: &str = "refs/goat/pre-program/";
/// Default per-repo capture timeout so a slow secondary repo never stalls tool execution.
pub const DEFAULT_PRE_PROGRAM_TIMEOUT: Duration = Duration::from_secs(3);
/// Default cap on retained pre-program snapshot refs per linked worktree.
pub const PRE_PROGRAM_RETENTION_MAX_COUNT: usize = 32;
/// Default age retention window (7 days) for pre-program snapshot refs.
pub const PRE_PROGRAM_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// Fixed fallback label used whenever a caller-supplied tool name fails strict validation.
pub const PRE_PROGRAM_FALLBACK_TOOL: &str = "program";
/// Commit trailer carrying the strictly validated tool name.
pub const PRE_PROGRAM_TOOL_TRAILER: &str = "GOAT-Pre-Program-Tool";
/// Commit trailer carrying the opaque per-worktree identifier.
pub const PRE_PROGRAM_WORKTREE_TRAILER: &str = "GOAT-Pre-Program-Worktree";

const MAX_TOOL_LABEL_BYTES: usize = 64;
const MAX_CONCURRENT_REPOS: usize = 4;
pub(super) const MAX_LIST_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_COLLISION_RETRIES: u32 = 1_000;
/// Skip post-capture pruning below this remaining budget so a timeout cannot SIGKILL `update-ref`.
pub(super) const MIN_PRUNE_BUDGET: Duration = Duration::from_millis(500);

/// Fixed GOAT identity passed to commit and reflog writes so user Git config never leaks.
const GOAT_IDENTITY_ENV: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "GOAT"),
    ("GIT_AUTHOR_EMAIL", "checkpoint@goat.invalid"),
    ("GIT_COMMITTER_NAME", "GOAT"),
    ("GIT_COMMITTER_EMAIL", "checkpoint@goat.invalid"),
];

/// Validate a caller-supplied tool identifier against `[A-Za-z0-9][A-Za-z0-9._-]{0,63}` (no `..`,
/// not ending in `.` or `.lock`). Any string outside that grammar (such as command lines,
/// arguments, paths, env assignments, or multi-line text) is discarded whole to the fixed fallback;
/// production callers pass static tool names only.
pub fn sanitize_tool_label(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= MAX_TOOL_LABEL_BYTES
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_' | b'-'))
        && !raw.contains("..")
        && !raw.ends_with('.')
        && !raw.ends_with(".lock");
    if valid {
        raw.to_owned()
    } else {
        PRE_PROGRAM_FALLBACK_TOOL.to_owned()
    }
}

pub(super) fn worktree_ref_prefix(worktree_id: &str) -> String {
    format!("{PRE_PROGRAM_REF_PREFIX}{worktree_id}/")
}

fn format_label_line(tool_label: &str) -> String {
    format!("goat pre-program snapshot tool={tool_label}")
}

fn format_commit_message(tool_label: &str, worktree_id: &str) -> String {
    format!(
        "{}\n\n{PRE_PROGRAM_TOOL_TRAILER}: {tool_label}\n{PRE_PROGRAM_WORKTREE_TRAILER}: {worktree_id}",
        format_label_line(tool_label)
    )
}

pub(super) fn parse_pre_program_ref_key(suffix: &str) -> Option<(u64, u32)> {
    let (ts_part, seq) = match suffix.split_once('-') {
        Some((ts, seq_str)) => {
            if seq_str.is_empty() || !seq_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (ts, seq_str.parse::<u32>().ok()?)
        }
        None => (suffix, 0),
    };
    if ts_part.is_empty() || !ts_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ts_ms = ts_part.parse::<u64>().ok()?;
    Some((ts_ms, seq))
}

pub(super) fn remaining_budget(deadline: Instant) -> Option<Duration> {
    let now = Instant::now();
    (deadline > now).then(|| deadline.saturating_duration_since(now))
}

#[derive(Debug, Clone)]
pub struct PreProgramCaptureRequest {
    pub tool_name: String,
    pub candidate_paths: Vec<PathBuf>,
    pub timeout_per_repo: Duration,
    pub now_ms: Option<u64>,
    pub max_retained: usize,
    pub retention_ms: u64,
}

impl PreProgramCaptureRequest {
    pub fn new(tool_name: impl Into<String>, candidate_paths: Vec<PathBuf>) -> Self {
        Self {
            tool_name: tool_name.into(),
            candidate_paths,
            timeout_per_repo: DEFAULT_PRE_PROGRAM_TIMEOUT,
            now_ms: None,
            max_retained: PRE_PROGRAM_RETENTION_MAX_COUNT,
            retention_ms: PRE_PROGRAM_RETENTION_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreProgramSnapshot {
    pub repo_root: PathBuf,
    pub ref_name: String,
    pub commit: String,
    pub tool_name: String,
    pub captured_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoSnapshotOutcome {
    Captured(PreProgramSnapshot),
    SkippedClean {
        repo_root: PathBuf,
    },
    SkippedUnchanged {
        repo_root: PathBuf,
        ref_name: String,
    },
    SkippedNotRepo {
        path: PathBuf,
    },
    SkippedDuplicate {
        repo_root: PathBuf,
    },
    SkippedUnsupported {
        repo_root: PathBuf,
        reason: String,
    },
    TimedOut {
        path: PathBuf,
    },
    Failed {
        path: PathBuf,
        reason: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreProgramCaptureReport {
    pub tool_name: String,
    pub outcomes: Vec<RepoSnapshotOutcome>,
}

impl PreProgramCaptureReport {
    pub fn captured(&self) -> impl Iterator<Item = &PreProgramSnapshot> {
        self.outcomes.iter().filter_map(|outcome| match outcome {
            RepoSnapshotOutcome::Captured(snapshot) => Some(snapshot),
            _ => None,
        })
    }

    pub fn timed_out_count(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| matches!(outcome, RepoSnapshotOutcome::TimedOut { .. }))
            .count()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredPreProgramSnapshot {
    pub repo_root: PathBuf,
    pub snapshot_ref: String,
    pub commit: String,
    pub rescue_ref: Option<String>,
}

/// Probe `candidate` strictly against real git worktrees (never shadow repos) and return
/// `(worktree_root, opaque_worktree_id)` derived from hashing the per-worktree `--git-dir`.
pub(super) async fn resolve_real_worktree(
    candidate: &Path,
    timeout: Duration,
) -> Result<Option<(PathBuf, String)>, GitError> {
    let out = Git::new(
        candidate,
        [
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
        ],
    )
    .real_only()
    .allow_nonzero()
    .timeout(timeout)
    .run()
    .await?;
    if out.code == 0 {
        let text = out.text();
        let mut lines = text.lines();
        if let (Some(root), Some(git_dir)) = (lines.next(), lines.next())
            && !root.is_empty()
            && !git_dir.is_empty()
        {
            let git_dir_path = PathBuf::from(git_dir);
            let canonical_git_dir = folder_key(&git_dir_path).await.unwrap_or(git_dir_path);
            let hash = goat2_host_kit::primitives::sha256_hex(
                canonical_git_dir.as_os_str().as_encoded_bytes(),
            );
            let worktree_id = hash[..16].to_owned();
            return Ok(Some((PathBuf::from(root), worktree_id)));
        }
    }
    if out.code == 128 && out.stderr.contains("not a git repository") {
        return Ok(None);
    }
    if out.code != 0 {
        return Err(GitError::Exit {
            command: "rev-parse".into(),
            code: out.code,
            detail: out.stderr.trim().to_owned(),
        });
    }
    Ok(None)
}

/// Check if a real worktree is completely clean (tracked, staged, untracked, submodule gitlinks,
/// and assume-unchanged / skip-worktree bits).
async fn is_clean_real_worktree(
    repo_root: &Path,
    index_cfg: &[String],
    timeout: Duration,
) -> Result<bool, GitError> {
    let mut status_args: Vec<String> = index_cfg.to_vec();
    status_args.extend([
        "status".into(),
        "--porcelain=v1".into(),
        "-z".into(),
        "--untracked-files=normal".into(),
        "--ignore-submodules=none".into(),
        "--".into(),
        ".".into(),
    ]);
    let status_fut = Git::new(repo_root, status_args)
        .real_only()
        .allow_nonzero()
        .max_output(4_096, Overflow::Truncate)
        .timeout(timeout)
        .run();

    let mut ls_args: Vec<String> = index_cfg.to_vec();
    ls_args.extend([
        "ls-files".into(),
        "--full-name".into(),
        "--stage".into(),
        "-v".into(),
        "-z".into(),
        "--".into(),
        ".".into(),
    ]);
    let flags_fut = async {
        let mut flagged = false;
        let mut record_start = true;
        let mut on_chunk = |chunk: &[u8]| -> bool {
            for &b in chunk {
                if record_start && (b.is_ascii_lowercase() || b == b'S') {
                    flagged = true;
                    return false;
                }
                record_start = b == 0;
            }
            true
        };
        Git::new(repo_root, ls_args)
            .real_only()
            .timeout(timeout)
            .scan(&mut on_chunk)
            .await?;
        Ok::<bool, GitError>(!flagged)
    };

    let (status_res, flags_res) = tokio::join!(status_fut, flags_fut);
    let status = status_res?;
    if status.code != 0 {
        return Err(GitError::Exit {
            command: "status".into(),
            code: status.code,
            detail: status.stderr.trim().to_owned(),
        });
    }
    let no_flags = flags_res?;
    Ok(!status.truncated && status.stdout.is_empty() && no_flags)
}

pub(super) async fn resolve_real_commit(
    cwd: &Path,
    rev: &str,
    timeout: Duration,
) -> Result<Option<String>, GitError> {
    let out = Git::new(
        cwd,
        [
            "rev-parse".to_owned(),
            "--verify".into(),
            "--quiet".into(),
            format!("{rev}^{{commit}}"),
        ],
    )
    .real_only()
    .allow_nonzero()
    .timeout(timeout)
    .run()
    .await?;
    Ok((out.code == 0)
        .then(|| out.line())
        .filter(|s| !s.is_empty()))
}

async fn publish_pre_program_ref(
    repo_root: &Path,
    wt_prefix: &str,
    commit: &str,
    tool_label: &str,
    now_ms: u64,
    deadline: Instant,
) -> Result<String, GitError> {
    let durable = durable_write();
    let reflog_msg = format_label_line(tool_label);
    let identity_env: Vec<(OsString, OsString)> = GOAT_IDENTITY_ENV
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    for seq in 0u32..=MAX_COLLISION_RETRIES {
        let rem = remaining_budget(deadline).ok_or_else(|| GitError::Timeout {
            command: "update-ref".into(),
        })?;
        let ref_name = if seq == 0 {
            format!("{wt_prefix}{now_ms}")
        } else {
            format!("{wt_prefix}{now_ms}-{seq}")
        };
        let mut args = durable.clone();
        args.extend([
            "update-ref".to_owned(),
            "--create-reflog".to_owned(),
            "--no-deref".to_owned(),
            "-m".to_owned(),
            reflog_msg.clone(),
            ref_name.clone(),
            commit.to_owned(),
            String::new(),
        ]);
        let out = Git::new(repo_root, args)
            .real_only()
            .envs(&identity_env)
            .allow_nonzero()
            .timeout(rem)
            .run()
            .await?;
        if out.code == 0 {
            return Ok(ref_name);
        }
        let Some(check_rem) = remaining_budget(deadline) else {
            return Err(GitError::Timeout {
                command: "update-ref".into(),
            });
        };
        if matches!(
            resolve_real_commit(repo_root, &ref_name, check_rem).await,
            Ok(Some(_))
        ) {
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
        detail: "exhausted pre-program ref collision retries".into(),
    })
}

/// Stage the working tree privately and return `(tree_oid, head_oid)`.
async fn stage_dirty_tree(
    repo_root: &Path,
    deadline: Instant,
) -> Result<(String, Option<String>), CaptureError> {
    let files = IndexFiles::of(repo_root);
    let index_cfg = index_config();
    let durable = durable_write();
    let stage_cfg = strings(&["-c", "core.safecrlf=false"]);

    let (common_res, head_res) = tokio::join!(
        git_common_and_index(repo_root),
        resolve_head_and_tree(repo_root),
    );
    let (common, index_path) = common_res?;
    let head = head_res?.map(|(commit, _)| commit);

    let temp = common.join(format!("goat-pre-program-index-{}", uuid::Uuid::new_v4()));
    let cleanup = Arc::new(TempIndex(temp.clone()));
    let mut env: Vec<(OsString, OsString)> = vec![(
        OsString::from("GIT_INDEX_FILE"),
        temp.as_os_str().to_os_string(),
    )];
    env.extend(
        GOAT_IDENTITY_ENV
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );

    if let Some(head) = &head
        && !reuse_index(
            repo_root,
            &index_path,
            &cleanup,
            head,
            &index_cfg,
            &env,
            &files,
        )
        .await
    {
        let _ = std::fs::remove_file(&temp);
        let rem = remaining_budget(deadline).ok_or_else(|| {
            CaptureError::Git(GitError::Timeout {
                command: "read-tree".into(),
            })
        })?;
        Git::new(repo_root, cat(&[&index_cfg], &["read-tree", head]))
            .real_only()
            .envs(&env)
            .timeout(rem)
            .run()
            .await?;
    }

    stage_folder_into_temp_index(
        repo_root,
        head.as_deref(),
        &index_cfg,
        &durable,
        &stage_cfg,
        &env,
    )
    .await?;

    let rem = remaining_budget(deadline).ok_or_else(|| {
        CaptureError::Git(GitError::Timeout {
            command: "write-tree".into(),
        })
    })?;
    let tree = Git::new(repo_root, cat(&[&index_cfg, &durable], &["write-tree"]))
        .real_only()
        .envs(&env)
        .timeout(rem)
        .run()
        .await?
        .line();
    if tree.is_empty() {
        return Err(CaptureError::Git(GitError::Exit {
            command: "write-tree".into(),
            code: 0,
            detail: "git write-tree returned an empty tree oid.".into(),
        }));
    }
    Ok((tree, head))
}

async fn commit_staged_tree(
    repo_root: &Path,
    tree: &str,
    head: Option<&str>,
    tool_label: &str,
    worktree_id: &str,
    deadline: Instant,
) -> Result<String, CaptureError> {
    let durable = durable_write();
    let env: Vec<(OsString, OsString)> = GOAT_IDENTITY_ENV
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    let rem = remaining_budget(deadline).ok_or_else(|| {
        CaptureError::Git(GitError::Timeout {
            command: "commit-tree".into(),
        })
    })?;
    let mut args = cat(&[&durable], &["commit-tree", tree]);
    if let Some(head) = head {
        args.extend(["-p".to_owned(), head.to_owned()]);
    }
    args.extend([
        "-m".to_owned(),
        format_commit_message(tool_label, worktree_id),
    ]);
    let commit = Git::new(repo_root, args)
        .real_only()
        .envs(&env)
        .timeout(rem)
        .run()
        .await?
        .line();
    if commit.is_empty() {
        return Err(CaptureError::Git(GitError::Exit {
            command: "commit-tree".into(),
            code: 0,
            detail: "git commit-tree returned an empty commit oid.".into(),
        }));
    }
    Ok(commit)
}

/// Capture the working tree of a confirmed real repository into an unpublished commit.
pub(super) async fn capture_dirty_commit(
    repo_root: &Path,
    tool_label: &str,
    worktree_id: &str,
    deadline: Instant,
) -> Result<String, CaptureError> {
    let (tree, head) = stage_dirty_tree(repo_root, deadline).await?;
    commit_staged_tree(
        repo_root,
        &tree,
        head.as_deref(),
        tool_label,
        worktree_id,
        deadline,
    )
    .await
}

impl CheckpointService {
    /// Capture lightweight dirty-worktree snapshots for each unique real git worktree among
    /// `req.candidate_paths`, enforcing an independent timeout per repository so a slow or hung
    /// secondary repo never blocks the primary repo or stalls tool execution.
    pub async fn capture_pre_program(
        &self,
        req: PreProgramCaptureRequest,
    ) -> PreProgramCaptureReport {
        let tool_label = sanitize_tool_label(&req.tool_name);
        if self.fenced() || self.closing.load(std::sync::atomic::Ordering::SeqCst) {
            return PreProgramCaptureReport {
                tool_name: tool_label,
                outcomes: Vec::new(),
            };
        }

        let mut unique_candidates: Vec<PathBuf> = Vec::new();
        for path in req.candidate_paths {
            if path.as_os_str().is_empty() || unique_candidates.contains(&path) {
                continue;
            }
            unique_candidates.push(path);
        }
        if unique_candidates.is_empty() {
            return PreProgramCaptureReport {
                tool_name: tool_label,
                outcomes: Vec::new(),
            };
        }

        let now_ms = req.now_ms.unwrap_or_else(now_unix_ms);
        let seen_roots = Arc::new(Mutex::new(HashSet::<PathBuf>::new()));
        let concurrency = Arc::new(Semaphore::new(MAX_CONCURRENT_REPOS));
        let mut futures = Vec::with_capacity(unique_candidates.len());

        for candidate in unique_candidates {
            let tool_label = tool_label.clone();
            let seen_roots = Arc::clone(&seen_roots);
            let concurrency = Arc::clone(&concurrency);
            let timeout = req.timeout_per_repo;
            let max_retained = req.max_retained;
            let retention_ms = req.retention_ms;
            futures.push(async move {
                let _permit = concurrency.acquire_owned().await.ok();
                self.capture_pre_program_one(
                    candidate,
                    &tool_label,
                    timeout,
                    now_ms,
                    max_retained,
                    retention_ms,
                    seen_roots,
                )
                .await
            });
        }

        let outcomes = futures_join_ordered(futures).await;
        PreProgramCaptureReport {
            tool_name: tool_label,
            outcomes,
        }
    }

    #[allow(clippy::too_many_arguments)] // reason: per-repo capture passes immutable request parameters and shared dedup state
    async fn capture_pre_program_one(
        &self,
        candidate: PathBuf,
        tool_label: &str,
        timeout: Duration,
        now_ms: u64,
        max_retained: usize,
        retention_ms: u64,
        seen_roots: Arc<Mutex<HashSet<PathBuf>>>,
    ) -> RepoSnapshotOutcome {
        let mut stop_rx = self.stopped.subscribe();
        let deadline = Instant::now() + timeout;
        let path_for_timeout = candidate.clone();
        let work = self.capture_pre_program_inner(
            &candidate,
            tool_label,
            deadline,
            now_ms,
            max_retained,
            retention_ms,
            seen_roots,
        );
        tokio::select! {
            res = tokio::time::timeout_at(deadline, work) => {
                match res {
                    Ok(outcome) => outcome,
                    Err(_) => RepoSnapshotOutcome::TimedOut { path: path_for_timeout },
                }
            }
            () = until_stopped(&mut stop_rx) => {
                RepoSnapshotOutcome::Failed {
                    path: path_for_timeout,
                    reason: "shutdown".into(),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)] // reason: internal per-repo pipeline receives bounded request knobs directly
    async fn capture_pre_program_inner(
        &self,
        candidate: &Path,
        tool_label: &str,
        deadline: Instant,
        now_ms: u64,
        max_retained: usize,
        retention_ms: u64,
        seen_roots: Arc<Mutex<HashSet<PathBuf>>>,
    ) -> RepoSnapshotOutcome {
        let Some(rem) = remaining_budget(deadline) else {
            return RepoSnapshotOutcome::TimedOut {
                path: candidate.to_path_buf(),
            };
        };
        let (repo_root, worktree_id) = match resolve_real_worktree(candidate, rem).await {
            Ok(Some(pair)) => pair,
            Ok(None) => {
                return RepoSnapshotOutcome::SkippedNotRepo {
                    path: candidate.to_path_buf(),
                };
            }
            Err(err) if err.is_timeout() => {
                return RepoSnapshotOutcome::TimedOut {
                    path: candidate.to_path_buf(),
                };
            }
            Err(err) => {
                return RepoSnapshotOutcome::Failed {
                    path: candidate.to_path_buf(),
                    reason: super::classify_checkpoint_error(&err.to_string()).to_owned(),
                };
            }
        };

        let canonical_root = folder_key(&repo_root)
            .await
            .unwrap_or_else(|| repo_root.clone());
        {
            let mut seen = seen_roots.lock().unwrap_or_else(|e| e.into_inner());
            if !seen.insert(canonical_root) {
                return RepoSnapshotOutcome::SkippedDuplicate { repo_root };
            }
        }

        shadow::detach(&repo_root);
        if let Some(root_str) = repo_root.to_str() {
            self.wait_while_restoring(root_str).await;
        }
        let lock = self.lock_for(&repo_root).await;
        let _guard = lock.lock().await;

        if self.fenced() || self.closing.load(std::sync::atomic::Ordering::SeqCst) {
            return RepoSnapshotOutcome::Failed {
                path: repo_root,
                reason: "shutdown".into(),
            };
        }

        let Some(rem) = remaining_budget(deadline) else {
            return RepoSnapshotOutcome::TimedOut { path: repo_root };
        };
        match Git::new(&repo_root, ["config", "--bool", "core.sparseCheckout"])
            .real_only()
            .allow_nonzero()
            .timeout(rem)
            .run()
            .await
        {
            Ok(out) if out.line() == "true" => {
                return RepoSnapshotOutcome::SkippedUnsupported {
                    repo_root,
                    reason: "sparse_checkout".into(),
                };
            }
            Ok(_) => {}
            Err(err) if err.is_timeout() => {
                return RepoSnapshotOutcome::TimedOut { path: repo_root };
            }
            Err(err) => {
                return RepoSnapshotOutcome::Failed {
                    path: repo_root,
                    reason: super::classify_checkpoint_error(&err.to_string()).to_owned(),
                };
            }
        }

        let Some(rem) = remaining_budget(deadline) else {
            return RepoSnapshotOutcome::TimedOut { path: repo_root };
        };
        let index_cfg = index_config();
        match is_clean_real_worktree(&repo_root, &index_cfg, rem).await {
            Ok(true) => return RepoSnapshotOutcome::SkippedClean { repo_root },
            Ok(false) => {}
            Err(err) if err.is_timeout() => {
                return RepoSnapshotOutcome::TimedOut { path: repo_root };
            }
            Err(err) => {
                return RepoSnapshotOutcome::Failed {
                    path: repo_root,
                    reason: super::classify_checkpoint_error(&err.to_string()).to_owned(),
                };
            }
        }

        let (tree, head) = match stage_dirty_tree(&repo_root, deadline).await {
            Ok(pair) => pair,
            Err(err) if err.is_timeout() => {
                return RepoSnapshotOutcome::TimedOut { path: repo_root };
            }
            Err(CaptureError::Unsupported(reason)) => {
                return RepoSnapshotOutcome::SkippedUnsupported { repo_root, reason };
            }
            Err(err) => {
                return RepoSnapshotOutcome::Failed {
                    path: repo_root,
                    reason: super::classify_checkpoint_error(&err.to_string()).to_owned(),
                };
            }
        };

        let wt_prefix = worktree_ref_prefix(&worktree_id);
        if let Some(rem) = remaining_budget(deadline)
            && let Some((existing_ref, latest_tree)) =
                latest_worktree_snapshot_tree(&repo_root, &wt_prefix, rem).await
            && latest_tree == tree
        {
            return RepoSnapshotOutcome::SkippedUnchanged {
                repo_root,
                ref_name: existing_ref,
            };
        }

        let commit = match commit_staged_tree(
            &repo_root,
            &tree,
            head.as_deref(),
            tool_label,
            &worktree_id,
            deadline,
        )
        .await
        {
            Ok(commit) => commit,
            Err(err) if err.is_timeout() => {
                return RepoSnapshotOutcome::TimedOut { path: repo_root };
            }
            Err(err) => {
                return RepoSnapshotOutcome::Failed {
                    path: repo_root,
                    reason: super::classify_checkpoint_error(&err.to_string()).to_owned(),
                };
            }
        };

        if self.fenced() || self.closing.load(std::sync::atomic::Ordering::SeqCst) {
            return RepoSnapshotOutcome::Failed {
                path: repo_root,
                reason: "shutdown".into(),
            };
        }

        let ref_name = match publish_pre_program_ref(
            &repo_root, &wt_prefix, &commit, tool_label, now_ms, deadline,
        )
        .await
        {
            Ok(name) => name,
            Err(err) if err.is_timeout() => {
                return RepoSnapshotOutcome::TimedOut { path: repo_root };
            }
            Err(err) => {
                return RepoSnapshotOutcome::Failed {
                    path: repo_root,
                    reason: super::classify_checkpoint_error(&err.to_string()).to_owned(),
                };
            }
        };

        // Only prune when enough budget remains to avoid SIGKILL while git holds packed-refs.lock.
        if let Some(prune_rem) = remaining_budget(deadline)
            && prune_rem >= MIN_PRUNE_BUDGET
        {
            let _ = prune_worktree_pre_program_refs(
                &repo_root,
                &wt_prefix,
                now_ms,
                max_retained,
                retention_ms,
                Some(&ref_name),
                deadline,
            )
            .await;
        }

        RepoSnapshotOutcome::Captured(PreProgramSnapshot {
            repo_root,
            ref_name,
            commit,
            tool_name: tool_label.to_owned(),
            captured_at_ms: now_ms,
        })
    }
}

/// Poll a list of non-`'static` futures concurrently and return their results in input order.
async fn futures_join_ordered<F>(futures: Vec<F>) -> Vec<F::Output>
where
    F: std::future::Future,
{
    let count = futures.len();
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        let mut iter = futures.into_iter();
        if let Some(fut) = iter.next() {
            return vec![fut.await];
        }
        return Vec::new();
    }
    let mut pinned: Vec<std::pin::Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut results: Vec<Option<F::Output>> = (0..count).map(|_| None).collect();
    let mut remaining = count;
    std::future::poll_fn(|cx| {
        for idx in 0..count {
            if results[idx].is_some() {
                continue;
            }
            if let std::task::Poll::Ready(val) = pinned[idx].as_mut().poll(cx) {
                results[idx] = Some(val);
                remaining -= 1;
            }
        }
        if remaining == 0 {
            let out = results
                .iter_mut()
                .filter_map(Option::take)
                .collect::<Vec<_>>();
            std::task::Poll::Ready(out)
        } else {
            std::task::Poll::Pending
        }
    })
    .await
}

#[cfg(test)]
#[path = "pre_program_tests.rs"]
mod tests;
