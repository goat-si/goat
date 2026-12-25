//! Git ref listing for the `list_refs` frame (lane R-REF): local branches and remote-tracking
//! refs of the repository a folder belongs to, for the new-thread branch picker.
//!
//! Ported to Rust from GOAT v1 @ 916b5ccc1b2 with the git CLI (PART5: never libgit2):
//! - `apps/server/src/vcs/GitVcsDriverCore.ts:3296-3437` `readGitRefsSnapshot` (one
//!   `for-each-ref`, the origin HEAD, `worktree list`, `remote`; recency order) and
//!   `:3515-3619` `listRefs` (non-repository answer, current branch, worktree paths, origin
//!   dedupe, current/default first, kind filter, query, page);
//! - `:734-827` `resolveRepositoryPathsUncached` (common dir, top level, repository root check),
//!   `:726-732` `readCurrentBranch`, `:511-525` `executeWorktreeList`;
//! - `gitBranchListQuery.ts:1-37`, `primaryDefaultBranch.ts:6-33`, `parseUpstreamRemote.ts:19-30`,
//!   `git/remoteRefs.ts:3-44`, `worktreeListParsing.ts:7-49`, `gitNonRepository.ts:18-24`,
//!   `gitStatusParsing.ts:5-10`, `packages/shared/src/git.ts:100-106,330-347`;
//! - `VcsProcess.ts:145-191,260-268`: inherited repository selectors unset, `LANGUAGE=C`, the
//!   server git config.
//!
//! GOAT 2 differences: no snapshot cache (v1 caches per common dir and `refresh` skips it), so
//! every call reads the repository now and `refresh` changes nothing; and because the snapshot and
//! the current branch come from the same call, v1's "current branch missing from a cached
//! snapshot" patch (`:3555-3571`) has nothing to patch.
//!
//! Safety (v1 `refuseOptionLikeRefName.ts`): no text from the client ever reaches git's argv. The
//! folder is the process working directory, the query filters in Rust, and every argument is a
//! fixed flag or a `refs/...` path built here, so nothing can be read as an option.

use goat2_host_kit::fenced_start::{
    NEVER_RAN, fenced_like, find_for_work_blocking, log_refusal, never_ran,
};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::ProcessTree;

use goat2_contracts::{
    ClientFrame, CommandError, CommandValue, GitRefName, HostFrame, ProjectText,
    VCS_LIST_REFS_DEFAULT_LIMIT, VcsListRefsResult, VcsRef, VcsRefKind,
};

use crate::api::{Reason, command_error};

/// v1 timeouts: 5 s for small reads, 30 s for the ref and worktree enumerations.
const SHORT_TIMEOUT: Duration = Duration::from_secs(5);
const LONG_TIMEOUT: Duration = Duration::from_secs(30);
/// v1 `maxOutputBytes` for the enumerations (16 MiB).
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// v1 `REPOSITORY_SELECTORS` (VcsProcess.ts:159-167): a hook's `GIT_DIR` must not pick the repo.
const REPOSITORY_SELECTORS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_QUARANTINE_PATH",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];
/// v1 `SERVER_GIT_CONFIG` (VcsProcess.ts:145-149).
const SERVER_GIT_CONFIG: [&str; 3] = [
    "safe.bareRepository=explicit",
    "maintenance.auto=false",
    "gc.auto=0",
];

/// The fields of a `list_refs` frame (v1 `VcsListRefsInput`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListRefsRequest {
    pub cwd: String,
    pub query: Option<String>,
    pub cursor: Option<u32>,
    pub include_matching_remote_refs: bool,
    pub ref_kind: Option<VcsRefKind>,
    pub limit: Option<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum ListRefsError {
    #[error("cwd must be an absolute path")]
    RelativeCwd,
    #[error("the folder could not be read: {0}")]
    Cwd(std::io::Error),
    #[error("git could not be started: {0}")]
    Spawn(std::io::Error),
    #[error("git {operation} did not finish in {seconds} s")]
    Timeout {
        operation: &'static str,
        seconds: u64,
    },
    #[error("git {operation} wrote more than 16 MiB")]
    TooMuchOutput { operation: &'static str },
    #[error("git {operation} failed (exit {code}): {detail}")]
    Failed {
        operation: &'static str,
        code: String,
        detail: String,
    },
}

#[derive(Debug)]
struct GitOutput {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl GitOutput {
    fn ok(&self) -> bool {
        self.code == Some(0)
    }
    fn failure(&self, operation: &'static str) -> ListRefsError {
        let detail: String = self
            .stderr
            .trim()
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(300)
            .collect();
        ListRefsError::Failed {
            operation,
            code: self
                .code
                .map_or_else(|| "signal".to_owned(), |c| c.to_string()),
            detail,
        }
    }
}

fn read_capped(mut from: impl Read + Send + 'static) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let over = (&mut from)
            .take(MAX_OUTPUT_BYTES as u64 + 1)
            .read_to_end(&mut buf)
            .is_ok()
            && buf.len() > MAX_OUTPUT_BYTES;
        // Drain the rest so git never blocks on a full pipe before it is killed or exits.
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        (buf, over)
    })
}

/// Runs `git <server config> <args>` in `cwd` with v1's process environment.
fn git<S: AsRef<OsStr>>(
    cwd: &Path,
    args: &[S],
    timeout: Duration,
    operation: &'static str,
) -> Result<GitOutput, ListRefsError> {
    let refused = |error: std::io::Error| {
        log_refusal("git", &error);
        ListRefsError::Spawn(error)
    };
    let found = find_for_work_blocking(Path::new("git"), cwd, &[]).map_err(refused)?;
    let mut command = Command::new(&found.path);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    command.no_console_window();
    for config in SERVER_GIT_CONFIG {
        command.arg("-c").arg(config);
    }
    command
        .args(args)
        .current_dir(cwd)
        .env("LANGUAGE", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in REPOSITORY_SELECTORS {
        command.env_remove(name);
    }
    goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, true);
    if let Some(request) = found.fence {
        let fenced = fenced_like(request, &found.path, false, &command);
        let child = fenced
            .spawn_std()
            .and_then(goat2_engine_api::vault_fence::StartingStdChild::confirm_blocking)
            .map_err(refused)?;
        let output = wait_child_in_group(child, &ProcessTree::default(), timeout, operation)?;
        return if never_ran(true, output.code) {
            Err(ListRefsError::Spawn(std::io::Error::other(NEVER_RAN)))
        } else {
            Ok(output)
        };
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    // Spawned under the host's spawn lock (goat2_engine_api::spawn_guard): its stdio pipes are made
    // there, so no guarded spawn on another thread inherits them. The wait runs outside the lock.
    let (child, tree) = ProcessTree::spawn_std(&mut command, |command| {
        goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
    })
    .map_err(ListRefsError::Spawn)?;
    wait_child_in_group(child, &tree, timeout, operation)
}

/// Waits for a child spawned in its own process group (Windows: its own tree), bounded by
/// `timeout`, killing the whole group on timeout or early return. On Windows what git started ends
/// with git after its own exit too: a process holding the output would hold the answer.
fn wait_child_in_group(
    mut child: std::process::Child,
    tree: &ProcessTree,
    timeout: Duration,
    operation: &'static str,
) -> Result<GitOutput, ListRefsError> {
    let mut guard = goat2_engine_api::GroupGuard::new(Some(child.id()));
    let stdout =
        read_capped(child.stdout.take().ok_or_else(|| {
            ListRefsError::Spawn(std::io::Error::other("git stdout was not piped"))
        })?);
    let stderr =
        read_capped(child.stderr.take().ok_or_else(|| {
            ListRefsError::Spawn(std::io::Error::other("git stderr was not piped"))
        })?);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().map_err(ListRefsError::Spawn)? {
            Some(status) => {
                guard.disarm();
                tree.close();
                break status;
            }
            None if Instant::now() >= deadline => {
                guard.kill();
                tree.close();
                let _ = child.kill();
                let _ = child.wait();
                guard.disarm();
                return Err(ListRefsError::Timeout {
                    operation,
                    seconds: timeout.as_secs(),
                });
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let (out, out_over) = stdout.join().unwrap_or_default();
    let (err, _) = stderr.join().unwrap_or_default();
    if out_over {
        return Err(ListRefsError::TooMuchOutput { operation });
    }
    Ok(GitOutput {
        code: status.code(),
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

/// `path.normalize(path.resolve(p))` without touching the disk: drops `.`, folds `..`.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Comparison key for paths (symlinks and `/private` aliases resolved), the path itself when it
/// cannot be resolved.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| normalize(path))
}

/// Git terminates path output with exactly one newline; other whitespace belongs to the path
/// (v1 GitVcsDriverCore.ts:796-801).
fn strip_newline(s: &str) -> &str {
    s.strip_suffix('\n').unwrap_or(s)
}

fn trim_ascii(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_ascii_whitespace())
}

/// v1 `isNonRepositoryGitStderr` (gitNonRepository.ts:18-24).
fn is_non_repository_stderr(stderr: &str) -> bool {
    let normalized = stderr.to_lowercase();
    normalized.contains("not a git repository")
        || normalized.contains("gitfile does not point to a valid repository")
}

/// v1 `branchNameFromHeadRef` (gitStatusParsing.ts:5-10).
fn branch_name_from_head_ref(value: &str) -> Option<String> {
    trim_ascii(value)
        .strip_prefix("refs/heads/")
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// v1 `parseDefaultBranchFromRemoteHeadRef` (primaryDefaultBranch.ts:6-17).
fn default_branch_from_remote_head_ref(value: &str, remote: &str) -> Option<String> {
    trim_ascii(value)
        .strip_prefix(&format!("refs/remotes/{remote}/"))
        .filter(|name| !name.is_empty() && *name != "HEAD")
        .map(str::to_owned)
}

/// v1 `parseRemoteNamesInGitOrder` (remoteRefs.ts:3-12).
fn remote_names_in_git_order(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(trim_ascii)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// v1 `parseRemoteRefWithRemoteNames` (remoteRefs.ts:18-44): `names` longest first.
fn parse_remote_ref<'a>(name: &'a str, names: &'a [String]) -> Option<(&'a str, &'a str)> {
    let name = trim_ascii(name);
    for remote in names {
        if let Some(branch) = name
            .strip_prefix(remote.as_str())
            .and_then(|r| r.strip_prefix('/'))
        {
            return (!branch.is_empty()).then_some((remote.as_str(), branch));
        }
    }
    None
}

/// v1 `fallbackDefaultRemote` (parseUpstreamRemote.ts:19-30): without an origin remote, the first
/// remote in git order supplies the default branch.
fn fallback_default_remote(
    origin_default: Option<&str>,
    in_git_order: &[String],
) -> Option<String> {
    match in_git_order.first() {
        Some(first) if origin_default.is_none() && !in_git_order.iter().any(|n| n == "origin") => {
            Some(first.clone())
        }
        _ => None,
    }
}

/// v1 `parseWorktreeBranchPaths` (worktreeListParsing.ts:20-49) on `-z` fields.
fn worktree_branch_paths(fields: &str, separator: char) -> HashMap<String, String> {
    let mut paths = HashMap::new();
    let (mut path, mut branch, mut prunable) = (None::<String>, None::<String>, false);
    let mut flush =
        |path: &mut Option<String>, branch: &mut Option<String>, prunable: &mut bool| {
            if let (Some(p), Some(b), false) = (path.take(), branch.take(), *prunable) {
                paths.insert(b, p);
            }
            *prunable = false;
        };
    for field in fields.split(separator) {
        let field = field.strip_suffix('\r').unwrap_or(field);
        if field.is_empty() {
            flush(&mut path, &mut branch, &mut prunable);
        } else if let Some(p) = field.strip_prefix("worktree ") {
            path = Some(p.to_owned());
        } else if let Some(b) = field.strip_prefix("branch refs/heads/") {
            branch = Some(b.to_owned());
        } else if field == "prunable" || field.starts_with("prunable ") {
            prunable = true;
        }
    }
    flush(&mut path, &mut branch, &mut prunable);
    paths
}

/// v1 `deriveLocalBranchNameFromRemoteRef` (packages/shared/src/git.ts:100-106).
fn local_name_of_remote_ref(name: &str) -> &str {
    match name.find('/') {
        Some(i) if i > 0 && i < name.len() - 1 => &name[i + 1..],
        _ => name,
    }
}

struct RepositoryPaths {
    /// As resolved (absolute, normalized); passed to git as `--git-dir`.
    git_common_dir: PathBuf,
    /// As git reports it (`--show-toplevel`); `None` in a bare repository.
    worktree_root: Option<String>,
    is_at_repository_root: Option<bool>,
    current_branch: Option<String>,
}

/// v1 `resolveRepositoryPathsUncached`; `None` when the folder is missing or in no repository
/// (v1 `isMissingGitCwdError` + `isNonRepositoryGitStderr`).
fn repository_paths(cwd: &Path) -> Result<Option<RepositoryPaths>, ListRefsError> {
    match std::fs::metadata(cwd) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(None),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(ListRefsError::Cwd(e)),
    }
    let common = git(
        cwd,
        &["rev-parse", "--git-common-dir"],
        SHORT_TIMEOUT,
        "rev-parse --git-common-dir",
    )?;
    if !common.ok() {
        if is_non_repository_stderr(&common.stderr) {
            return Ok(None);
        }
        return Err(common.failure("rev-parse --git-common-dir"));
    }
    // Git reports a relative common dir from the physical cwd, which can differ from a symlink.
    let physical_cwd = real(cwd);
    let reported = Path::new(strip_newline(&common.stdout));
    let git_common_dir = if reported.is_absolute() {
        normalize(reported)
    } else {
        normalize(&physical_cwd.join(reported))
    };
    // `physical_cwd` is canonical, so on Windows it is verbatim (`\\?\C:\...`), and git for Windows
    // exits 128 "not a git repository" on a verbatim `--git-dir` (PC1, 2026-12-07). Every git
    // argument gets the plain form when it names the same folder
    // (docs/design/windows-landmine-audit.md WA-6).
    let git_common_dir = goat2_engine_api::verbatim::plain_path(&git_common_dir).into_owned();
    let top = git(
        cwd,
        &["rev-parse", "--show-toplevel"],
        SHORT_TIMEOUT,
        "rev-parse --show-toplevel",
    )?;
    let top_out = strip_newline(&top.stdout);
    let worktree_root = (top.ok() && !top_out.is_empty()).then(|| {
        let p = Path::new(top_out);
        let p = if p.is_absolute() {
            normalize(p)
        } else {
            normalize(&cwd.join(p))
        };
        p.to_string_lossy().into_owned()
    });
    let is_at_repository_root = worktree_root.as_deref().and_then(|root| {
        let root = std::fs::canonicalize(root).ok()?;
        Some(root == std::fs::canonicalize(cwd).ok()?)
    });
    let head = git(
        cwd,
        &["symbolic-ref", "--quiet", "HEAD"],
        SHORT_TIMEOUT,
        "symbolic-ref HEAD",
    )?;
    let current_branch = head
        .ok()
        .then(|| branch_name_from_head_ref(&head.stdout))
        .flatten();
    Ok(Some(RepositoryPaths {
        git_common_dir,
        worktree_root,
        is_at_repository_root,
        current_branch,
    }))
}

struct Snapshot {
    local: Vec<VcsRef>,
    remote: Vec<VcsRef>,
    has_primary_remote: bool,
    primary_remote: Option<GitRefName>,
}

fn git_ref(name: &str) -> Option<GitRefName> {
    GitRefName::parse(name)
}

/// v1 `readGitRefsSnapshot` (GitVcsDriverCore.ts:3296-3437).
fn read_snapshot(git_common_dir: &Path) -> Result<Snapshot, ListRefsError> {
    let fetch_cwd = if git_common_dir.file_name() == Some(OsStr::new(".git")) {
        git_common_dir.parent().unwrap_or(git_common_dir)
    } else {
        git_common_dir
    };
    let with_dir = |rest: &[&str]| -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["--git-dir".into(), git_common_dir.into()];
        args.extend(rest.iter().map(OsString::from));
        args
    };
    let refs = git(
        fetch_cwd,
        &with_dir(&[
            "for-each-ref",
            "--format=%(refname)%09%(committerdate:unix)%09%(symref)%09%(upstream)",
            "refs/heads",
            "refs/remotes",
        ]),
        LONG_TIMEOUT,
        "for-each-ref",
    )?;
    if !refs.ok() {
        return Err(refs.failure("for-each-ref"));
    }
    let remote_head = |remote: &str| -> Result<Option<String>, ListRefsError> {
        let head_ref = format!("refs/remotes/{remote}/HEAD");
        // Unlike symbolic-ref, this fails when the remote deleted the branch its HEAD points at.
        let out = git(
            fetch_cwd,
            &with_dir(&[
                "rev-parse",
                "--verify",
                "--quiet",
                "--symbolic-full-name",
                &head_ref,
            ]),
            SHORT_TIMEOUT,
            "rev-parse remote HEAD",
        )?;
        Ok(out
            .ok()
            .then(|| default_branch_from_remote_head_ref(&out.stdout, remote))
            .flatten())
    };
    let origin_default = remote_head("origin")?;
    let mut worktrees = git(
        fetch_cwd,
        &with_dir(&["worktree", "list", "--porcelain", "-z"]),
        LONG_TIMEOUT,
        "worktree list",
    )
    .map(|out| (out, '\0'))?;
    if !worktrees.0.ok() {
        // Git before 2.36 has no -z: read the line form (v1 executeWorktreeList).
        worktrees = (
            git(
                fetch_cwd,
                &with_dir(&["worktree", "list", "--porcelain"]),
                LONG_TIMEOUT,
                "worktree list",
            )?,
            '\n',
        );
    }
    let remotes = git(fetch_cwd, &with_dir(&["remote"]), SHORT_TIMEOUT, "remote")?;
    let in_git_order = if remotes.ok() {
        remote_names_in_git_order(&remotes.stdout)
    } else {
        Vec::new()
    };
    if !remotes.ok() && !remotes.stderr.trim().is_empty() {
        tracing::warn!(code = ?remotes.code, "list_refs: git remote failed; listing without remote names");
    }
    let mut longest_first = in_git_order.clone();
    longest_first.sort_by_key(|name| std::cmp::Reverse(name.len()));

    // Without core.worktree, git reports a separate git dir as the main checkout: drop it, and
    // drop folders that are gone.
    let common_real = real(git_common_dir);
    let worktree_map: HashMap<String, String> = if worktrees.0.ok() {
        worktree_branch_paths(&worktrees.0.stdout, worktrees.1)
            .into_iter()
            .filter_map(|(branch, path)| {
                let path = normalize(Path::new(&path));
                let resolved = std::fs::canonicalize(&path).ok()?;
                (resolved != common_real).then(|| (branch, path.to_string_lossy().into_owned()))
            })
            .collect()
    } else {
        HashMap::new()
    };

    let fallback_remote = fallback_default_remote(origin_default.as_deref(), &in_git_order);
    let default_branch = match &fallback_remote {
        Some(remote) => remote_head(remote)?,
        None => origin_default,
    };
    let default_remote = fallback_remote.as_deref().unwrap_or("origin");

    let mut local: Vec<(VcsRef, i64)> = Vec::new();
    let mut remote: Vec<(VcsRef, i64)> = Vec::new();
    for line in refs.stdout.lines() {
        let mut parts = line.split('\t');
        let (Some(full), last_commit, symref, upstream) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if full.is_empty() || symref.is_some_and(|s| !s.is_empty()) {
            continue;
        }
        let last_commit = last_commit.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        if let Some(name) = full.strip_prefix("refs/heads/") {
            let Some(ref_name) = git_ref(name) else {
                continue;
            };
            local.push((
                VcsRef {
                    name: ref_name,
                    is_remote: Some(false),
                    remote_name: None,
                    upstream_ref: upstream.filter(|u| !u.is_empty()).and_then(git_ref),
                    current: false,
                    is_default: default_branch.as_deref() == Some(name),
                    worktree_path: worktree_map
                        .get(name)
                        .and_then(|p| ProjectText::parse(p).ok()),
                },
                last_commit,
            ));
            continue;
        }
        let Some(name) = full.strip_prefix("refs/remotes/") else {
            continue;
        };
        let Some(ref_name) = git_ref(name) else {
            continue;
        };
        let parsed = parse_remote_ref(name, &longest_first);
        remote.push((
            VcsRef {
                name: ref_name,
                is_remote: Some(true),
                remote_name: parsed.and_then(|(r, _)| git_ref(r)),
                upstream_ref: None,
                current: false,
                is_default: default_branch
                    .as_deref()
                    .is_some_and(|d| parsed.is_some_and(|(r, b)| r == default_remote && b == d)),
                worktree_path: None,
            },
            last_commit,
        ));
    }
    let by_recency_then_name = |a: &(VcsRef, i64), b: &(VcsRef, i64)| {
        b.1.cmp(&a.1)
            .then_with(|| locale_compare(a.0.name.as_str(), b.0.name.as_str()))
    };
    local.sort_by(by_recency_then_name);
    remote.sort_by(by_recency_then_name);
    Ok(Snapshot {
        local: local.into_iter().map(|(r, _)| r).collect(),
        remote: remote.into_iter().map(|(r, _)| r).collect(),
        has_primary_remote: !in_git_order.is_empty(),
        primary_remote: in_git_order
            .iter()
            .find(|r| r.as_str() == "origin")
            .or_else(|| in_git_order.first())
            .and_then(|r| git_ref(r)),
    })
}

/// Close to JavaScript `localeCompare` (ICU root collation) for ref names, v1's tie-break
/// (GitVcsDriverCore.ts:3429): first by base characters with punctuation and symbols before digits
/// before letters, accents and case ignored (`é` sorts with `e`, before `z`); then accents; then
/// lower case before upper case.
fn locale_compare(a: &str, b: &str) -> std::cmp::Ordering {
    use unicode_general_category::{GeneralCategory as Gc, get_general_category};
    use unicode_normalization::UnicodeNormalization;
    let is_mark = |c: char| {
        matches!(
            get_general_category(c),
            Gc::NonspacingMark | Gc::SpacingMark | Gc::EnclosingMark
        )
    };
    let primary = |s: &str| -> Vec<(u8, char)> {
        s.nfd()
            .filter(|c| !is_mark(*c))
            .flat_map(char::to_lowercase)
            .map(|c| {
                let class = if c.is_alphabetic() {
                    2
                } else if c.is_numeric() {
                    1
                } else {
                    0
                };
                (class, c)
            })
            .collect()
    };
    let secondary = |s: &str| -> String { s.nfd().flat_map(char::to_lowercase).collect() };
    primary(a)
        .cmp(&primary(b))
        .then_with(|| secondary(a).cmp(&secondary(b)))
        .then_with(|| b.cmp(a))
}

/// v1 `listRefs` (GitVcsDriverCore.ts:3515-3619).
pub fn list_refs(request: &ListRefsRequest) -> Result<VcsListRefsResult, ListRefsError> {
    let cwd = Path::new(&request.cwd);
    if !cwd.is_absolute() {
        return Err(ListRefsError::RelativeCwd);
    }
    let Some(paths) = repository_paths(cwd)? else {
        return Ok(VcsListRefsResult {
            is_at_repository_root: None,
            refs: Vec::new(),
            is_repo: false,
            has_primary_remote: false,
            primary_remote: None,
            next_cursor: None,
            total_count: 0,
        });
    };
    let snapshot = read_snapshot(&paths.git_common_dir)?;
    let current_branch = paths.current_branch.as_deref();
    let root = paths.worktree_root.as_deref();
    let root_real = root.map(|r| real(Path::new(r)));
    let root_text = root.and_then(|r| ProjectText::parse(r).ok());
    let is_current_worktree =
        |path: &ProjectText| root_real.as_ref() == Some(&real(Path::new(path.as_str())));

    let mut refs: Vec<VcsRef> = snapshot
        .local
        .into_iter()
        .map(|mut r| {
            let current = Some(r.name.as_str()) == current_branch;
            if root.is_some() {
                r.worktree_path = if current {
                    root_text.clone()
                } else if r.worktree_path.as_ref().is_some_and(is_current_worktree) {
                    None
                } else {
                    r.worktree_path
                };
            }
            r.current = current;
            r
        })
        .collect();
    let local_names: HashSet<String> = refs.iter().map(|r| r.name.as_str().to_owned()).collect();
    refs.extend(snapshot.remote.into_iter().filter(|r| {
        // v1 dedupeRemoteBranchesWithLocalMatches: origin/x hides behind a local x by default.
        request.include_matching_remote_refs
            || r.remote_name.as_ref().map(GitRefName::as_str) != Some("origin")
            || {
                let local = local_name_of_remote_ref(r.name.as_str());
                local.is_empty() || !local_names.contains(local)
            }
    }));
    // Stable: current first, then default, each group keeping its recency order.
    refs.sort_by_key(|r| {
        if r.current {
            0
        } else if r.is_default {
            1
        } else {
            2
        }
    });
    refs.retain(|r| match request.ref_kind {
        Some(VcsRefKind::Local) => r.is_remote != Some(true),
        Some(VcsRefKind::Remote) => r.is_remote == Some(true),
        Some(VcsRefKind::All) | None => true,
    });
    if let Some(query) = request
        .query
        .as_deref()
        .map(trim_ascii)
        .filter(|q| !q.is_empty())
    {
        let query = query.to_lowercase();
        refs.retain(|r| r.name.as_str().to_lowercase().contains(&query));
    }
    // v1 paginateBranches (gitBranchListQuery.ts:17-37).
    let total = refs.len();
    let cursor = (request.cursor.unwrap_or(0) as usize).min(total);
    let limit = request
        .limit
        .filter(|&l| l > 0)
        .unwrap_or(VCS_LIST_REFS_DEFAULT_LIMIT) as usize;
    let page: Vec<VcsRef> = refs.into_iter().skip(cursor).take(limit).collect();
    let end = cursor + page.len();
    Ok(VcsListRefsResult {
        is_at_repository_root: paths.is_at_repository_root,
        refs: page,
        is_repo: true,
        has_primary_remote: snapshot.has_primary_remote,
        primary_remote: snapshot.primary_remote,
        next_cursor: (end < total).then(|| u32::try_from(end).unwrap_or(u32::MAX)),
        total_count: u32::try_from(total).unwrap_or(u32::MAX),
    })
}

#[cfg(test)]
#[path = "vcs_refs_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use goat2_host_testkit::held_git::HeldGit;

    fn start(held: &HeldGit) -> (std::process::Child, ProcessTree) {
        let mut git = Command::new("git");
        git.args(held.args())
            .current_dir(held.dir())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        ProcessTree::spawn_std(&mut git, |git| git.spawn()).unwrap()
    }
    #[test]
    fn a_timed_out_git_leaves_nothing_running() {
        let held = HeldGit::waiting();
        let (git, tree) = start(&held);
        let pid = held.started();
        let answer = wait_child_in_group(git, &tree, Duration::from_millis(200), "held");
        assert!(matches!(answer, Err(ListRefsError::Timeout { .. })));
        assert!(held.ends(pid), "git's process outlived its limit");
    }

    #[test]
    fn a_process_holding_the_output_does_not_hold_the_answer() {
        let held = HeldGit::leaving(true);
        let (git, tree) = start(&held);
        held.started();
        let began = Instant::now();
        assert!(wait_child_in_group(git, &tree, Duration::from_secs(30), "held").is_ok());
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "the answer waited for it"
        );
    }
}

/// Takes a `list_refs` frame apart; any other frame comes back untouched.
#[allow(clippy::result_large_err)]
pub fn take_frame(
    frame: ClientFrame,
) -> Result<(String, Option<goat2_contracts::MachineRef>, ListRefsRequest), ClientFrame> {
    match frame {
        ClientFrame::ListRefs {
            req_id,
            cwd,
            query,
            cursor,
            include_matching_remote_refs,
            ref_kind,
            limit,
            machine,
            // Every call reads the repository now (no snapshot cache), so refresh changes nothing.
            refresh: _,
            client_request_id: _,
            thread_id: _,
        } => Ok((
            req_id,
            machine,
            ListRefsRequest {
                cwd: cwd.as_str().to_owned(),
                query: query.map(|q| q.as_str().to_owned()),
                cursor,
                include_matching_remote_refs: include_matching_remote_refs == Some(true),
                ref_kind,
                limit,
            },
        )),
        other => Err(other),
    }
}

/// The `command_result` for one `list_refs` frame. The git calls run on a blocking thread, outside
/// the host's command lock; a read is answered afresh every time (no clientRequestId replay).
pub async fn reply(req_id: String, request: ListRefsRequest) -> HostFrame {
    match tokio::task::spawn_blocking(move || list_refs(&request)).await {
        Ok(Ok(list)) => HostFrame::command_ok(
            req_id,
            CommandValue {
                list_refs: Some(Box::new(list)),
                ..Default::default()
            },
        ),
        Ok(Err(error)) => HostFrame::command_err(req_id, error_reply(&error)),
        Err(error) => HostFrame::command_err(
            req_id,
            command_error(Reason::Internal, format!("list_refs stopped: {error}")),
        ),
    }
}

pub fn error_reply(error: &ListRefsError) -> CommandError {
    let reason = match error {
        ListRefsError::RelativeCwd => Reason::InvalidRequest,
        ListRefsError::Spawn(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return command_error(
                Reason::NotAvailable,
                "git is not installed on this machine (or not on the host's PATH)",
            );
        }
        _ => Reason::Internal,
    };
    command_error(reason, error.to_string())
}

#[cfg(all(test, unix))]
mod process_group_tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    #[test]
    fn git_runs_in_its_own_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let host_pgid = unsafe { libc::getpgrp() };
        let out = git(
            dir.path(),
            &["-c", "alias.pgid=!ps -o pgid= -p $$", "pgid"],
            SHORT_TIMEOUT,
            "pgid",
        )
        .expect("git alias pgid runs");
        assert!(out.ok(), "stderr: {}", out.stderr);
        let child_pgid: libc::pid_t = out.stdout.trim().parse().expect("ps prints numeric pgid");
        assert!(child_pgid > 0);
        assert_ne!(child_pgid, host_pgid);
    }

    #[test]
    fn timeout_kills_child_and_grandchild_in_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let ready_file = dir.path().join("ready");
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(r#"sleep 60 & echo $! > "$1"; touch "$2"; wait"#)
            .arg("_")
            .arg(&pid_file)
            .arg(&ready_file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = command.spawn().expect("spawn sh");
        let mut pre_guard = goat2_engine_api::GroupGuard::new(Some(child.id()));

        // Wait bounded for the child and grandchild to start before arming the timeout under test.
        let start_deadline = Instant::now() + Duration::from_secs(10);
        while !ready_file.exists() {
            if Instant::now() >= start_deadline {
                pre_guard.kill();
                let _ = child.kill();
                let _ = child.wait();
                pre_guard.disarm();
                panic!("fake child did not write ready marker within 10s");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let grandchild_pid: libc::pid_t = std::fs::read_to_string(&pid_file)
            .expect("read grandchild pid")
            .trim()
            .parse()
            .expect("numeric grandchild pid");
        assert!(grandchild_pid > 0);

        pre_guard.disarm();
        let err = wait_child_in_group(
            child,
            &ProcessTree::default(),
            Duration::from_millis(50),
            "test-timeout",
        )
        .expect_err("must time out");
        assert!(
            matches!(
                err,
                ListRefsError::Timeout {
                    operation: "test-timeout",
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );

        let reap_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let alive = unsafe { libc::kill(grandchild_pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
            if !alive {
                break;
            }
            assert!(
                Instant::now() < reap_deadline,
                "grandchild {grandchild_pid} still alive after process-group kill"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
