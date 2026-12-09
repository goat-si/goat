//! Worktree inventory and the cleanup preview (read-only).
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

use super::directory::{is_managed_worktree_location, managed_worktrees_directories};
use super::git::{Git, GitOptions, complete};
use super::list::{WorktreeRecord, parse_worktree_list_z};

/// v1 scans worktrees of one repository 8 at a time (`WorktreeInventoryService.ts:397`).
const SCAN_CONCURRENCY: usize = 8;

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
    pub managed_records: Vec<super::managed_record::ManagedRecord>,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeFacts {
    pub entry: InventoryEntry,
    pub head: Option<String>,
    /// The folder is, or contains, a registered project's folder.
    pub holds_project: bool,
    /// Some live thread has not finished a run here.
    unfinished: Option<(String, String)>,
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

pub(crate) fn real(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if parent != path => real(parent).join(name),
            _ => path.to_path_buf(),
        },
    }
}

fn fold(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    if cfg!(target_os = "linux") {
        s
    } else {
        s.to_lowercase()
    }
}

/// Whether any registered project root equals or sits inside `key`.
pub(crate) fn contains_project(project_roots: &[PathBuf], key: &Path) -> bool {
    let key_folded = fold(&real(key));
    let prefix = format!("{key_folded}{}", std::path::MAIN_SEPARATOR);
    project_roots.iter().any(|root| {
        let r = fold(&real(root));
        r == key_folded || r.starts_with(&prefix)
    })
}

/// v1 `WorktreeHolderGuard` path matching: threads whose recorded path, resolved through
/// symlinks (missing tails kept), is the worktree or inside it. Case is folded except on Linux.
pub fn threads_within<'a>(threads: &'a [BoundThread], key: &Path) -> Vec<&'a BoundThread> {
    let root = fold(&real(key));
    let sep = std::path::MAIN_SEPARATOR;
    let mut memo: HashMap<&Path, String> = HashMap::new();
    threads
        .iter()
        .filter(|t| {
            let c = memo
                .entry(t.worktree_path.as_path())
                .or_insert_with(|| fold(&real(&t.worktree_path)))
                .clone();
            c == root || c.starts_with(&format!("{root}{sep}"))
        })
        .collect()
}

/// v1 `countStatusEntries`: a rename or copy carries its source as an extra field.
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

/// A complete, successful answer, or `None`: a cut or failed answer reads as "could not be
/// checked", never as an empty one.
async fn read(git: &Git, cwd: &Path, args: &[&str]) -> Option<String> {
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
#[cfg(test)]
pub(crate) static STATUS_PROBES: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, usize>>> =
    std::sync::LazyLock::new(Default::default);

#[cfg(test)]
fn count_status_probe(repository: &Path) {
    *STATUS_PROBES
        .lock()
        .unwrap()
        .entry(real(repository))
        .or_default() += 1;
}

/// One record of `git worktree list` as facts. `probe` reads its status and its commits on no
/// remote (the git calls that cost); without it both stay unread, which every check that needs
/// them reads as "could not be read" (GOAT 1 #3757 / PR #4032: probe only what a sweep reaches).
#[allow(clippy::too_many_arguments)]
async fn facts_of(
    git: &Git,
    ctx: &InventoryContext,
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
    let holders = threads_within(&ctx.threads, &key);
    // Only a folder known to be absent is missing. One that cannot be checked (a parent
    // without permission; git then also lists it as prunable) keeps its status unread,
    // so it is kept (review P3). v1 also counted every prunable record as missing.
    let missing = matches!(path.try_exists(), Ok(false));
    let status = if missing || !probe {
        None
    } else {
        #[cfg(test)]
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
        _ if !probe => None,
        None => None,
        Some(head) => read(
            git,
            repository,
            &["rev-list", "--count", head, "--not", "--remotes"],
        )
        .await
        .and_then(|s| s.trim().parse::<u64>().ok()),
    };
    let key_folded = fold(&key);
    WorktreeFacts {
        entry: InventoryEntry {
            path: path.clone(),
            repository: repository.to_path_buf(),
            branch: record.branch.clone(),
            main,
            missing,
            managed: !ctx.managed_records.iter().any(|r| {
                super::managed_record::matches_path(r, &path)
                    && !super::managed_record::owns(r, &path)
            }) && (ctx
                .managed_records
                .iter()
                .any(|r| super::managed_record::owns(r, &path))
                || managed_roots
                    .iter()
                    .any(|root| is_managed_worktree_location(root, &key))),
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
    scan_repository_with(git, cwd, ctx, true).await
}

async fn scan_repository_with(
    git: &Git,
    cwd: &Path,
    ctx: &InventoryContext,
    probe: bool,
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
            facts_of(
                git,
                ctx,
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
async fn repository_of(git: &Git, cwd: &Path) -> Option<PathBuf> {
    let listed = read(git, cwd, &["worktree", "list", "--porcelain", "-z"]).await?;
    let first = parse_worktree_list_z(&listed).into_iter().next()?;
    Some(real(&cwd.join(first.path)))
}

/// `repo` is inside the repository of a registered GOAT project, or why not.
async fn registered(git: &Git, ctx: &InventoryContext, repo: &Path) -> Result<(), InventoryError> {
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
    let Some(repository) = repository_of(git, repo).await else {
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
    for record in &ctx.managed_records {
        if super::managed_record::owns(record, repo)
            && repository_of(git, &record.main_checkout).await.as_ref() == Some(&repository)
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
    if let Some(repo) = repo {
        registered(git, ctx, repo).await?;
        let mut scanned = scan_repository_with(git, repo, ctx, probe)
            .await
            .unwrap_or_default();
        let repository = repository_of(git, repo).await;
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
        let Some(scanned) = scan_repository_with(git, root, ctx, probe).await else {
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
        let Some(scanned) = scan_repository_with(git, &record.main_checkout, ctx, probe).await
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
    let Some(listed) = read(git, target, &["worktree", "list", "--porcelain", "-z"]).await else {
        return Ok(None);
    };
    let records = parse_worktree_list_z(&listed);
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
    Ok(Some(
        facts_of(
            git,
            ctx,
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
    let Some(listed) = read(git, target, &["worktree", "list", "--porcelain", "-z"]).await else {
        registered(git, ctx, target).await?;
        return Ok(None);
    };
    let records = parse_worktree_list_z(&listed);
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
pub(crate) async fn with_ahead(git: &Git, facts: &WorktreeFacts) -> WorktreeFacts {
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
pub(crate) async fn saved_by(git: &Git, facts: &WorktreeFacts) -> Option<String> {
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

/// `unsavedWork`: the refusal `force` overrides, or `Ok` with what holds the commits.
pub(crate) async fn unsaved_work(git: &Git, facts: &WorktreeFacts) -> Result<String, String> {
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
pub(crate) fn sweep_blocker(facts: &WorktreeFacts) -> Option<String> {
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
        match unsaved_work(git, fact).await {
            Err(blocker) => kept.push(entry(blocker)),
            Ok(saved) => removed.push(entry(if fact.entry.missing {
                "its folder is already gone".to_string()
            } else {
                saved
            })),
        }
    }
    Ok(CleanupPreview { removed, kept })
}

/// The scan context from this host: every live card with a workspace, every live project's
/// folder and every managed worktrees folder.
pub fn host_context(host: &crate::core::Host) -> Result<InventoryContext, InventoryError> {
    let projects = host
        .inner
        .forge
        .projects()
        .as_ref()
        .map_err(|e| InventoryError::Unavailable(e.clone()))?;
    let default_dir = host.inner.opts.data_dir.join("worktrees");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    Ok(InventoryContext {
        threads: {
            // v1 worktreeThreadBusy also counts pendingBackgroundTasks: here the actor's live
            // runtime, so native subagents that outlive their turn keep the checkout (review P2).
            let live: HashSet<String> = host
                .inner
                .runtime
                .lock()
                .expect("runtime")
                .iter()
                .filter(|(_, rt)| rt.busy || rt.active_run.is_some() || rt.live_subagents > 0)
                .map(|(id, _)| id.as_str().to_string())
                .collect();
            host.inner
                .store
                .cards()
                .iter()
                .filter_map(BoundThread::from_card)
                .map(|mut t| {
                    t.busy |= live.contains(&t.thread_id);
                    t
                })
                .collect()
        },
        project_roots: projects
            .list(false)
            .into_iter()
            .map(|p| PathBuf::from(p.workspace_root.as_str()))
            .collect(),
        // Host settings (`worktreesDirectory`) arrive with lane E's settings slice, as in
        // `wiring::request`.
        managed_roots: managed_worktrees_directories("", &[], &default_dir, home.as_deref()),
        managed_records: super::managed_record::load(&host.inner.opts.data_dir).unwrap_or_else(|error| {
            tracing::warn!(%error, "cannot read managed worktree ownership; projectless worktrees are unavailable");
            Vec::new()
        }),
    })
}

/// `worktree.inventory` for this host: every worktree of `repo` (or of every project).
pub async fn host_inventory(
    host: &crate::core::Host,
    repo: Option<&Path>,
) -> Result<Vec<InventoryEntry>, InventoryError> {
    let ctx = host_context(host)?;
    Ok(scan(&Git::default(), &ctx, repo)
        .await?
        .into_iter()
        .map(|f| f.entry)
        .collect())
}

/// `worktree.cleanup {dryRun: true}` for this host.
pub async fn host_cleanup_preview(
    host: &crate::core::Host,
    repo: Option<&Path>,
) -> Result<CleanupPreview, InventoryError> {
    let ctx = host_context(host)?;
    cleanup_preview(&Git::default(), &ctx, repo).await
}

/// `list_worktrees` (C5-39) for this host: every worktree of `repo` (or of every project) as UI
/// rows, plus the snapshot ledger. A path that the row type cannot carry unchanged (over 4096 UTF-16
/// units, or with leading/trailing whitespace that ProjectText would trim) is left out and
/// `truncated` is set, as are rows past the list caps or past the 4 MiB inventory budget; the host
/// never shortens a path. `lastUsedAt` and `cleanup` come from the cleanup planner on the same
/// scanned facts; `sizeBytes` stays null until the APFS-clone-aware measurement slice.
pub async fn host_list_worktrees(
    host: &crate::core::Host,
    repo: Option<&Path>,
) -> Result<goat2_contracts::WorktreeInventory, InventoryError> {
    use goat2_contracts::{
        InventoryReason, InventoryTitle, IsoDateTime, McpThreadStatus, ProjectText, SafeInteger,
        ThreadId, WorktreeInventory, WorktreeInventoryCleanup, WorktreeInventoryRow,
        WorktreeInventoryThread, WorktreeSnapshotRow, limits::WORKTREE_INVENTORY_MAX_BYTES,
    };
    const MAX_ROWS: usize = 1000;
    const MAX_THREADS: usize = 200;
    const MAX_PATH: usize = 4096;
    let ctx = host_context(host)?;
    let git = Git::default();
    let facts = scan(&git, &ctx, repo).await?;
    let now = super::snapshot::now_ms();
    let cards = host.inner.store.cards();
    let last_used = super::cleanup_run::last_used_times(&facts, &ctx, &cards, now).await;
    // P5-07: measured sizes of linked worktrees (remembered ones at once, the rest within 1.5 s).
    let linked = facts.iter().filter(|f| !f.entry.main && !f.entry.missing);
    let sizes = super::disk_usage::sizes_within(
        linked.map(|f| f.entry.path.clone()).collect(),
        std::time::Duration::from_millis(1500),
    )
    .await;
    let cleanup_by_path: HashMap<PathBuf, WorktreeInventoryCleanup> =
        if let Some(rules) = super::cleanup_run::rules(&host.inner.settings.get()) {
            let reason = |raw: &str| -> InventoryReason {
                let mut s = String::new();
                let mut units = 0;
                for c in raw.chars() {
                    let n = c.len_utf16();
                    if units + n > 512 {
                        break;
                    }
                    units += n;
                    s.push(c);
                }
                if s.is_empty() {
                    s.push_str("kept");
                }
                InventoryReason(s)
            };
            super::cleanup_run::plan_facts(host, &git, &ctx, &facts, &rules, now, None)
                .await
                .into_iter()
                .map(|d| {
                    let cleanup = match d.remove {
                        Some(why) => WorktreeInventoryCleanup {
                            planned: true,
                            reason: reason(&why),
                        },
                        None => WorktreeInventoryCleanup {
                            planned: false,
                            reason: reason(&d.keep),
                        },
                    };
                    (d.facts.entry.path, cleanup)
                })
                .collect()
        } else {
            HashMap::new()
        };
    let projects: Vec<(PathBuf, goat2_contracts::ProjectId)> = match host.inner.forge.projects() {
        Ok(projects) => projects
            .list(false)
            .into_iter()
            .map(|p| (real(Path::new(p.workspace_root.as_str())), p.id))
            .collect(),
        Err(e) => {
            tracing::debug!(error = %e, "projects unavailable: worktree rows carry no projectId");
            Vec::new()
        }
    };
    let exact = |p: &Path| -> Option<ProjectText> {
        let s = p.to_string_lossy();
        if s.encode_utf16().count() > MAX_PATH {
            return None;
        }
        ProjectText::parse(&s).ok().filter(|t| t.as_str() == s)
    };
    let title = |raw: &str, id: &str| -> InventoryTitle {
        let trimmed = raw.trim();
        let base = if trimmed.is_empty() { id } else { trimmed };
        let mut out = String::new();
        let mut units = 0;
        for c in base.chars() {
            let n = c.len_utf16();
            if units + n > 255 {
                out = out.trim_end().to_string();
                out.push('…');
                return InventoryTitle(out);
            }
            units += n;
            out.push(c);
        }
        InventoryTitle(out)
    };
    let status = |raw: &str| -> McpThreadStatus {
        // The card says needs_you where v1's shell said waiting.
        let wire = if raw == "needs_you" { "waiting" } else { raw };
        serde_json::from_value(serde_json::Value::String(wire.to_string()))
            .unwrap_or(McpThreadStatus::Unknown(wire.to_string()))
    };
    let mut truncated = false;
    let mut budget = WORKTREE_INVENTORY_MAX_BYTES.saturating_sub(64 * 1024);
    let mut worktrees = Vec::new();
    for fact in &facts {
        let e = &fact.entry;
        let (Some(path), Some(repository)) = (exact(&e.path), exact(&e.repository)) else {
            truncated = true;
            continue;
        };
        if worktrees.len() >= MAX_ROWS {
            truncated = true;
            break;
        }
        let repo_real = real(&e.repository);
        let row = WorktreeInventoryRow {
            path,
            repository,
            // A branch the row type cannot carry unchanged is left out like a path (cc-02 P3), never
            // shown as "no branch" without saying so.
            branch: match e.branch.as_deref() {
                None => None,
                Some(b) => match ProjectText::parse(b).ok().filter(|t| t.as_str() == b) {
                    Some(t) => Some(t),
                    None => {
                        truncated = true;
                        None
                    }
                },
            },
            main: e.main,
            missing: e.missing,
            managed: e.managed,
            threads: {
                truncated |= e.threads.len() > MAX_THREADS;
                e.threads
                    .iter()
                    .take(MAX_THREADS)
                    .map(|t| WorktreeInventoryThread {
                        thread_id: ThreadId::from(t.thread_id.as_str()),
                        title: title(&t.title, &t.thread_id),
                        status: status(&t.status),
                        archived: t.archived,
                        busy: t.busy,
                    })
                    .collect()
            },
            dirty_count: e.dirty_count.map(SafeInteger),
            ahead_count: e.ahead_count.map(SafeInteger),
            project_id: projects
                .iter()
                .find(|(root, _)| *root == repo_real)
                .map(|(_, id)| id.clone()),
            size_bytes: sizes.get(&e.path).map(|u| SafeInteger(u.bytes)),
            last_used_at: last_used
                .get(&e.path)
                .copied()
                .map(|ms| IsoDateTime(iso(ms))),
            cleanup: cleanup_by_path.get(&e.path).cloned(),
        };
        let size = serde_json::to_vec(&row)
            .map(|v| v.len())
            .unwrap_or(usize::MAX);
        if size > budget {
            truncated = true;
            break;
        }
        budget -= size;
        worktrees.push(row);
    }
    let mut snapshots = Vec::new();
    let ledger = host
        .inner
        .forge
        .worktree_snapshots()
        .rows()
        .map_err(InventoryError::Unavailable)?;
    for row in ledger.iter().rev() {
        if snapshots.len() >= MAX_ROWS {
            truncated = true;
            break;
        }
        let path = row.worktree_path.to_string_lossy().into_owned();
        if path.encode_utf16().count() > MAX_PATH {
            truncated = true;
            continue;
        }
        let snapshot: Result<goat2_contracts::WorktreeSnapshot, _> =
            serde_json::from_value(serde_json::json!({
                "threadId": row.thread_id,
                "worktreePath": path,
                "branch": row.branch,
                "baseRef": row.base_ref,
                "headSha": row.head_sha,
                "snapshotRef": row.snapshot_ref,
                "snapshotSha": row.snapshot_sha,
                "createdAt": iso(row.created_at),
                "reason": row.reason,
            }));
        let Ok(snapshot) = snapshot else {
            truncated = true;
            continue;
        };
        let item = WorktreeSnapshotRow {
            snapshot,
            restored_at: row.restored_at.map(|ms| IsoDateTime(iso(ms))),
        };
        let size = serde_json::to_vec(&item)
            .map(|v| v.len())
            .unwrap_or(usize::MAX);
        if size > budget {
            truncated = true;
            break;
        }
        budget -= size;
        snapshots.push(item);
    }
    Ok(WorktreeInventory {
        worktrees,
        snapshots,
        truncated,
    })
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
