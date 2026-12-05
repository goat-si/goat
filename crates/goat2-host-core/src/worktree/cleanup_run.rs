//! The storage cleanup run for worktrees (C5-37 `run_storage_cleanup`,
//! `respond_worktree_cleanup_preview`; P5-W A2b).
//!
//! Lifted from v1 `apps/server/src/storageCleanup.ts` @ `916b5ccc1b2` (`cleanWorktrees` :470-820),
//! `storageCleanupRetention.ts` (`rankWorktrees`, `retentionReason`, `storageCleanupActivityAt`),
//! `storageCleanupPolicy.ts` (`worktreeCleanupEnabled`) and the first-run preview of
//! `worktreeSnapshots/WorktreeCleanupPreviewState*.ts`, with the owner's GOAT 2 decisions
//! (PRD part5/parallel-worktrees, decisions 2026-12-01): dirty worktrees are removed after a
//! verified snapshot (the removal core, `worktree/removal.rs`); pinned threads, threads in progress
//! and worktrees no thread uses that are younger than 1 hour are always kept; candidates beyond the
//! keep count are ranked by their threads' last activity (worktrees no thread uses by their folder's
//! age); the first run (and any run whose planned set grows) is a preview that removes nothing
//! until a person saw it a day ago or confirmed it.
//!
//! Differences from v1, also in `docs/PROVENANCE.md`: PR merge status is not wired into
//! `worktree_on_merge` yet, so `worktree_on_merge` fails closed (never matching a fresh zero-commit
//! branch via `merge-base --is-ancestor`, which belongs to `worktree_unchanged`); no terminal or
//! other-GOAT-home bindings yet; `bytes` stays null until the size measurement slice.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use goat2_contracts::storage_cleanup::{
    CleanupPath, CleanupPreviewId, CleanupPreviewResponse, CleanupText, StorageCleanupCounts,
    StorageCleanupKind, StorageCleanupOutcome, StorageCleanupReport, StorageCleanupReportEntry,
    StorageCleanupTrigger, WorktreeCleanup, WorktreeCleanupPreview, WorktreeCleanupRules,
    WorktreeKeepWhen,
};
use goat2_contracts::{IsoDateTime, ThreadCard};
use serde::{Deserialize, Serialize};

use super::git::Git;
use super::inventory::{
    InventoryContext, WorktreeFacts, contains_project, host_context, saved_by, scan_with,
    threads_within, with_ahead,
};
use super::removal::{RemovalInput, RemovalOutcome, remove};

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
/// The report keeps at most this many entries (C5-37); the rest are counted in omittedCount.
const MAX_ENTRIES: usize = 200;
/// Retained trash is kept 7 days, never removed younger than 1 hour (owner, removal decision).
const TRASH_DAYS_MS: i64 = 7 * DAY_MS;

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

fn now_ms() -> i64 {
    super::snapshot::now_ms()
}

fn iso(ms: i64) -> IsoDateTime {
    IsoDateTime(
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap_or_default()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
}

fn ms_of(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.timestamp_millis())
}

fn text(s: impl Into<String>) -> CleanupText {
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
fn activity_at(card: &ThreadCard) -> i64 {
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
}

/// How long ago a worktree no thread names was last used. The newest change time among the
/// folder itself, its Git admin files (HEAD, index, logs/HEAD: any checkout, commit or add), and
/// its entries a few levels down (a file edited in a subfolder changes neither the root's mtime
/// nor Git's files; cc-03 P3 on 1c79b2e9ec9). The walk is bounded (depth and entries), skips
/// symlinks and the usual build/dependency folders, and only ever makes the worktree look newer,
/// which keeps it (the safe side).
fn folder_age_ms(path: &Path, now: i64) -> Option<i64> {
    const DEPTH: usize = 3;
    const ENTRIES: usize = 5_000;
    const SKIP: &[&str] = &[".git", "node_modules", "target", ".venv", "dist", "build"];
    fn ms(meta: &std::fs::Metadata) -> Option<i64> {
        let at = meta.modified().ok()?;
        Some(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64)
    }
    let root = std::fs::symlink_metadata(path).ok()?;
    let mut newest = ms(&root)?;
    // The admin dir named by the worktree's `.git` file (`gitdir: <common>/worktrees/<id>`).
    if let Ok(text) = std::fs::read_to_string(path.join(".git"))
        && let Some(dir) = text.trim().strip_prefix("gitdir:")
    {
        let admin = path.join(dir.trim());
        for f in ["HEAD", "index", "logs/HEAD"] {
            if let Some(at) = std::fs::metadata(admin.join(f)).ok().as_ref().and_then(ms) {
                newest = newest.max(at);
            }
        }
    }
    let mut seen = 0usize;
    let mut stack = vec![(path.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > ENTRIES {
                return Some(now - newest);
            }
            // DirEntry::metadata does not follow symlinks.
            let Ok(meta) = entry.metadata() else { continue };
            if let Some(at) = ms(&meta) {
                newest = newest.max(at);
            }
            let name = entry.file_name();
            if meta.is_dir()
                && depth + 1 < DEPTH
                && !SKIP.iter().any(|s| name == std::ffi::OsStr::new(s))
            {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    Some(now - newest)
}

/// Contract rule (`goat2-contracts/src/storage_cleanup.rs:2`): an unknown keep policy from a newer
/// build reads as `any-local-files` (fail closed).
fn keep_any_local_files(keep_when: &WorktreeKeepWhen) -> bool {
    matches!(
        keep_when,
        WorktreeKeepWhen::AnyLocalFiles | WorktreeKeepWhen::Unknown(_)
    )
}

/// v1 `localChangesReason` (storageCleanup.ts:398-437), the GOAT 2 way for any-local-files: build
/// output folders and `.worktreeinclude` copies are not "local files" (PRD decision).
async fn local_changes(git: &Git, path: &Path, keep_when: &WorktreeKeepWhen) -> Option<String> {
    let untracked = if matches!(keep_when, WorktreeKeepWhen::TrackedChanges) {
        "--untracked-files=no"
    } else {
        "--untracked-files=all"
    };
    let status = super::remove_host::line(
        git,
        path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--ignore-submodules=none",
            untracked,
        ],
        30,
    )
    .await;
    let Some(status) = status else {
        return Some("its status could not be read".into());
    };
    let records: Vec<&str> = status.split('\0').filter(|r| !r.is_empty()).collect();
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
    if count > 0 {
        return Some(format!(
            "has uncommitted changes ({count} {})",
            if count == 1 { "file" } else { "files" }
        ));
    }
    if !keep_any_local_files(keep_when) {
        return None;
    }
    // Fail closed if ignored local files cannot be read (never assume clean on git failure).
    let Some(ignored) = super::remove_host::line(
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
        30,
    )
    .await
    else {
        return Some("its local files could not be read".into());
    };
    let build = super::include::REFUSED_FOLDERS;
    let configured_outputs = super::symlinks::load_project_build_outputs(path).paths;
    let local = ignored.split('\0').filter(|e| !e.is_empty()).any(|e| {
        let trimmed = e.trim_end_matches('/');
        let first = trimmed.split('/').next().unwrap_or("");
        let is_builtin = build.iter().any(|b| b.eq_ignore_ascii_case(first));
        let is_configured =
            super::symlinks::matches_configured_build_output(trimmed, &configured_outputs)
                .is_some();
        !is_builtin && !is_configured
    });
    local.then(|| "has local files git ignores".to_string())
}

/// Whether HEAD is already in the default branch (used strictly by `worktree_unchanged` on settled
/// or archived threads, matching v1 `storageCleanupShipping.ts:34-43`): `Some(true)` when in the
/// remote's default branch, `Some(false)` when the repo has no remotes and HEAD is in the project
/// checkout's current branch, and `None` when not integrated or unreadable (fail closed).
async fn integrated_with_default(git: &Git, facts: &WorktreeFacts) -> Option<bool> {
    let repo = &facts.entry.repository;
    let head = facts.head.as_deref()?;
    let raw_remotes = super::remove_host::line(git, repo, &["remote"], 10).await?;
    let remotes: Vec<String> = raw_remotes
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .collect();
    if remotes.is_empty() {
        let project_ref =
            super::remove_host::line(git, repo, &["symbolic-ref", "--quiet", "HEAD"], 10).await?;
        let project_ref = project_ref.trim();
        if project_ref.is_empty() {
            return None;
        }
        return super::remove_host::line(
            git,
            repo,
            &["merge-base", "--is-ancestor", head, project_ref],
            15,
        )
        .await
        .map(|_| false);
    }
    let remote = super::create::primary_remote(&remotes)?;
    let default = super::remove_host::remote_default_branch(git, repo, &remote).await?;
    super::remove_host::line(
        git,
        repo,
        &[
            "merge-base",
            "--is-ancestor",
            head,
            &format!("refs/remotes/{remote}/{default}"),
        ],
        15,
    )
    .await
    .map(|_| true)
}

/// Computes `folder_age_ms` for a batch of worktree paths on a blocking thread so the async runtime
/// never stalls walking directories.
async fn folder_ages(paths: Vec<PathBuf>, now: i64) -> HashMap<PathBuf, i64> {
    if paths.is_empty() {
        return HashMap::new();
    }
    tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .filter_map(|p| folder_age_ms(&p, now).map(|age| (p, age)))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Last-used timestamps (epoch ms) for scanned worktrees: newest bound-thread activity when a
/// thread owns it, otherwise the worktree folder's newest change time (non-missing only).
pub(crate) async fn last_used_times(
    facts: &[WorktreeFacts],
    ctx: &InventoryContext,
    cards: &[ThreadCard],
    now: i64,
) -> HashMap<PathBuf, i64> {
    let by_id: HashMap<&str, &ThreadCard> = cards.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut out = HashMap::new();
    let mut ownerless = Vec::new();
    for f in facts {
        let holders = threads_within(&ctx.threads, &f.entry.path);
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

/// Plans every managed linked worktree in `facts` (v1 `cleanWorktrees`'s decision part) without
/// re-scanning git: used by both [`plan`] and `inventory::host_list_worktrees`.
pub(crate) async fn plan_facts(
    host: &crate::core::Host,
    git: &Git,
    ctx: &InventoryContext,
    facts: &[WorktreeFacts],
    rules: &WorktreeCleanupRules,
    now: i64,
) -> Vec<Decision> {
    let cards = host.inner.store.cards();
    let by_id: HashMap<&str, &ThreadCard> = cards.iter().map(|c| (c.id.as_str(), c)).collect();
    let live = live_threads(host);
    let candidates: Vec<&WorktreeFacts> = facts
        .iter()
        .filter(|f| !f.entry.main && f.entry.managed && !f.entry.missing)
        .collect();
    let ownerless_paths: Vec<PathBuf> = candidates
        .iter()
        .filter(|f| {
            threads_within(&ctx.threads, &f.entry.path)
                .iter()
                .all(|t| !by_id.contains_key(t.thread_id.as_str()))
        })
        .map(|f| f.entry.path.clone())
        .collect();
    let ages = folder_ages(ownerless_paths, now).await;
    // v1 rankWorktrees: newest activity first; a worktree no thread uses ranks by its folder's age.
    let mut ranked: Vec<(PathBuf, i64)> = candidates
        .iter()
        .map(|f| {
            let holders = threads_within(&ctx.threads, &f.entry.path);
            let at = holders
                .iter()
                .filter_map(|t| by_id.get(t.thread_id.as_str()).copied())
                .map(activity_at)
                .max()
                .unwrap_or_else(|| now - ages.get(&f.entry.path).copied().unwrap_or(0));
            (f.entry.path.clone(), at)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let rank_of: HashMap<PathBuf, usize> = ranked
        .iter()
        .enumerate()
        .map(|(i, (p, _))| (p.clone(), i))
        .collect();
    let snapshot_covers =
        rules.worktree_snapshot_changes && !keep_any_local_files(&rules.worktree_keep_when);
    let mut out = Vec::new();
    for facts in candidates {
        let holders = threads_within(&ctx.threads, &facts.entry.path);
        let owners: Vec<&ThreadCard> = holders
            .iter()
            .filter_map(|t| by_id.get(t.thread_id.as_str()).copied())
            .collect();
        let owner = owners.first().map(|c| (*c).clone());
        let keep = |why: &str| Decision {
            facts: facts.clone(),
            owner: owner.clone(),
            remove: None,
            keep: why.to_string(),
        };
        if owners.len() > 1 {
            out.push(keep(&format!("shared by {} threads", owners.len())));
            continue;
        }
        if owners.iter().any(|c| c.pinned_at.is_some()) {
            out.push(keep("thread is pinned"));
            continue;
        }
        if holders.iter().any(|t| t.busy) || holders.iter().any(|t| live.contains(&t.thread_id)) {
            out.push(keep("thread is running or has pending work"));
            continue;
        }
        if facts.holds_project {
            out.push(keep("contains a project checkout"));
            continue;
        }
        let rank = rank_of.get(&facts.entry.path).copied();
        let reason: Option<String> = match owners.first() {
            // No thread uses it (its thread was deleted, or made by hand): never younger than 1 h.
            None => {
                let age = ages.get(&facts.entry.path).copied().unwrap_or(0);
                if age < HOUR_MS {
                    out.push(keep("made less than an hour ago and no thread uses it"));
                    continue;
                }
                if rules.worktree_on_delete {
                    Some("no thread uses it".into())
                } else if rules
                    .worktree_keep_recent
                    .is_some_and(|k| rank.is_some_and(|r| r >= k as usize))
                {
                    Some(format!(
                        "beyond the most recent {} worktrees",
                        rules.worktree_keep_recent.unwrap_or(0)
                    ))
                } else {
                    None
                }
            }
            Some(card) => {
                let activity = activity_at(card);
                let old = rules
                    .worktree_after_days
                    .is_some_and(|d| activity < now - i64::from(d) * DAY_MS);
                let settled_for = card
                    .settled_at
                    .as_deref()
                    .and_then(ms_of)
                    .map(|s| now - s.max(activity));
                let settled = settled_for.is_some_and(|f| {
                    rules
                        .worktree_settled_after_days
                        .is_some_and(|d| f >= i64::from(d) * DAY_MS)
                });
                let unchanged_applies = rules.worktree_unchanged
                    && (card.settled_at.is_some() || card.archived_at.is_some());
                if old {
                    Some(format!("inactive for {} days", (now - activity) / DAY_MS))
                } else if settled {
                    Some(format!(
                        "settled for {} days",
                        settled_for.unwrap_or(0) / DAY_MS
                    ))
                } else if card.archived_at.is_some() && rules.worktree_on_archive {
                    Some("thread was archived".into())
                } else if let Some(k) = rules.worktree_keep_recent
                    && rank.is_some_and(|r| r >= k as usize)
                {
                    Some(format!("beyond the most recent {k} worktrees"))
                } else if unchanged_applies {
                    // `worktree_on_merge` fails closed until PR merge status is wired from Forge:
                    // plain `merge-base --is-ancestor` matches brand-new zero-commit worktrees
                    // branched from origin/<default> and belongs strictly to `worktree_unchanged`
                    // (v1 storageCleanup.ts:681-724).
                    integrated_with_default(git, facts).await.map(|remote| {
                        if remote {
                            "no commits beyond the default branch"
                        } else {
                            "no commits beyond the project branch"
                        }
                        .into()
                    })
                } else {
                    None
                }
            }
        };
        let Some(reason) = reason else {
            let why = match (owners.first(), rules.worktree_after_days) {
                (Some(card), Some(d)) => format!(
                    "inactive for {} of {d} days",
                    (now - activity_at(card)).max(0) / DAY_MS
                ),
                (Some(card), None)
                    if rules.worktree_unchanged
                        && card.settled_at.is_none()
                        && card.archived_at.is_none() =>
                {
                    "not settled".into()
                }
                _ => "no rule applies".into(),
            };
            out.push(keep(&why));
            continue;
        };
        // Only commits held elsewhere may go (v1: proof that the commits shipped). An unprobed
        // plan reads the commits on no remote here, for this worktree only (#3757).
        if saved_by(git, &with_ahead(git, facts).await).await.is_none() {
            out.push(keep("has commits on no remote or other branch"));
            continue;
        }
        if let Some(changes) =
            local_changes(git, &facts.entry.path, &rules.worktree_keep_when).await
            && !snapshot_covers
        {
            out.push(keep(&changes));
            continue;
        }
        out.push(Decision {
            facts: facts.clone(),
            owner: owner.clone(),
            remove: Some(reason),
            keep: String::new(),
        });
    }
    out
}

/// Plans every managed linked worktree of the projects' repositories (v1 `cleanWorktrees`'s
/// decision part): which would be removed now and why, and why the others stay.
/// The scan reads no worktree's status (GOAT 1 #3757 / PR #4032): the rules decide from the
/// threads and folder ages, and only a worktree they reach reads its commits and local changes.
pub async fn plan(
    host: &crate::core::Host,
    rules: &WorktreeCleanupRules,
    now: i64,
) -> Result<Vec<Decision>, String> {
    let git = Git::default();
    let ctx = host_context(host).map_err(|e| e.to_string())?;
    let facts = scan_with(&git, &ctx, None, false)
        .await
        .map_err(|e| e.to_string())?;
    Ok(plan_facts(host, &git, &ctx, &facts, rules, now).await)
}

/// The first-run preview's state (v1 WorktreeCleanupPreviewState), kept in
/// `<data dir>/worktree-cleanup-preview.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewState {
    pub id: String,
    pub planned: Vec<String>,
    pub started_at: i64,
    pub seen_at: Option<i64>,
    pub confirmed: bool,
}

fn preview_file(data_dir: &Path) -> PathBuf {
    data_dir.join("worktree-cleanup-preview.json")
}

fn read_preview(data_dir: &Path) -> Option<PreviewState> {
    std::fs::read(preview_file(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

fn write_preview(data_dir: &Path, state: &PreviewState) -> Result<(), String> {
    use std::io::Write;
    let file = preview_file(data_dir);
    let tmp = file.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    super::snapshot::sync_dir_after_rename(data_dir);
    Ok(())
}

fn preview_wire(state: &PreviewState) -> WorktreeCleanupPreview {
    WorktreeCleanupPreview {
        id: CleanupPreviewId(state.id.clone()),
        planned_count: state.planned.len() as u64,
        started_at: iso(state.started_at),
        seen_at: state.seen_at.map(iso),
        // v1: a day after the preview was seen.
        activates_at: state.seen_at.map(|s| iso(s + DAY_MS)),
        requires_confirmation: false,
    }
}

/// Whether the preview lets these planned removals go now, and the preview to show otherwise.
fn gate(
    data_dir: &Path,
    planned: &[String],
    now: i64,
) -> Result<Option<WorktreeCleanupPreview>, String> {
    let current = read_preview(data_dir);
    if let Some(state) = &current {
        // A planned set the preview already covers: allowed once confirmed or a day after seen.
        let covered = planned.iter().all(|p| state.planned.contains(p));
        if covered && (state.confirmed || state.seen_at.is_some_and(|s| now >= s + DAY_MS)) {
            return Ok(None);
        }
        if covered {
            return Ok(Some(preview_wire(state)));
        }
    }
    // A first or larger planned set starts a new preview.
    let mut sorted = planned.to_vec();
    sorted.sort();
    let id = {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(sorted.join("\n").as_bytes());
        digest
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let state = PreviewState {
        id,
        planned: sorted,
        started_at: now,
        seen_at: None,
        confirmed: false,
    };
    write_preview(data_dir, &state)?;
    Ok(Some(preview_wire(&state)))
}

/// v1 `respondPreview`: "seen" starts the one-day wait, "confirm" allows removal now. A response
/// for another preview id is ignored (the planned set changed since). Holds the host's cleanup
/// lock (`run_lock`) while it reads and writes the preview file; call it on a blocking thread.
pub fn respond(
    data_dir: &Path,
    run_lock: &tokio::sync::Mutex<()>,
    preview_id: &str,
    response: &CleanupPreviewResponse,
) -> Result<Answer, String> {
    let _run = run_lock.blocking_lock();
    let Some(mut state) = read_preview(data_dir) else {
        return Ok(Answer::Stale);
    };
    if state.id != preview_id {
        return Ok(Answer::Stale);
    }
    match response {
        CleanupPreviewResponse::Seen => {
            if state.seen_at.is_some() {
                return Ok(Answer::Repeat);
            }
            state.seen_at = Some(now_ms());
        }
        CleanupPreviewResponse::Confirm => {
            if state.confirmed {
                return Ok(Answer::Repeat);
            }
            state.confirmed = true;
        }
    }
    write_preview(data_dir, &state)?;
    Ok(Answer::Changed)
}

/// The `respond_worktree_cleanup_preview` command (v1 StorageCleanup.respondPreview,
/// storageCleanup.ts:1078-1096 @916b5ccc1b2). While the preview setting is off a response changes
/// nothing (a preview left from when it was on can't approve or start anything). An answered
/// "confirm" runs now (a repeated one too: the person asked for the run). A first "seen" runs a
/// sweep that republishes the preview with its new start time (it removes nothing unless the
/// preview already allows it, as v1's requestSweep); a repeated "seen" changes nothing and runs
/// nothing (lane E P3: no extra scans). The answer is the latest report.
pub async fn respond_and_publish(
    host: &crate::core::Host,
    preview_id: String,
    response: CleanupPreviewResponse,
) -> Result<Option<StorageCleanupReport>, String> {
    let latest = || host.inner.storage_cleanup.latest().map(|r| (*r).clone());
    if !host
        .inner
        .settings
        .get()
        .storage_cleanup
        .worktree_cleanup_preview
    {
        return Ok(latest());
    }
    let confirm = matches!(response, CleanupPreviewResponse::Confirm);
    let data_dir = host.inner.opts.data_dir.clone();
    let lock = host.inner.storage_cleanup.run_lock();
    let answer =
        tokio::task::spawn_blocking(move || respond(&data_dir, &lock, &preview_id, &response))
            .await
            .map_err(|e| e.to_string())??;
    if answer == Answer::Stale || (answer == Answer::Repeat && !confirm) {
        return Ok(latest());
    }
    if confirm {
        return Box::pin(run(host, StorageCleanupTrigger::Manual))
            .await
            .map(Some);
    }
    // "seen" is saved; a failed republish only leaves the older report showing.
    match Box::pin(run(host, StorageCleanupTrigger::Automatic)).await {
        Ok(report) => Ok(Some(report)),
        Err(e) => {
            tracing::warn!(error = %e, "cleanup sweep after a seen preview failed");
            Ok(latest())
        }
    }
}

/// Retained trash older than 7 days goes (never younger than 1 hour).
fn expire_trash(trash_root: &Path, now: i64) {
    let Ok(entries) = std::fs::read_dir(trash_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Aged by the move time in the name (removal.rs move_aside: <name>-<UTC stamp>-<id>), never
        // by the folder's mtime: a rename keeps it, so an inactive worktree would look weeks old the
        // moment it was moved (cc-03 P1 on 1c79b2e9ec9). A name without a stamp is never removed.
        let Some(moved_at) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(moved_at_ms)
        else {
            continue;
        };
        if now - moved_at > TRASH_DAYS_MS.max(HOUR_MS)
            && let Err(e) = std::fs::remove_dir_all(&path)
        {
            tracing::warn!(path = %path.display(), error = %e, "could not remove expired worktree trash");
        }
    }
}

/// The move time in a trash entry's name: `<name>-<YYYYMMDDTHHMMSSZ>-<8 hex>`.
fn moved_at_ms(name: &str) -> Option<i64> {
    let mut parts = name.rsplitn(3, '-');
    let id = parts.next()?;
    let stamp = parts.next()?;
    parts.next()?;
    if id.len() != 8 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let at = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ").ok()?;
    Some(at.and_utc().timestamp_millis())
}

/// Threads whose agent may still use a folder: busy, an active run, live subagents, or an open
/// agent session (plan and the last check before each move use the same set).
fn live_threads(host: &crate::core::Host) -> Vec<String> {
    host.inner
        .runtime
        .lock()
        .expect("runtime")
        .iter()
        .filter(|(_, rt)| {
            rt.busy || rt.active_run.is_some() || rt.live_subagents > 0 || rt.session_alive
        })
        .map(|(id, _)| id.as_str().to_string())
        .collect()
}

/// Priority order for report entries before truncating to [`MAX_ENTRIES`] (v1
/// `storageCleanup.ts:1060-1067`): failures first, then removals, then planned or ownerless kept
/// worktrees, then other kept worktrees.
fn entry_priority(entry: &StorageCleanupReportEntry) -> u8 {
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

/// Start the automatic storage cleanup schedule (v1 `Schedule.spaced("1 hour")` + coalesced
/// `requestSweep` worker, `storageCleanup.ts:1110-1155`). Never sweeps at `t = 0` so startup stays
/// fast and tests are not raced; stops cleanly when the host drops or shuts down.
pub(crate) fn start_schedule(host: &crate::core::Host) {
    let weak: Weak<crate::core::Inner> = Arc::downgrade(&host.inner);
    let every = host.inner.opts.storage_cleanup_sweep;
    let wake = host.inner.storage_cleanup.wake();
    let task = tokio::spawn(async move {
        let mut tick = every.map(|d| {
            let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + d, d);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval
        });
        loop {
            tokio::select! {
                _ = async {
                    match tick.as_mut() {
                        Some(interval) => {
                            interval.tick().await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                } => {}
                _ = wake.notified() => {}
            }
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let host = crate::core::Host { inner };
            if host.is_shutting_down() {
                return;
            }
            let settings = host.inner.settings.get();
            let active = rules(&settings).is_some()
                || settings.storage_cleanup.worktree_snapshot_days.is_some();
            if active && let Err(e) = run(&host, StorageCleanupTrigger::Automatic).await {
                tracing::warn!(error = %e, "scheduled storage cleanup sweep failed");
            }
            drop(host);
        }
    });
    host.track(&task);
}

/// One cleanup run: plan, then (when the preview allows) remove each planned worktree with the
/// snapshot + rename-to-trash core, and publish the report.
pub async fn run(
    host: &crate::core::Host,
    trigger: StorageCleanupTrigger,
) -> Result<StorageCleanupReport, String> {
    let lock = host.inner.storage_cleanup.run_lock();
    let _run = lock.lock().await;
    let started = now_ms();
    let settings = host.inner.settings.get();
    let preview_setting = settings.storage_cleanup.worktree_cleanup_preview;
    let data_dir = host.inner.opts.data_dir.clone();
    let trash_root = data_dir.join("trash").join("worktrees");
    let git = Git::default();
    if let Some(days) = settings.storage_cleanup.worktree_snapshot_days {
        host.inner
            .worktree_snapshots
            .expire(&git, started, days)
            .await;
    }
    let trash_for_expire = trash_root.clone();
    let _ = tokio::task::spawn_blocking(move || expire_trash(&trash_for_expire, started)).await;
    let mut entries = Vec::new();
    let mut counts = StorageCleanupCounts {
        removed: 0,
        kept: 0,
        failed: 0,
    };
    let mut preview = None;
    if let Some(rules) = rules(&settings) {
        let snapshot_covers =
            rules.worktree_snapshot_changes && !keep_any_local_files(&rules.worktree_keep_when);
        let decisions = plan(host, &rules, started).await?;
        let planned: Vec<String> = decisions
            .iter()
            .filter(|d| d.remove.is_some())
            .map(|d| d.facts.entry.path.to_string_lossy().into_owned())
            .collect();
        preview = if preview_setting && !planned.is_empty() {
            let dir = data_dir.clone();
            let p = planned.clone();
            tokio::task::spawn_blocking(move || gate(&dir, &p, started))
                .await
                .map_err(|e| e.to_string())??
        } else {
            None
        };
        for d in decisions {
            let entry =
                |outcome: StorageCleanupOutcome, reason: String| StorageCleanupReportEntry {
                    kind: StorageCleanupKind::Worktree,
                    outcome,
                    reason: text(reason),
                    path: Some(CleanupPath(
                        d.facts.entry.path.to_string_lossy().into_owned(),
                    )),
                    project_path: Some(CleanupPath(
                        d.facts.entry.repository.to_string_lossy().into_owned(),
                    )),
                    thread_id: d.owner.as_ref().map(|c| c.id.clone()),
                    thread_title: d.owner.as_ref().map(|c| text(c.title.clone())),
                    bytes: None,
                    files: None,
                    snapshot_ref: None,
                    planned: None,
                };
            let Some(reason) = d.remove.clone() else {
                counts.kept += 1;
                entries.push(entry(StorageCleanupOutcome::Kept, d.keep.clone()));
                continue;
            };
            if preview.is_some() {
                counts.kept += 1;
                let mut e = entry(
                    StorageCleanupOutcome::Kept,
                    format!("Will be cleaned up once cleanup starts: {reason}"),
                );
                e.planned = Some(true);
                entries.push(e);
                continue;
            }
            let path = d.facts.entry.path.clone();
            let expected_managed = match super::managed_record::load(&host.inner.opts.data_dir) {
                Ok(records) => records
                    .into_iter()
                    .find(|r| super::managed_record::matches_path(r, &path)),
                Err(_) => {
                    counts.kept += 1;
                    entries.push(entry(
                        StorageCleanupOutcome::Kept,
                        "cannot read managed worktree ownership".into(),
                    ));
                    continue;
                }
            };
            let expected_head = d.facts.head.clone();
            let expected_owner = d.owner.as_ref().map(|c| c.id.as_str().to_string());
            let input = RemovalInput {
                thread_id: d
                    .owner
                    .as_ref()
                    .map(|c| c.id.as_str().to_string())
                    .unwrap_or_else(|| "worktree".into()),
                project_id: d
                    .owner
                    .as_ref()
                    .and_then(|c| c.project_id.as_ref().map(|p| p.as_str().to_string())),
                worktree_path: path.clone(),
                branch: d.facts.entry.branch.clone(),
                base_ref: d
                    .owner
                    .as_ref()
                    .and_then(|c| c.workspace.as_ref().and_then(|w| w.base_ref.clone())),
                reason: reason.clone(),
                trash_root: trash_root.clone(),
            };
            let outcome = remove(
                &git,
                &host.inner.worktree_snapshots,
                &input,
                None,
                async || {
                    if expected_managed
                        .as_ref()
                        .is_some_and(|r| !super::managed_record::owns(r, &path))
                    {
                        return Some("managed worktree identity changed".into());
                    }
                    // Fresh facts under the exclusive workspace lease right before the move (v1
                    // blockedSinceCheck / removalSettingsChanged): settings, threads (busy, live
                    // session, pinned, shared or new owner), project roots, HEAD commit, and local
                    // changes when snapshot coverage is off.
                    let current = host.inner.settings.get();
                    if crate::worktree::cleanup_run::rules(&current).as_ref() != Some(&rules)
                        || current.storage_cleanup.worktree_cleanup_preview != preview_setting
                    {
                        return Some("settings changed since check".into());
                    }
                    let Ok(ctx) = host_context(host) else {
                        return Some("its threads could not be read".into());
                    };
                    if !matches!(
                        super::inventory::scan_one(&git, &ctx, &path).await,
                        Ok(Some(_))
                    ) {
                        return Some("worktree ownership changed".into());
                    }
                    if contains_project(&ctx.project_roots, &path) {
                        return Some("contains a project checkout".into());
                    }
                    let live = live_threads(host);
                    let holders = threads_within(&ctx.threads, &path);
                    if holders.len() > 1 {
                        return Some("a thread started using it".into());
                    }
                    if holders
                        .iter()
                        .any(|t| t.busy || live.contains(&t.thread_id))
                    {
                        return Some("a thread started using it".into());
                    }
                    let current_owner = holders.first().map(|t| t.thread_id.as_str());
                    if current_owner != expected_owner.as_deref() {
                        return Some("a thread started using it".into());
                    }
                    if let Some(owner_id) = current_owner {
                        let cards = host.inner.store.cards();
                        match cards.iter().find(|c| c.id.as_str() == owner_id) {
                            None => return Some("a thread changed since check".into()),
                            Some(c) if c.pinned_at.is_some() => {
                                return Some("thread is pinned".into());
                            }
                            Some(c)
                                if d.owner.as_ref().is_some_and(|prev| {
                                    activity_at(c) != activity_at(prev)
                                        || c.archived_at != prev.archived_at
                                        || c.settled_at != prev.settled_at
                                }) =>
                            {
                                return Some("thread activity changed since check".into());
                            }
                            Some(_) => {}
                        }
                    }
                    let current_head = super::remove_host::line(
                        &git,
                        &path,
                        &["rev-parse", "--verify", "HEAD"],
                        10,
                    )
                    .await
                    .map(|s| s.trim().to_string());
                    if expected_head.is_none() || current_head != expected_head {
                        return Some("commit changed since check".into());
                    }
                    if !snapshot_covers
                        && let Some(why) =
                            local_changes(&git, &path, &rules.worktree_keep_when).await
                    {
                        return Some(why);
                    }
                    None
                },
            )
            .await;
            match outcome {
                RemovalOutcome::Removed { snapshot_ref, .. } => {
                    if let Err(error) =
                        super::managed_record::retire(&host.inner.opts.data_dir, &path)
                    {
                        tracing::warn!(%error, "could not retire managed worktree ownership");
                    }
                    counts.removed += 1;
                    let mut e = entry(StorageCleanupOutcome::Removed, reason);
                    e.snapshot_ref = Some(text(snapshot_ref));
                    entries.push(e);
                }
                RemovalOutcome::Kept { reason } => {
                    counts.kept += 1;
                    entries.push(entry(StorageCleanupOutcome::Kept, reason));
                }
                RemovalOutcome::Retained {
                    snapshot_ref,
                    recoverable_path,
                    reason,
                    ..
                } => {
                    counts.failed += 1;
                    let mut e = entry(
                        StorageCleanupOutcome::Failed,
                        format!("{reason}; it is at {}", recoverable_path.display()),
                    );
                    e.snapshot_ref = Some(text(snapshot_ref));
                    entries.push(e);
                }
                RemovalOutcome::Unknown { reason, .. } => {
                    counts.failed += 1;
                    entries.push(entry(StorageCleanupOutcome::Failed, reason));
                }
            }
        }
    }
    entries.sort_by_key(entry_priority);
    let omitted = entries.len().saturating_sub(MAX_ENTRIES) as u64;
    entries.truncate(MAX_ENTRIES);
    let report = StorageCleanupReport {
        trigger,
        started_at: iso(started),
        finished_at: iso(now_ms()),
        entries,
        counts,
        omitted_count: omitted,
        bytes_freed: 0,
        worktree_preview: preview,
    };
    host.inner.storage_cleanup.publish(report.clone());
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2025-01-01 00:00 UTC: an mtime far older than any age limit.
    fn long_ago() -> std::time::SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_735_689_600)
    }

    /// Sets the mtime of one file or folder with std, so the tests need no Unix `touch`/`find`.
    fn set_mtime(path: &Path, at: std::time::SystemTime) {
        let mut open = std::fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES; FILE_FLAG_BACKUP_SEMANTICS lets a folder be opened.
            open.access_mode(0x0100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        open.read(true);
        open.open(path)
            .and_then(|f| f.set_modified(at))
            .unwrap_or_else(|e| panic!("set mtime of {}: {e}", path.display()));
    }

    /// `path` and everything under it get `at` as mtime (what `find -exec touch` did).
    fn set_mtime_tree(path: &Path, at: std::time::SystemTime) {
        if std::fs::symlink_metadata(path).unwrap().is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                set_mtime_tree(&entry.unwrap().path(), at);
            }
        }
        set_mtime(path, at);
    }

    // cc-03 P1 on 1c79b2e9ec9: trash is aged by the move time in its name, not by mtime.
    #[test]
    fn trash_is_aged_by_its_move_stamp_and_unstamped_names_stay() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("trash");
        let now = now_ms();
        let stamp = |ms: i64| {
            chrono::DateTime::from_timestamp_millis(ms)
                .unwrap()
                .format("%Y%m%dT%H%M%SZ")
                .to_string()
        };
        let fresh = trash.join(format!("wt-a-{}-0a1b2c3d", stamp(now - 60_000)));
        let old = trash.join(format!("wt-b-{}-0a1b2c3d", stamp(now - 8 * DAY_MS)));
        let odd = trash.join("hand-made");
        for p in [&fresh, &old, &odd] {
            std::fs::create_dir_all(p.join("sub")).unwrap();
            // An old root mtime (a rename keeps it) must not make a fresh entry expire.
            set_mtime(p, long_ago());
        }
        expire_trash(&trash, now);
        assert!(fresh.exists(), "moved a minute ago");
        assert!(!old.exists(), "moved eight days ago");
        assert!(odd.exists(), "no stamp: never removed");
        assert_eq!(moved_at_ms("x-20260101T000000Z-zzzzzzzz"), None);
    }

    // cc-03 P3 on 1c79b2e9ec9: a file edited in a subfolder makes a worktree "in use" even though
    // the root's mtime is old.
    #[test]
    fn a_worktree_is_aged_by_its_newest_change_a_few_levels_down() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(wt.join("src/deep")).unwrap();
        std::fs::write(wt.join("src/deep/main.rs"), "fn main() {}").unwrap();
        std::fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
        let old = |p: &Path| set_mtime_tree(p, long_ago());
        let now = now_ms();
        old(&wt);
        assert!(folder_age_ms(&wt, now).unwrap() > 300 * DAY_MS, "all old");
        // Rewriting an existing file changes only that file's mtime, not its folders'.
        std::fs::write(wt.join("src/deep/main.rs"), "fn main() { edited() }").unwrap();
        assert!(
            folder_age_ms(&wt, now_ms()).unwrap() < HOUR_MS,
            "an edit two levels down counts"
        );
        // Build and dependency folders are not walked: a fresh file there alone doesn't count.
        old(&wt);
        std::fs::write(wt.join("node_modules/pkg/index.js"), "x").unwrap();
        set_mtime(&wt.join("node_modules"), long_ago());
        set_mtime(&wt.join("node_modules/pkg"), long_ago());
        assert!(
            folder_age_ms(&wt, now_ms()).unwrap() > 300 * DAY_MS,
            "node_modules skipped"
        );
    }

    #[tokio::test]
    async fn unknown_keep_when_policy_fails_closed_as_any_local_files() {
        let unknown = WorktreeKeepWhen::Unknown("future-policy".into());
        assert!(keep_any_local_files(&unknown));
        assert!(keep_any_local_files(&WorktreeKeepWhen::AnyLocalFiles));
        assert!(!keep_any_local_files(&WorktreeKeepWhen::UncommittedChanges));
        assert!(!keep_any_local_files(&WorktreeKeepWhen::TrackedChanges));

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run_git = |args: &[&str]| {
            let status = goat2_host_testkit::git()
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@goat.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), ".env.local\ntarget/\n").unwrap();
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-q", "-m", "init"]);

        // Ignored build output alone does not count as a local file.
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/bin"), "x").unwrap();
        let git = Git::default();
        assert_eq!(local_changes(&git, &repo, &unknown).await, None);

        // An ignored non-build file keeps the worktree under Unknown(_) just like AnyLocalFiles.
        std::fs::write(repo.join(".env.local"), "SECRET=1\n").unwrap();
        assert_eq!(
            local_changes(&git, &repo, &unknown).await.as_deref(),
            Some("has local files git ignores")
        );
        assert_eq!(
            local_changes(&git, &repo, &WorktreeKeepWhen::UncommittedChanges).await,
            None
        );

        // Non-git path fails closed.
        let not_repo = dir.path().join("not-a-repo");
        std::fs::create_dir_all(&not_repo).unwrap();
        assert!(local_changes(&git, &not_repo, &unknown).await.is_some());
    }

    #[test]
    fn entry_priority_orders_failures_and_removals_ahead_of_kept() {
        let mk = |outcome: StorageCleanupOutcome,
                  planned: Option<bool>,
                  owner: Option<&str>|
         -> StorageCleanupReportEntry {
            StorageCleanupReportEntry {
                kind: StorageCleanupKind::Worktree,
                outcome,
                reason: text("r"),
                path: None,
                project_path: None,
                thread_id: owner.map(goat2_contracts::ThreadId::new),
                thread_title: None,
                bytes: None,
                files: None,
                snapshot_ref: None,
                planned,
            }
        };
        let mut entries = [
            mk(StorageCleanupOutcome::Kept, None, Some("t1")),
            mk(StorageCleanupOutcome::Kept, Some(true), Some("t2")),
            mk(StorageCleanupOutcome::Removed, None, Some("t3")),
            mk(StorageCleanupOutcome::Failed, None, Some("t4")),
            mk(StorageCleanupOutcome::Kept, None, None),
        ];
        entries.sort_by_key(entry_priority);
        assert_eq!(entries[0].outcome, StorageCleanupOutcome::Failed);
        assert_eq!(entries[1].outcome, StorageCleanupOutcome::Removed);
        assert_eq!(entries[2].planned, Some(true));
        assert!(entries[3].thread_id.is_none());
        assert_eq!(
            entries[4].thread_id.as_ref().map(|t| t.as_str()),
            Some("t1")
        );
    }
}
