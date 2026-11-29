//! Worktree inventory, single removal and cleanup sweep.
//!
//! Ported from v1 `apps/server/src/mcp/WorktreeInventoryService.ts` (`scanRepository` :317-399,
//! `scan` :417-445, `savedBy` :451-484, `hardBlocker` :486-499, `unsavedWork` :505-530,
//! `removeChecked` :634-720, `sweepBlocker` :822-833, `sweep` :836-903, `cleanup` :905-920),
//! `WorktreeSweepRounds.ts`, `git/WorktreeHolderGuard.ts` (path matching) and
//! `worktreeSnapshots/openHandles.ts` with the keep rule of `storageCleanupRemoval.ts:58-69`.
//!
//! Thread facts come from the caller (the card index's `workspace.worktreePath`, PRD §6), so
//! nothing here reads a thread body. Differences from v1, listed in `docs/PROVENANCE.md`: no
//! merged-pull-request check in `savedBy` (GOAT 2 has no PR service before Part 3 P3-G), no
//! cross-server workspace leases (the busy check is re-read just before deletion instead), and
//! `lsof` runs once per removing sweep for all candidates instead of once per worktree.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::{StreamExt, stream};
use serde::Serialize;

use super::directory::is_managed_worktree_location;
use super::git::{Git, GitOptions};
use super::list::parse_worktree_list_z;
use super::remove::{prune_worktrees, remove_worktree};

/// v1 `CLEANUP_SWEEP_BUDGET_MS` (`WorktreeInventoryService.ts:50`).
pub const CLEANUP_SWEEP_BUDGET: Duration = Duration::from_secs(60);
/// v1 `MAX_REMOVING_SWEEPS_PER_SCOPE` (`WorktreeSweepRounds.ts:8`).
const MAX_REMOVING_SWEEPS_PER_SCOPE: usize = 4;
/// v1 `MAX_SWEEP_ROUNDS` (`WorktreeSweepRounds.ts:10`).
const MAX_SWEEP_ROUNDS: usize = 64;
/// v1 scans worktrees of one repository 8 at a time (`WorktreeInventoryService.ts:397`).
const SCAN_CONCURRENCY: usize = 8;

/// A thread whose card names a worktree path. `busy` is v1 `worktreeThreadBusy`
/// (`WorktreeInventoryService.ts:131-148`): an active run, a preparing/queued/starting/running/
/// waiting status, a pending request, background work or a queued turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundThread {
    pub thread_id: String,
    pub title: String,
    pub status: String,
    pub worktree_path: PathBuf,
    pub branch: Option<String>,
    pub archived: bool,
    pub busy: bool,
}

/// What a scan needs from the rest of the host.
#[derive(Debug, Clone, Default)]
pub struct InventoryContext {
    pub threads: Vec<BoundThread>,
    /// Every registered project's folder.
    pub project_roots: Vec<PathBuf>,
    /// [`super::directory::managed_worktrees_directories`].
    pub managed_roots: Vec<PathBuf>,
    /// [`super::directory::scratch_root`]: a removed worktree's scratch folder goes with it.
    pub scratch_root: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryThread {
    pub thread_id: String,
    pub title: String,
    pub status: String,
    pub archived: bool,
    pub busy: bool,
}

/// v1 `WorktreeMcpInventoryEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryEntry {
    pub path: PathBuf,
    pub repository: PathBuf,
    pub branch: Option<String>,
    pub main: bool,
    pub missing: bool,
    pub managed: bool,
    pub threads: Vec<InventoryThread>,
    /// Files with uncommitted changes; `None` when the status could not be read.
    pub dirty_count: Option<u64>,
    /// Commits on no remote-tracking ref; `None` when unknown.
    pub ahead_count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeFacts {
    pub entry: InventoryEntry,
    pub head: Option<String>,
    /// The folder is, or contains, a registered project's folder.
    pub holds_project: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupEntry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub reason: String,
}

/// v1 `WorktreeMcpCleanupResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupResult {
    pub dry_run: bool,
    pub removed: Vec<CleanupEntry>,
    pub kept: Vec<CleanupEntry>,
    /// Worktrees left unchecked because the 60 s budget ran out; call again until 0.
    pub remaining: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InventoryError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    Orchestration(String),
}

fn files(n: u64) -> String {
    if n == 1 {
        "1 file".into()
    } else {
        format!("{n} files")
    }
}

fn commits(n: u64) -> String {
    if n == 1 {
        "1 commit".into()
    } else {
        format!("{n} commits")
    }
}

fn real(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if parent != path => real(parent).join(name),
            _ => path.to_path_buf(),
        },
    }
}

/// v1 `WorktreeHolderGuard` path matching (`WorktreeHolderGuard.ts:53-84`): threads whose recorded
/// path, resolved through symlinks (missing tails kept), is the worktree or inside it. Case is
/// folded except on Linux, as v1.
pub fn threads_within<'a>(threads: &'a [BoundThread], key: &Path) -> Vec<&'a BoundThread> {
    let fold = |p: PathBuf| -> String {
        let s = p.to_string_lossy().into_owned();
        if cfg!(target_os = "linux") {
            s
        } else {
            s.to_lowercase()
        }
    };
    let root = fold(real(key));
    let sep = std::path::MAIN_SEPARATOR;
    let mut memo: HashMap<&Path, String> = HashMap::new();
    threads
        .iter()
        .filter(|t| {
            let c = memo
                .entry(t.worktree_path.as_path())
                .or_insert_with(|| fold(real(&t.worktree_path)))
                .clone();
            c == root || c.starts_with(&format!("{root}{sep}"))
        })
        .collect()
}

/// v1 `countStatusEntries` (`WorktreeInventoryService.ts:178-187`): a rename or copy carries its
/// source as an extra field.
fn count_status_entries(stdout: &str) -> u64 {
    let records: Vec<&str> = stdout.split('\0').filter(|r| !r.is_empty()).collect();
    let mut count = 0;
    let mut i = 0;
    while i < records.len() {
        count += 1;
        let b = records[i].as_bytes();
        if matches!(b.first(), Some(b'R' | b'C')) || matches!(b.get(1), Some(b'R' | b'C')) {
            i += 1;
        }
        i += 1;
    }
    count
}

async fn read(git: &Git, cwd: &Path, args: &[&str]) -> Option<String> {
    git.run(
        "worktree.inventory",
        cwd,
        args,
        GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )
    .await
    .ok()
    // A cut answer is no answer: a truncated status must read as "could not be checked".
    .filter(|o| o.success() && !o.stdout_truncated)
    .map(|o| o.stdout)
}

/// `scanRepository`: every non-bare worktree of the repository at `cwd`; `None` when it is not one.
pub async fn scan_repository(
    git: &Git,
    cwd: &Path,
    ctx: &InventoryContext,
) -> Option<Vec<WorktreeFacts>> {
    if !cwd.exists() {
        return None;
    }
    let listed = read(git, cwd, &["worktree", "list", "--porcelain", "-z"]).await?;
    let records = parse_worktree_list_z(&listed);
    let first = records.first()?.path.clone();
    let repository = cwd.join(&first);
    let managed_roots: Vec<PathBuf> = ctx.managed_roots.iter().map(|r| real(r)).collect();
    let project_roots: Vec<PathBuf> = ctx.project_roots.iter().map(|r| real(r)).collect();
    let facts = stream::iter(records.into_iter().filter(|r| !r.bare).map(|record| {
        let repository = repository.clone();
        let main = record.path == first;
        let managed_roots = &managed_roots;
        let project_roots = &project_roots;
        async move {
            let path = cwd.join(&record.path);
            let key = real(&path);
            let shells = threads_within(&ctx.threads, &key);
            let missing = record.prunable || !path.exists();
            let status = if missing {
                None
            } else {
                read(
                    git,
                    &path,
                    &[
                        "status",
                        "--porcelain=v1",
                        "-z",
                        "--untracked-files=normal",
                        "--ignore-submodules=none",
                    ],
                )
                .await
            };
            let ahead = match &record.head {
                None => None,
                Some(head) => read(
                    git,
                    &repository,
                    &["rev-list", "--count", head, "--not", "--remotes"],
                )
                .await
                .and_then(|s| s.trim().parse::<u64>().ok()),
            };
            WorktreeFacts {
                entry: InventoryEntry {
                    path: path.clone(),
                    repository: repository.clone(),
                    branch: record.branch.clone(),
                    main,
                    missing,
                    managed: managed_roots
                        .iter()
                        .any(|root| is_managed_worktree_location(root, &key)),
                    threads: shells
                        .iter()
                        .map(|t| InventoryThread {
                            thread_id: t.thread_id.clone(),
                            title: t.title.clone(),
                            status: t.status.clone(),
                            archived: t.archived,
                            busy: t.busy,
                        })
                        .collect(),
                    dirty_count: status.as_deref().map(count_status_entries),
                    ahead_count: ahead,
                },
                head: record.head.clone(),
                holds_project: project_roots.iter().any(|root| root.starts_with(&key)),
            }
        }
    }))
    .buffered(SCAN_CONCURRENCY)
    .collect::<Vec<_>>()
    .await;
    Some(facts)
}

/// The main checkout of the repository at `cwd`, canonical.
async fn repository_of(git: &Git, cwd: &Path) -> Option<PathBuf> {
    let listed = read(git, cwd, &["worktree", "list", "--porcelain", "-z"]).await?;
    let first = parse_worktree_list_z(&listed).into_iter().next()?;
    Some(real(&cwd.join(first.path)))
}

/// `scan`: worktrees of `repo`, or of every project repository, each repository once. Only
/// registered projects' repositories count, so these tools never reach a checkout GOAT does
/// not manage.
pub async fn scan(
    git: &Git,
    repositories: &[PathBuf],
    ctx: &InventoryContext,
    repo: Option<&Path>,
) -> Result<Vec<WorktreeFacts>, InventoryError> {
    if let Some(repo) = repo {
        if !repo.is_absolute() {
            return Err(InventoryError::InvalidRequest(
                "repo must be an absolute path.".into(),
            ));
        }
        let Some(repository) = repository_of(git, repo).await else {
            return Err(InventoryError::InvalidRequest(format!(
                "{} is not inside a git repository.",
                repo.display()
            )));
        };
        let mut registered = false;
        for root in repositories {
            if repository_of(git, root).await.as_ref() == Some(&repository) {
                registered = true;
                break;
            }
        }
        if !registered {
            return Err(InventoryError::InvalidRequest(format!(
                "{} is not a repository of a GOAT project. project.list lists them.",
                repo.display()
            )));
        }
        return Ok(scan_repository(git, repo, ctx).await.unwrap_or_default());
    }
    let mut seen = HashSet::new();
    let mut facts = Vec::new();
    for root in repositories {
        let Some(scanned) = scan_repository(git, root, ctx).await else {
            continue;
        };
        let Some(repository) = scanned.first().map(|f| f.entry.repository.clone()) else {
            continue;
        };
        if seen.insert(real(&repository)) {
            facts.extend(scanned);
        }
    }
    Ok(facts)
}

/// `savedBy`: why the worktree's commits survive its removal, or `None` when some exist only
/// here. Counts remote-tracking refs as of the last fetch.
async fn saved_by(git: &Git, facts: &WorktreeFacts) -> Option<String> {
    let entry = &facts.entry;
    if entry.ahead_count == Some(0) {
        return Some("every commit is on a remote".into());
    }
    let head = facts.head.as_deref()?;
    let containing = read(
        git,
        &entry.repository,
        &[
            "for-each-ref",
            "--contains",
            head,
            "--format=%(refname:short)",
            "refs/heads",
        ],
    )
    .await?;
    containing
        .lines()
        .map(str::trim)
        .find(|n| !n.is_empty() && Some(*n) != entry.branch.as_deref())
        .map(|other| format!("its commits are on branch {other}"))
}

/// `hardBlocker`: refusals no flag overrides.
pub fn hard_blocker(facts: &WorktreeFacts) -> Option<String> {
    if facts.entry.main {
        return Some("it is the repository's main checkout".into());
    }
    if facts.holds_project {
        return Some("it is, or contains, a GOAT project's folder".into());
    }
    facts.entry.threads.iter().find(|t| t.busy).map(|t| {
        format!(
            "thread {} ({}) is running or has pending work; interrupt it or wait for it to finish",
            t.thread_id, t.title
        )
    })
}

struct UnsavedWork {
    blocker: Option<String>,
    saved: Option<String>,
}

/// `unsavedWork`: refusals `force` overrides, and what holds the commits.
async fn unsaved_work(git: &Git, facts: &WorktreeFacts) -> UnsavedWork {
    let entry = &facts.entry;
    let saved = saved_by(git, facts).await;
    let dirty = if entry.missing {
        None
    } else {
        match entry.dirty_count {
            None => Some("its status could not be read".to_string()),
            Some(n) if n > 0 => Some(format!("it has {} with uncommitted changes", files(n))),
            _ => None,
        }
    };
    if dirty.is_some() {
        return UnsavedWork {
            blocker: dirty,
            saved,
        };
    }
    if saved.is_some() {
        return UnsavedWork {
            blocker: None,
            saved,
        };
    }
    UnsavedWork {
        blocker: Some(match entry.ahead_count {
            None => "its commits could not be compared with the remotes".into(),
            Some(n) => format!(
                "it has {} on no remote and no branch or merged pull request holds them",
                commits(n)
            ),
        }),
        saved: None,
    }
}

/// `sweepBlocker`.
fn sweep_blocker(facts: &WorktreeFacts) -> Option<String> {
    if let Some(hard) = hard_blocker(facts) {
        return Some(hard);
    }
    if let Some(t) = facts
        .entry
        .threads
        .iter()
        .find(|t| !t.archived && t.status == "idle")
    {
        return Some(format!(
            "thread {} ({}) has not finished a run",
            t.thread_id, t.title
        ));
    }
    // A thread can point at a checkout GOAT never made, such as an imported session's own worktree.
    if !facts.entry.managed {
        return Some("it is outside GOAT's worktrees folder".into());
    }
    None
}

/// Processes with files open under a folder: v1 `findOpenHandles` (`openHandles.ts:42-79`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenHandles {
    /// `false` when lsof could not list everything.
    pub complete: bool,
    pub holders: Vec<(u32, PathBuf)>,
}

impl OpenHandles {
    fn first_under(&self, root: &Path) -> Option<u32> {
        let root = real(root);
        self.holders
            .iter()
            .find(|(_, p)| p.starts_with(&root))
            .map(|(pid, _)| *pid)
    }
}

/// Parses `lsof -n -u <uid> -F pn`.
pub fn parse_lsof(stdout: &str, stderr: &str, exit_code: Option<i32>) -> OpenHandles {
    let complete =
        stderr.is_empty() && (exit_code == Some(0) || (exit_code == Some(1) && stdout.is_empty()));
    let mut holders = Vec::new();
    let mut pid: Option<u32> = None;
    for line in stdout.lines() {
        if let Some(v) = line.strip_prefix('p') {
            pid = v.parse::<u32>().ok().filter(|p| *p > 0);
        } else if let (Some(name), Some(p)) = (line.strip_prefix('n'), pid) {
            let path = PathBuf::from(name);
            if path.is_absolute() {
                holders.push((p, path));
            }
        }
    }
    OpenHandles { complete, holders }
}

/// Runs lsof once for this user (10 s, as v1). Windows: incomplete, no holders.
pub async fn find_open_handles() -> OpenHandles {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let run = tokio::process::Command::new("lsof")
            .args(["-n", "-u", &uid.to_string(), "-F", "pn"])
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(Duration::from_secs(10), run).await {
            Ok(Ok(out)) => parse_lsof(
                &String::from_utf8_lossy(&out.stdout),
                &String::from_utf8_lossy(&out.stderr),
                out.status.code(),
            ),
            _ => OpenHandles::default(),
        }
    }
    #[cfg(not(unix))]
    {
        OpenHandles::default()
    }
}

/// How a removing sweep or removal reads fresh facts and open files.
pub trait CleanupHost: Send + Sync {
    /// Thread facts read now (the busy check is repeated right before deletion).
    fn context(&self) -> InventoryContext;
    /// Defaults to [`find_open_handles`]; tests replace it.
    fn open_handles(&self) -> impl std::future::Future<Output = OpenHandles> + Send {
        find_open_handles()
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RemoveOptions {
    pub force: bool,
    pub delete_branch: bool,
    pub delete_unsaved_branch: bool,
}

/// `removeChecked`: removes one worktree after checking it again on fresh facts. Busy threads,
/// main checkouts and project folders are always refused; unsaved work unless `force`.
pub async fn remove_checked(
    git: &Git,
    host: &impl CleanupHost,
    target: &WorktreeFacts,
    options: RemoveOptions,
    handles: Option<&OpenHandles>,
) -> Result<Vec<String>, InventoryError> {
    let key = real(&target.entry.path);
    let ctx = host.context();
    let scanned = scan_repository(git, &target.entry.repository, &ctx)
        .await
        .unwrap_or_default();
    let Some(facts) = scanned.into_iter().find(|f| real(&f.entry.path) == key) else {
        return Err(InventoryError::InvalidRequest(format!(
            "{} is no longer a worktree of {}.",
            target.entry.path.display(),
            target.entry.repository.display()
        )));
    };
    let refuse = |reason: String| {
        InventoryError::InvalidRequest(format!(
            "Refused to remove {}: {reason}.",
            facts.entry.path.display()
        ))
    };
    if let Some(hard) = hard_blocker(&facts) {
        return Err(refuse(hard));
    }
    let work = unsaved_work(git, &facts).await;
    if let Some(b) = &work.blocker
        && !options.force
    {
        return Err(refuse(format!("{b}. Pass force:true to remove it anyway")));
    }
    let branch = facts.entry.branch.clone();
    if options.delete_branch
        && let Some(b) = &branch
        && work.saved.is_none()
        && !options.delete_unsaved_branch
    {
        return Err(refuse(format!(
            "branch {b} holds commits on no remote, other branch, or merged pull request. Pass deleteUnsavedBranch:true to delete it anyway"
        )));
    }
    if !facts.entry.missing {
        let fresh;
        let handles = match handles {
            Some(h) => h,
            None => {
                fresh = host.open_handles().await;
                &fresh
            }
        };
        if let Some(pid) = handles.first_under(&facts.entry.path) {
            return Err(refuse(format!(
                "a process is using this worktree (pid {pid})"
            )));
        }
    }
    if let Some(busy) = threads_within(&host.context().threads, &key)
        .into_iter()
        .find(|t| t.busy)
    {
        return Err(refuse(format!(
            "thread {} started while this removal was checked",
            busy.thread_id
        )));
    }
    // v1 removes under the workspace lease turn start takes (`WorktreeInventoryService.ts:643`).
    let Some(_lease) = super::lease::try_lease(&facts.entry.path) else {
        return Err(refuse("it is in use".into()));
    };
    let scratch = ctx
        .scratch_root
        .as_deref()
        .map(|root| super::directory::scratch_dir(root, &facts.entry.path));
    remove_worktree(
        git,
        &facts.entry.repository,
        &facts.entry.path,
        options.force,
    )
    .await
    .map_err(|e| {
        InventoryError::Orchestration(format!(
            "git worktree remove failed for {}: {}",
            facts.entry.path.display(),
            e.detail
        ))
    })?;
    let _ = prune_worktrees(git, &facts.entry.repository).await;
    if let Some(scratch) = scratch
        && scratch.exists()
        && let Err(e) = std::fs::remove_dir_all(&scratch)
    {
        tracing::warn!(path = %scratch.display(), error = %e, "could not remove the worktree's scratch folder");
    }
    let mut notes = Vec::new();
    if let Some(b) = &work.blocker {
        notes.push(format!("Forced past: {b}."));
    }
    if options.delete_branch
        && let Some(b) = &branch
        && let Err(e) = git
            .run(
                "worktree.remove",
                &facts.entry.repository,
                &["branch", "-D", "--", b],
                GitOptions::default(),
            )
            .await
    {
        notes.push(format!("Branch {b} was kept: {}", e.detail));
    }
    Ok(notes)
}

/// One repo scope's cleanup round (`WorktreeSweepRounds.ts:12-24`).
#[derive(Default)]
struct SweepRound {
    last_start: HashMap<PathBuf, u64>,
    decided: HashSet<PathBuf>,
    removing_sweeps: usize,
}

/// Rounds by repo scope, least recently used first, capped at 64 idle rounds
/// (`WorktreeSweepRounds.ts:30-47`). Removing sweeps of one scope take turns.
#[derive(Default)]
pub struct SweepRounds {
    rounds: Mutex<(u64, Vec<(String, SweepRound)>)>,
    turns: tokio::sync::Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
}

impl SweepRounds {
    fn with_round<R>(&self, key: &str, f: impl FnOnce(&mut SweepRound, &mut u64) -> R) -> R {
        let mut guard = self.rounds.lock().unwrap();
        let (seq, rounds) = &mut *guard;
        let round = match rounds.iter().position(|(k, _)| k == key) {
            Some(i) => rounds.remove(i).1,
            None => SweepRound::default(),
        };
        rounds.push((key.to_string(), round));
        while rounds.len() > MAX_SWEEP_ROUNDS {
            match rounds
                .iter()
                .position(|(k, r)| k != key && r.removing_sweeps == 0)
            {
                Some(i) => {
                    rounds.remove(i);
                }
                None => break,
            }
        }
        let last = rounds.last_mut().unwrap();
        f(&mut last.1, seq)
    }
}

#[derive(Debug, Clone, Default)]
pub struct CleanupInput {
    pub repo: Option<PathBuf>,
    /// Defaults to true: a preview that deletes nothing.
    pub dry_run: Option<bool>,
}

/// `cleanup`: keeps or removes each worktree with the reason; a preview by default. A removing
/// sweep stops starting new checks after 60 s and reports `remaining`; repeat until it is 0.
pub async fn cleanup(
    git: &Git,
    host: &impl CleanupHost,
    rounds: &SweepRounds,
    repositories: &[PathBuf],
    input: &CleanupInput,
) -> Result<CleanupResult, InventoryError> {
    let dry_run = input.dry_run != Some(false);
    let deadline = Instant::now() + CLEANUP_SWEEP_BUDGET;
    let key = input
        .repo
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if dry_run {
        return sweep(
            git,
            host,
            rounds,
            &key,
            repositories,
            input,
            true,
            deadline,
            false,
        )
        .await;
    }
    let admitted = rounds.with_round(&key, |r, _| {
        if r.removing_sweeps >= MAX_REMOVING_SWEEPS_PER_SCOPE {
            false
        } else {
            r.removing_sweeps += 1;
            true
        }
    });
    if !admitted {
        return Err(InventoryError::Orchestration(
            "Other removing sweeps of these worktrees are running or waiting. Call again when one returns.".into(),
        ));
    }
    let turn = {
        let mut turns = rounds.turns.lock().await;
        turns.entry(key.clone()).or_default().clone()
    };
    // Removing sweeps of a scope share its round, so they take turns; the wait counts against
    // the budget (`WorktreeSweepRounds.ts:57-72`).
    let result = match turn.try_lock() {
        Ok(_g) => {
            sweep(
                git,
                host,
                rounds,
                &key,
                repositories,
                input,
                false,
                deadline,
                false,
            )
            .await
        }
        Err(_) => {
            let _g = turn.lock().await;
            sweep(
                git,
                host,
                rounds,
                &key,
                repositories,
                input,
                false,
                deadline,
                true,
            )
            .await
        }
    };
    rounds.with_round(&key, |r, _| r.removing_sweeps -= 1);
    result
}

#[allow(clippy::too_many_arguments)]
async fn sweep(
    git: &Git,
    host: &impl CleanupHost,
    rounds: &SweepRounds,
    key: &str,
    repositories: &[PathBuf],
    input: &CleanupInput,
    dry_run: bool,
    deadline: Instant,
    waited: bool,
) -> Result<CleanupResult, InventoryError> {
    let ctx = host.context();
    let mut facts = scan(git, repositories, &ctx, input.repo.as_deref()).await?;
    if !dry_run {
        let order: BTreeMap<PathBuf, u64> = rounds.with_round(key, |r, _| {
            r.last_start.iter().map(|(k, v)| (k.clone(), *v)).collect()
        });
        facts.sort_by(|a, b| {
            let oa = order.get(&a.entry.path).copied().unwrap_or(0);
            let ob = order.get(&b.entry.path).copied().unwrap_or(0);
            oa.cmp(&ob).then_with(|| a.entry.path.cmp(&b.entry.path))
        });
    }
    // One lsof for every candidate of a removing sweep (v1 ran it per worktree).
    let handles = if dry_run {
        None
    } else {
        Some(host.open_handles().await)
    };
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    let mut remaining = 0;
    let mut checked = waited;
    for fact in &facts {
        if fact.entry.main {
            continue;
        }
        let path = fact.entry.path.clone();
        if !dry_run && checked && Instant::now() >= deadline {
            if !rounds.with_round(key, |r, _| r.decided.contains(&path)) {
                remaining += 1;
            }
            continue;
        }
        checked = true;
        if !dry_run {
            rounds.with_round(key, |r, seq| {
                *seq += 1;
                r.last_start.insert(path.clone(), *seq);
            });
        }
        let entry = |reason: String| CleanupEntry {
            path: path.clone(),
            branch: fact.entry.branch.clone(),
            reason,
        };
        let decide = |r: &mut SweepRound, _: &mut u64| {
            r.decided.insert(path.clone());
        };
        if let Some(blocker) = sweep_blocker(fact) {
            kept.push(entry(blocker));
            if !dry_run {
                rounds.with_round(key, decide);
            }
            continue;
        }
        let work = unsaved_work(git, fact).await;
        if let Some(b) = work.blocker {
            kept.push(entry(b));
            if !dry_run {
                rounds.with_round(key, decide);
            }
            continue;
        }
        let reason = if fact.entry.missing {
            "its folder is already gone".to_string()
        } else {
            work.saved.unwrap_or_default()
        };
        if dry_run {
            removed.push(entry(reason));
            continue;
        }
        match remove_checked(git, host, fact, RemoveOptions::default(), handles.as_ref()).await {
            Ok(_) => removed.push(entry(reason)),
            Err(e) => kept.push(entry(e.to_string())),
        }
        rounds.with_round(key, decide);
    }
    if !dry_run && remaining == 0 {
        rounds.with_round(key, |r, _| r.decided.clear());
    }
    Ok(CleanupResult {
        dry_run,
        removed,
        kept,
        remaining,
    })
}
