//! Partial-file commit safety (lane goat2_git_sync item 4), ported from GOAT 1 @ 064e2b2814d:
//! `apps/server/src/vcs/commitOperationHeads.ts:1-6` (operation heads) and
//! `apps/server/src/vcs/GitVcsDriverCore.ts:1839-1904` (`stageCommitChanges`: operation heads
//! including reftable refs, unselected conflicts kept).

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{GitActionError, map_git_error, non_interactive_env, restat_index, text_context};
use crate::worktree::git::{Git, GitCommandError, GitOptions, QUICK_TIMEOUT, complete};

/// Specific lock category detected when a Git staging, patch, or commit operation hits a locked
/// working-tree file or transient lockfile (`[P1 B3]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockedFileErrorKind {
    /// Windows sharing violation (`ERROR_SHARING_VIOLATION`, error 32/33, held by another process).
    SharingViolation,
    /// POSIX/cross-platform busy file (`EBUSY`, `ETXTBSY`, resource busy).
    ResourceBusy,
    /// `.git/index.lock` is held by another Git process.
    IndexLock,
    /// Another transient Git lockfile or concurrent Git process conflict.
    TransientLock,
}

/// Structured locked-file failure returned when staging/commit/patch operations abort atomically
/// without mutating `.git/index` (`[P1 B3]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedFileError {
    pub locked_path: Option<String>,
    pub kind: LockedFileErrorKind,
    /// Pre-staged tree OID from `git write-tree` captured before the attempted operation, when
    /// available (None when the index had unmerged conflicts or was unborn).
    pub preserved_index_tree: Option<String>,
    pub retry_guidance: String,
    pub detail: String,
}

impl LockedFileError {
    pub(crate) fn index_lock(
        preserved_index_tree: Option<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            locked_path: Some(".git/index.lock".to_owned()),
            kind: LockedFileErrorKind::IndexLock,
            preserved_index_tree,
            retry_guidance: "Wait for the active Git operation to finish, remove a stale .git/index.lock if no Git process is running, and retry. Previously staged changes were preserved.".to_owned(),
            detail: detail.into(),
        }
    }
}

impl fmt::Display for LockedFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.locked_path.as_deref() {
            Some(path) => write!(
                f,
                "Working-tree or Git lock blocked operation on '{path}'. {}",
                self.retry_guidance
            ),
            None => write!(
                f,
                "Working-tree or Git lock blocked operation. {}",
                self.retry_guidance
            ),
        }
    }
}

/// Git config flags passed to EVERY command inside [`AtomicIndexSession`] so a private
/// `GIT_INDEX_FILE` never re-splits or expires shared-index files referenced by the real index.
pub(crate) const SPLIT_INDEX_OFF_CONFIG: [&str; 4] = [
    "-c",
    "core.splitIndex=false",
    "-c",
    "splitIndex.sharedIndexExpire=never",
];

/// Follows up to five index symlinks before adding `.lock`, matching Git's `lockfile.c`.
pub(crate) fn resolve_index_path(mut index: PathBuf) -> Option<PathBuf> {
    for _ in 0..5 {
        let Ok(target) = std::fs::read_link(&index) else {
            return Some(index);
        };
        index = index.parent()?.join(target);
    }
    std::fs::read_link(&index).is_err().then_some(index)
}

/// Resolves the repository's real index file path via `git rev-parse --git-path index` without
/// touching or locking `.git/index`.
pub(crate) async fn resolve_repo_index_path(
    git: &Git,
    repo_root: &Path,
) -> Result<PathBuf, GitActionError> {
    let out = git
        .run(
            "git_actions.selected_index_path",
            repo_root,
            &["rev-parse", "--git-path", "index"],
            quick(false),
        )
        .await
        .map_err(map_git_error)?;
    let raw = out.stdout.trim_end_matches(['\r', '\n']);
    if raw.is_empty() {
        return Err(GitActionError::GitFailed(
            "Could not resolve Git index path.".into(),
        ));
    }
    let joined = {
        let p = Path::new(raw);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            repo_root.join(p)
        }
    };
    let resolved = resolve_index_path(joined).ok_or_else(|| {
        GitActionError::GitFailed("Could not resolve Git index symlink chain.".into())
    })?;
    Ok(goat2_engine_api::verbatim::plain_path(&resolved).into_owned())
}

fn extract_quoted_path_after(text: &str, marker: &str, quote: char) -> Option<String> {
    let idx = text.find(marker)?;
    let rest = &text[idx + marker.len()..];
    let end = rest.find(quote)?;
    let candidate = rest[..end].trim();
    (!candidate.is_empty()).then(|| candidate.to_owned())
}

fn extract_locked_path(
    detail: &str,
    candidate_paths: &[String],
    allow_candidate_fallback: bool,
) -> Option<String> {
    for (marker, quote) in [
        ("open(\"", '"'),
        ("unable to index file '", '\''),
        ("unable to index file \"", '"'),
        ("unable to unlink old '", '\''),
        ("unable to unlink old \"", '"'),
        ("unable to unlink '", '\''),
        ("unable to unlink \"", '"'),
        ("unlink of file '", '\''),
        ("unlink of file \"", '"'),
        ("unable to write file '", '\''),
        ("unable to write file \"", '"'),
        ("unable to create file '", '\''),
        ("unable to create file \"", '"'),
        ("cannot open '", '\''),
        ("cannot open \"", '"'),
        ("failed to stat '", '\''),
        ("Unable to create '", '\''),
        ("unable to create '", '\''),
    ] {
        if let Some(path) = extract_quoted_path_after(detail, marker, quote) {
            return Some(path);
        }
    }
    if !allow_candidate_fallback {
        return None;
    }
    for path in candidate_paths {
        if !path.is_empty() && detail.contains(path.as_str()) {
            return Some(path.clone());
        }
    }
    if candidate_paths.len() == 1 {
        return Some(candidate_paths[0].clone());
    }
    None
}

pub(super) fn is_lock_io_error_for_platform(
    kind: std::io::ErrorKind,
    raw_os_error: Option<i32>,
    is_windows: bool,
) -> bool {
    if matches!(kind, std::io::ErrorKind::ResourceBusy) {
        return true;
    }
    if is_windows
        && (matches!(kind, std::io::ErrorKind::PermissionDenied)
            || matches!(raw_os_error, Some(32 | 33)))
    {
        return true;
    }
    false
}

/// Classifies a Git stderr/detail string into a structured [`LockedFileError`] when it reflects
/// a Windows sharing violation (`ERROR_SHARING_VIOLATION`, OS error 32/33), POSIX busy error
/// (`EBUSY`/`ETXTBSY`), or transient Git lockfile contention. Generic POSIX `EACCES`/`Permission
/// denied` without an explicit lock/sharing indicator returns `None`.
pub fn classify_locked_file_error(
    detail: &str,
    candidate_paths: &[String],
    preserved_index_tree: Option<String>,
) -> Option<LockedFileError> {
    classify_locked_file_error_for_platform(
        detail,
        candidate_paths,
        preserved_index_tree,
        cfg!(windows),
    )
}

pub(super) fn classify_locked_file_error_for_platform(
    detail: &str,
    candidate_paths: &[String],
    preserved_index_tree: Option<String>,
    is_windows: bool,
) -> Option<LockedFileError> {
    let lower = detail.to_ascii_lowercase();
    let is_index_lock = lower.contains("index is locked")
        || (lower.contains("index.lock")
            && (lower.contains("unable to create")
                || lower.contains("file exists")
                || lower.contains("already exists")
                || lower.contains("another git process")
                || lower.contains("cannot lock")
                || lower.contains("unable to lock")
                || lower.contains("permission denied")
                || lower.contains("sharing violation")
                || lower.contains("resource busy")));
    let is_windows_permission_lock = is_windows
        && lower.contains("permission denied")
        && (lower.contains("unable to index file")
            || lower.contains("open(\"")
            || lower.contains("cannot open")
            || lower.contains("unable to unlink")
            || lower.contains("unlink of file")
            || lower.contains("unable to write")
            || lower.contains("unable to create file")
            || lower.contains("unable to create '")
            || lower.contains("failed to stat"));
    let kind = if is_index_lock {
        LockedFileErrorKind::IndexLock
    } else if lower.contains("error_sharing_violation")
        || lower.contains("error_lock_violation")
        || lower.contains("sharing violation")
        || lower.contains("lock violation")
        || lower.contains("being used by another process")
        || lower.contains("the process cannot access the file")
        || lower.contains("another process has locked a portion of the file")
        || lower.contains("os error 32")
        || lower.contains("os error 33")
        || lower.contains("winerror 32")
        || lower.contains("winerror 33")
        || is_windows_permission_lock
    {
        LockedFileErrorKind::SharingViolation
    } else if lower.contains("ebusy")
        || lower.contains("etxtbsy")
        || lower.contains("device or resource busy")
        || lower.contains("resource busy")
        || lower.contains("text file busy")
        || lower.contains("resource temporarily unavailable")
    {
        LockedFileErrorKind::ResourceBusy
    } else if lower.contains("another git process seems to be running")
        || (lower.contains(".lock")
            && (lower.contains("file exists") || lower.contains("unable to create")))
        || lower.contains("cannot lock ref")
    {
        LockedFileErrorKind::TransientLock
    } else {
        return None;
    };

    let allow_candidate_fallback = !matches!(
        kind,
        LockedFileErrorKind::IndexLock | LockedFileErrorKind::TransientLock
    );
    let locked_path = extract_locked_path(detail, candidate_paths, allow_candidate_fallback);
    let retry_guidance = match (&kind, locked_path.as_deref()) {
        (LockedFileErrorKind::IndexLock | LockedFileErrorKind::TransientLock, _) => {
            "Wait for the active Git operation to finish and retry. Previously staged changes were preserved.".to_owned()
        }
        (_, Some(path)) => format!(
            "Close the application holding '{path}' and retry. Previously staged changes were preserved."
        ),
        (_, None) => {
            "Close any application holding the locked working-tree file and retry. Previously staged changes were preserved.".to_owned()
        }
    };

    Some(LockedFileError {
        locked_path,
        kind,
        preserved_index_tree,
        retry_guidance,
        detail: detail.to_owned(),
    })
}

/// Holds `.git/index.lock` and a private `GIT_INDEX_FILE` copy so staging, patch application,
/// and commit operations never mutate `.git/index` until [`AtomicIndexSession::publish`] succeeds.
/// Dropping the session without publishing releases `.git/index.lock` and leaves all previously
/// staged user hunks 100% atomically preserved.
pub(crate) struct AtomicIndexSession {
    real_index: PathBuf,
    lock: tempfile::TempPath,
    _tmp: tempfile::TempDir,
    private_index: PathBuf,
    had_real_index: bool,
    pre_staged_tree: Option<String>,
}

impl AtomicIndexSession {
    pub(crate) async fn prepare(git: &Git, repo_root: &Path) -> Result<Self, GitActionError> {
        let prepare_error =
            || GitActionError::GitFailed("Could not prepare isolated Git staging index.".into());
        let real_index = resolve_repo_index_path(git, repo_root).await?;
        let parent = real_index.parent().ok_or_else(prepare_error)?;
        let mut lock_name = real_index
            .file_name()
            .ok_or_else(prepare_error)?
            .to_os_string();
        lock_name.push(".lock");

        goat2_host_kit::fenced_files::named_by_git::check_place(&parent.join(&lock_name)).map_err(
            |error| {
                if error.to_string().contains("Vault fence") {
                    GitActionError::GitFailed(error.to_string())
                } else {
                    prepare_error()
                }
            },
        )?;

        // Hold Git's standard index lock across snapshot -> private staging/commit -> publish.
        let lock = tempfile::Builder::new()
            .prefix(&lock_name)
            .rand_bytes(0)
            .tempfile_in(parent)
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::AlreadyExists {
                    GitActionError::LockedFile(LockedFileError::index_lock(
                        None,
                        "Git index is locked.",
                    ))
                } else {
                    prepare_error()
                }
            })?
            .into_temp_path();

        let tmp = tempfile::tempdir().map_err(|_| prepare_error())?;
        let private_index =
            goat2_engine_api::verbatim::plain_path(&tmp.path().join("index")).into_owned();

        let mut env = non_interactive_env();
        env.push((
            "GIT_INDEX_FILE".to_owned(),
            private_index.to_string_lossy().into_owned(),
        ));

        let had_real_index = match text_context::copy_index(&real_index, &private_index) {
            Ok(()) => {
                git.run(
                    "git_actions.detach_private_split_index",
                    repo_root,
                    &[
                        "-c",
                        "core.splitIndex=false",
                        "-c",
                        "splitIndex.sharedIndexExpire=never",
                        "update-index",
                        "--no-split-index",
                    ],
                    GitOptions {
                        env: env.clone(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)?;
                true
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) if error.to_string().contains("Vault fence") => {
                return Err(GitActionError::GitFailed(error.to_string()));
            }
            Err(_) => return Err(prepare_error()),
        };

        // Capture best-effort pre-staged tree OID (`None` when unborn, unmerged, or intent-to-add).
        let pre_staged_tree = if had_real_index {
            match git
                .run(
                    "git_actions.snapshot_pre_staged_tree",
                    repo_root,
                    &[
                        "-c",
                        "core.splitIndex=false",
                        "-c",
                        "splitIndex.sharedIndexExpire=never",
                        "write-tree",
                    ],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env,
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(out) if out.success() && !out.stdout_truncated && !out.stdout_unfinished => {
                    let oid = out.stdout.trim();
                    (!oid.is_empty()).then(|| oid.to_owned())
                }
                _ => None,
            }
        } else {
            None
        };

        Ok(Self {
            real_index,
            lock,
            _tmp: tmp,
            private_index,
            had_real_index,
            pre_staged_tree,
        })
    }

    pub(crate) fn env(&self) -> Vec<(String, String)> {
        let mut env = non_interactive_env();
        env.push((
            "GIT_INDEX_FILE".to_owned(),
            self.private_index.to_string_lossy().into_owned(),
        ));
        env
    }

    pub(crate) fn with_config<'a>(&self, args: &[&'a str]) -> Vec<&'a str> {
        let mut full = Vec::with_capacity(SPLIT_INDEX_OFF_CONFIG.len() + args.len());
        full.extend_from_slice(&SPLIT_INDEX_OFF_CONFIG);
        full.extend_from_slice(args);
        full
    }

    pub(crate) fn map_error(
        &self,
        err: GitCommandError,
        candidate_paths: &[String],
    ) -> GitActionError {
        if let Some(locked) =
            classify_locked_file_error(&err.detail, candidate_paths, self.pre_staged_tree.clone())
        {
            return GitActionError::LockedFile(locked);
        }
        map_git_error(err)
    }

    pub(crate) fn classify_stderr(
        &self,
        stderr: &str,
        candidate_paths: &[String],
    ) -> Option<LockedFileError> {
        classify_locked_file_error(stderr, candidate_paths, self.pre_staged_tree.clone())
    }

    /// Atomically publishes the private index over `.git/index` and clears the restat cache.
    pub(crate) async fn publish(self) -> Result<(), GitActionError> {
        let publish_error =
            || GitActionError::GitFailed("Could not publish the updated Git index.".into());
        if !self.private_index.exists() && !self.had_real_index {
            // Unborn repository where no index existed before and the command made no index edits
            // (for example, `git rm --cached --ignore-unmatch` on an unstaged file).
            drop(self.lock);
            restat_index::forget(&self.real_index);
            return Ok(());
        }
        if let Err(err) = text_context::copy_index(&self.private_index, &self.lock) {
            if is_lock_io_error_for_platform(err.kind(), err.raw_os_error(), cfg!(windows)) {
                return Err(GitActionError::LockedFile(LockedFileError {
                    locked_path: Some(self.real_index.to_string_lossy().into_owned()),
                    kind: if cfg!(windows) {
                        LockedFileErrorKind::SharingViolation
                    } else {
                        LockedFileErrorKind::ResourceBusy
                    },
                    preserved_index_tree: self.pre_staged_tree,
                    retry_guidance: "Wait for the active Git operation or application holding the Git index to finish and retry. Previously staged changes were preserved.".to_owned(),
                    detail: err.to_string(),
                }));
            }
            return Err(publish_error());
        }

        // Retry briefly on transient Windows AV/indexer sharing/lock violations during atomic replace.
        let mut lock = self.lock;
        let max_attempts = if cfg!(windows) { 5 } else { 1 };
        let mut attempt = 0usize;
        loop {
            match lock.persist(&self.real_index) {
                Ok(()) => {
                    restat_index::forget(&self.real_index);
                    return Ok(());
                }
                Err(persist_err) => {
                    attempt += 1;
                    let is_lock = is_lock_io_error_for_platform(
                        persist_err.error.kind(),
                        persist_err.error.raw_os_error(),
                        cfg!(windows),
                    );
                    if cfg!(windows) && is_lock && attempt < max_attempts {
                        lock = persist_err.path;
                        tokio::time::sleep(Duration::from_millis(25 * attempt as u64)).await;
                        continue;
                    }
                    if is_lock {
                        return Err(GitActionError::LockedFile(LockedFileError {
                            locked_path: Some(self.real_index.to_string_lossy().into_owned()),
                            kind: if cfg!(windows) {
                                LockedFileErrorKind::SharingViolation
                            } else {
                                LockedFileErrorKind::ResourceBusy
                            },
                            preserved_index_tree: self.pre_staged_tree,
                            retry_guidance: "Wait for the active Git operation or application holding the Git index to finish and retry. Previously staged changes were preserved.".to_owned(),
                            detail: persist_err.error.to_string(),
                        }));
                    }
                    return Err(publish_error());
                }
            }
        }
    }
}

/// v1 `commitOperationHeads.ts:1-6`: the state files (or refs) of an operation a partial commit
/// would break, with the name the refusal uses.
const OPERATION_HEADS: [(&str, &str); 4] = [
    ("MERGE_HEAD", "merge"),
    ("CHERRY_PICK_HEAD", "cherry-pick"),
    ("REVERT_HEAD", "revert"),
    ("sequencer", "cherry-pick or revert"),
];

/// v1 `GitVcsDriverCore.ts:1847-1849`: reftable keeps these two as refs with no file under .git.
const OPERATION_REFS: [&str; 2] = ["CHERRY_PICK_HEAD", "REVERT_HEAD"];

const CHECK_FAILED: &str = "Could not check whether a merge, cherry-pick or revert is in progress.";

/// One path per `--git-path` argument, exactly as git printed it: only the line break is
/// dropped, never leading spaces (a relative git dir may start with one; v1's `trim()` at
/// GitVcsDriverCore.ts:1844 would hide the operation, a deliberate safety difference). Any missing
/// or empty line makes the whole check fail closed.
pub(super) fn parse_git_path_lines(stdout: &str, expected: usize) -> Option<Vec<&str>> {
    let body = stdout.strip_suffix('\n').unwrap_or(stdout);
    let lines: Vec<&str> = body
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    (lines.len() == expected && lines.iter().all(|line| !line.is_empty())).then_some(lines)
}

fn quick(allow_non_zero_exit: bool) -> GitOptions<'static> {
    GitOptions {
        allow_non_zero_exit,
        env: non_interactive_env(),
        timeout: Some(QUICK_TIMEOUT),
        ..Default::default()
    }
}

/// The operation in progress that forbids a partial commit, if any (v1
/// `GitVcsDriverCore.ts:1840-1892`): the first head whose state file exists, or, for
/// CHERRY_PICK_HEAD and REVERT_HEAD, which resolves as that very ref.
pub(super) async fn in_progress_operation(
    git: &Git,
    cwd: &Path,
) -> Result<Option<&'static str>, GitActionError> {
    let mut args = vec!["rev-parse"];
    for (head, _) in OPERATION_HEADS {
        args.extend(["--git-path", head]);
    }
    let out = git
        .run(
            "git_actions.partial_commit.operation_heads",
            cwd,
            &args,
            quick(true),
        )
        .await
        .map_err(|_| GitActionError::GitFailed(CHECK_FAILED.to_owned()))?;
    if !out.success() || out.stdout_truncated || out.stdout_unfinished {
        return Err(GitActionError::GitFailed(CHECK_FAILED.to_owned()));
    }
    let paths = parse_git_path_lines(&out.stdout, OPERATION_HEADS.len())
        .ok_or_else(|| GitActionError::GitFailed(CHECK_FAILED.to_owned()))?;
    // v1 :1845-1846: git's relative paths use the physical cwd, also behind a symlink.
    let physical_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    for (index, (head, operation)) in OPERATION_HEADS.into_iter().enumerate() {
        let raw = paths[index];
        let exists = {
            let path = PathBuf::from(raw);
            if path.is_absolute() {
                path.exists()
            } else {
                physical_cwd.join(path).exists()
            }
        };
        if exists || (OPERATION_REFS.contains(&head) && is_operation_ref(git, cwd, head).await?) {
            return Ok(Some(operation));
        }
    }
    Ok(None)
}

/// v1 `GitVcsDriverCore.ts:1850-1864`: whether `head` resolves as that pseudo-ref. A branch of
/// the same name resolves to its full name (`refs/heads/...`), and the ambiguity warning that
/// would blank stdout is off.
pub(super) async fn is_operation_ref(
    git: &Git,
    cwd: &Path,
    head: &str,
) -> Result<bool, GitActionError> {
    is_operation_ref_capped(git, cwd, head, None).await
}

/// [`is_operation_ref`] with an output cap override (tests).
pub(super) async fn is_operation_ref_capped(
    git: &Git,
    cwd: &Path,
    head: &str,
    max_stdout: Option<usize>,
) -> Result<bool, GitActionError> {
    let out = git
        .run(
            "git_actions.partial_commit.operation_ref",
            cwd,
            &[
                "-c",
                "core.warnAmbiguousRefs=false",
                "rev-parse",
                "--verify",
                "--quiet",
                "--symbolic-full-name",
                head,
            ],
            GitOptions {
                max_stdout,
                ..quick(true)
            },
        )
        .await
        .map_err(|_| GitActionError::GitFailed(CHECK_FAILED.to_owned()))?;
    // A cut-off answer cannot prove the ref is not an open operation (review R2 P2).
    if out.stdout_truncated || out.stdout_unfinished {
        return Err(GitActionError::GitFailed(CHECK_FAILED.to_owned()));
    }
    Ok(out.success() && out.stdout.trim() == head)
}

/// v1 `GitVcsDriverCore.ts:1893-1901`: whether a conflicted (unmerged) path is outside the
/// selection. `reset` drops every conflict stage, so the caller then keeps the index and
/// commits with `--only`. `cwd` is the repository root; paths are repository-relative.
pub(super) async fn has_unselected_conflicts(
    git: &Git,
    repo_root: &Path,
    selected: &[String],
) -> Result<bool, GitActionError> {
    has_unselected_conflicts_capped(git, repo_root, selected, None).await
}

/// [`has_unselected_conflicts`] with an output cap override (tests). A cut-off list cannot prove
/// that every conflict is selected, so it fails the check (v1 reads it under
/// `maxOutputBytes`, GitVcsDriverCore.ts:1894-1899, and fails rather than parse a part).
pub(super) async fn has_unselected_conflicts_capped(
    git: &Git,
    repo_root: &Path,
    selected: &[String],
    max_stdout: Option<usize>,
) -> Result<bool, GitActionError> {
    let operation = "git_actions.partial_commit.unmerged_paths";
    let out = git
        .run(
            operation,
            repo_root,
            &[
                "-c",
                "diff.relative=false",
                "diff",
                "--cached",
                "--name-only",
                "--diff-filter=U",
                "-z",
            ],
            GitOptions {
                max_stdout,
                ..quick(false)
            },
        )
        .await
        .map_err(super::map_git_error)?;
    complete(operation, repo_root, &out).map_err(super::map_git_error)?;
    Ok(out
        .stdout
        .split('\0')
        .any(|file| !file.is_empty() && !selected.iter().any(|s| s == file)))
}
