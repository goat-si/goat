//! Capturing the working folder as a checkpoint commit (port of GOAT v1
//! `apps/server/src/vcs/GitVcsDriver.ts` `captureTree` @ 916b5ccc1b2, the non-strict checkpoint
//! path, `:862-1490`).
//!
//! The folder is staged into a private index file (never the person's index), written as a tree and
//! committed with HEAD as first parent (so authored paths can see how HEAD moved) and, after a
//! branch switch, the turn start as second parent. The ref is updated last.
//!
//! Kept from v1: the private index seeded from a copy of the real one (stat data, racy timestamp
//! kept), staged-only additions force-added, `add -A -- .` limited to the working folder, the
//! embedded-repository recovery, durable-write config, Windows long paths, the head-mark trailer,
//! the GOAT author. Written differences (docs/PROVENANCE.md): a copied index with any
//! assume-unchanged / skip-worktree entry is dropped for a fresh one (v1 re-indexes just those
//! entries); sparse checkouts are not checkpointed (v1 handles cone mode); objects go straight into
//! the repository (v1 stages them in a private object folder and links them in before the ref);
//! a folder ignored by its own repository is not special-cased (v1 seeds its staged additions).

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::git::{Git, GitError, GitOutput, Overflow};
use super::turn_start::{self, TurnStartInput};

/// v1 `gitStdoutPaths.ts:3`.
const WORKSPACE_FILES_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// v1 `GitVcsDriver.ts:535-536`.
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
    /// The name the commit message records (v1 `goat checkpoint ref=<ref>`).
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

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

/// Windows paths beyond MAX_PATH even with `core.longpaths` off (v1 `:858-861`).
fn long_paths() -> Vec<String> {
    if cfg!(windows) {
        strings(&["-c", "core.longpaths=true"])
    } else {
        Vec::new()
    }
}

/// v1 `durableWrite` (`:844-857`): flush objects and refs before publication.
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

/// v1 `indexConfig` (`:886-898`): scratch index writes must not expire the real index's files.
fn index_config() -> Vec<String> {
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

fn cat(parts: &[&[String]], tail: &[&str]) -> Vec<String> {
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

/// Git's answer to whether `cwd` is inside a work tree of its own (a private checkpoint git folder does not count);
/// `None` when git did not answer (it could not run, timed out, or failed for another reason than the folder).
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

/// True when `cwd` is inside a git work tree.
pub async fn is_work_tree(cwd: &Path) -> bool {
    matches!(
        Git::new(cwd, ["rev-parse", "--is-inside-work-tree"]).allow_nonzero().run().await,
        Ok(GitOutput { code: 0, ref stdout, .. }) if stdout.starts_with(b"true")
    )
}

/// v1 `checkpointGitCommonDir.ts`: where the private index goes.
async fn git_common_dir(cwd: &Path) -> Result<PathBuf, GitError> {
    let out = Git::new(
        cwd,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .run()
    .await?;
    Ok(PathBuf::from(out.line()))
}

/// Removes the private index (and a lock a killed git left) when the capture ends. Held in an
/// `Arc` shared with the blocking steps that write the file (`blocking_io`), so a capture dropped
/// while a copy runs removes the file after that copy ends instead of before it.
struct TempIndex(PathBuf);

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }
}

fn set_mtime(path: &Path, secs: u64) -> std::io::Result<()> {
    #[cfg(test)]
    io_probe::hit("set_mtime", path);
    let at = std::time::UNIX_EPOCH + Duration::from_secs(secs);
    let file = std::fs::File::options().write(true).open(path)?;
    file.set_times(std::fs::FileTimes::new().set_accessed(at).set_modified(at))
}

/// Runs one filesystem step of a capture on the blocking pool: the real index can be tens of MB,
/// too much to copy on an async worker. The closure keeps the capture's temp index guard until the
/// step returns, so when the capture is dropped at this await (a timeout) and the step keeps
/// running, the guard removes the temp index after the step and a late copy cannot leave it behind.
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

fn index_metadata(path: &Path) -> std::io::Result<std::fs::Metadata> {
    #[cfg(test)]
    io_probe::hit("metadata", path);
    std::fs::metadata(path)
}

fn copy_index(from: &Path, to: &Path) -> std::io::Result<u64> {
    #[cfg(test)]
    io_probe::hit("copy", from);
    std::fs::copy(from, to)
}

/// Snapshot the real index, optionally followed by the worktree, without writing the real index.
pub async fn review_snapshots(
    cwd: &Path,
    worktree: bool,
) -> Result<(PathBuf, String, String), CaptureError> {
    let root = PathBuf::from(
        Git::new(
            cwd,
            ["rev-parse", "--path-format=absolute", "--show-toplevel"],
        )
        .run()
        .await?
        .line(),
    );
    let real = PathBuf::from(
        Git::new(
            &root,
            ["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )
        .run()
        .await?
        .line(),
    );
    let temp = git_common_dir(&root)
        .await?
        .join(format!("goat-review-index-{}", uuid::Uuid::new_v4()));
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
    match blocking_io(&cleanup, move || index_metadata(&real_path)).await {
        Ok(meta) => {
            let ms = meta
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let secs = (ms.saturating_sub(1) / 1000) as u64;
            let (from, to) = (real.clone(), temp.clone());
            blocking_io(&cleanup, move || {
                copy_index(&from, &to)?;
                set_mtime(&to, secs)
            })
            .await?;
            Git::new(&root, cat(&[&cfg], &["update-index", "--no-split-index"]))
                .envs(&env)
                .run()
                .await?;
            let to = temp.clone();
            blocking_io(&cleanup, move || set_mtime(&to, secs)).await?;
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

/// Seed the private index from a copy of the real one so unchanged files keep their stat data and
/// `add -A` does not hash them again (v1 `:984-1112`). False when the copy cannot be used.
async fn reuse_index(
    cwd: &Path,
    temp: &Arc<TempIndex>,
    head: &str,
    index_cfg: &[String],
    env: &[(OsString, OsString)],
) -> bool {
    let attempt = async {
        let index_path = PathBuf::from(
            Git::new(
                cwd,
                ["rev-parse", "--path-format=absolute", "--git-path", "index"],
            )
            .run()
            .await?
            .line(),
        );
        let meta_path = index_path.clone();
        let modified = blocking_io(temp, move || index_metadata(&meta_path))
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
        blocking_io(temp, move || copy_index(&index_path, &to)).await?;
        // Retain stat data only where the copied index already matches HEAD.
        Git::new(cwd, cat(&[index_cfg], &["read-tree", "--reset", head]))
            .envs(env)
            .run()
            .await?;
        // read-tree can rewrite the index, so restore its racy timestamp afterward.
        let to = temp.0.clone();
        blocking_io(temp, move || set_mtime(&to, index_time)).await?;
        // Assume-unchanged (lowercase tag) and skip-worktree ('S') entries would hide edits from
        // add -A: v1 re-indexes those entries, GOAT 2 takes a fresh index.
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

/// Stage newly staged additions from the real index (so ignored force-added files are kept) and
/// then `add -A -- .` into a private temporary index, recovering from embedded repositories that
/// have no commits yet.
async fn stage_folder_into_temp_index(
    cwd: &Path,
    head: Option<&str>,
    index_cfg: &[String],
    extra_cfg: &[String],
    stage_cfg: &[String],
    env: &[(OsString, OsString)],
) -> Result<(), CaptureError> {
    // Newly staged paths belong to the snapshot even when ignore rules match them: read the real
    // index, then stage disk content only into the private index.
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
        let deletions = Git::new(cwd, ["ls-files", "--deleted", "-z"])
            .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES, Overflow::Truncate)
            .run()
            .await;
        if let (Ok(changes), Ok(deletions)) = (changes, deletions)
            && !changes.truncated
            && !deletions.truncated
        {
            // Git's deletion scan retains dangling symlinks, unlike a filesystem stat.
            let deleted: HashSet<String> = deletions.nul_records().into_iter().collect();
            let records = changes.nul_records();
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
                        record[0] == "D" && added_names.contains(&record[1].to_ascii_lowercase())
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
                    // Missing siblings can keep the old directory spelling in the private index
                    // until the final add -A. Clear them before Git adds the rename destinations.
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
        // Git cannot stage an embedded repository until it has a commit. Discover these only after
        // staging fails so ordinary checkpoints need no other file scan.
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
            // Refuse excessive recovery work before probing any nested repositories.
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

/// Compare the current working folder (including tracked edits/deletions and untracked
/// non-ignored files, without false-positiving on untracked files already present in
/// `baseline_commit`) against `baseline_commit` using a private temporary index seeded from
/// `.git/index` via `reuse_index` so stat-clean tracked files are not rehashed and the user's
/// real `.git/index` is never modified.
pub async fn diff_working_tree_paths(
    cwd: &Path,
    baseline_commit: &str,
) -> Result<(Vec<String>, bool), CaptureError> {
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
    let common = git_common_dir(cwd).await?;
    let temp = common.join(format!("goat-safety-index-{}", uuid::Uuid::new_v4()));
    let cleanup = Arc::new(TempIndex(temp.clone()));
    let env: Vec<(OsString, OsString)> = vec![(
        OsString::from("GIT_INDEX_FILE"),
        temp.as_os_str().to_os_string(),
    )];

    let head = resolve_head(cwd).await?;
    if let Some(head) = &head
        && !reuse_index(cwd, &cleanup, head, &index_cfg, &env).await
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
    let index_cfg = index_config();
    let durable = durable_write();
    let stage_cfg = strings(&["-c", "core.safecrlf=false"]);
    let common = git_common_dir(cwd).await?;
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

    let head = resolve_head(cwd).await?;
    // Read pinned to the same HEAD, so a switch landing while files are staged is the next one's.
    let moves = match &head {
        Some(_) => turn_start::read_head_moves(cwd).await,
        None => Vec::new(),
    };
    let mark = turn_start::head_mark_for(&moves, head.as_deref());

    let sparse = Git::new(cwd, ["config", "--bool", "core.sparseCheckout"])
        .allow_nonzero()
        .run()
        .await?;
    if sparse.line() == "true" {
        return Err(CaptureError::Unsupported(
            "Checkpoints are not taken in sparse checkouts yet.".into(),
        ));
    }

    if let Some(head) = &head
        && !reuse_index(cwd, &cleanup, head, &index_cfg, &env).await
    {
        let _ = std::fs::remove_file(&temp);
        Git::new(cwd, cat(&[&index_cfg], &["read-tree", head]))
            .envs(&env)
            .run()
            .await?;
    }

    stage_folder_into_temp_index(cwd, head.as_deref(), &index_cfg, &durable, &stage_cfg, &env)
        .await?;

    let tree = Git::new(cwd, cat(&[&index_cfg, &durable], &["write-tree"]))
        .envs(&env)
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
    // HEAD is the first parent so authored paths can see how HEAD moved between checkpoints.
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
        // Create-only (empty old value) and without following a symbolic ref: a checkpoint ref that
        // already exists is never overwritten (lane P3-D review r1).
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
mod io_probe {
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
