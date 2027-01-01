//! Worktree inventory and the cleanup preview (read-only), without the host: goat2-host-core's
//! `worktree/inventory` adds the scan context from a running host and re-exports this module.
//!
//! Ported from v1 `apps/server/src/mcp/WorktreeInventoryService.ts` at `916b5ccc1b2`
//! (`worktreeThreadBusy` :131-148, `countStatusEntries` :178-187, `scanRepository` :317-399,
//! `scan` :417-445, `savedBy` :451-484, `hardBlocker` :486-499, `unsavedWork` :505-530,
//! `sweepBlocker` :822-833, the dry-run arm of `sweep` :836-903) and the path matching of
//! `git/WorktreeHolderGuard.ts:53-84`. The removing sweep uses these preview rules and the
//! checked rename-to-trash removal in `remove_host`.
//!
//! Thread facts come from the card index (every live card, so a fork sharing its source's
//! checkout counts as a holder: the reference-count rule agreed with P5-K and lane E). Differences
//! from v1 are listed in `docs/PROVENANCE.md`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use futures_util::{StreamExt, stream};
use goat2_contracts::{ThreadCard, ThreadStatus, WorktreePreparation};
use serde::Serialize;

use super::directory::is_managed_worktree_location;
use super::git::{Git, GitOptions, complete};
use super::list::{WorktreeRecord, list_worktrees};

/// v1 scans worktrees of one repository 8 at a time (`WorktreeInventoryService.ts:397`).
pub const SCAN_CONCURRENCY: usize = 8;

/// A live thread whose card names a worktree path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundThread {
    pub thread_id: String,
    pub title: String,
    pub status: String,
    pub worktree_path: PathBuf,
    pub archived: bool,
    /// v1 `worktreeThreadBusy`: it may still use its checkout.
    pub busy: bool,
    /// v1 `status === "idle"` in `sweepBlocker`: no run of it has finished yet.
    pub unfinished: bool,
}

impl BoundThread {
    /// The card's facts. Busy maps v1's statuses: an active run, queued/running/needs-you, a
    /// preparing workspace, an open ask (v1 `pendingRuntimeRequest`) or an open resend (v1 queued
    /// turn start). A failed preparation keeps its message for Retry, so it counts as unfinished.
    pub fn from_card(card: &ThreadCard) -> Option<Self> {
        let workspace = card.workspace.as_ref()?;
        let path = workspace
            .worktree_path
            .clone()
            .unwrap_or_else(|| workspace.root.clone());
        // Fail closed: a state written by a newer build may be work in progress (review P3).
        let preparing = matches!(
            workspace.preparation,
            Some(WorktreePreparation::Preparing | WorktreePreparation::Unknown(_))
        );
        let status = card.status.as_str().to_string();
        let busy = card.active_run_id.is_some()
            || matches!(
                card.status,
                ThreadStatus::Queued
                    | ThreadStatus::Running
                    | ThreadStatus::NeedsYou
                    | ThreadStatus::Unknown(_)
            )
            || preparing
            || card.open_asks > 0
            || card.open_resends.unwrap_or(0) > 0;
        Some(Self {
            thread_id: card.id.as_str().to_string(),
            title: card.title.clone(),
            status,
            worktree_path: PathBuf::from(path),
            archived: card.archived_at.is_some(),
            busy,
            unfinished: card.latest_run_completed_at.is_none(),
        })
    }
}

/// What a scan needs from the rest of the host.
#[derive(Debug, Clone, Default)]
pub struct InventoryContext {
    pub threads: Vec<BoundThread>,
    /// Every live project's folder.
    pub project_roots: Vec<PathBuf>,
    /// [`managed_worktrees_directories`].
    pub managed_roots: Vec<PathBuf>,
    /// `<data_dir>/repos` when available, used to grant explicit `GIT_DIR` ONLY to verified
    /// managed bare repositories during inventory/cleanup scans (P1-4).
    pub managed_repos_root: Option<PathBuf>,
    pub managed_records: Vec<super::managed_record::ManagedRecord>,
}

impl InventoryContext {
    /// A folder an automatic cleanup would read although it must not or cannot now: one on an external volume that macOS
    /// has not allowed or that does not answer. The whole cleanup then waits. Leaving out only that folder would make its
    /// worktrees look unused. Nothing on the volume is touched to find out.
    pub fn waits_for_volume(&self, data_dir: &Path) -> Option<PathBuf> {
        let worktrees = data_dir.join("worktrees");
        let records = self
            .managed_records
            .iter()
            .flat_map(|record| [&record.worktree_path, &record.main_checkout]);
        std::iter::once(&worktrees)
            .chain(self.project_roots.iter())
            .chain(self.threads.iter().map(|thread| &thread.worktree_path))
            .chain(records)
            .find(|folder| {
                goat2_engine_api::external_volume::volume_of(folder).is_some()
                    && (!goat2_engine_api::external_volume::background_may_read(folder)
                        || super::fs_gate::is_not_responding(folder))
            })
            .cloned()
    }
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

/// v1 `WorktreeMcpInventoryEntry` (goat2-contracts `WorktreeMcpInventoryEntry`).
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeFacts {
    pub entry: InventoryEntry,
    pub head: Option<String>,
    /// The folder is, or contains, a registered project's folder.
    pub holds_project: bool,
    /// Some live thread has not finished a run here.
    pub unfinished: Option<(String, String)>,
}

/// v1 `WorktreeMcpCleanupEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupEntry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub reason: String,
}

/// v1 `WorktreeMcpCleanupResult` for a preview: `removed` lists what a removing sweep would
/// remove now, `kept` what it would keep and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupPreview {
    pub removed: Vec<CleanupEntry>,
    pub kept: Vec<CleanupEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InventoryError {
    /// v1 `invalid_request`.
    #[error("{0}")]
    InvalidRequest(String),
    /// The projects service is not available on this host.
    #[error("{0}")]
    Unavailable(String),
}

pub fn files(n: u64) -> String {
    if n == 1 {
        "1 file".into()
    } else {
        format!("{n} files")
    }
}

pub fn commits(n: u64) -> String {
    if n == 1 {
        "1 commit".into()
    } else {
        format!("{n} commits")
    }
}

pub fn real(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if parent != path => real(parent).join(name),
            _ => path.to_path_buf(),
        },
    }
}

pub fn fold(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    if cfg!(target_os = "linux") {
        s
    } else {
        s.to_lowercase()
    }
}

/// Whether any registered project root equals or sits inside `key`.
pub fn contains_project(project_roots: &[PathBuf], key: &Path) -> bool {
    let key_folded = fold(&real(key));
    let prefix = format!("{key_folded}{}", std::path::MAIN_SEPARATOR);
    project_roots.iter().any(|root| {
        let r = fold(&real(root));
        r == key_folded || r.starts_with(&prefix)
    })
}

/// v1 `WorktreeHolderGuard` path matching: threads whose recorded path, resolved through
/// symlinks (missing tails kept), is the worktree or inside it. Case is folded except on Linux.
/// Reads the disk now, for one check right before something changes; a pass over many worktrees
/// uses [ThreadPaths].
pub fn threads_within<'a>(threads: &'a [BoundThread], key: &Path) -> Vec<&'a BoundThread> {
    ThreadPaths::read(distinct_paths(threads)).within(threads, key)
}

fn distinct_paths(threads: &[BoundThread]) -> HashSet<PathBuf> {
    threads.iter().map(|t| t.worktree_path.clone()).collect()
}

/// Where the threads' folders really are, read once for a pass over many worktrees: thousands of
/// threads resolved again for every worktree kept a core busy for minutes. A removal checks its
/// one worktree again with a fresh context and [threads_within].
pub struct ThreadPaths(HashMap<PathBuf, String>);

impl ThreadPaths {
    /// Reads the folders off the async workers.
    pub async fn resolve(threads: &[BoundThread]) -> Self {
        let paths = distinct_paths(threads);
        tokio::task::spawn_blocking(move || Self::read(paths))
            .await
            .unwrap_or_else(|_| Self(HashMap::new()))
    }

    fn read(paths: HashSet<PathBuf>) -> Self {
        Self(
            paths
                .into_iter()
                .map(|path| {
                    let real = resolved(&path);
                    (path, real)
                })
                .collect(),
        )
    }

    /// [threads_within], from what was read. A folder that was not read is resolved now, so a
    /// holder is never missed.
    pub fn within<'a>(&self, threads: &'a [BoundThread], key: &Path) -> Vec<&'a BoundThread> {
        let root = fold(&real(key));
        let inside = format!("{root}{}", std::path::MAIN_SEPARATOR);
        let holds = |path: &str| path == root || path.starts_with(&inside);
        threads
            .iter()
            .filter(|t| match self.0.get(&t.worktree_path) {
                Some(path) => holds(path),
                None => holds(&resolved(&t.worktree_path)),
            })
            .collect()
    }
}

/// Tests: how often each thread's worktree path was resolved on disk.
#[cfg(any(test, feature = "test-support"))]
pub static THREAD_PATH_READS: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, usize>>> =
    std::sync::LazyLock::new(Default::default);

fn resolved(worktree_path: &Path) -> String {
    #[cfg(any(test, feature = "test-support"))]
    {
        *THREAD_PATH_READS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(worktree_path.to_path_buf())
            .or_default() += 1;
    }
    fold(&real(worktree_path))
}

/// v1 `countStatusEntries`: a rename or copy carries its source as an extra field.
pub fn count_status_entries(stdout: &str) -> u64 {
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

/// A complete, successful answer, or `None`: a cut or failed answer reads as "could not be
/// checked", never as an empty one.
pub async fn read(git: &Git, cwd: &Path, args: &[&str]) -> Option<String> {
    let out = git
        .run(
            "worktree.inventory",
            cwd,
            args,
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if !out.success() {
        return None;
    }
    complete("worktree.inventory", cwd, &out).ok()?;
    Some(out.stdout)
}

/// Tests: `git status` probes per repository (main checkout path), to measure what a sweep reads
/// (GOAT 1 #3757 / PR #4032).
#[cfg(any(test, feature = "test-support"))]
pub static STATUS_PROBES: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, usize>>> =
    std::sync::LazyLock::new(Default::default);

#[cfg(any(test, feature = "test-support"))]
pub fn count_status_probe(repository: &Path) {
    *STATUS_PROBES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(real(repository))
        .or_default() += 1;
}

/// One record of `git worktree list` as facts. `probe` reads its status and its commits on no
/// remote (the git calls that cost); without it both stay unread, which every check that needs
/// them reads as "could not be read" (GOAT 1 #3757 / PR #4032: probe only what a sweep reaches).
#[allow(clippy::too_many_arguments)] // reason: one record of one scan, with the scan context it is read in
pub async fn facts_of(
    git: &Git,
    ctx: &InventoryContext,
    paths: &ThreadPaths,
    cwd: &Path,
    repository: &Path,
    main: bool,
    record: &WorktreeRecord,
    managed_roots: &[PathBuf],
    project_roots: &[PathBuf],
    probe: bool,
) -> WorktreeFacts {
    let path = cwd.join(&record.path);
    let key = real(&path);
    let holders = paths.within(&ctx.threads, &key);
    // Only a folder known to be absent is missing. One that cannot be checked (a parent
    // without permission; git then also lists it as prunable) keeps its status unread,
    // so it is kept (review P3). v1 also counted every prunable record as missing.
    let missing = matches!(path.try_exists(), Ok(false));
    let status = if missing || !probe {
        None
    } else {
        #[cfg(any(test, feature = "test-support"))]
        count_status_probe(repository);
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
        Some(head) if probe => read(git, repository, &["rev-list", "--count", head, "--not", "--remotes"])
            .await
            .and_then(|s| s.trim().parse::<u64>().ok()),
        _ => None,
    };
    let checkout_id = super::checkout_id::catalog_checkout_id(&path, main, missing).await;
    let key_folded = fold(&key);
    WorktreeFacts {
        entry: InventoryEntry {
            path: path.clone(),
            repository: repository.to_path_buf(),
            branch: record.branch.clone(),
            main,
            missing,
            managed: !ctx.managed_records.iter().any(|r| {
                super::managed_record::matches_path(r, &path) && !super::managed_record::owns(r, &path)
            }) && (ctx.managed_records.iter().any(|r| super::managed_record::owns(r, &path))
                || managed_roots.iter().any(|root| is_managed_worktree_location(root, &key))),
            threads: holders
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
            checkout_id,
        },
        head: record.head.clone(),
        holds_project: project_roots.iter().any(|root| {
            let r = fold(root);
            r == key_folded || r.starts_with(&format!("{key_folded}{}", std::path::MAIN_SEPARATOR))
        }),
        unfinished: holders
            .iter()
            .find(|t| !t.archived && t.unfinished)
            .map(|t| (t.thread_id.clone(), t.title.clone())),
    }
}

/// `scanRepository`: every non-bare worktree of the repository at `cwd`; `None` when it is
/// not one.
pub async fn scan_repository(
    git: &Git,
    cwd: &Path,
    ctx: &InventoryContext,
) -> Option<Vec<WorktreeFacts>> {
    let paths = ThreadPaths::resolve(&ctx.threads).await;
    scan_repository_with(git, cwd, ctx, &paths, true).await
}

pub async fn scan_repository_with(
    git: &Git,
    cwd: &Path,
    ctx: &InventoryContext,
    paths: &ThreadPaths,
    probe: bool,
) -> Option<Vec<WorktreeFacts>> {
    if !cwd.exists() {
        return None;
    }
    let repo_git = super::managed_repo::git_for_verified_repos_root(
        git,
        ctx.managed_repos_root.as_deref(),
        cwd,
    );
    let records = list_worktrees(&repo_git, "worktree.inventory", cwd)
        .await
        .ok()?;
    let first = records.first()?.path.clone();
    let repository = cwd.join(&first);
    let managed_roots: Vec<PathBuf> = ctx.managed_roots.iter().map(|r| real(r)).collect();
    let project_roots: Vec<PathBuf> = ctx.project_roots.iter().map(|r| real(r)).collect();
    let facts = stream::iter(records.into_iter().filter(|r| !r.bare).map(|record| {
        let repository = repository.clone();
        let main = record.path == first;
        let managed_roots = &managed_roots;
        let project_roots = &project_roots;
        let repo_git = &repo_git;
        async move {
            facts_of(
                repo_git,
                ctx,
                paths,
                cwd,
                &repository,
                main,
                &record,
                managed_roots,
                project_roots,
                probe,
            )
            .await
        }
    }))
    .buffered(SCAN_CONCURRENCY)
    .collect::<Vec<_>>()
    .await;
    Some(facts)
}

/// The main checkout of the repository at `cwd`, canonical.
pub async fn repository_of(git: &Git, cwd: &Path) -> Option<PathBuf> {
    let first = list_worktrees(git, "worktree.inventory", cwd)
        .await
        .ok()?
        .into_iter()
        .next()?;
    Some(real(&cwd.join(first.path)))
}

/// `repo` is inside the repository of a registered GOAT project, or why not.
pub async fn registered(
    git: &Git,
    ctx: &InventoryContext,
    repo: &Path,
) -> Result<(), InventoryError> {
    if !repo.is_absolute() {
        return Err(InventoryError::InvalidRequest(
            "repo must be an absolute path.".into(),
        ));
    }
    if ctx.managed_records.iter().any(|r| {
        super::managed_record::matches_path(r, repo) && !super::managed_record::owns(r, repo)
    }) {
        return Err(InventoryError::InvalidRequest(
            "managed worktree identity changed".into(),
        ));
    }
    let repo_git = super::managed_repo::git_for_verified_repos_root(
        git,
        ctx.managed_repos_root.as_deref(),
        repo,
    );
    let Some(repository) = repository_of(&repo_git, repo).await else {
        return Err(InventoryError::InvalidRequest(format!(
            "{} is not inside a git repository.",
            repo.display()
        )));
    };
    for root in &ctx.project_roots {
        if repository_of(git, root).await.as_ref() == Some(&repository) {
            return Ok(());
        }
    }
    let repo_is_verified_managed_bare = ctx.managed_repos_root.as_deref().is_some_and(|root| {
        super::managed_repo::is_verified_managed_bare_repo_under_repos_root(root, repo)
    });
    for record in &ctx.managed_records {
        let main_git = super::managed_repo::git_for_verified_repos_root(
            git,
            ctx.managed_repos_root.as_deref(),
            &record.main_checkout,
        );
        if (super::managed_record::owns(record, repo)
            || (repo_is_verified_managed_bare && real(&record.main_checkout) == real(repo)))
            && repository_of(&main_git, &record.main_checkout)
                .await
                .as_ref()
                == Some(&repository)
        {
            return Ok(());
        }
    }
    Err(InventoryError::InvalidRequest(format!(
        "{} is not a repository of a GOAT project. project.list lists them.",
        repo.display()
    )))
}

/// `scan`: worktrees of `repo`, or of every project repository, each repository once. Only
/// registered projects' repositories count, so these tools never reach a checkout GOAT does
/// not know.
pub async fn scan(
    git: &Git,
    ctx: &InventoryContext,
    repo: Option<&Path>,
) -> Result<Vec<WorktreeFacts>, InventoryError> {
    scan_with(git, ctx, repo, true).await
}

/// `scan` that probes the worktrees only when `probe` (see [facts_of]).
pub async fn scan_with(
    git: &Git,
    ctx: &InventoryContext,
    repo: Option<&Path>,
    probe: bool,
) -> Result<Vec<WorktreeFacts>, InventoryError> {
    let paths = ThreadPaths::resolve(&ctx.threads).await;
    if let Some(repo) = repo {
        registered(git, ctx, repo).await?;
        let repo_git = super::managed_repo::git_for_verified_repos_root(
            git,
            ctx.managed_repos_root.as_deref(),
            repo,
        );
        let mut scanned = scan_repository_with(&repo_git, repo, ctx, &paths, probe)
            .await
            .unwrap_or_default();
        let repository = repository_of(&repo_git, repo).await;
        let mut is_project = false;
        for root in &ctx.project_roots {
            if repository_of(git, root).await == repository {
                is_project = true;
                break;
            }
        }
        if !is_project {
            scanned.retain(|f| {
                ctx.managed_records
                    .iter()
                    .any(|r| super::managed_record::owns(r, &f.entry.path))
            });
        }
        return Ok(scanned);
    }
    let mut seen = HashSet::new();
    let mut facts = Vec::new();
    for root in &ctx.project_roots {
        let Some(scanned) = scan_repository_with(git, root, ctx, &paths, probe).await else {
            continue;
        };
        let Some(repository) = scanned.first().map(|f| f.entry.repository.clone()) else {
            continue;
        };
        if seen.insert(real(&repository)) {
            facts.extend(scanned);
        }
    }
    // A recorded repository may contain hand-made siblings. Expose only the exact paths
    // recorded by GOAT unless the repository is already covered by a registered project.
    // Lane WC R4: one `worktree list` per main checkout, not per record (a repository with 100
    // managed worktrees has 100 records naming the same checkout).
    let mut listed_checkouts = HashSet::new();
    for record in &ctx.managed_records {
        let checkout = real(&record.main_checkout);
        if seen.contains(&checkout) || !listed_checkouts.insert(checkout) {
            continue;
        }
        let Some(scanned) =
            scan_repository_with(git, &record.main_checkout, ctx, &paths, probe).await
        else {
            continue;
        };
        let Some(repository) = scanned.first().map(|f| real(&f.entry.repository)) else {
            continue;
        };
        if seen.contains(&repository) {
            continue;
        }
        facts.extend(scanned.into_iter().filter(|f| {
            ctx.managed_records
                .iter()
                .any(|r| super::managed_record::owns(r, &f.entry.path))
        }));
        seen.insert(repository);
    }
    Ok(facts)
}

/// The probed facts of the one worktree at `target`, reading none of the repository's other
/// worktrees (GOAT 1 #3757 / PR #4032: a removal used to scan every worktree of the repository,
/// twice). `None` when `target` is no worktree of it. Same registration check as `scan`.
pub async fn scan_one(
    git: &Git,
    ctx: &InventoryContext,
    target: &Path,
) -> Result<Option<WorktreeFacts>, InventoryError> {
    registered(git, ctx, target).await?;
    if !target.exists() {
        return Ok(None);
    }
    let Ok(records) = list_worktrees(git, "worktree.inventory", target).await else {
        return Ok(None);
    };
    let Some(first) = records.first().map(|r| r.path.clone()) else {
        return Ok(None);
    };
    let repository = target.join(&first);
    let key = real(target);
    let Some(record) = records
        .iter()
        .filter(|r| !r.bare)
        .find(|r| real(&target.join(&r.path)) == key)
    else {
        return Ok(None);
    };
    let managed_roots: Vec<PathBuf> = ctx.managed_roots.iter().map(|r| real(r)).collect();
    let project_roots: Vec<PathBuf> = ctx.project_roots.iter().map(|r| real(r)).collect();
    let repo_git = super::managed_repo::git_for_verified_repos_root(
        git,
        ctx.managed_repos_root.as_deref(),
        &repository,
    );
    Ok(Some(
        facts_of(
            &repo_git,
            ctx,
            &ThreadPaths::resolve(&ctx.threads).await,
            target,
            &repository,
            record.path == first,
            record,
            &managed_roots,
            &project_roots,
            true,
        )
        .await,
    ))
}
/// [scan_one] for the check right before a cleanup removal (lane WC R4, R7), unprobed: the target's
/// own `worktree list` also names its repository (the registration check read it a second time),
/// the status and commit probe no caller reads are skipped, and the registered project root that
/// is that repository's main checkout (`hint`, when the fresh context still has it) is re-read
/// first instead of every project root. Any other case, or a mismatch, takes the full
/// registration check of [scan_one].
pub async fn still_listed(
    git: &Git,
    ctx: &InventoryContext,
    target: &Path,
    hint: Option<&Path>,
) -> Result<Option<WorktreeFacts>, InventoryError> {
    if !target.is_absolute()
        || ctx.managed_records.iter().any(|r| {
            super::managed_record::matches_path(r, target)
                && !super::managed_record::owns(r, target)
        })
    {
        // The full check names the refusal.
        registered(git, ctx, target).await?;
    }
    if !target.exists() {
        registered(git, ctx, target).await?;
        return Ok(None);
    }
    let Ok(records) = list_worktrees(git, "worktree.inventory", target).await else {
        registered(git, ctx, target).await?;
        return Ok(None);
    };
    let Some(first) = records.first().map(|r| r.path.clone()) else {
        registered(git, ctx, target).await?;
        return Ok(None);
    };
    let repository = target.join(&first);
    let canonical = real(&repository);
    let fast = match hint {
        Some(root)
            if ctx
                .project_roots
                .iter()
                .any(|r| real(r) == real(root) && real(r) == canonical) =>
        {
            repository_of(git, root).await.as_ref() == Some(&canonical)
        }
        _ => false,
    };
    if !fast {
        registered(git, ctx, target).await?;
    }
    let key = real(target);
    let Some(record) = records
        .iter()
        .filter(|r| !r.bare)
        .find(|r| real(&target.join(&r.path)) == key)
    else {
        return Ok(None);
    };
    let managed_roots: Vec<PathBuf> = ctx.managed_roots.iter().map(|r| real(r)).collect();
    let project_roots: Vec<PathBuf> = ctx.project_roots.iter().map(|r| real(r)).collect();
    Ok(Some(
        facts_of(
            git,
            ctx,
            &ThreadPaths::resolve(&ctx.threads).await,
            target,
            &repository,
            record.path == first,
            record,
            &managed_roots,
            &project_roots,
            false,
        )
        .await,
    ))
}
/// The facts with their commits-on-no-remote count read now when an unprobed scan left it unread
/// (GOAT 1 #3757: the scheduled plan reads it only for a worktree its rules reach).
pub async fn with_ahead(git: &Git, facts: &WorktreeFacts) -> WorktreeFacts {
    let mut out = facts.clone();
    if out.entry.ahead_count.is_none()
        && let Some(head) = out.head.as_deref()
    {
        out.entry.ahead_count = read(
            git,
            &out.entry.repository,
            &["rev-list", "--count", head, "--not", "--remotes"],
        )
        .await
        .and_then(|s| s.trim().parse::<u64>().ok());
    }
    out
}

/// `savedBy`: why the worktree's commits survive its removal, or `None` when some exist only
/// here. Counts remote-tracking refs as of the last fetch.
pub async fn saved_by(git: &Git, facts: &WorktreeFacts) -> Option<String> {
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

const MAX_FOR_EACH_REF_CONTAINS_BATCH: usize = 64;
const MAX_MERGE_BASE_INDEPENDENT_ARGS: usize = 256;

/// Reads all local branch tips (`refs/heads`) in one git call: commit SHA -> branch names.
pub(crate) async fn read_local_branch_tips(
    git: &Git,
    repository: &Path,
) -> Option<HashMap<String, Vec<String>>> {
    let out = read(
        git,
        repository,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname:short)",
            "refs/heads",
        ],
    )
    .await?;
    let mut tips: HashMap<String, Vec<String>> = HashMap::new();
    for line in out.lines() {
        if let Some((sha, name)) = line.split_once(' ') {
            tips.entry(sha.to_string())
                .or_default()
                .push(name.to_string());
        }
    }
    Some(tips)
}

/// Checks a batch of worktree HEAD commits in one repository and returns the subset mathematically
/// proven NOT to be a strict ancestor of any local branch (`refs/heads`). Callers must still check
/// exact branch-tip matches (`tips.get(head)`) first; for any remaining head present in the
/// returned set, no other local branch contains it, avoiding per-worktree
/// `git for-each-ref --contains <head>` spawns.
pub(crate) async fn find_independent_uncontained_heads(
    git: &Git,
    repository: &Path,
    heads: &[String],
) -> HashSet<String> {
    let mut unique_heads: Vec<&str> = Vec::with_capacity(heads.len());
    let mut seen: HashSet<&str> = HashSet::with_capacity(heads.len());
    for head in heads {
        let trimmed = head.trim();
        if !trimmed.is_empty() && seen.insert(trimmed) {
            unique_heads.push(trimmed);
        }
    }
    // For 0 or 1 head, a single direct `for-each-ref --contains` call is already optimal.
    if unique_heads.len() < 2 {
        return HashSet::new();
    }

    let mut uncontained = HashSet::new();
    for chunk in unique_heads.chunks(MAX_FOR_EACH_REF_CONTAINS_BATCH) {
        let mut args: Vec<&str> = Vec::with_capacity(chunk.len() * 2 + 3);
        args.push("for-each-ref");
        for head in chunk {
            args.push("--contains");
            args.push(head);
        }
        args.push("--format=%(objectname)");
        args.push("refs/heads");

        let Some(containing_out) = read(git, repository, &args).await else {
            continue;
        };
        let containing_tips: HashSet<&str> = containing_out
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if containing_tips.is_empty() {
            for head in chunk {
                uncontained.insert((*head).to_string());
            }
            continue;
        }

        let mut candidates: Vec<&str> = Vec::with_capacity(containing_tips.len() + chunk.len());
        let mut cand_seen: HashSet<&str> =
            HashSet::with_capacity(containing_tips.len() + chunk.len());
        for sha in containing_tips.iter().copied().chain(chunk.iter().copied()) {
            if cand_seen.insert(sha) {
                candidates.push(sha);
            }
        }
        if candidates.len() > MAX_MERGE_BASE_INDEPENDENT_ARGS {
            continue;
        }
        if candidates.len() == 1 {
            // Only one unique SHA across all containing tips and heads: no strict descendant exists.
            for head in chunk {
                uncontained.insert((*head).to_string());
            }
            continue;
        }

        let mut mb_args: Vec<&str> = Vec::with_capacity(candidates.len() + 2);
        mb_args.push("merge-base");
        mb_args.push("--independent");
        mb_args.extend(candidates.iter().copied());
        let Some(ind_out) = read(git, repository, &mb_args).await else {
            continue;
        };
        let independent: HashSet<&str> = ind_out
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        for head in chunk {
            if independent.contains(head) {
                uncontained.insert((*head).to_string());
            }
        }
    }

    uncontained
}

fn tip_saved_by(
    tips: &HashMap<String, Vec<String>>,
    head: &str,
    own_branch: Option<&str>,
) -> Option<String> {
    tips.get(head)
        .and_then(|names| {
            names
                .iter()
                .filter(|n| Some(n.as_str()) != own_branch)
                .min()
        })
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

/// `unsavedWork`: the refusal `force` overrides, or `Ok` with what holds the commits.
pub async fn unsaved_work(git: &Git, facts: &WorktreeFacts) -> Result<String, String> {
    let entry = &facts.entry;
    if !entry.missing {
        match entry.dirty_count {
            None => return Err("its status could not be read".into()),
            Some(n) if n > 0 => {
                return Err(format!("it has {} with uncommitted changes", files(n)));
            }
            _ => {}
        }
    }
    if let Some(saved) = saved_by(git, facts).await {
        return Ok(saved);
    }
    Err(match entry.ahead_count {
        None => "its commits could not be compared with the remotes".into(),
        Some(n) => format!(
            "it has {} on no remote and no branch holds them",
            commits(n)
        ),
    })
}

/// `sweepBlocker`.
pub fn sweep_blocker(facts: &WorktreeFacts) -> Option<String> {
    if let Some(hard) = hard_blocker(facts) {
        return Some(hard);
    }
    if let Some((id, title)) = &facts.unfinished {
        return Some(format!("thread {id} ({title}) has not finished a run"));
    }
    // A thread can point at a checkout GOAT never made, such as an imported session's own worktree.
    if !facts.entry.managed {
        return Some("it is outside GOAT's worktrees folder".into());
    }
    None
}

/// The dry-run arm of v1 `sweep`: what a cleanup would remove now and what it would keep, each
/// with its reason. Reads only; deletes nothing.
pub async fn cleanup_preview(
    git: &Git,
    ctx: &InventoryContext,
    repo: Option<&Path>,
) -> Result<CleanupPreview, InventoryError> {
    let facts = scan(git, ctx, repo).await?;

    // First pass: collect repositories with >=2 clean, sweep-eligible worktrees needing
    // branch-containment resolution so `for-each-ref` checks are batched while the second pass
    // emits `kept`/`removed` in exact `facts` order.
    let mut worktrees_by_repo: HashMap<PathBuf, (usize, Vec<String>)> = HashMap::new();
    for fact in facts.iter().filter(|f| !f.entry.main) {
        if sweep_blocker(fact).is_some() {
            continue;
        }
        if !fact.entry.missing && fact.entry.dirty_count != Some(0) {
            continue;
        }
        if fact.entry.ahead_count != Some(0)
            && let Some(head) = &fact.head
        {
            let (count, heads) = worktrees_by_repo
                .entry(fact.entry.repository.clone())
                .or_default();
            *count += 1;
            if !heads.contains(head) {
                heads.push(head.clone());
            }
        }
    }

    struct RepoBatch {
        tips: Option<HashMap<String, Vec<String>>>,
        uncontained: HashSet<String>,
    }

    let mut repo_batch: HashMap<PathBuf, RepoBatch> = HashMap::new();
    for (repository, (count, heads)) in worktrees_by_repo {
        if count < 2 {
            continue;
        }
        let repo_git = super::managed_repo::git_for_verified_repos_root(
            git,
            ctx.managed_repos_root.as_deref(),
            &repository,
        );
        let tips = read_local_branch_tips(&repo_git, &repository).await;
        let uncontained = if let Some(tip_map) = &tips {
            let unresolved: Vec<String> = heads
                .into_iter()
                .filter(|h| tip_map.get(h).is_none_or(|names| names.len() < 2))
                .collect();
            find_independent_uncontained_heads(&repo_git, &repository, &unresolved).await
        } else {
            HashSet::new()
        };
        repo_batch.insert(repository, RepoBatch { tips, uncontained });
    }

    let mut removed = Vec::new();
    let mut kept = Vec::new();
    for fact in facts.iter().filter(|f| !f.entry.main) {
        let entry = |reason: String| CleanupEntry {
            path: fact.entry.path.clone(),
            branch: fact.entry.branch.clone(),
            reason,
        };
        if let Some(blocker) = sweep_blocker(fact) {
            kept.push(entry(blocker));
            continue;
        }
        if !fact.entry.missing {
            match fact.entry.dirty_count {
                None => {
                    kept.push(entry("its status could not be read".into()));
                    continue;
                }
                Some(n) if n > 0 => {
                    kept.push(entry(format!(
                        "it has {} with uncommitted changes",
                        files(n)
                    )));
                    continue;
                }
                _ => {}
            }
        }
        let saved = if fact.entry.ahead_count == Some(0) {
            Some("every commit is on a remote".into())
        } else if let Some(head) = fact.head.as_deref()
            && let Some(batch) = repo_batch.get(&fact.entry.repository)
        {
            if let Some(saved) = batch
                .tips
                .as_ref()
                .and_then(|t| tip_saved_by(t, head, fact.entry.branch.as_deref()))
            {
                Some(saved)
            } else if batch.uncontained.contains(head) {
                None
            } else {
                let repo_git = super::managed_repo::git_for_verified_repos_root(
                    git,
                    ctx.managed_repos_root.as_deref(),
                    &fact.entry.repository,
                );
                saved_by(&repo_git, fact).await
            }
        } else {
            let repo_git = super::managed_repo::git_for_verified_repos_root(
                git,
                ctx.managed_repos_root.as_deref(),
                &fact.entry.repository,
            );
            saved_by(&repo_git, fact).await
        };

        match saved {
            None => kept.push(entry(match fact.entry.ahead_count {
                None => "its commits could not be compared with the remotes".into(),
                Some(n) => format!(
                    "it has {} on no remote and no branch holds them",
                    commits(n)
                ),
            })),
            Some(saved) => removed.push(entry(if fact.entry.missing {
                "its folder is already gone".to_string()
            } else {
                saved
            })),
        }
    }
    Ok(CleanupPreview { removed, kept })
}
