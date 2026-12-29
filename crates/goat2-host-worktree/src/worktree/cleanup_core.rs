//! The host-free half of the worktree storage cleanup run (C5-37 `run_storage_cleanup`,
//! `respond_worktree_cleanup_preview`; P5-W A2b): the rules, the git checks of each worktree a rule
//! reaches, the first-run preview file and the run's report. goat2-host-core's
//! `worktree/cleanup_run` plans and runs the cleanup on a host and re-exports this module
//! (PART_HOT_W4 Wave A); the GOAT 1 sources and the differences from v1 are listed there.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use goat2_contracts::storage_cleanup::{
    CleanupRunId, CleanupText, StorageCleanupCounts, StorageCleanupOutcome, StorageCleanupReport,
    StorageCleanupReportEntry, StorageCleanupRun, StorageCleanupRunState, StorageCleanupTrigger,
    WorktreeCleanup, WorktreeCleanupPreview, WorktreeCleanupRules, WorktreeKeepWhen,
};
use goat2_contracts::{IsoDateTime, ThreadCard};

pub use super::cleanup_preview::*;

use crate::worktree::cleanup_fs::folder_ages;
use crate::worktree::git::Git;
use crate::worktree::inventory_core::{
    InventoryContext, ThreadPaths, WorktreeFacts, find_independent_uncontained_heads, saved_by,
    with_ahead,
};
use crate::worktree::storage::RunOutcome;

pub const DAY_MS: i64 = 86_400_000;
pub const HOUR_MS: i64 = 3_600_000;
/// The report keeps at most this many entries (C5-37); the rest are counted in omittedCount.
pub const MAX_ENTRIES: usize = 200;
/// Run progress is published at most this often (PRD R3: about twice a second).
pub const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_millis(500);
/// What a run that stopped without finishing (aborted at shutdown, or a panic) reports.
pub const STOPPED: &str = "the cleanup stopped before it finished";

pub fn first_run(
    id: &str,
    number: u64,
    trigger: StorageCleanupTrigger,
    started: i64,
) -> StorageCleanupRun {
    StorageCleanupRun {
        run_id: CleanupRunId(id.to_string()),
        number,
        state: StorageCleanupRunState::Running,
        trigger,
        started_at: iso(started),
        finished_at: None,
        checked: 0,
        total: 0,
        counts: StorageCleanupCounts {
            removed: 0,
            kept: 0,
            failed: 0,
        },
        error: None,
    }
}

/// How a preview response landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// No preview, or another preview's id: nothing changed.
    Stale,
    /// The preview took it, but it was already in that state (a resent "seen").
    Repeat,
    /// The preview changed.
    Changed,
}

pub fn now_ms() -> i64 {
    crate::worktree::snapshot::now_ms()
}

pub fn iso(ms: i64) -> IsoDateTime {
    IsoDateTime(
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap_or_default()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
}

pub fn ms_of(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.timestamp_millis())
}

pub fn text(s: impl Into<String>) -> CleanupText {
    let mut s: String = s.into();
    while s.encode_utf16().count() > 1024 {
        s.pop();
    }
    CleanupText(s)
}

/// v1 `resolveWorktreeCleanup` without per-project overrides (GOAT 2 has none yet): None when off.
pub fn rules(settings: &goat2_contracts::HostSettings) -> Option<WorktreeCleanupRules> {
    let rules = match &settings.worktree_cleanup {
        Some(WorktreeCleanup::Off) => return None,
        Some(WorktreeCleanup::Custom { rules }) => rules.clone(),
        None => WorktreeCleanupRules::from(&settings.storage_cleanup),
    };
    // v1 worktreeCleanupEnabled.
    let enabled = rules.worktree_after_days.is_some()
        || rules.worktree_settled_after_days.is_some()
        || rules.worktree_on_merge
        || rules.worktree_on_delete
        || rules.worktree_unchanged
        || rules.worktree_on_archive
        || rules.worktree_keep_recent.is_some();
    enabled.then_some(rules)
}

/// v1 `storageCleanupActivityAt`: the latest of the thread's creation, input, run start and end.
pub fn activity_at(card: &ThreadCard) -> i64 {
    [
        card.created_at.as_ref().map(|t| t.0.as_str()),
        card.last_activity_at.as_deref(),
        card.active_run_started_at.as_ref().map(|t| t.0.as_str()),
        card.latest_run_completed_at.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(ms_of)
    .max()
    .unwrap_or(0)
}

/// One planned or decided worktree.
#[derive(Debug, Clone)]
pub struct Decision {
    pub facts: WorktreeFacts,
    pub owner: Option<ThreadCard>,
    /// Some(reason) to remove; None to keep with `keep`.
    pub remove: Option<String>,
    pub keep: String,
    /// The merged pull request a `worktree_on_merge` removal relies on; the move checks it again.
    pub merged_pr: Option<std::num::NonZeroU32>,
}

impl Decision {
    /// This worktree's report entry with `outcome` and `reason` (no size, snapshot or plan mark).
    pub fn entry(
        &self,
        outcome: StorageCleanupOutcome,
        reason: String,
    ) -> StorageCleanupReportEntry {
        StorageCleanupReportEntry {
            kind: goat2_contracts::storage_cleanup::StorageCleanupKind::Worktree,
            outcome,
            reason: text(reason),
            path: Some(goat2_contracts::storage_cleanup::CleanupPath(
                self.facts.entry.path.to_string_lossy().into_owned(),
            )),
            project_path: Some(goat2_contracts::storage_cleanup::CleanupPath(
                self.facts.entry.repository.to_string_lossy().into_owned(),
            )),
            thread_id: self.owner.as_ref().map(|c| c.id.clone()),
            thread_title: self.owner.as_ref().map(|c| text(c.title.clone())),
            bytes: None,
            files: None,
            snapshot_ref: None,
            planned: None,
        }
    }
}

/// Converts a worktree removal outcome into its cleanup report entry, retiring managed ownership
/// and recording paths whose preview entries should be retired after the pass.
pub fn record_removal_outcome(
    data_dir: &Path,
    decision: &Decision,
    reason: String,
    size: Option<crate::worktree::disk_usage::Usage>,
    outcome: crate::worktree::removal::RemovalOutcome,
    retire_paths: &mut Vec<String>,
) -> StorageCleanupReportEntry {
    let path = &decision.facts.entry.path;
    match outcome {
        crate::worktree::removal::RemovalOutcome::Removed { snapshot_ref, .. } => {
            if let Err(error) = crate::worktree::managed_record::retire(data_dir, path) {
                tracing::warn!(%error, "could not retire managed worktree ownership");
            }
            crate::worktree::disk_usage::forget(path);
            retire_paths.push(path.to_string_lossy().into_owned());
            let mut e = decision.entry(StorageCleanupOutcome::Removed, reason);
            e.bytes = size.map(|u| u.bytes);
            e.files = size.map(|u| u.files);
            e.snapshot_ref = Some(text(snapshot_ref));
            e
        }
        crate::worktree::removal::RemovalOutcome::Kept { reason } => {
            decision.entry(StorageCleanupOutcome::Kept, reason)
        }
        crate::worktree::removal::RemovalOutcome::Retained {
            snapshot_ref,
            recoverable_path,
            reason,
            ..
        } => {
            retire_paths.push(path.to_string_lossy().into_owned());
            let mut e = decision.entry(
                StorageCleanupOutcome::Failed,
                format!("{reason}; it is at {}", recoverable_path.display()),
            );
            e.snapshot_ref = Some(text(snapshot_ref));
            e
        }
        crate::worktree::removal::RemovalOutcome::Unknown { reason, .. } => {
            retire_paths.push(path.to_string_lossy().into_owned());
            decision.entry(StorageCleanupOutcome::Failed, reason)
        }
    }
}

/// Contract rule (`goat2-contracts/src/storage_cleanup.rs:2`): an unknown keep policy from a newer
/// build reads as `any-local-files` (fail closed).
pub fn keep_any_local_files(keep_when: &WorktreeKeepWhen) -> bool {
    matches!(
        keep_when,
        WorktreeKeepWhen::AnyLocalFiles | WorktreeKeepWhen::Unknown(_)
    )
}

/// Files that exist only in a worktree folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LocalFiles {
    /// Changed and, unless only tracked files were asked for, new files.
    pub changed: usize,
    /// Entries git ignores that are no build output (`any-local-files`).
    pub ignored: usize,
}

/// v1 `localChangesReason` (storageCleanup.ts:398-437), the GOAT 2 way for any-local-files: build
/// output folders and `.worktreeinclude` copies are not "local files" (PRD decision).
pub async fn local_changes(git: &Git, path: &Path, keep_when: &WorktreeKeepWhen) -> Option<String> {
    match local_files(git, path, keep_when).await {
        Err(why) => Some(why.into()),
        Ok(LocalFiles {
            changed: 0,
            ignored: 0,
        }) => None,
        Ok(LocalFiles { changed: 0, .. }) => Some("has local files git ignores".into()),
        Ok(LocalFiles { changed, .. }) => Some(format!(
            "has uncommitted changes ({changed} {})",
            if changed == 1 { "file" } else { "files" }
        )),
    }
}

/// The local files `keep_when` counts, or why they could not be read (never assumed clean).
pub async fn local_files(
    git: &Git,
    path: &Path,
    keep_when: &WorktreeKeepWhen,
) -> Result<LocalFiles, &'static str> {
    let Ok(isolated) =
        crate::worktree::isolated_index::IsolatedGitIndex::for_repo_async(path.to_path_buf()).await
    else {
        return Err("its index could not be isolated");
    };
    let index_env = vec![isolated.env_pair()];
    let untracked = if matches!(keep_when, WorktreeKeepWhen::TrackedChanges) {
        "--untracked-files=no"
    } else {
        "--untracked-files=all"
    };
    let status = crate::worktree::remove_core::line_with_env(
        git,
        path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--ignore-submodules=none",
            untracked,
        ],
        index_env.clone(),
        30,
    )
    .await
    .ok_or("its status could not be read")?;
    let records: Vec<&str> = status.split('\0').filter(|r| !r.is_empty()).collect();
    let mut files = LocalFiles::default();
    let mut i = 0;
    while i < records.len() {
        files.changed += 1;
        let b = records[i].as_bytes();
        if matches!(b.first(), Some(b'R' | b'C')) || matches!(b.get(1), Some(b'R' | b'C')) {
            i += 1;
        }
        i += 1;
    }
    if !keep_any_local_files(keep_when) {
        return Ok(files);
    }
    let ignored = crate::worktree::remove_core::line_with_env(
        git,
        path,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
        index_env,
        30,
    )
    .await
    .ok_or("its local files could not be read")?;
    let build = crate::worktree::include::REFUSED_FOLDERS;
    let configured_outputs = crate::worktree::symlinks::load_project_build_outputs(path).paths;
    files.ignored = ignored
        .split('\0')
        .filter(|e| !e.is_empty())
        .filter(|e| {
            let trimmed = e.trim_end_matches('/');
            let first = trimmed.split('/').next().unwrap_or("");
            let is_builtin = build.iter().any(|b| b.eq_ignore_ascii_case(first));
            let is_configured = crate::worktree::symlinks::matches_configured_build_output(
                trimmed,
                &configured_outputs,
            )
            .is_some();
            !is_builtin && !is_configured
        })
        .count();
    Ok(files)
}

/// Whether HEAD is already in the default branch (used strictly by `worktree_unchanged` on settled
/// or archived threads, matching v1 `storageCleanupShipping.ts:34-43`): `Some(true)` when in the
/// remote's default branch, `Some(false)` when the repo has no remotes and HEAD is in the project
/// checkout's current branch, and `None` when not integrated or unreadable (fail closed). The
/// ref to compare with is read once per repository and pass (lane WC R4); the ancestry check stays
/// one exact `merge-base --is-ancestor` per worktree.
pub async fn integrated_with_default(
    git: &Git,
    repo: Option<&RepoFacts>,
    facts: &WorktreeFacts,
) -> Option<bool> {
    let repository = &facts.entry.repository;
    let head = facts.head.as_deref()?;
    let (target, remote) = match repo {
        Some(r) => r
            .default_target
            .get_or_init(|| default_target(git, repository))
            .await
            .clone()?,
        None => default_target(git, repository).await?,
    };
    crate::worktree::remove_core::line(
        git,
        repository,
        &["merge-base", "--is-ancestor", head, &target],
        15,
    )
    .await
    .map(|_| remote)
}

/// The ref `worktree_unchanged` compares HEAD with: the primary remote's default branch, or the
/// project checkout's current branch when the repository has no remotes (false), or `None` when
/// unreadable.
pub async fn default_target(git: &Git, repo: &Path) -> Option<(String, bool)> {
    let raw_remotes = crate::worktree::remove_core::line(git, repo, &["remote"], 10).await?;
    let remotes: Vec<String> = raw_remotes
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .collect();
    if remotes.is_empty() {
        let project_ref =
            crate::worktree::remove_core::line(git, repo, &["symbolic-ref", "--quiet", "HEAD"], 10)
                .await?;
        let project_ref = project_ref.trim();
        if project_ref.is_empty() {
            return None;
        }
        return Some((project_ref.to_string(), false));
    }
    let remote = crate::worktree::create::primary_remote(&remotes)?;
    let default = crate::worktree::remove_core::remote_default_branch(git, repo, &remote).await?;
    Some((format!("refs/remotes/{remote}/{default}"), true))
}

/// Last-used timestamps (epoch ms) for scanned worktrees: newest bound-thread activity when a
/// thread owns it, otherwise the worktree folder's newest change time (non-missing only).
pub async fn last_used_times(
    facts: &[WorktreeFacts],
    ctx: &InventoryContext,
    cards: &[ThreadCard],
    now: i64,
) -> HashMap<PathBuf, i64> {
    let by_id: HashMap<&str, &ThreadCard> = cards.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut out = HashMap::new();
    let mut ownerless = Vec::new();
    let paths = ThreadPaths::resolve(&ctx.threads).await;
    for f in facts {
        let holders = paths.within(&ctx.threads, &f.entry.path);
        let thread_at = holders
            .iter()
            .filter_map(|t| by_id.get(t.thread_id.as_str()).copied())
            .map(activity_at)
            .max()
            .filter(|&ms| ms > 0);
        if let Some(at) = thread_at {
            out.insert(f.entry.path.clone(), at);
        } else if !f.entry.missing {
            ownerless.push(f.entry.path.clone());
        }
    }
    for (path, age) in folder_ages(ownerless, now).await {
        out.insert(path, now - age);
    }
    out
}

/// Why a rule reaches a worktree (step 1 of the plan).
pub enum Reason {
    Rule(String),
    /// `worktree_unchanged`: removed only when HEAD is in the default branch (step 2).
    Unchanged,
    /// `worktree_on_merge` (P5-07): pull request #n merged at that time; removed only when HEAD was
    /// committed by then (a branch that moved on after the merge keeps its worktree, step 2).
    Merged(std::num::NonZeroU32, Option<i64>),
}

/// A worktree a rule reached, waiting for its git checks (step 2 of the plan).
pub struct PendingCheck<'a> {
    pub facts: &'a WorktreeFacts,
    pub owner: Option<ThreadCard>,
    pub reason: Reason,
    /// Why it stays when the default-branch check answers no.
    pub no_rule: String,
    /// A deleted thread that a person can still restore worked here (#7237).
    pub restorable: bool,
}

impl PendingCheck<'_> {
    /// The checks of the old plan loop, in its order: the default-branch check, commits held
    /// elsewhere, then local changes (only when a snapshot does not cover them).
    pub async fn check(
        &self,
        git: &Git,
        repo: Option<&RepoFacts>,
        keep_when: &WorktreeKeepWhen,
        snapshot_covers: bool,
    ) -> Decision {
        let facts = self.facts;
        let keep = |why: String| Decision {
            facts: facts.clone(),
            owner: self.owner.clone(),
            remove: None,
            keep: why,
            merged_pr: None,
        };
        let reason = match &self.reason {
            Reason::Rule(r) => r.clone(),
            Reason::Merged(n, merged_at) => {
                let head = facts.head.as_deref().unwrap_or("HEAD");
                let args = ["show", "-s", "--format=%ct", head];
                let at =
                    crate::worktree::remove_core::line(git, &facts.entry.path, &args, 10).await;
                let at = at.and_then(|s| s.trim().parse::<i64>().ok());
                match (at, merged_at) {
                    (Some(at), Some(m)) if at * 1000 <= *m => {
                        format!("pull request #{n} was merged")
                    }
                    _ => return keep(format!("has commits after pull request #{n} merged")),
                }
            }
            Reason::Unchanged => match integrated_with_default(git, repo, facts).await {
                Some(true) => "no commits beyond the default branch".into(),
                Some(false) => "no commits beyond the project branch".into(),
                None => return keep(self.no_rule.clone()),
            },
        };
        // Only commits held elsewhere may go (v1: proof that the commits shipped).
        if commits_saved(git, repo, facts).await.is_none() {
            return keep("has commits on no remote or other branch".into());
        }
        // A removal's snapshot has no ignored files and is not filed under a deleted thread, so
        // restoring that thread would not bring them back.
        if self.restorable
            && let Some(changes) =
                local_changes(git, &facts.entry.path, &WorktreeKeepWhen::AnyLocalFiles).await
        {
            return keep(format!(
                "its deleted thread can still be restored and it {changes}"
            ));
        }
        // A snapshot covers local changes: no status read is needed to decide (the removal
        // still reads it before it snapshots and moves the worktree).
        if !snapshot_covers
            && let Some(changes) = local_changes(git, &facts.entry.path, keep_when).await
        {
            return keep(changes);
        }
        Decision {
            facts: facts.clone(),
            owner: self.owner.clone(),
            remove: Some(reason),
            keep: String::new(),
            merged_pr: match self.reason {
                Reason::Merged(n, _) => Some(n),
                _ => None,
            },
        }
    }
}

/// What one pass reads once per repository and every worktree check of it shares (lane WC R4).
/// `None` fields could not be read: each worktree then reads its own answer, as before.
#[derive(Default)]
pub struct RepoFacts {
    /// Branch tips (`refs/heads`): commit -> branch names.
    pub tips: Option<HashMap<String, Vec<String>>>,
    /// The pass's worktree HEADs whose commits are not all on a remote-tracking ref.
    pub not_on_remote: Option<std::collections::HashSet<String>>,
    /// Unresolved worktree HEADs proven in a single batch check not to be a strict ancestor of any
    /// local branch (`refs/heads`), avoiding per-worktree `git for-each-ref --contains` spawns.
    pub uncontained: std::collections::HashSet<String>,
    /// The ref `worktree_unchanged` compares with and whether it is the remote's default branch.
    pub default_target: tokio::sync::OnceCell<Option<(String, bool)>>,
}

impl RepoFacts {
    pub async fn read_all(git: &Git, pending: &[&PendingCheck<'_>]) -> HashMap<PathBuf, RepoFacts> {
        Self::read_all_for_repos_root(git, None, pending).await
    }

    pub async fn read_all_for_repos_root(
        git: &Git,
        managed_repos_root: Option<&Path>,
        pending: &[&PendingCheck<'_>],
    ) -> HashMap<PathBuf, RepoFacts> {
        let mut heads: HashMap<PathBuf, Vec<String>> = HashMap::new();
        for p in pending {
            let entry = heads.entry(p.facts.entry.repository.clone()).or_default();
            if let Some(head) = &p.facts.head
                && !entry.contains(head)
            {
                entry.push(head.clone());
            }
        }
        let mut out = HashMap::new();
        for (repository, heads) in heads {
            let repo_git = super::managed_repo::git_for_verified_repos_root(
                git,
                managed_repos_root,
                &repository,
            );
            let facts = RepoFacts::read(&repo_git, &repository, &heads).await;
            out.insert(repository, facts);
        }
        out
    }

    /// Two or three git calls: the branch tips, the remote-tracking tips, and (when there are
    /// any) which of `heads` have commits on no remote.
    pub async fn read(git: &Git, repository: &Path, heads: &[String]) -> RepoFacts {
        let tips = crate::worktree::remove_core::line(
            git,
            repository,
            &[
                "for-each-ref",
                "--format=%(objectname) %(refname:short)",
                "refs/heads",
            ],
            30,
        )
        .await
        .map(|out| {
            let mut tips: HashMap<String, Vec<String>> = HashMap::new();
            for line in out.lines() {
                if let Some((sha, name)) = line.split_once(' ') {
                    tips.entry(sha.to_string())
                        .or_default()
                        .push(name.to_string());
                }
            }
            tips
        });
        let remote_tips = crate::worktree::remove_core::line(
            git,
            repository,
            &["for-each-ref", "--format=%(objectname)", "refs/remotes"],
            30,
        )
        .await;
        let not_on_remote: Option<std::collections::HashSet<String>> = match remote_tips {
            None => None,
            // No remote-tracking ref: no commit is on a remote.
            Some(r) if r.trim().is_empty() => Some(heads.iter().cloned().collect()),
            // `rev-list --count <head> --not --remotes` is 0 exactly when <head> is not among the
            // commits reachable from the heads but from no remote-tracking ref.
            Some(r) => {
                let mut stdin: String = heads.iter().map(|h| format!("{h}\n")).collect();
                for tip in r.lines().map(str::trim).filter(|t| !t.is_empty()) {
                    stdin.push_str(&format!("^{tip}\n"));
                }
                rev_list_stdin(git, repository, stdin).await.map(|out| {
                    let listed: std::collections::HashSet<&str> =
                        out.lines().map(str::trim).collect();
                    heads
                        .iter()
                        .filter(|h| listed.contains(h.as_str()))
                        .cloned()
                        .collect()
                })
            }
        };
        let unresolved_heads: Vec<String> = match (&tips, &not_on_remote) {
            (Some(tip_map), Some(not_on)) => heads
                .iter()
                .filter(|h| {
                    not_on.contains(*h) && tip_map.get(*h).is_none_or(|names| names.len() < 2)
                })
                .cloned()
                .collect(),
            (Some(tip_map), None) => heads
                .iter()
                .filter(|h| tip_map.get(*h).is_none_or(|names| names.len() < 2))
                .cloned()
                .collect(),
            (None, _) => Vec::new(),
        };
        let uncontained = if unresolved_heads.len() >= 2 {
            find_independent_uncontained_heads(git, repository, &unresolved_heads).await
        } else {
            std::collections::HashSet::new()
        };
        RepoFacts {
            tips,
            not_on_remote,
            uncontained,
            default_target: tokio::sync::OnceCell::new(),
        }
    }
}

/// `git rev-list --stdin` (revisions and `^` exclusions on stdin), complete or `None`.
pub async fn rev_list_stdin(git: &Git, repository: &Path, stdin: String) -> Option<String> {
    let out = git
        .run(
            "worktree.cleanup",
            repository,
            &["rev-list", "--stdin"],
            crate::worktree::git::GitOptions {
                allow_non_zero_exit: true,
                timeout: Some(std::time::Duration::from_secs(60)),
                stdin: Some(stdin),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if !out.success() {
        return None;
    }
    crate::worktree::git::complete("worktree.cleanup", repository, &out).ok()?;
    Some(out.stdout)
}

/// `inventory::saved_by(with_ahead(..))`, answered from the repository's facts when they
/// decide it: every commit on a remote (HEAD reachable from a remote-tracking ref), or HEAD is the
/// tip of another branch. Anything else reads what that worktree needs, as before.
pub async fn commits_saved(
    git: &Git,
    repo: Option<&RepoFacts>,
    facts: &WorktreeFacts,
) -> Option<String> {
    let Some(repo) = repo else {
        return saved_by(git, &with_ahead(git, facts).await).await;
    };
    let mut known = facts.clone();
    if known.entry.ahead_count.is_none()
        && let (Some(head), Some(not_on_remote)) = (&facts.head, &repo.not_on_remote)
        && !not_on_remote.contains(head)
    {
        known.entry.ahead_count = Some(0);
    }
    if known.entry.ahead_count == Some(0) {
        return saved_by(git, &known).await;
    }
    if let (Some(head), Some(tips)) = (&facts.head, &repo.tips)
        && let Some(other) = tips.get(head).and_then(|names| {
            names
                .iter()
                .filter(|n| Some(n.as_str()) != facts.entry.branch.as_deref())
                .min()
        })
    {
        return Some(format!("its commits are on branch {other}"));
    }
    // When `not_on_remote` could not be computed for the pass, check remote reachability before
    // concluding that an uncontained head has unsaved commits (matches GOAT 1 `savedBy`).
    if repo.not_on_remote.is_none() && known.entry.ahead_count.is_none() {
        known = with_ahead(git, &known).await;
        if known.entry.ahead_count == Some(0) {
            return saved_by(git, &known).await;
        }
    }
    if let Some(head) = &facts.head
        && repo.uncontained.contains(head)
    {
        return None;
    }
    saved_by(git, &known).await
}

/// What a cleanup command answers: the latest finished report and the run it started or joined.
pub type CommandAnswer = (Option<StorageCleanupReport>, Option<StorageCleanupRun>);

/// Priority order for report entries before truncating to [`MAX_ENTRIES`] (v1
/// `storageCleanup.ts:1060-1067`): failures first, then removals, then planned or ownerless kept
/// worktrees, then other kept worktrees.
pub fn entry_priority(entry: &StorageCleanupReportEntry) -> u8 {
    match entry.outcome {
        StorageCleanupOutcome::Failed => 0,
        StorageCleanupOutcome::Removed => 1,
        StorageCleanupOutcome::Kept => {
            if entry.planned == Some(true) || entry.thread_id.is_none() {
                2
            } else {
                3
            }
        }
        StorageCleanupOutcome::Unknown(_) => 0,
    }
}

/// How the run behind `done` ended; an error when it stopped without an outcome.
pub async fn wait_for(mut done: tokio::sync::watch::Receiver<Option<RunOutcome>>) -> RunOutcome {
    loop {
        if let Some(outcome) = done.borrow_and_update().clone() {
            return outcome;
        }
        if done.changed().await.is_err() {
            return done.borrow().clone().unwrap_or_else(|| Err(STOPPED.into()));
        }
    }
}

/// Aborts the progress ticker when the run ends (or its task is dropped).
pub struct AbortOnDrop(pub tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One pass's result before the run's report is made: every entry (not yet cut to
/// [MAX_ENTRIES]) and the preview it showed.
pub struct Pass {
    pub trigger: StorageCleanupTrigger,
    pub entries: Vec<StorageCleanupReportEntry>,
    pub preview: Option<WorktreeCleanupPreview>,
}

impl Pass {
    /// This pass after `self`, an earlier pass of the same run: the later pass decides every
    /// worktree it saw again (one entry per path, the later one wins); removals and failures of the
    /// earlier pass for worktrees it did not see again stay (a removed worktree is gone).
    pub fn then(self, later: Pass) -> Pass {
        let key = |e: &StorageCleanupReportEntry| e.path.as_ref().map(|p| p.0.clone());
        let seen: std::collections::HashSet<Option<String>> =
            later.entries.iter().map(key).collect();
        let mut entries: Vec<StorageCleanupReportEntry> = self
            .entries
            .into_iter()
            .filter(|e| e.outcome != StorageCleanupOutcome::Kept && !seen.contains(&key(e)))
            .collect();
        entries.extend(later.entries);
        Pass {
            trigger: later.trigger,
            entries,
            preview: later.preview,
        }
    }

    /// The run's report: counts from every entry, then the entries ordered and cut.
    pub fn report(&self, started: i64, run_id: &str) -> StorageCleanupReport {
        let mut counts = StorageCleanupCounts {
            removed: 0,
            kept: 0,
            failed: 0,
        };
        for e in &self.entries {
            match e.outcome {
                StorageCleanupOutcome::Removed => counts.removed += 1,
                StorageCleanupOutcome::Kept => counts.kept += 1,
                _ => counts.failed += 1,
            }
        }
        let mut entries = self.entries.clone();
        entries.sort_by_key(entry_priority);
        let omitted = entries.len().saturating_sub(MAX_ENTRIES) as u64;
        entries.truncate(MAX_ENTRIES);
        StorageCleanupReport {
            trigger: self.trigger.clone(),
            started_at: iso(started),
            finished_at: iso(now_ms()),
            entries,
            counts,
            omitted_count: omitted,
            bytes_freed: self
                .entries
                .iter()
                .filter(|e| e.outcome == StorageCleanupOutcome::Removed)
                .filter_map(|e| e.bytes)
                .sum(),
            worktree_preview: self.preview.clone(),
            run_id: Some(CleanupRunId(run_id.to_string())),
        }
    }
}

#[cfg(test)]
#[path = "cleanup_core_tests.rs"]
mod tests;
