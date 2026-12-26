//! Per-worktree first-run preview state for automatic worktree storage cleanup.
//!
//! Kept in `<data dir>/worktree-cleanup-preview.json`. Tracking `started_at`, `seen_at`, and
//! `confirmed` per worktree path ensures that adding a newly eligible worktree never resets the
//! 24-hour post-seen preview window (or confirmation) of worktrees already previewed, while
//! holding newly unseen worktrees until either a user sees them (starting the 24-hour window),
//! confirms them, or the 72-hour unseen preview expiry elapses (preventing permanent deadlocks on
//! headless hosts where no UI ever opens the preview).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::IsoDateTime;
use goat2_contracts::storage_cleanup::{
    CleanupPreviewId, CleanupPreviewResponse, WorktreeCleanupPreview,
};
use serde::{Deserialize, Serialize};

use super::cleanup_core::{Answer, DAY_MS, HOUR_MS, iso, now_ms};
use super::storage::StorageCleanup;

/// Maximum time an unseen worktree stays held in preview before automatically maturing.
///
/// Prevents permanent clean-up deadlocks on headless servers (e.g. Linux workers with no GUI)
/// where no client ever sends `CleanupPreviewResponse::Seen`, while still giving desktop users
/// who open the app within 3 days a full 24-hour post-seen preview window.
pub const UNSEEN_PREVIEW_EXPIRY_MS: i64 = 3 * DAY_MS;

fn seen_matured(seen_at: i64, now: i64) -> bool {
    seen_at > 0 && seen_at.checked_add(DAY_MS).is_some_and(|due| now >= due)
}

fn unseen_expired(started_at: i64, now: i64) -> bool {
    started_at > 0
        && started_at
            .checked_add(UNSEEN_PREVIEW_EXPIRY_MS)
            .is_some_and(|due| now >= due)
}

/// Per-worktree preview progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewEntry {
    pub started_at: i64,
    pub seen_at: Option<i64>,
    pub confirmed: bool,
}

/// The first-run preview's state (v1 WorktreeCleanupPreviewState), kept in
/// `<data dir>/worktree-cleanup-preview.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewState {
    pub id: String,
    pub planned: Vec<String>,
    pub started_at: i64,
    pub seen_at: Option<i64>,
    pub confirmed: bool,
    /// Per-path preview state; absent in legacy files on disk.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: BTreeMap<String, PreviewEntry>,
}

impl PreviewState {
    /// Returns per-path preview entries, backfilling legacy files that lacked `entries`.
    pub fn normalized_entries(&self) -> BTreeMap<String, PreviewEntry> {
        if !self.entries.is_empty() {
            return self.entries.clone();
        }
        self.planned
            .iter()
            .map(|path| {
                (
                    path.clone(),
                    PreviewEntry {
                        started_at: self.started_at,
                        seen_at: self.seen_at,
                        confirmed: self.confirmed,
                    },
                )
            })
            .collect()
    }
}

/// What [`gate`] decided for a cleanup pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateOutcome {
    /// Preview to show for planned worktrees still waiting for their preview window.
    pub preview: Option<WorktreeCleanupPreview>,
    /// Paths permitted for removal in this pass (`None` when preview gating is bypassed).
    pub allowed: Option<HashSet<String>>,
}

impl GateOutcome {
    pub fn bypass() -> Self {
        Self {
            preview: None,
            allowed: None,
        }
    }

    /// Fail-closed check: returns `true` when preview gating is active and `path` is not
    /// explicitly cleared for removal in this pass.
    pub fn holds(&self, path: &Path) -> bool {
        self.allowed
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(path.to_string_lossy().as_ref()))
    }
}

pub fn preview_file(data_dir: &Path) -> PathBuf {
    data_dir.join("worktree-cleanup-preview.json")
}

pub fn read_preview(data_dir: &Path) -> Option<PreviewState> {
    std::fs::read(preview_file(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

pub fn write_preview(data_dir: &Path, state: &PreviewState) -> Result<(), String> {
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
    crate::worktree::snapshot::sync_dir_after_rename(data_dir);
    Ok(())
}

fn remove_preview_file(data_dir: &Path) -> Result<(), String> {
    match std::fs::remove_file(preview_file(data_dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn earliest_seen_at(paths: &[String], entries: &BTreeMap<String, PreviewEntry>) -> Option<i64> {
    paths
        .iter()
        .filter_map(|p| entries.get(p).and_then(|e| e.seen_at))
        .min()
}

fn preview_id(waiting: &[String], entries: &BTreeMap<String, PreviewEntry>) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for path in waiting {
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        if let Some(entry) = entries.get(path) {
            hasher.update(entry.started_at.to_le_bytes());
        }
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    digest
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

fn folded_real(path: &str) -> String {
    let real = super::inventory_core::real(Path::new(path));
    let plain = goat2_engine_api::verbatim::plain_path(&real);
    let folded = super::inventory_core::fold(plain.as_ref());
    if cfg!(windows) {
        folded.replace('/', "\\")
    } else {
        folded
    }
}

fn iso_checked(ms: i64) -> Option<IsoDateTime> {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| IsoDateTime(dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)))
}

pub fn preview_wire(state: &PreviewState) -> WorktreeCleanupPreview {
    WorktreeCleanupPreview {
        id: CleanupPreviewId(state.id.clone()),
        planned_count: state.planned.len() as u64,
        started_at: iso(state.started_at),
        seen_at: state.seen_at.map(iso),
        // v1: a day after the preview was seen.
        activates_at: state
            .seen_at
            .filter(|&s| s > 0)
            .and_then(|s| s.checked_add(DAY_MS))
            .and_then(iso_checked),
        requires_confirmation: false,
    }
}

/// Partitions `planned` into worktrees cleared for removal now and worktrees still waiting for
/// their preview window (or confirmation).
///
/// A worktree is cleared when explicitly confirmed, when seen at least 24 hours ago (`DAY_MS`),
/// or when still unseen after [`UNSEEN_PREVIEW_EXPIRY_MS`] (72 hours since `started_at`, so
/// headless hosts without a GUI client do not deadlock forever). Once a worktree is marked seen,
/// it strictly honors its 24-hour post-seen window rather than expiring early on `started_at`.
/// Already-approved worktrees are never reset when newer worktrees join `planned`.
pub fn gate(data_dir: &Path, planned: &[String], now: i64) -> Result<GateOutcome, String> {
    let mut unique_planned: Vec<String> = planned.to_vec();
    unique_planned.sort();
    unique_planned.dedup();
    if unique_planned.is_empty() {
        remove_preview_file(data_dir)?;
        return Ok(GateOutcome {
            preview: None,
            allowed: Some(HashSet::new()),
        });
    }

    let current = read_preview(data_dir);
    let prior_entries = current
        .as_ref()
        .map(PreviewState::normalized_entries)
        .unwrap_or_default();

    let mut next_entries = BTreeMap::new();
    let mut allowed = HashSet::new();
    let mut waiting = Vec::new();
    let mut unseen_expired_count = 0usize;
    for path in &unique_planned {
        let entry = prior_entries.get(path).cloned().unwrap_or(PreviewEntry {
            started_at: now,
            seen_at: None,
            confirmed: false,
        });
        let matured = match entry.seen_at {
            Some(seen_at) => seen_matured(seen_at, now),
            None => unseen_expired(entry.started_at, now),
        };
        if entry.confirmed || matured {
            if !entry.confirmed && entry.seen_at.is_none() && matured {
                unseen_expired_count += 1;
            }
            allowed.insert(path.clone());
        } else {
            waiting.push(path.clone());
        }
        next_entries.insert(path.clone(), entry);
    }
    if unseen_expired_count > 0 {
        tracing::info!(
            expired_unseen = unseen_expired_count,
            expiry_hours = UNSEEN_PREVIEW_EXPIRY_MS / HOUR_MS,
            "unseen worktree cleanup preview entries expired; allowing eligible worktrees"
        );
    }

    if waiting.is_empty() {
        // Every planned path is approved. Keep `planned` and `entries` synchronized to the
        // retained paths (pruning any path that left `planned`) while preserving `id` so
        // concurrent confirms keep joining the pass until `retire_preview` cleans up.
        let mut next = current.clone().unwrap_or_default();
        next.planned = unique_planned;
        next.started_at = next_entries
            .values()
            .map(|e| e.started_at)
            .min()
            .unwrap_or(now);
        next.seen_at = earliest_seen_at(&next.planned, &next_entries);
        next.confirmed = next
            .planned
            .iter()
            .all(|p| next_entries.get(p).is_some_and(|e| e.confirmed));
        if next.id.is_empty() {
            next.id = preview_id(&next.planned, &next_entries);
        }
        next.entries = next_entries;
        if current.as_ref() != Some(&next) {
            write_preview(data_dir, &next)?;
        }
        return Ok(GateOutcome {
            preview: None,
            allowed: Some(allowed),
        });
    }

    let started_at = waiting
        .iter()
        .filter_map(|p| next_entries.get(p).map(|e| e.started_at))
        .min()
        .unwrap_or(now);
    let all_seen = waiting
        .iter()
        .all(|p| next_entries.get(p).is_some_and(|e| e.seen_at.is_some()));
    let seen_at = if all_seen {
        earliest_seen_at(&waiting, &next_entries)
    } else {
        None
    };
    let id = match current.as_ref() {
        Some(c)
            if c.planned == waiting
                && c.started_at == started_at
                && !c.confirmed
                && !c.id.is_empty() =>
        {
            c.id.clone()
        }
        _ => preview_id(&waiting, &next_entries),
    };
    let state = PreviewState {
        id,
        planned: waiting,
        started_at,
        seen_at,
        confirmed: false,
        entries: next_entries,
    };
    if current.as_ref() != Some(&state) {
        write_preview(data_dir, &state)?;
    }
    Ok(GateOutcome {
        preview: Some(preview_wire(&state)),
        allowed: Some(allowed),
    })
}

/// Runs [`gate`] under `storage`'s preview lock on a blocking thread and returns the outcome
/// together with the preview generation observed in the same critical section.
pub async fn gate_async(
    preview_setting: bool,
    data_dir: &Path,
    planned: Vec<String>,
    now: i64,
    storage: &StorageCleanup,
) -> Result<(GateOutcome, u64), String> {
    let data_dir = data_dir.to_path_buf();
    let preview_lock = storage.preview_lock();
    let generation = storage.preview_generation();
    tokio::task::spawn_blocking(move || {
        let _preview = preview_lock
            .lock()
            .map_err(|_| "cleanup preview lock".to_string())?;
        let seen = generation.load(Ordering::SeqCst);
        let outcome = if preview_setting {
            gate(&data_dir, &planned, now)?
        } else {
            GateOutcome::bypass()
        };
        Ok::<_, String>((outcome, seen))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Deterministic core of [`respond`]: marks unseen paths in `state.planned` as seen at `now`
/// (never overwriting an earlier per-path `seen_at`) or confirms every path in `state.planned`.
pub fn respond_at(
    data_dir: &Path,
    preview_lock: &Mutex<()>,
    generation: &AtomicU64,
    preview_id: &str,
    response: &CleanupPreviewResponse,
    now: i64,
) -> Result<(Answer, u64), String> {
    let _preview = preview_lock
        .lock()
        .map_err(|_| "cleanup preview lock".to_string())?;
    let current = generation.load(Ordering::SeqCst);
    let Some(mut state) = read_preview(data_dir) else {
        return Ok((Answer::Stale, current));
    };
    if state.id != preview_id || state.planned.is_empty() {
        return Ok((Answer::Stale, current));
    }
    let mut entries = state.normalized_entries();
    match response {
        CleanupPreviewResponse::Seen => {
            if state.seen_at.is_some() {
                return Ok((Answer::Repeat, current));
            }
            for path in &state.planned {
                let entry = entries.entry(path.clone()).or_insert(PreviewEntry {
                    started_at: state.started_at,
                    seen_at: None,
                    confirmed: state.confirmed,
                });
                entry.seen_at.get_or_insert(now);
            }
            state.seen_at = earliest_seen_at(&state.planned, &entries).or(Some(now));
        }
        CleanupPreviewResponse::Confirm => {
            if state.confirmed {
                return Ok((Answer::Repeat, current));
            }
            for path in &state.planned {
                let entry = entries.entry(path.clone()).or_insert(PreviewEntry {
                    started_at: state.started_at,
                    seen_at: state.seen_at,
                    confirmed: false,
                });
                entry.confirmed = true;
            }
            state.confirmed = true;
        }
    }
    state.entries = entries;
    write_preview(data_dir, &state)?;
    Ok((
        Answer::Changed,
        generation.fetch_add(1, Ordering::SeqCst) + 1,
    ))
}

/// v1 `respondPreview`: "seen" starts the one-day wait, "confirm" allows removal now. A response
/// for another preview id is ignored (the planned set changed since). Holds the preview file's
/// lock while it reads and writes the file (never the pass lock, so a running pass does not delay
/// the answer) and bumps `generation` when it changed the preview; returns the generation after
/// the response. Call it on a blocking thread.
pub fn respond(
    data_dir: &Path,
    preview_lock: &Mutex<()>,
    generation: &AtomicU64,
    preview_id: &str,
    response: &CleanupPreviewResponse,
) -> Result<(Answer, u64), String> {
    respond_at(
        data_dir,
        preview_lock,
        generation,
        preview_id,
        response,
        now_ms(),
    )
}

/// Removes deleted or freshly restored paths from the saved preview state so a worktree recreated
/// at the same path never inherits a prior preview or confirmation.
pub fn retire_preview(
    data_dir: &Path,
    preview_lock: &Mutex<()>,
    paths: &[String],
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let _preview = preview_lock
        .lock()
        .map_err(|_| "cleanup preview lock".to_string())?;
    let Some(mut state) = read_preview(data_dir) else {
        return Ok(());
    };
    let mut entries = state.normalized_entries();
    let exact: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let folded: HashSet<String> = paths.iter().map(|p| folded_real(p)).collect();
    let before_entries = entries.len();
    entries.retain(|k, _| !exact.contains(k.as_str()) && !folded.contains(&folded_real(k)));
    let mut changed = entries.len() != before_entries;
    let before_planned = state.planned.len();
    state.planned.retain(|p| entries.contains_key(p));
    let planned_shrunk = state.planned.len() != before_planned;
    if planned_shrunk {
        changed = true;
    }
    if !changed {
        return Ok(());
    }
    if entries.is_empty() {
        return remove_preview_file(data_dir);
    }
    if state.planned.is_empty() {
        state.id.clear();
        state.seen_at = None;
        state.confirmed = false;
    } else if planned_shrunk {
        if let Some(started) = state
            .planned
            .iter()
            .filter_map(|p| entries.get(p).map(|e| e.started_at))
            .min()
        {
            state.started_at = started;
        }
        let all_seen = state
            .planned
            .iter()
            .all(|p| entries.get(p).is_some_and(|e| e.seen_at.is_some()));
        state.seen_at = if all_seen {
            earliest_seen_at(&state.planned, &entries)
        } else {
            None
        };
        state.confirmed = state
            .planned
            .iter()
            .all(|p| entries.get(p).is_some_and(|e| e.confirmed));
    }
    state.entries = entries;
    write_preview(data_dir, &state)
}

/// Best-effort async wrapper around [`retire_preview`]: logs on error so already-removed entries
/// and snapshots are never discarded from a cleanup report.
pub async fn retire_preview_async(data_dir: &Path, storage: &StorageCleanup, paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    let data_dir = data_dir.to_path_buf();
    let preview_lock = storage.preview_lock();
    match tokio::task::spawn_blocking(move || retire_preview(&data_dir, &preview_lock, &paths))
        .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "could not retire cleanup preview entries"),
        Err(error) => tracing::warn!(%error, "could not retire cleanup preview entries"),
    }
}

/// Best-effort async wrapper around [`retire_preview`] for a single worktree path.
pub async fn retire_preview_path_async(data_dir: &Path, storage: &StorageCleanup, path: &Path) {
    retire_preview_async(data_dir, storage, vec![path.to_string_lossy().into_owned()]).await;
}

/// Deletes any saved preview state (for example when worktree cleanup rules are turned off).
pub fn clear_preview(data_dir: &Path, preview_lock: &Mutex<()>) -> Result<(), String> {
    let _preview = preview_lock
        .lock()
        .map_err(|_| "cleanup preview lock".to_string())?;
    remove_preview_file(data_dir)
}

/// Best-effort async wrapper around [`clear_preview`].
pub async fn clear_preview_async(data_dir: &Path, storage: &StorageCleanup) {
    let data_dir = data_dir.to_path_buf();
    let preview_lock = storage.preview_lock();
    match tokio::task::spawn_blocking(move || clear_preview(&data_dir, &preview_lock)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "could not clear cleanup preview state"),
        Err(error) => tracing::warn!(%error, "could not clear cleanup preview state"),
    }
}

/// Async wrapper around [`respond`] that runs on a blocking thread.
pub async fn respond_async(
    data_dir: &Path,
    storage: &StorageCleanup,
    preview_id: String,
    response: CleanupPreviewResponse,
) -> Result<(Answer, u64), String> {
    let data_dir = data_dir.to_path_buf();
    let preview_lock = storage.preview_lock();
    let generation = storage.preview_generation();
    tokio::task::spawn_blocking(move || {
        respond(
            &data_dir,
            &preview_lock,
            &generation,
            &preview_id,
            &response,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Retires managed worktree ownership and any saved cleanup preview entry for a manually removed
/// worktree, bounded by `wait` so a slow record write does not hold up the caller.
pub async fn retire_removed_worktree(
    data_dir: &Path,
    storage: &StorageCleanup,
    removed_path: &Path,
    wait: std::time::Duration,
) {
    let data_dir = data_dir.to_path_buf();
    let preview_lock = storage.preview_lock();
    let removed_path = removed_path.to_path_buf();
    let retiring = tokio::task::spawn_blocking(move || {
        if let Err(error) = retire_preview(
            &data_dir,
            &preview_lock,
            &[removed_path.to_string_lossy().into_owned()],
        ) {
            tracing::warn!(%error, "could not retire cleanup preview entry");
        }
        crate::worktree::managed_record::retire(&data_dir, &removed_path)
    });
    match tokio::time::timeout(wait, retiring).await {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(error))) => tracing::warn!(%error, "could not retire managed worktree ownership"),
        Ok(Err(error)) => tracing::warn!(%error, "could not retire managed worktree ownership"),
        Err(_elapsed) => {
            tracing::warn!("managed worktree ownership is still being retired in the background")
        }
    }
}
