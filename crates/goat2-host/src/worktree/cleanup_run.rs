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
//! Differences from v1, also in `docs/PROVENANCE.md`: no pull-request service, so "merged" means the
//! worktree's HEAD is in the remote's default branch; no terminal or other-GOAT-home bindings yet;
//! `bytes` stays null until the size measurement slice.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use goat2_contracts::storage_cleanup::{
    CleanupPath, CleanupPreviewId, CleanupPreviewResponse, CleanupText, StorageCleanupCounts,
    StorageCleanupKind, StorageCleanupOutcome, StorageCleanupReport, StorageCleanupReportEntry,
    StorageCleanupTrigger, WorktreeCleanup, WorktreeCleanupPreview, WorktreeCleanupRules,
    WorktreeKeepWhen,
};
use goat2_contracts::{IsoDateTime, ThreadCard};
use serde::{Deserialize, Serialize};

use super::git::Git;
use super::inventory::{WorktreeFacts, host_context, saved_by, scan, threads_within};
use super::removal::{RemovalInput, RemovalOutcome, remove};

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
/// The report keeps at most this many entries (C5-37); the rest are counted in omittedCount.
const MAX_ENTRIES: usize = 200;
/// Retained trash is kept 7 days, never removed younger than 1 hour (owner, removal decision).
const TRASH_DAYS_MS: i64 = 7 * DAY_MS;

/// One cleanup run at a time on this host, and no preview response while one runs (lane E P3s):
/// no duplicate scans, no folder removed twice, no lost seen/confirm.
static RUN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

fn folder_age_ms(path: &Path, now: i64) -> Option<i64> {
    let meta = std::fs::metadata(path).ok()?;
    // The folder's last change (an entry added or removed): a worktree touched within the hour is
    // in use even when no thread names it.
    let at = meta.modified().ok()?;
    let at = at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64;
    Some(now - at)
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
    if !matches!(keep_when, WorktreeKeepWhen::AnyLocalFiles) {
        return None;
    }
    let ignored = super::remove_host::line(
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
    .await?;
    let build = super::include::REFUSED_FOLDERS;
    let local = ignored.split('\0').filter(|e| !e.is_empty()).any(|e| {
        let first = e.trim_end_matches('/').split('/').next().unwrap_or("");
        !build.iter().any(|b| b.eq_ignore_ascii_case(first))
    });
    local.then(|| "has local files git ignores".to_string())
}

/// Whether HEAD is already in the remote's default branch (the GOAT 2 stand-in for v1's merged
/// pull request: GOAT 2 has no PR service yet).
async fn merged(git: &Git, facts: &WorktreeFacts) -> bool {
    let repo = &facts.entry.repository;
    let Some(head) = &facts.head else {
        return false;
    };
    let remotes: Vec<String> = super::remove_host::line(git, repo, &["remote"], 10)
        .await
        .map(|s| {
            s.lines()
                .map(str::to_string)
                .filter(|r| !r.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let Some(remote) = super::create::primary_remote(&remotes) else {
        return false;
    };
    let Some(default) = super::remove_host::remote_default_branch(git, repo, &remote).await else {
        return false;
    };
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
    .is_some()
}

/// Plans every managed linked worktree of the projects' repositories (v1 `cleanWorktrees`'s
/// decision part): which would be removed now and why, and why the others stay.
pub async fn plan(
    host: &crate::core::Host,
    rules: &WorktreeCleanupRules,
    now: i64,
) -> Result<Vec<Decision>, String> {
    let git = Git::default();
    let ctx = host_context(host).map_err(|e| e.to_string())?;
    let facts = scan(&git, &ctx, None).await.map_err(|e| e.to_string())?;
    let cards = host.inner.store.cards();
    let by_id: HashMap<String, &ThreadCard> = cards
        .iter()
        .map(|c| (c.id.as_str().to_string(), c))
        .collect();
    let live = live_threads(host);
    let candidates: Vec<WorktreeFacts> = facts
        .into_iter()
        .filter(|f| !f.entry.main && f.entry.managed && !f.entry.missing)
        .collect();
    // v1 rankWorktrees: newest activity first; a worktree no thread uses ranks by its folder's age.
    let mut ranked: Vec<(PathBuf, i64)> = candidates
        .iter()
        .map(|f| {
            let holders = threads_within(&ctx.threads, &f.entry.path);
            let at = holders
                .iter()
                .filter_map(|t| by_id.get(&t.thread_id))
                .map(|c| activity_at(c))
                .max()
                .unwrap_or_else(|| now - folder_age_ms(&f.entry.path, now).unwrap_or(0));
            (f.entry.path.clone(), at)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let rank_of: HashMap<PathBuf, usize> = ranked
        .iter()
        .enumerate()
        .map(|(i, (p, _))| (p.clone(), i))
        .collect();
    let snapshot_covers = rules.worktree_snapshot_changes
        && !matches!(rules.worktree_keep_when, WorktreeKeepWhen::AnyLocalFiles);
    let mut out = Vec::new();
    for facts in candidates {
        let holders = threads_within(&ctx.threads, &facts.entry.path);
        let owners: Vec<&ThreadCard> = holders
            .iter()
            .filter_map(|t| by_id.get(&t.thread_id).copied())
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
                let age = folder_age_ms(&facts.entry.path, now).unwrap_or(0);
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
                } else if rules.worktree_on_merge && merged(&git, &facts).await {
                    Some("its branch is in the remote's default branch".into())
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
                _ => "no rule applies".into(),
            };
            out.push(keep(&why));
            continue;
        };
        // Only commits held elsewhere may go (v1: proof that the commits shipped).
        if saved_by(&git, &facts).await.is_none() {
            out.push(keep("has commits on no remote or other branch"));
            continue;
        }
        if let Some(changes) =
            local_changes(&git, &facts.entry.path, &rules.worktree_keep_when).await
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
    Ok(out)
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
/// for another preview id is ignored (the planned set changed since).
pub fn respond(
    data_dir: &Path,
    preview_id: &str,
    response: &CleanupPreviewResponse,
) -> Result<bool, String> {
    // Called on a blocking thread: waits for a running cleanup to finish first.
    let _run = RUN_LOCK.blocking_lock();
    let Some(mut state) = read_preview(data_dir) else {
        return Ok(false);
    };
    if state.id != preview_id {
        return Ok(false);
    }
    match response {
        CleanupPreviewResponse::Seen => {
            if state.seen_at.is_none() {
                state.seen_at = Some(now_ms());
            }
        }
        CleanupPreviewResponse::Confirm => state.confirmed = true,
    }
    write_preview(data_dir, &state)?;
    Ok(true)
}

/// The `respond_worktree_cleanup_preview` command (v1 StorageCleanup.respondPreview,
/// storageCleanup.ts:1078-1096 @916b5ccc1b2). While the preview setting is off a response changes
/// nothing (a preview left from when it was on can't approve or start anything). An answered
/// "confirm" runs now; an answered "seen" runs a sweep that republishes the preview with its new
/// start time (it removes nothing unless the preview already allows it, as v1's requestSweep). The
/// answer is the latest report.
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
    let answered = tokio::task::spawn_blocking(move || respond(&data_dir, &preview_id, &response))
        .await
        .map_err(|e| e.to_string())??;
    if !answered {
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

/// One cleanup run: plan, then (when the preview allows) remove each planned worktree with the
/// snapshot + rename-to-trash core, and publish the report.
pub async fn run(
    host: &crate::core::Host,
    trigger: StorageCleanupTrigger,
) -> Result<StorageCleanupReport, String> {
    let _run = RUN_LOCK.lock().await;
    let started = now_ms();
    let settings = host.inner.settings.get();
    let data_dir = host.inner.opts.data_dir.clone();
    let trash_root = data_dir.join("trash").join("worktrees");
    let git = Git::default();
    if let Some(days) = settings.storage_cleanup.worktree_snapshot_days {
        host.inner
            .worktree_snapshots
            .expire(&git, started, days)
            .await;
    }
    expire_trash(&trash_root, started);
    let mut entries = Vec::new();
    let mut counts = StorageCleanupCounts {
        removed: 0,
        kept: 0,
        failed: 0,
    };
    let mut preview = None;
    if let Some(rules) = rules(&settings) {
        let decisions = plan(host, &rules, started).await?;
        let planned: Vec<String> = decisions
            .iter()
            .filter(|d| d.remove.is_some())
            .map(|d| d.facts.entry.path.to_string_lossy().into_owned())
            .collect();
        preview = if settings.storage_cleanup.worktree_cleanup_preview && !planned.is_empty() {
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
                    // Fresh facts right before the move (v1 blockedSinceCheck): a busy card, or a
                    // run, subagent or agent session that started since the plan (cc-03 P2).
                    let Ok(ctx) = host_context(host) else {
                        return Some("its threads could not be read".into());
                    };
                    let live = live_threads(host);
                    let holders = threads_within(&ctx.threads, &path);
                    holders
                        .iter()
                        .any(|t| t.busy || live.contains(&t.thread_id))
                        .then(|| "a thread started using it".to_string())
                },
            )
            .await;
            match outcome {
                RemovalOutcome::Removed { snapshot_ref, .. } => {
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
            let status = std::process::Command::new("touch")
                .args(["-t", "202501010000", &p.to_string_lossy()])
                .status()
                .unwrap();
            assert!(status.success());
        }
        expire_trash(&trash, now);
        assert!(fresh.exists(), "moved a minute ago");
        assert!(!old.exists(), "moved eight days ago");
        assert!(odd.exists(), "no stamp: never removed");
        assert_eq!(moved_at_ms("x-20260101T000000Z-zzzzzzzz"), None);
    }
}
