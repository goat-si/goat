//! Isolated, non-interactive background Git upstream fetch for status refresh.
//!
//! Ported from GOAT 1 `apps/server/src/vcs/gitIsolatedStatusFetch.ts:8-180`,
//! `statusRefreshEnvironment.ts:1-7`, `statusRefreshCooldown.ts:1-15`, and
//! `GitVcsDriverCore.ts:637-720` @ `9a305e95e5b`.
//!
//! Downloads remote objects into a private `tmp_objdir-goat-*` quarantine directory inside
//! `<git_common_dir>/objects`, adopts completed packs/loose objects (`.idx` last), and only then
//! updates remote-tracking refs in a second pass whose object directory has a sealed `pack` file.
//! Never writes `FETCH_HEAD`, never runs `git gc --auto`, never prompts interactively, and
//! coalesces concurrent callers per `(canonical_common_dir, remote_name)` with exponential
//! failure backoff.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{Semaphore, watch};

use crate::worktree::default_branch::resolve_primary_remote;
use crate::worktree::git::{Git, GitCommandError, GitOptions};

use super::{
    QUICK_TIMEOUT, list_remotes, non_interactive_env, read_config_value, resolve_common_dir,
};

/// Timeout for one isolated upstream status fetch (v1 `STATUS_UPSTREAM_FETCH_TIMEOUT`).
const STATUS_UPSTREAM_FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// Base exponential cooldown after a failed upstream fetch (v1 `statusRefreshCooldown.ts:3`).
const FAILURE_BASE_COOLDOWN: Duration = Duration::from_secs(30);
/// Maximum exponential cooldown after repeated upstream fetch failures (v1 `statusRefreshCooldown.ts:4`).
const FAILURE_MAX_COOLDOWN: Duration = Duration::from_secs(15 * 60);
/// Maximum concurrent isolated background fetches host-wide.
const MAX_CONCURRENT_STATUS_FETCHES: usize = 4;
/// Maximum distinct `(common_dir, remote)` entries tracked in flight simultaneously.
const MAX_PENDING_STATUS_FETCHES: usize = 64;
/// Maximum distinct `(common_dir, remote)` failure-backoff entries retained in memory.
const MAX_TRACKED_FAILURES: usize = 256;
/// Grace window after `retry_at` before an unretried failure entry is pruned as stale.
/// Preserves exponential backoff escalation for active retries while reclaiming entries
/// for deleted or closed repositories.
const FAILURE_STALE_TTL: Duration = Duration::from_secs(30 * 60);

/// Non-interactive environment for background upstream fetches (v1 `statusRefreshEnvironment.ts:1-7`).
pub fn status_upstream_refresh_env() -> Vec<(String, String)> {
    vec![
        ("GCM_INTERACTIVE".to_owned(), "never".to_owned()),
        ("GIT_ASKPASS".to_owned(), String::new()),
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
        ("SSH_ASKPASS".to_owned(), String::new()),
        ("SSH_ASKPASS_REQUIRE".to_owned(), "never".to_owned()),
    ]
}

/// Computes exponential failure cooldown capped at 15 minutes (v1 `statusRefreshCooldown.ts:6-14`).
pub fn failure_cooldown(consecutive_failures: u32) -> Duration {
    let shift = consecutive_failures.saturating_sub(1).min(10);
    let secs = FAILURE_BASE_COOLDOWN
        .as_secs()
        .saturating_mul(1u64 << shift);
    Duration::from_secs(secs).min(FAILURE_MAX_COOLDOWN)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamRefreshOutcome {
    /// Fetch succeeded and moved at least one remote-tracking ref.
    Updated,
    /// Fetch succeeded with no ref changes.
    UpToDate,
    /// Skipped (not a git repo, no remote, or currently inside failure backoff cooldown).
    Skipped,
    /// Fetch failed (caller still returns local status cleanly).
    Failed,
}

#[derive(Debug, Clone)]
struct FailureState {
    consecutive_failures: u32,
    retry_at: Instant,
}

#[derive(Debug, Default)]
struct CoordinatorState {
    in_flight: HashMap<(PathBuf, String), watch::Receiver<Option<UpstreamRefreshOutcome>>>,
    failures: HashMap<(PathBuf, String), FailureState>,
}

impl CoordinatorState {
    fn is_stale(failure: &FailureState, now: Instant) -> bool {
        now.checked_duration_since(failure.retry_at)
            .is_some_and(|elapsed| elapsed >= FAILURE_STALE_TTL)
    }

    fn prune_stale_failures_at(&mut self, now: Instant) {
        self.failures.retain(|_, f| !Self::is_stale(f, now));
    }

    fn record_failure_at(&mut self, key: (PathBuf, String), now: Instant) {
        let next_count = self
            .failures
            .get(&key)
            .filter(|f| !Self::is_stale(f, now))
            .map_or(1, |f| f.consecutive_failures.saturating_add(1));
        self.prune_stale_failures_at(now);
        let delay = failure_cooldown(next_count);
        self.failures.insert(
            key.clone(),
            FailureState {
                consecutive_failures: next_count,
                retry_at: now + delay,
            },
        );
        if self.failures.len() > MAX_TRACKED_FAILURES {
            self.failures.retain(|k, f| k == &key || now < f.retry_at);
        }
        while self.failures.len() > MAX_TRACKED_FAILURES {
            let Some(evict_key) = self
                .failures
                .iter()
                .filter(|(k, _)| *k != &key)
                .min_by_key(|(_, f)| f.retry_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.failures.remove(&evict_key);
        }
    }
}

/// Coalesces concurrent isolated upstream status fetches per `(canonical_common_dir, remote_name)`
/// and enforces exponential backoff on failures.
#[derive(Debug)]
pub struct UpstreamFetchCoordinator {
    state: Arc<Mutex<CoordinatorState>>,
    permits: Arc<Semaphore>,
}

impl Default for UpstreamFetchCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl UpstreamFetchCoordinator {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(CoordinatorState::default())),
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_STATUS_FETCHES)),
        }
    }

    /// Best-effort isolated upstream refresh for the repository containing `cwd`.
    /// Never fails local status reads: offline/unauthenticated errors record backoff and return
    /// [`UpstreamRefreshOutcome::Failed`].
    pub async fn refresh_for_cwd(&self, git: &Git, cwd: &Path) -> UpstreamRefreshOutcome {
        self.refresh_for_cwd_with_options(git, cwd, false).await
    }

    /// Explicit user-initiated upstream refresh for `cwd`: bypasses any background failure
    /// cooldown so a manual retry succeeds immediately once connectivity returns.
    pub async fn refresh_for_cwd_force(&self, git: &Git, cwd: &Path) -> UpstreamRefreshOutcome {
        self.refresh_for_cwd_with_options(git, cwd, true).await
    }

    async fn refresh_for_cwd_with_options(
        &self,
        git: &Git,
        cwd: &Path,
        bypass_cooldown: bool,
    ) -> UpstreamRefreshOutcome {
        let Some(common_dir) = resolve_common_dir(git, cwd).await.ok().flatten() else {
            return UpstreamRefreshOutcome::Skipped;
        };
        let Some(remote_name) = resolve_status_fetch_remote(git, cwd).await else {
            return UpstreamRefreshOutcome::Skipped;
        };
        self.fetch_remote_with_options(git, common_dir, remote_name, bypass_cooldown)
            .await
    }

    /// Runs (or joins an in-flight) isolated status fetch for `(common_dir, remote_name)`.
    pub async fn fetch_remote(
        &self,
        git: &Git,
        common_dir: PathBuf,
        remote_name: String,
    ) -> UpstreamRefreshOutcome {
        self.fetch_remote_with_options(git, common_dir, remote_name, false)
            .await
    }

    async fn fetch_remote_with_options(
        &self,
        git: &Git,
        common_dir: PathBuf,
        remote_name: String,
        bypass_cooldown: bool,
    ) -> UpstreamRefreshOutcome {
        let canonical = tokio::fs::canonicalize(&common_dir)
            .await
            .unwrap_or(common_dir);
        let key = (canonical.clone(), remote_name.clone());

        let (mut rx, tx_opt) = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let now = Instant::now();
            guard.prune_stale_failures_at(now);
            if let Some(existing) = guard.in_flight.get(&key) {
                (existing.clone(), None)
            } else {
                if !bypass_cooldown
                    && let Some(failure) = guard.failures.get(&key)
                    && now < failure.retry_at
                {
                    return UpstreamRefreshOutcome::Skipped;
                }
                if guard.in_flight.len() >= MAX_PENDING_STATUS_FETCHES {
                    tracing::warn!("Background Git fetch admission limit reached");
                    return UpstreamRefreshOutcome::Skipped;
                }
                let (tx, rx) = watch::channel(None);
                guard.in_flight.insert(key.clone(), rx.clone());
                (rx, Some(tx))
            }
        };

        let Some(tx) = tx_opt else {
            // Another caller is already fetching `(canonical, remote_name)` — wait for its outcome.
            loop {
                if let Some(outcome) = *rx.borrow() {
                    return outcome;
                }
                if rx.changed().await.is_err() {
                    return UpstreamRefreshOutcome::Failed;
                }
            }
        };

        // Run the actual fetch inside a spawned task so a cancelled/disconnected caller does not
        // interrupt a healthy pack adoption or leave waiting joiners hanging.
        let state = Arc::clone(&self.state);
        let permits = Arc::clone(&self.permits);
        let git_owned = git.clone();
        let key_owned = key.clone();
        tokio::spawn(async move {
            let outcome = match permits.acquire_owned().await {
                Ok(_permit) => {
                    match run_isolated_status_fetch(&git_owned, &canonical, &remote_name).await {
                        Ok(true) => UpstreamRefreshOutcome::Updated,
                        Ok(false) => UpstreamRefreshOutcome::UpToDate,
                        Err(err) => {
                            tracing::debug!(
                                remote = %remote_name,
                                reason = ?err.reason,
                                "isolated background git fetch failed"
                            );
                            UpstreamRefreshOutcome::Failed
                        }
                    }
                }
                Err(_) => UpstreamRefreshOutcome::Failed,
            };
            {
                let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
                guard.in_flight.remove(&key_owned);
                match outcome {
                    UpstreamRefreshOutcome::Updated | UpstreamRefreshOutcome::UpToDate => {
                        guard.failures.remove(&key_owned);
                    }
                    UpstreamRefreshOutcome::Failed => {
                        guard.record_failure_at(key_owned, Instant::now());
                    }
                    UpstreamRefreshOutcome::Skipped => {}
                }
            }
            let _ = tx.send(Some(outcome));
        });

        loop {
            if let Some(outcome) = *rx.borrow() {
                return outcome;
            }
            if rx.changed().await.is_err() {
                return UpstreamRefreshOutcome::Failed;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn is_in_cooldown(&self, common_dir: &Path, remote_name: &str) -> bool {
        let canonical =
            std::fs::canonicalize(common_dir).unwrap_or_else(|_| common_dir.to_path_buf());
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .failures
            .get(&(canonical, remote_name.to_owned()))
            .is_some_and(|f| Instant::now() < f.retry_at)
    }
}

/// Resolves which remote to fetch for `cwd`: the current branch's configured upstream remote
/// (`branch.<name>.remote`), falling back to the repository's primary remote (`origin` or first).
async fn resolve_status_fetch_remote(git: &Git, cwd: &Path) -> Option<String> {
    let remotes = list_remotes(git, cwd).await.ok()?;
    if remotes.is_empty() {
        return None;
    }
    let head_out = git
        .run(
            "git_actions.fetch.head_branch",
            cwd,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .ok();
    if let Some(branch) = head_out
        .filter(|out| out.success())
        .map(|out| out.stdout.trim().to_owned())
        .filter(|b| !b.is_empty())
        && let Some(branch_remote) =
            read_config_value(git, cwd, &format!("branch.{branch}.remote")).await
        && remotes.iter().any(|r| r == &branch_remote)
    {
        return Some(branch_remote);
    }
    resolve_primary_remote(&remotes).map(str::to_owned)
}

/// Builds `GIT_OBJECT_DIRECTORY` + `GIT_ALTERNATE_OBJECT_DIRECTORIES` (v1 `gitIsolatedStatusFetch.ts:49-72`).
fn private_object_directory_env(
    private_objects: &Path,
    repository_objects: &Path,
    count_objects_stdout: &str,
) -> Vec<(String, String)> {
    fn c_quote(entry: &str) -> String {
        if entry.starts_with('"') {
            return entry.to_owned();
        }
        let mut out = String::with_capacity(entry.len() + 2);
        out.push('"');
        for ch in entry.chars() {
            if ch == '\\' || ch == '"' {
                out.push('\\');
            }
            out.push(ch);
        }
        out.push('"');
        out
    }

    let mut alternates = Vec::new();
    alternates.push(repository_objects.to_string_lossy().into_owned());
    for line in count_objects_stdout.lines() {
        if let Some(alt) = line.strip_prefix("alternate: ") {
            let trimmed = alt.trim_end_matches('\r');
            if !trimmed.is_empty() {
                alternates.push(trimmed.to_owned());
            }
        }
    }
    let sep = if cfg!(windows) { ";" } else { ":" };
    let joined = alternates
        .iter()
        .map(|entry| c_quote(entry))
        .collect::<Vec<_>>()
        .join(sep);

    vec![
        (
            "GIT_OBJECT_DIRECTORY".to_owned(),
            private_objects.to_string_lossy().into_owned(),
        ),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES".to_owned(), joined),
    ]
}

/// Moves finished loose objects and packs from `private_objects` into `repository_objects`,
/// always moving `.idx` files last so Git never observes a pack index before its `.pack` file
/// (v1 `gitIsolatedStatusFetch.ts:76-93`).
fn adopt_private_objects(private_objects: &Path, repository_objects: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(private_objects)? {
        let entry = entry?;
        let dir_name = entry.file_name();
        let Some(dir_str) = dir_name.to_str() else {
            continue;
        };
        let is_fanout = dir_str.len() == 2 && dir_str.bytes().all(|b| b.is_ascii_hexdigit());
        if dir_str != "pack" && !is_fanout {
            continue;
        }
        let src_dir = entry.path();
        if !src_dir.is_dir() {
            continue;
        }
        let mut names: Vec<String> = Vec::new();
        for file_entry in std::fs::read_dir(&src_dir)? {
            let file_entry = file_entry?;
            let fname = file_entry.file_name();
            let Some(name_str) = fname.to_str() else {
                continue;
            };
            if name_str.starts_with("tmp_") {
                continue;
            }
            names.push(name_str.to_owned());
        }
        if names.is_empty() {
            continue;
        }
        // `.idx` files move last so concurrent git readers never see an index without its pack.
        names.sort_by(|a, b| {
            a.ends_with(".idx")
                .cmp(&b.ends_with(".idx"))
                .then_with(|| a.cmp(b))
        });

        let dst_dir = repository_objects.join(dir_str);
        std::fs::create_dir_all(&dst_dir)?;
        for name in names {
            let target = dst_dir.join(&name);
            if target.exists() {
                continue;
            }
            let src = src_dir.join(&name);
            // Ignore race if another fetch adopted the exact same content-addressed file.
            if let Err(err) = std::fs::rename(&src, &target)
                && !target.exists()
            {
                return Err(err);
            }
        }
    }
    Ok(())
}

/// Executes the two-pass isolated status fetch (v1 `gitIsolatedStatusFetch.ts:95-179`).
/// Returns `Ok(true)` when remote-tracking refs moved, `Ok(false)` when already up to date.
pub async fn run_isolated_status_fetch(
    git: &Git,
    git_common_dir: &Path,
    remote_name: &str,
) -> Result<bool, GitCommandError> {
    // git for Windows cannot open a verbatim (`\\?\C:\...`) path given as `--git-dir` or in
    // `GIT_OBJECT_DIRECTORY`, and the common dir is canonical (verbatim there): hand git the plain
    // form of the same folder (unchanged on every other OS).
    let git_common_dir: &Path = &crate::worktree::verbatim::plain_path(git_common_dir);
    let fetch_cwd = if git_common_dir.file_name().is_some_and(|n| n == ".git") {
        git_common_dir.parent().unwrap_or(git_common_dir)
    } else {
        git_common_dir
    };
    let objects_path = git_common_dir.join("objects");
    let quarantine = tempfile::Builder::new()
        .prefix("tmp_objdir-goat-")
        .tempdir_in(&objects_path)
        .map_err(|e| {
            GitCommandError::new(
                "git_actions.isolated_fetch.quarantine",
                fetch_cwd,
                crate::worktree::git::GitFailureReason::Spawn,
                format!("Background Git fetch could not create its object directory: {e}"),
            )
        })?;
    let private_objects = quarantine.path().to_path_buf();
    let common_dir_str = git_common_dir.to_string_lossy().into_owned();

    let count_out = git
        .run(
            "git_actions.isolated_fetch.alternates",
            fetch_cwd,
            &["--git-dir", &common_dir_str, "count-objects", "-v"],
            GitOptions {
                env: status_upstream_refresh_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await?;

    let build_env = |writable_objects: &Path| {
        let mut env = status_upstream_refresh_env();
        env.extend(private_object_directory_env(
            writable_objects,
            &objects_path,
            &count_out.stdout,
        ));
        env
    };

    // Pass 1: dry-run download into quarantine without moving refs or writing FETCH_HEAD.
    let dry_run = git
        .run(
            "git_actions.isolated_fetch.download",
            fetch_cwd,
            &[
                "--git-dir",
                &common_dir_str,
                "fetch",
                "--dry-run",
                "--no-tags",
                "--no-auto-gc",
                "--no-write-fetch-head",
                "--",
                remote_name,
            ],
            GitOptions {
                env: build_env(&private_objects),
                timeout: Some(STATUS_UPSTREAM_FETCH_TIMEOUT),
                ..Default::default()
            },
        )
        .await?;

    let adopt_src = private_objects.clone();
    let adopt_dst = objects_path.clone();
    tokio::task::spawn_blocking(move || adopt_private_objects(&adopt_src, &adopt_dst))
        .await
        .map_err(|e| {
            GitCommandError::new(
                "git_actions.isolated_fetch.adopt",
                fetch_cwd,
                crate::worktree::git::GitFailureReason::Spawn,
                format!("Background Git fetch adoption panicked: {e}"),
            )
        })?
        .map_err(|e| {
            GitCommandError::new(
                "git_actions.isolated_fetch.adopt",
                fetch_cwd,
                crate::worktree::git::GitFailureReason::Spawn,
                format!("Background Git fetch could not adopt objects: {e}"),
            )
        })?;

    // A dry run prints every ref it would move on stderr and is silent when none would move.
    if dry_run.stderr.trim().is_empty() {
        return Ok(false);
    }

    // Pass 2: seal `pack` as a regular file so git can only move refs to objects already adopted
    // into the main repository; if the remote moved again, git fails cleanly without writing a pack.
    let sealed_objects = private_objects.join("sealed");
    tokio::fs::create_dir_all(&sealed_objects)
        .await
        .map_err(|e| {
            GitCommandError::new(
                "git_actions.isolated_fetch.seal",
                fetch_cwd,
                crate::worktree::git::GitFailureReason::Spawn,
                format!("Background Git fetch could not seal object dir: {e}"),
            )
        })?;
    tokio::fs::write(sealed_objects.join("pack"), b"")
        .await
        .map_err(|e| {
            GitCommandError::new(
                "git_actions.isolated_fetch.seal",
                fetch_cwd,
                crate::worktree::git::GitFailureReason::Spawn,
                format!("Background Git fetch could not create sealed pack marker: {e}"),
            )
        })?;

    git.run(
        "git_actions.isolated_fetch.apply_refs",
        fetch_cwd,
        &[
            "-c",
            "fetch.unpackLimit=1",
            "--git-dir",
            &common_dir_str,
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-auto-gc",
            "--no-write-fetch-head",
            "--",
            remote_name,
        ],
        GitOptions {
            env: build_env(&sealed_objects),
            timeout: Some(STATUS_UPSTREAM_FETCH_TIMEOUT),
            ..Default::default()
        },
    )
    .await?;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::git_actions::read_git_status;
    use crate::forge::git_actions::upstream_tests::{repo, run};

    #[test]
    fn failure_cooldown_doubles_and_caps_at_fifteen_minutes() {
        assert_eq!(failure_cooldown(1), Duration::from_secs(30));
        assert_eq!(failure_cooldown(2), Duration::from_secs(60));
        assert_eq!(failure_cooldown(3), Duration::from_secs(120));
        assert_eq!(failure_cooldown(5), Duration::from_secs(480));
        assert_eq!(failure_cooldown(6), Duration::from_secs(900));
        assert_eq!(failure_cooldown(20), Duration::from_secs(900));
    }

    #[test]
    fn private_object_directory_env_c_quotes_paths_and_preserves_alternates() {
        let env = private_object_directory_env(
            Path::new("/tmp/repo/.git/objects/tmp_objdir-goat-1"),
            Path::new("/tmp/repo:with:colon/.git/objects"),
            "count: 0\nalternate: /shared/objects\nalternate: \"/already/quoted\"\n",
        );
        assert_eq!(env[0].0, "GIT_OBJECT_DIRECTORY");
        assert_eq!(env[0].1, "/tmp/repo/.git/objects/tmp_objdir-goat-1");
        assert_eq!(env[1].0, "GIT_ALTERNATE_OBJECT_DIRECTORIES");
        let sep = if cfg!(windows) { ";" } else { ":" };
        assert_eq!(
            env[1].1,
            format!(
                "\"/tmp/repo:with:colon/.git/objects\"{sep}\"/shared/objects\"{sep}\"/already/quoted\""
            )
        );
    }

    #[tokio::test]
    async fn isolated_fetch_updates_behind_count_without_touching_fetch_head_or_working_tree() {
        let (_dir, bare, work) = repo();
        let git = Git::default();

        // Create a second clone and push a new commit to the bare origin remote.
        let peer_dir = tempfile::TempDir::new().expect("peer dir");
        let peer = peer_dir.path().join("peer");
        let out = std::process::Command::new("git")
            .args([
                "clone",
                "-q",
                bare.to_str().unwrap(),
                peer.to_str().unwrap(),
            ])
            .output()
            .expect("clone peer");
        assert!(out.status.success());
        run(&peer, &["config", "user.name", "Peer"]);
        run(&peer, &["config", "user.email", "peer@example.com"]);
        std::fs::write(peer.join("upstream.txt"), "from upstream\n").unwrap();
        run(&peer, &["add", "."]);
        run(&peer, &["commit", "-q", "-m", "upstream commit"]);
        run(&peer, &["push", "-q", "origin", "main"]);

        // Leave a dirty uncommitted change in `work` and remove any existing FETCH_HEAD.
        std::fs::write(work.join("local_dirty.txt"), "uncommitted\n").unwrap();
        let fetch_head = work.join(".git").join("FETCH_HEAD");
        let _ = std::fs::remove_file(&fetch_head);

        let before = read_git_status(&git, &work).await.expect("status before");
        assert_eq!(before.behind_count, 0);

        let coord = UpstreamFetchCoordinator::new();
        let outcome = coord.refresh_for_cwd(&git, &work).await;
        assert_eq!(outcome, UpstreamRefreshOutcome::Updated);

        let after = read_git_status(&git, &work).await.expect("status after");
        assert_eq!(after.behind_count, 1);
        assert!(
            !fetch_head.exists(),
            "isolated fetch must never write FETCH_HEAD"
        );
        assert_eq!(
            std::fs::read_to_string(work.join("local_dirty.txt")).unwrap(),
            "uncommitted\n"
        );
        // Second immediate fetch sees no ref movement.
        assert_eq!(
            coord.refresh_for_cwd(&git, &work).await,
            UpstreamRefreshOutcome::UpToDate
        );
        // Verify zero leftover tmp_objdir-goat-* quarantine directories.
        let leftovers: Vec<_> = std::fs::read_dir(work.join(".git").join("objects"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("tmp_objdir-goat-")
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "leftover quarantine dirs: {leftovers:?}"
        );
    }

    #[tokio::test]
    async fn isolated_fetch_failure_enters_cooldown_and_skips_repeat_fetches() {
        let (_dir, _bare, work) = repo();
        run(
            &work,
            &["remote", "set-url", "origin", "/nonexistent/goat2/bare.git"],
        );
        let git = Git::default();
        let coord = UpstreamFetchCoordinator::new();
        assert_eq!(
            coord.refresh_for_cwd(&git, &work).await,
            UpstreamRefreshOutcome::Failed
        );
        let common_dir = work.join(".git");
        assert!(coord.is_in_cooldown(&common_dir, "origin"));
        // Repeat during cooldown skips immediately without spawning another failing fetch.
        assert_eq!(
            coord.refresh_for_cwd(&git, &work).await,
            UpstreamRefreshOutcome::Skipped
        );
    }

    #[tokio::test]
    async fn coordinator_prunes_stale_and_bounds_failure_entries() {
        let (_dir, _bare, work) = repo();
        run(
            &work,
            &["remote", "set-url", "origin", "/nonexistent/goat2/bare.git"],
        );
        let git = Git::default();
        let coord = UpstreamFetchCoordinator::new();
        {
            let mut guard = coord.state.lock().unwrap();
            let stale_retry = Instant::now()
                .checked_sub(Duration::from_secs(3600))
                .unwrap_or_else(Instant::now);
            for i in 0..300 {
                guard.failures.insert(
                    (
                        PathBuf::from(format!("/deleted/repo-{i}/.git")),
                        "origin".to_owned(),
                    ),
                    FailureState {
                        consecutive_failures: 1,
                        retry_at: stale_retry,
                    },
                );
            }
        }
        assert_eq!(
            coord.refresh_for_cwd(&git, &work).await,
            UpstreamRefreshOutcome::Failed
        );
        let len = coord.state.lock().unwrap().failures.len();
        assert!(
            len <= 256,
            "stale failure entries should be pruned and bounded, got {len}"
        );
        assert_eq!(
            len, 1,
            "all 300 stale entries should be pruned leaving only the fresh failure"
        );
    }

    #[test]
    fn coordinator_state_preserves_backoff_escalation_and_prunes_stale_entries() {
        let mut state = CoordinatorState::default();
        let key = (PathBuf::from("/repo/a/.git"), "origin".to_owned());
        let t0 = Instant::now();

        state.record_failure_at(key.clone(), t0);
        let first = state.failures.get(&key).unwrap();
        assert_eq!(first.consecutive_failures, 1);
        assert_eq!(first.retry_at, t0 + Duration::from_secs(30));

        // Retrying shortly after retry_at (before FAILURE_STALE_TTL) escalates exponential backoff.
        let t1 = t0 + Duration::from_secs(31);
        state.prune_stale_failures_at(t1);
        assert!(state.failures.contains_key(&key));
        state.record_failure_at(key.clone(), t1);
        let second = state.failures.get(&key).unwrap();
        assert_eq!(second.consecutive_failures, 2);
        assert_eq!(second.retry_at, t1 + Duration::from_secs(60));

        // Once FAILURE_STALE_TTL elapses past retry_at, the stale entry is pruned.
        let t2 = second.retry_at + FAILURE_STALE_TTL;
        state.prune_stale_failures_at(t2);
        assert!(!state.failures.contains_key(&key));

        // A failure after TTL expiration starts fresh at consecutive_failures = 1.
        state.record_failure_at(key.clone(), t2);
        assert_eq!(state.failures.get(&key).unwrap().consecutive_failures, 1);
    }

    #[test]
    fn coordinator_state_enforces_hard_cap_evicting_expired_then_earliest_retry() {
        let mut state = CoordinatorState::default();
        let t0 = Instant::now();

        // Fill up to MAX_TRACKED_FAILURES with staggered active entries plus 2 expired entries.
        let expired_key = (PathBuf::from("/repo/expired/.git"), "origin".to_owned());
        state.failures.insert(
            expired_key.clone(),
            FailureState {
                consecutive_failures: 1,
                retry_at: t0, // expired once now == t0
            },
        );
        let earliest_active = (PathBuf::from("/repo/earliest/.git"), "origin".to_owned());
        state.failures.insert(
            earliest_active.clone(),
            FailureState {
                consecutive_failures: 1,
                retry_at: t0 + Duration::from_secs(10),
            },
        );
        for i in 0..(MAX_TRACKED_FAILURES - 1) {
            state.failures.insert(
                (
                    PathBuf::from(format!("/repo/active-{i}/.git")),
                    "origin".to_owned(),
                ),
                FailureState {
                    consecutive_failures: 1,
                    retry_at: t0 + Duration::from_secs(60 + i as u64),
                },
            );
        }
        assert_eq!(state.failures.len(), MAX_TRACKED_FAILURES + 1);

        // Recording a new failure evicts the expired entry first, keeping active entries intact.
        let fresh_a = (PathBuf::from("/repo/fresh-a/.git"), "origin".to_owned());
        state.record_failure_at(fresh_a.clone(), t0);
        assert_eq!(state.failures.len(), MAX_TRACKED_FAILURES);
        assert!(!state.failures.contains_key(&expired_key));
        assert!(state.failures.contains_key(&fresh_a));

        // With all entries active, recording another failure evicts the earliest retry_at entry.
        let fresh_b = (PathBuf::from("/repo/fresh-b/.git"), "origin".to_owned());
        state.record_failure_at(fresh_b.clone(), t0);
        assert_eq!(state.failures.len(), MAX_TRACKED_FAILURES);
        assert!(
            !state.failures.contains_key(&earliest_active),
            "earliest-expiring active entry should be evicted when full"
        );
        assert!(state.failures.contains_key(&fresh_b));
    }
}
