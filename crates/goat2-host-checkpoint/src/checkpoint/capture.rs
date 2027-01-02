//! Stage the folder in a private index, commit with HEAD first and any branch-adjusted
//! turn start second, then publish the ref. Objects go directly to the repository.
//! Sparse checkouts are unsupported.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::capture_probe::{git_common_and_index, is_clean_worktree_under, resolve_head_and_tree};
use super::git::{Git, GitError, GitOutput, Overflow};
use super::index_files::IndexFiles;
use super::turn_start::{self, TurnStartInput};

const WORKSPACE_FILES_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const CHECKPOINT_RECOVERY_MAX_CANDIDATES: usize = 64;
const CHECKPOINT_RECOVERY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error(transparent)]
    Git(#[from] GitError),
    /// The folder cannot be checkpointed (v1 `VcsUnsupportedOperationError`): status `missing`.
    #[error("{0}")]
    Unsupported(String),
    #[error("checkpoint i/o: {0}")]
    Io(#[from] std::io::Error),
    /// The ref was not created: it exists already (or git refused the update).
    #[error("checkpoint ref {0} was not created: {1}")]
    RefExists(String, String),
}

impl CaptureError {
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Git(e) if e.is_timeout())
    }
}

pub struct CaptureInput<'a> {
    pub cwd: &'a Path,
    /// The ref to publish; `None` writes the commit only (a snapshot of "now" for a diff).
    pub publish_ref: Option<&'a str>,
    pub message_ref: &'a str,
    /// The checkpoint this one follows, so a turn that switched branches starts where it landed.
    pub previous_checkpoint_ref: Option<&'a str>,
    /// GOAT 2: the run whose end this checkpoint marks (a `GOAT-Run-Id` trailer).
    pub run_id: Option<&'a str>,
    /// GOAT 2: the turn this run started from (a `GOAT-Start-Turn` trailer, with `run_id`).
    pub start_turn: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub commit: String,
    pub tree: String,
    pub head: Option<String>,
}

pub(super) fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

/// Support paths beyond MAX_PATH even with `core.longpaths` off.
fn long_paths() -> Vec<String> {
    if cfg!(windows) {
        strings(&["-c", "core.longpaths=true"])
    } else {
        Vec::new()
    }
}

/// Flush objects and refs before publication.
pub fn durable_write() -> Vec<String> {
    let mut v = strings(&[
        "-c",
        "core.fsync=objects,reference",
        "-c",
        "core.fsyncMethod=fsync",
    ]);
    if cfg!(any(target_os = "macos", windows)) {
        v.extend(strings(&["-c", "core.fsyncMethod=batch"]));
    }
    v
}

/// Scratch index writes must never expire the real index's files.
pub(super) fn index_config() -> Vec<String> {
    let mut v = long_paths();
    v.extend(strings(&[
        "-c",
        "core.fsmonitor=false",
        "-c",
        "sparse.expectFilesOutsideOfPatterns=false",
        "-c",
        "core.splitIndex=false",
        "-c",
        "splitIndex.sharedIndexExpire=never",
    ]));
    v
}

pub(super) fn cat(parts: &[&[String]], tail: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = parts.iter().flat_map(|p| p.iter().cloned()).collect();
    v.extend(tail.iter().map(|s| (*s).to_owned()));
    v
}

/// The HEAD commit, `None` on an unborn branch.
pub async fn resolve_head(cwd: &Path) -> Result<Option<String>, GitError> {
    let out = Git::new(cwd, ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .allow_nonzero()
        .run()
        .await?;
    Ok((out.code == 0)
        .then(|| out.line())
        .filter(|s| !s.is_empty()))
}

/// The commit a ref points at, `None` when it does not exist.
pub async fn resolve_commit(cwd: &Path, rev: &str) -> Result<Option<String>, GitError> {
    let out = Git::new(
        cwd,
        [
            "rev-parse".to_owned(),
            "--verify".into(),
            "--quiet".into(),
            format!("{rev}^{{commit}}"),
        ],
    )
    .allow_nonzero()
    .run()
    .await?;
    Ok((out.code == 0)
        .then(|| out.line())
        .filter(|s| !s.is_empty()))
}

/// Probe the folder's own worktree, excluding shadow repositories. `None` means Git failed.
pub async fn work_tree_answer(cwd: &Path) -> Option<bool> {
    match Git::new(cwd, ["rev-parse", "--is-inside-work-tree"])
        .allow_nonzero()
        .real_only()
        .run()
        .await
    {
        Ok(GitOutput {
            code: 0, stdout, ..
        }) => Some(stdout.starts_with(b"true")),
        // "not a git repository" (128) is git's answer; other failures are not.
        Ok(GitOutput {
            code: 128, stderr, ..
        }) if stderr.contains("not a git repository") => Some(false),
        _ => None,
    }
}

pub async fn is_work_tree(cwd: &Path) -> bool {
    matches!(
        Git::new(cwd, ["rev-parse", "--is-inside-work-tree"]).allow_nonzero().run().await,
        Ok(GitOutput { code: 0, ref stdout, .. }) if stdout.starts_with(b"true")
    )
}

/// The last blocking step removes the private index and any leftover lock.
pub(super) struct TempIndex(pub(super) PathBuf);

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }
}

/// Hold the guard across blocking I/O so a timed-out copy cannot recreate a deleted index.
async fn blocking_io<T, F>(keep: &Arc<TempIndex>, step: F) -> std::io::Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> std::io::Result<T> + Send + 'static,
{
    let keep = Arc::clone(keep);
    let task = tokio::task::spawn_blocking(move || {
        let _keep = keep;
        step()
    });
    match task.await {
        Ok(result) => result,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => Err(std::io::Error::other(e)),
    }
}

/// Snapshot the real index, optionally followed by the worktree, without writing the real index.
pub async fn review_snapshots(
    cwd: &Path,
    worktree: bool,
) -> Result<(PathBuf, String, String), CaptureError> {
    let files = IndexFiles::of(cwd);
    let root = PathBuf::from(
        Git::new(
            cwd,
            ["rev-parse", "--path-format=absolute", "--show-toplevel"],
        )
        .run()
        .await?
        .line(),
    );
    let (common, real) = git_common_and_index(&root).await?;
    let temp = common.join(format!("goat-review-index-{}", uuid::Uuid::new_v4()));
    let cleanup = Arc::new(TempIndex(temp.clone()));
    let env: Vec<(OsString, OsString)> = [
        ("GIT_INDEX_FILE", temp.as_os_str()),
        ("GIT_AUTHOR_NAME", "GOAT".as_ref()),
        ("GIT_AUTHOR_EMAIL", "checkpoint@goat.invalid".as_ref()),
        ("GIT_COMMITTER_NAME", "GOAT".as_ref()),
        ("GIT_COMMITTER_EMAIL", "checkpoint@goat.invalid".as_ref()),
    ]
    .into_iter()
    .map(|(k, v)| (OsString::from(k), v.to_os_string()))
    .collect();
    let cfg = index_config();
    let durable = durable_write();
    let head = resolve_head(&root).await?;
    let real_path = real.clone();
    let own = files.clone();
    match blocking_io(&cleanup, move || own.metadata(&real_path)).await {
        Ok(meta) => {
            let ms = meta
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let secs = (ms.saturating_sub(1) / 1000) as u64;
            let (own, from, to) = (files.clone(), real.clone(), temp.clone());
            blocking_io(&cleanup, move || {
                own.copy(&from, &to)?;
                own.set_mtime(&to, secs)
            })
            .await?;
            Git::new(&root, cat(&[&cfg], &["update-index", "--no-split-index"]))
                .envs(&env)
                .run()
                .await?;
            let to = temp.clone();
            blocking_io(&cleanup, move || files.set_mtime(&to, secs)).await?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !worktree {
                let empty = super::empty_commit(&root).await?;
                return Ok((root, head.unwrap_or_else(|| empty.clone()), empty));
            }
            Git::new(&root, cat(&[&cfg], &["read-tree", "--empty"]))
                .envs(&env)
                .run()
                .await?;
        }
        Err(e) => return Err(e.into()),
    }
    let unmerged = Git::new(&root, cat(&[&cfg], &["ls-files", "--unmerged", "-z"]))
        .envs(&env)
        .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Error)
        .run()
        .await?;
    let mut paths: Vec<String> = unmerged
        .nul_records()
        .into_iter()
        .filter_map(|record| record.split_once('\t').map(|(_, p)| p.to_owned()))
        .collect();
    paths.sort();
    paths.dedup();
    if !paths.is_empty() {
        // reset restores HEAD's version where present, and removes conflict-only additions.
        if let Some(head) = &head {
            let mut args = vec!["--literal-pathspecs".to_owned()];
            args.extend(cat(&[&cfg], &["reset", "-q", head, "--"]));
            args.extend(paths);
            Git::new(&root, args).envs(&env).run().await?;
        } else {
            let mut args = vec!["--literal-pathspecs".to_owned()];
            args.extend(cat(&[&cfg], &["update-index", "--force-remove", "--"]));
            args.extend(paths);
            Git::new(&root, args).envs(&env).run().await?;
        }
    }
    async fn commit(
        root: &Path,
        cfg: &[String],
        durable: &[String],
        env: &[(OsString, OsString)],
        parent: Option<&str>,
        message: &str,
    ) -> Result<String, CaptureError> {
        let tree = Git::new(root, cat(&[cfg, durable], &["write-tree"]))
            .envs(env)
            .run()
            .await?
            .line();
        let mut args = cat(&[durable], &["commit-tree", &tree]);
        if let Some(parent) = parent {
            args.extend(["-p".into(), parent.into()]);
        }
        args.extend(["-m".into(), message.into()]);
        Ok(Git::new(root, args).envs(env).run().await?.line())
    }
    let index_commit = commit(
        &root,
        &cfg,
        &durable,
        &env,
        head.as_deref(),
        "goat review index",
    )
    .await?;
    if !worktree {
        let from = match head {
            Some(head) => head,
            None => super::empty_commit(&root).await?,
        };
        return Ok((root, from, index_commit));
    }
    let stage_cfg = strings(&[
        "-c",
        "core.safecrlf=false",
        "-c",
        "core.sparseCheckout=false",
    ]);
    let stage = |exclusions: Vec<String>, ignore_errors: bool| {
        let mut args = cat(&[&cfg, &durable, &stage_cfg], &["add"]);
        if ignore_errors {
            args.push("--ignore-errors".into());
        }
        args.extend(strings(&["-A", "--", "."]));
        args.extend(exclusions);
        Git::new(&root, args).envs(&env).allow_nonzero()
    };
    let staged = stage(Vec::new(), false).run().await?;
    if staged.code != 0 {
        let error = GitError::Exit {
            command: "add".into(),
            code: staged.code,
            detail: staged.stderr.trim().to_owned(),
        };
        let recovery = async {
            let untracked = Git::new(
                &root,
                cat(
                    &[&long_paths()],
                    &[
                        "ls-files",
                        "--others",
                        "--exclude-standard",
                        "-z",
                        "--",
                        ".",
                    ],
                ),
            )
            .envs(&env)
            .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Truncate)
            .run()
            .await?;
            if untracked.truncated {
                return Ok::<bool, GitError>(false);
            }
            let candidates: Vec<_> = untracked
                .nul_records()
                .into_iter()
                .filter(|p| p.ends_with('/'))
                .collect();
            if candidates.len() > CHECKPOINT_RECOVERY_MAX_CANDIDATES {
                return Ok::<bool, GitError>(false);
            }
            let mut exclusions = Vec::new();
            for entry in candidates {
                let nested = root.join(&entry);
                if nested.join(".git").exists()
                    && resolve_head(&nested).await.ok().flatten().is_none()
                {
                    exclusions.push(format!(":(exclude,literal){entry}"));
                }
            }
            let retried = stage(exclusions, true).run().await?;
            Ok(retried.code == 0 || retried.code == 1)
        };
        if !matches!(
            tokio::time::timeout(CHECKPOINT_RECOVERY_TIMEOUT, recovery).await,
            Ok(Ok(true))
        ) {
            return Err(error.into());
        }
    }
    let worktree_commit = commit(
        &root,
        &cfg,
        &durable,
        &env,
        Some(&index_commit),
        "goat review worktree",
    )
    .await?;
    Ok((root, index_commit, worktree_commit))
}

/// Reuse the real index's stat data to avoid rehashing clean files when possible.
pub(super) async fn reuse_index(
    cwd: &Path,
    index_path: &Path,
    temp: &Arc<TempIndex>,
    head: &str,
    index_cfg: &[String],
    env: &[(OsString, OsString)],
    files: &IndexFiles,
) -> bool {
    let attempt = async {
        let index_path = index_path.to_path_buf();
        let meta_path = index_path.clone();
        let own = files.clone();
        let modified = blocking_io(temp, move || own.metadata(&meta_path))
            .await?
            .modified()?;
        let ms = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        // Stay below the source timestamp even if it rounded up, preserving Git's racy check.
        let index_time = (ms.saturating_sub(1) / 1000) as u64;
        if index_time == 0 {
            return Ok::<bool, CaptureError>(false);
        }
        let to = temp.0.clone();
        let own = files.clone();
        blocking_io(temp, move || own.copy(&index_path, &to)).await?;
        // Retain stat data only where the copied index already matches HEAD.
        Git::new(cwd, cat(&[index_cfg], &["read-tree", "--reset", head]))
            .envs(env)
            .run()
            .await?;
        // read-tree can rewrite the index, so restore its racy timestamp afterward.
        let to = temp.0.clone();
        let own = files.clone();
        blocking_io(temp, move || own.set_mtime(&to, index_time)).await?;
        // Rebuild if assume-unchanged or skip-worktree flags would hide edits.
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
        Git::new(
            cwd,
            cat(
                &[index_cfg],
                &["ls-files", "--full-name", "--stage", "-v", "-z"],
            ),
        )
        .envs(env)
        .scan(&mut on_chunk)
        .await?;
        Ok(!flagged)
    };
    attempt.await.unwrap_or(false)
}

/// Stage disk contents privately, recovering from unborn embedded repositories.
pub(super) async fn stage_folder_into_temp_index(
    cwd: &Path,
    head: Option<&str>,
    index_cfg: &[String],
    extra_cfg: &[String],
    stage_cfg: &[String],
    env: &[(OsString, OsString)],
) -> Result<(), CaptureError> {
    // Force-add staged additions even when ignored.
    {
        let mut args: Vec<&str> = vec![
            "diff",
            "--cached",
            "--no-renames",
            "--name-status",
            "--relative",
            "--diff-filter=AD",
            "-z",
        ];
        if let Some(head) = head {
            args.push(head);
        }
        args.extend(["--", "."]);
        let changes = Git::new(cwd, args)
            .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Truncate)
            .run()
            .await;
        if let Ok(changes) = changes
            && !changes.truncated
            && !changes.stdout.is_empty()
        {
            let records = changes.nul_records();
            let has_added = records.chunks_exact(2).any(|record| record[0] == "A");
            if has_added
                && let Ok(deletions) = Git::new(cwd, ["ls-files", "--deleted", "-z"])
                    .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Truncate)
                    .run()
                    .await
                && !deletions.truncated
            {
                // Git's deletion scan retains dangling symlinks, unlike a filesystem stat.
                let deleted: HashSet<String> = deletions.nul_records().into_iter().collect();
                let present: Vec<&str> = records
                    .chunks_exact(2)
                    .filter(|record| record[0] == "A" && !deleted.contains(&record[1]))
                    .map(|record| record[1].as_str())
                    .collect();
                if !present.is_empty() {
                    let added_names: HashSet<String> = present
                        .iter()
                        .map(|path| path.to_ascii_lowercase())
                        .collect();
                    let mut remove: Vec<String> = records
                        .chunks_exact(2)
                        .filter(|record| {
                            record[0] == "D"
                                && added_names.contains(&record[1].to_ascii_lowercase())
                        })
                        .map(|record| record[1].clone())
                        .collect();
                    // With core.ignoreCase, add aliases the destination to the source from HEAD.
                    if !remove.is_empty()
                        && Git::new(cwd, ["config", "--bool", "--get", "core.ignoreCase"])
                            .allow_nonzero()
                            .run()
                            .await?
                            .line()
                            == "true"
                    {
                        // Remove missing siblings first so the index forgets the old directory casing.
                        let missing = Git::new(
                            cwd,
                            cat(&[index_cfg], &["ls-files", "--deleted", "-z", "--", "."]),
                        )
                        .envs(env)
                        .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Truncate)
                        .run()
                        .await?;
                        if !missing.truncated {
                            remove.extend(missing.nul_records());
                            remove.sort_unstable();
                            remove.dedup();
                        }
                        Git::new(
                            cwd,
                            cat(
                                &[index_cfg],
                                &["update-index", "--force-remove", "-z", "--stdin"],
                            ),
                        )
                        .stdin(format!("{}\0", remove.join("\0")))
                        .envs(env)
                        .run()
                        .await?;
                    }
                    let mut args = vec!["--literal-pathspecs".to_owned()];
                    args.extend(cat(
                        &[index_cfg, extra_cfg, stage_cfg],
                        &["add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"],
                    ));
                    Git::new(cwd, args)
                        .stdin(format!("{}\0", present.join("\0")))
                        .envs(env)
                        .run()
                        .await?;
                }
            }
        }
    }

    let stage = |exclusions: Vec<String>, ignore_errors: bool| {
        let mut args = cat(&[index_cfg, extra_cfg, stage_cfg], &["add"]);
        if ignore_errors {
            args.push("--ignore-errors".into());
        }
        args.extend(strings(&["-A", "--", "."]));
        args.extend(exclusions);
        Git::new(cwd, args).envs(env).allow_nonzero()
    };
    let staged = stage(Vec::new(), false).run().await?;
    if staged.code != 0 {
        let error = GitError::Exit {
            command: "add".into(),
            code: staged.code,
            detail: staged.stderr.trim().to_owned(),
        };
        // Probe for unborn nested repositories only on staging failure.
        let recovery = async {
            let untracked = Git::new(
                cwd,
                cat(
                    &[&long_paths()],
                    &[
                        "ls-files",
                        "--others",
                        "--exclude-standard",
                        "-z",
                        "--",
                        ".",
                    ],
                ),
            )
            .envs(env)
            .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Truncate)
            .run()
            .await?;
            if untracked.truncated {
                return Ok::<bool, GitError>(false);
            }
            let candidates: Vec<String> = untracked
                .nul_records()
                .into_iter()
                .filter(|e| e.ends_with('/'))
                .collect();
            if candidates.len() > CHECKPOINT_RECOVERY_MAX_CANDIDATES {
                return Ok(false);
            }
            let mut exclusions = Vec::new();
            for entry in candidates {
                let nested = cwd.join(&entry);
                if nested.join(".git").exists()
                    && resolve_head(&nested).await.ok().flatten().is_none()
                {
                    exclusions.push(format!(":(exclude,literal){entry}"));
                }
            }
            let retried = stage(exclusions, true).run().await?;
            Ok(retried.code == 0 || retried.code == 1)
        };
        match tokio::time::timeout(CHECKPOINT_RECOVERY_TIMEOUT, recovery).await {
            Ok(Ok(true)) => {}
            _ => return Err(error.into()),
        }
    }
    Ok(())
}

/// Compare tracked and non-ignored untracked files to `baseline_commit` in a private index.
pub async fn diff_working_tree_paths(
    cwd: &Path,
    baseline_commit: &str,
) -> Result<(Vec<String>, bool), CaptureError> {
    let files = IndexFiles::of(cwd);
    let sparse = Git::new(cwd, ["config", "--bool", "core.sparseCheckout"])
        .allow_nonzero()
        .run()
        .await?;
    if sparse.line() == "true" {
        return Err(CaptureError::Unsupported(
            "Checkpoint restore safety checks are not available in sparse checkouts yet.".into(),
        ));
    }

    let index_cfg = index_config();
    let stage_cfg = strings(&["-c", "core.safecrlf=false"]);
    let (common, index_path) = git_common_and_index(cwd).await?;
    let temp = common.join(format!("goat-safety-index-{}", uuid::Uuid::new_v4()));
    let cleanup = Arc::new(TempIndex(temp.clone()));
    let env: Vec<(OsString, OsString)> = vec![(
        OsString::from("GIT_INDEX_FILE"),
        temp.as_os_str().to_os_string(),
    )];

    let head = resolve_head(cwd).await?;
    if let Some(head) = &head
        && !reuse_index(cwd, &index_path, &cleanup, head, &index_cfg, &env, &files).await
    {
        let _ = std::fs::remove_file(&temp);
        Git::new(cwd, cat(&[&index_cfg], &["read-tree", head]))
            .envs(&env)
            .run()
            .await?;
    }

    stage_folder_into_temp_index(cwd, head.as_deref(), &index_cfg, &[], &stage_cfg, &env).await?;

    let out = Git::new(
        cwd,
        cat(
            &[&index_cfg],
            &[
                "diff-index",
                "--cached",
                "--no-renames",
                "--name-only",
                "-z",
                baseline_commit,
                "--",
                ".",
            ],
        ),
    )
    .envs(&env)
    .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Truncate)
    .run()
    .await?;

    Ok((out.nul_records(), out.truncated))
}

/// Capture the working folder as a checkpoint commit (non-strict path).
pub async fn capture(input: CaptureInput<'_>) -> Result<Captured, CaptureError> {
    let cwd = input.cwd;
    let files = IndexFiles::of(cwd);
    let index_cfg = index_config();
    let durable = durable_write();
    let stage_cfg = strings(&["-c", "core.safecrlf=false"]);
    // Run independent read-only probes concurrently to avoid sequential process-spawn latency.
    let (common_res, head_res, moves, sparse_res) = tokio::join!(
        git_common_and_index(cwd),
        resolve_head_and_tree(cwd),
        turn_start::read_head_moves(cwd),
        Git::new(cwd, ["config", "--bool", "core.sparseCheckout"])
            .allow_nonzero()
            .run(),
    );
    let sparse = sparse_res?;
    if sparse.line() == "true" {
        return Err(CaptureError::Unsupported(
            "Checkpoints are not taken in sparse checkouts yet.".into(),
        ));
    }
    let (common, index_path) = common_res?;
    let head_pair = head_res?;
    let head = head_pair.as_ref().map(|(commit, _)| commit.clone());
    let moves = if head.is_some() { moves } else { Vec::new() };
    let mark = turn_start::head_mark_for(&moves, head.as_deref());
    let temp = common.join(format!("goat-checkpoint-index-{}", uuid::Uuid::new_v4()));
    let cleanup = Arc::new(TempIndex(temp.clone()));
    let env: Vec<(OsString, OsString)> = [
        ("GIT_INDEX_FILE", temp.as_os_str()),
        ("GIT_AUTHOR_NAME", "GOAT".as_ref()),
        ("GIT_AUTHOR_EMAIL", "checkpoint@goat.invalid".as_ref()),
        ("GIT_COMMITTER_NAME", "GOAT".as_ref()),
        ("GIT_COMMITTER_EMAIL", "checkpoint@goat.invalid".as_ref()),
    ]
    .into_iter()
    .map(|(k, v)| (OsString::from(k), v.to_os_string()))
    .collect();

    // Fast path for Turn-0 / baseline captures on a clean worktree: reuse HEAD^{tree} directly
    // without copying `.git/index` or running read-tree / add -A / write-tree.
    let clean_tree = if input.run_id.is_none()
        && input.previous_checkpoint_ref.is_none()
        && let Some((_, head_tree)) = &head_pair
        && is_clean_worktree_under(cwd, &index_cfg).await
    {
        Some(head_tree.clone())
    } else {
        None
    };

    let tree = if let Some(tree) = clean_tree {
        tree
    } else {
        if let Some(head) = &head
            && !reuse_index(cwd, &index_path, &cleanup, head, &index_cfg, &env, &files).await
        {
            let _ = std::fs::remove_file(&temp);
            Git::new(cwd, cat(&[&index_cfg], &["read-tree", head]))
                .envs(&env)
                .run()
                .await?;
        }
        stage_folder_into_temp_index(cwd, head.as_deref(), &index_cfg, &durable, &stage_cfg, &env)
            .await?;
        Git::new(cwd, cat(&[&index_cfg, &durable], &["write-tree"]))
            .envs(&env)
            .run()
            .await?
            .line()
    };
    if tree.is_empty() {
        return Err(CaptureError::Git(GitError::Exit {
            command: "write-tree".into(),
            code: 0,
            detail: "git write-tree returned an empty tree oid.".into(),
        }));
    }
    let mut message = format!(
        "goat checkpoint ref={}{}",
        input.message_ref,
        turn_start::head_mark_trailer(mark.as_deref())
    );
    if let Some(run_id) = input.run_id {
        message.push_str(if mark.is_some() { "\n" } else { "\n\n" });
        message.push_str(&format!("{RUN_TRAILER}: {run_id}"));
        if let Some(start) = input.start_turn {
            message.push_str(&format!("\n{START_TRAILER}: {start}"));
        }
    }
    let turn_start = turn_start::build_turn_start(TurnStartInput {
        cwd,
        checkpoint_ref: input.message_ref,
        previous_checkpoint_ref: input.previous_checkpoint_ref,
        head_mark: mark.as_deref(),
        head_moves: &moves,
        index_config: &index_cfg,
        durable_write: &durable,
        commit_env: &env,
    })
    .await;
    let mut args = cat(&[&durable], &["commit-tree", tree.as_str()]);
    if let Some(head) = &head {
        args.extend(["-p".to_owned(), head.clone()]);
    }
    if let Some(start) = &turn_start {
        args.extend(["-p".to_owned(), start.clone()]);
    }
    args.extend(["-m".to_owned(), message]);
    let commit = Git::new(cwd, args).envs(&env).run().await?.line();
    if commit.is_empty() {
        return Err(CaptureError::Git(GitError::Exit {
            command: "commit-tree".into(),
            code: 0,
            detail: "git commit-tree returned an empty commit oid.".into(),
        }));
    }
    if let Some(name) = input.publish_ref {
        // Create only, without dereferencing symbolic refs or replacing existing checkpoints.
        let published = Git::new(
            cwd,
            cat(
                &[&durable],
                &["update-ref", "--no-deref", name, commit.as_str(), ""],
            ),
        )
        .allow_nonzero()
        .run()
        .await?;
        if published.code != 0 {
            return Err(CaptureError::RefExists(
                name.to_owned(),
                published.stderr.trim().to_owned(),
            ));
        }
    }
    Ok(Captured { commit, tree, head })
}

/// GOAT 2 trailer naming the run a checkpoint closes (rebuilds the thread's index from refs).
pub const RUN_TRAILER: &str = "GOAT-Run-Id";
/// GOAT 2 trailer naming the turn a run's checkpoint is compared with (its start).
pub const START_TRAILER: &str = "GOAT-Start-Turn";

/// Test probe for the capture's filesystem steps: records which thread ran each step and can hold a
/// step until the test releases it. Steps and gates are matched by path, so parallel tests only see
/// their own folders.
#[cfg(test)]
pub(super) mod io_probe {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, mpsc};
    use std::thread::ThreadId;
    use std::time::Duration;

    #[derive(Debug, Clone)]
    pub struct Hit {
        pub step: &'static str,
        pub path: PathBuf,
        pub thread: ThreadId,
    }

    struct Gate {
        under: PathBuf,
        step: &'static str,
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    static HITS: Mutex<Vec<Hit>> = Mutex::new(Vec::new());
    static GATES: Mutex<Vec<Gate>> = Mutex::new(Vec::new());

    pub fn hit(step: &'static str, path: &Path) {
        HITS.lock().unwrap_or_else(|e| e.into_inner()).push(Hit {
            step,
            path: path.to_path_buf(),
            thread: std::thread::current().id(),
        });
        let gate = {
            let mut gates = GATES.lock().unwrap_or_else(|e| e.into_inner());
            gates
                .iter()
                .position(|g| g.step == step && path.starts_with(&g.under))
                .map(|i| gates.remove(i))
        };
        if let Some(gate) = gate {
            let _ = gate.entered.send(());
            let _ = gate.release.recv_timeout(Duration::from_secs(10));
        }
    }

    /// Every step recorded on a path under `dir`.
    pub fn hits_under(dir: &Path) -> Vec<Hit> {
        HITS.lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|h| h.path.starts_with(dir))
            .cloned()
            .collect()
    }

    /// Holds the next `step` on a path under `dir`: the receiver hears when it is reached, the
    /// sender lets it go on (it also goes on after 10 s).
    pub fn gate(dir: &Path, step: &'static str) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        GATES.lock().unwrap_or_else(|e| e.into_inner()).push(Gate {
            under: dir.to_path_buf(),
            step,
            entered: entered_tx,
            release: release_rx,
        });
        (entered_rx, release_tx)
    }
}

#[cfg(test)]
#[path = "capture_io_tests.rs"]
mod io_tests;

#[cfg(all(test, windows))]
#[path = "capture_windows_tests.rs"]
mod windows_tests;
