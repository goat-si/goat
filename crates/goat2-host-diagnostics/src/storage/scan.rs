//! Walks the data folder without following links and says what each part is.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_host_kit::anchored;
use sha2::{Digest, Sha256};

use super::removal::{FileIdentity, rotated_log_token};
use super::{
    CONSENT_TICKETS_FILENAME, StorageConsentGuard, StorageItemKind, StorageItemState,
    StorageUsageItem, StorageUsageReport, hex_encode,
};

const MAX_WALK_DEPTH: usize = 32;

// A real data folder holds about 270,000 files before cold storage packs its tool output.
const MAX_WALK_ENTRIES: usize = 1_000_000;

/// A walk that has not finished in this time stops and reports partial totals, as the entry
/// limit does (the entry limit alone bounded it at 100,000 entries before).
const MAX_WALK_TIME: Duration = Duration::from_secs(20);

/// How long a scan looks at one area of the storage cleanup.
const MAX_AREA_TIME: Duration = Duration::from_secs(30);

/// Removed worktrees inside `trash/`.
pub(super) const TRASHED_WORKTREES: &str = "worktrees";

pub(super) const TRASH_ID: &str = "trash:worktrees/";

impl StorageConsentGuard {
    /// Walk `<data_dir>` (bounded, never traversing symlinks), classify items, and cache the report.
    pub fn scan(&self) -> StorageUsageReport {
        let _scan_guard = self
            .inner
            .scan_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let started = Instant::now();
        let now = (self.inner.clock)();
        let scanned_at = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let data_dir = &self.inner.data_dir;

        let mut items = Vec::new();
        let mut notes = Vec::new();
        let mut budget = WalkBudget::new(MAX_WALK_ENTRIES, started + MAX_WALK_TIME);

        let entries = match fs::read_dir(data_dir) {
            Ok(rd) => {
                let mut collected = Vec::new();
                for entry in rd.flatten() {
                    collected.push(entry);
                }
                // Worktrees hold by far the most files: they come last, with their own time, so
                // that no other size is cut short because of them.
                collected.sort_by_key(|e| (e.file_name() == "worktrees", e.file_name()));
                collected
            }
            Err(err) => {
                notes.push(format!("could not read data directory: {err}"));
                return self.publish(StorageUsageReport {
                    scanned_at,
                    duration_ms: started.elapsed().as_millis() as u64,
                    data_dir: data_dir.display().to_string(),
                    total_bytes: 0,
                    removable_bytes: 0,
                    items,
                    notes,
                    truncated: true,
                });
            }
        };

        let mut cut_short = false;
        let mut cards_stats = StatsAccum::default();
        let mut search_stats = StatsAccum::default();

        for entry in entries {
            let name_os = entry.file_name();
            let name = name_os.to_string_lossy().into_owned();
            let full_path = entry.path();
            let meta = match fs::symlink_metadata(&full_path) {
                Ok(m) => m,
                Err(err) => {
                    notes.push(format!("skipped unreadable entry {name}: {err}"));
                    continue;
                }
            };

            if meta.file_type().is_symlink() {
                notes.push(format!("skipped symlink at top level: {name}"));
                continue;
            }

            if name == "logs" && meta.is_dir() {
                scan_logs_dir(&full_path, &mut items, &mut notes, &mut budget);
                continue;
            }
            if name == "worktrees" {
                cut_short |= budget.exhausted;
                budget = WalkBudget::new(MAX_WALK_ENTRIES, Instant::now() + MAX_WALK_TIME);
            }
            if name == "trash" && meta.is_dir() {
                scan_trash(&full_path.join(TRASHED_WORKTREES), &mut items, &mut notes);
                continue;
            }

            if is_cards_db_name(&name) {
                if meta.is_file() {
                    cards_stats.add_file(meta.len(), mtime_ns(&meta));
                } else if meta.is_dir() {
                    let s = walk_dir_no_symlinks(&full_path, 1, &mut budget, &mut notes);
                    cards_stats.merge(s);
                }
                continue;
            }

            if is_search_db_name(&name) {
                if meta.is_file() {
                    search_stats.add_file(meta.len(), mtime_ns(&meta));
                } else if meta.is_dir() {
                    let s = walk_dir_no_symlinks(&full_path, 1, &mut budget, &mut notes);
                    search_stats.merge(s);
                }
                continue;
            }

            let stats = if meta.is_file() {
                let mut s = StatsAccum::default();
                s.add_file(meta.len(), mtime_ns(&meta));
                s
            } else if meta.is_dir() {
                walk_dir_no_symlinks(&full_path, 1, &mut budget, &mut notes)
            } else {
                continue;
            };

            let (kind, state, label, reason) = match name.as_str() {
                "threads" => (
                    StorageItemKind::Threads,
                    StorageItemState::Protected,
                    "Threads".to_owned(),
                    "Active conversation history and thread logs are protected.".to_owned(),
                ),
                "blobs" => (
                    StorageItemKind::Blobs,
                    StorageItemState::Protected,
                    "Blobs".to_owned(),
                    "Stored attachments and binary blobs are protected.".to_owned(),
                ),
                "tmp" | "temp" => (
                    StorageItemKind::Temp,
                    StorageItemState::NeedsAttention,
                    format!("Temporary directory ({name})"),
                    "GOAT cannot confirm nothing uses it; check it and delete it yourself if it is unused."
                        .to_owned(),
                ),
                "mcp-keys" => (
                    StorageItemKind::McpKeys,
                    StorageItemState::Protected,
                    "MCP keys".to_owned(),
                    "MCP credentials and keys are protected.".to_owned(),
                ),
                CONSENT_TICKETS_FILENAME => (
                    StorageItemKind::Other,
                    StorageItemState::Protected,
                    "Diagnostics consent tickets".to_owned(),
                    "Persisted diagnostic consent tickets are protected.".to_owned(),
                ),
                "worktrees" => (
                    StorageItemKind::Worktrees,
                    StorageItemState::ReportOnly,
                    "Worktrees".to_owned(),
                    "Managed worktrees are reported for visibility and never removed here."
                        .to_owned(),
                ),
                _ => (
                    StorageItemKind::Other,
                    StorageItemState::ReportOnly,
                    format!("Other ({name})"),
                    "Unclassified host data is report-only and never removed automatically."
                        .to_owned(),
                ),
            };

            let mut item = build_item(kind, &name, &full_path, label, state, reason, stats);
            item.partial = budget.exhausted;
            items.push(item);
        }
        self.add_reclaimable(now, &mut items, &mut notes);

        if cards_stats.file_count > 0 {
            items.push(build_item(
                StorageItemKind::CardsIndex,
                "cards.sqlite",
                &data_dir.join("cards.sqlite"),
                "Cards index (cards.sqlite)".to_owned(),
                StorageItemState::Protected,
                "SQLite cards index is protected.".to_owned(),
                cards_stats,
            ));
        }

        if search_stats.file_count > 0 {
            items.push(build_item(
                StorageItemKind::SearchIndex,
                "search.sqlite",
                &data_dir.join("search.sqlite"),
                "Search index (search.sqlite)".to_owned(),
                StorageItemState::Protected,
                "SQLite search index is protected.".to_owned(),
                search_stats,
            ));
        }

        cut_short |= budget.exhausted;
        if cut_short {
            notes.push(format!(
                "storage scan reached its limit ({MAX_WALK_ENTRIES} entries or {} s); totals may be partial",
                MAX_WALK_TIME.as_secs()
            ));
        }

        items.sort_by(|a, b| a.id.cmp(&b.id));

        // What the cleanup would remove of an area is part of the folder's own item.
        let total_bytes: u64 = items
            .iter()
            .filter(|i| i.kind.area().is_none())
            .map(|i| i.bytes)
            .sum();
        let truncated = cut_short || items.iter().any(|i| i.partial);
        let removable_bytes: u64 = items
            .iter()
            .filter(|i| i.state == StorageItemState::Removable)
            .map(|i| i.bytes)
            .sum();

        self.publish(StorageUsageReport {
            scanned_at,
            duration_ms: started.elapsed().as_millis() as u64,
            data_dir: data_dir.display().to_string(),
            total_bytes,
            removable_bytes,
            items,
            notes,
            truncated,
        })
    }

    /// Keeps `report` as the latest and answers it.
    fn publish(&self, report: StorageUsageReport) -> StorageUsageReport {
        *self
            .inner
            .latest_report
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
        report
    }

    /// One item per area for what nothing used for its limit. Never part of the default selection.
    fn add_reclaimable(
        &self,
        now: DateTime<Utc>,
        items: &mut Vec<StorageUsageItem>,
        notes: &mut Vec<String>,
    ) {
        if !cfg!(unix) {
            return;
        }
        for (kind, folder, label, reason) in [
            (
                StorageItemKind::AgentTemp,
                "antigravity-tmp",
                "Unused temp files of agents",
                "Nothing used these for 7 days. What a program has open when they are deleted stays.",
            ),
            (
                StorageItemKind::AgentCaches,
                "providers",
                "Unused build caches of agents",
                "Build outputs that can be made again, in conversations idle for 7 days.",
            ),
            (
                StorageItemKind::AgentLogs,
                "providers",
                "Old provider logs",
                "Logs of the provider's own program that are older than 7 days.",
            ),
            (
                StorageItemKind::AgentConversations,
                "providers",
                "Provider conversations without a thread",
                "No thread runs in these. Each is looked up everywhere first, and one that another \
                 conversation or a log still names is kept, so less may be freed.",
            ),
        ] {
            let deadline = Instant::now() + MAX_AREA_TIME;
            let late = || Instant::now() >= deadline;
            let offer = kind
                .area()
                .and_then(|area| self.inner.reclaimer.offer(area, now.into(), &late));
            if offer.is_none() && late() {
                notes.push(format!(
                    "{label}: not listed, the look took over {} s; the automatic cleanup has no such limit",
                    MAX_AREA_TIME.as_secs()
                ));
            }
            let Some(offer) = offer else { continue };
            items.push(StorageUsageItem {
                id: format!("{}:{folder}", kind.as_str()),
                kind,
                path: self.inner.data_dir.join(folder).display().to_string(),
                label: format!("{label} ({})", offer.entries),
                bytes: offer.bytes,
                file_count: offer.files,
                state: StorageItemState::Removable,
                selected: false,
                reason: reason.to_owned(),
                token: offer.token,
                partial: false,
            });
        }
    }
}

/// One visible name directly in the trash: a single plain name, never a path. A dot name is the storage
/// cleanup's own, for what it moved aside.
pub(super) fn is_trash_name(name: &str) -> bool {
    !name.starts_with('.')
        && !name.contains('\\')
        && anchored::plain_names(Path::new(name)).is_some_and(|names| names == [name])
}

/// The folder itself: a rename keeps all of these, another folder under the name has others.
pub(super) fn trash_token(name: &str, meta: &fs::Metadata) -> String {
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        [meta.dev(), meta.ino()]
    };
    #[cfg(not(unix))]
    let id = [0u64; 2];
    let mut hasher = Sha256::new();
    hasher.update(b"storage-item:v1:trash\0");
    hasher.update(name.as_bytes());
    hasher.update(b"\0");
    for part in id {
        hasher.update(part.to_le_bytes());
    }
    hasher.update(mtime_ns(meta).to_le_bytes());
    hex_encode(&hasher.finalize())
}

/// One item per removed worktree. They go by themselves 7 days after their removal; a person can
/// empty them now.
fn scan_trash(root: &Path, items: &mut Vec<StorageUsageItem>, notes: &mut Vec<String>) {
    if !fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    let mut budget = WalkBudget::new(MAX_WALK_ENTRIES, Instant::now() + MAX_WALK_TIME);
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        // DirEntry::metadata does not follow links.
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_dir() || !is_trash_name(&name) {
            continue;
        }
        let stats = walk_dir_no_symlinks(&entry.path(), 1, &mut budget, notes);
        let removable = cfg!(unix);
        items.push(StorageUsageItem {
            id: format!("{TRASH_ID}{name}"),
            kind: StorageItemKind::Trash,
            path: entry.path().display().to_string(),
            label: format!("Removed worktree ({name})"),
            bytes: stats.bytes,
            file_count: stats.file_count,
            state: if removable {
                StorageItemState::Removable
            } else {
                StorageItemState::ReportOnly
            },
            selected: false,
            reason: "Goes by itself 7 days after its removal. Emptying it now cannot be undone."
                .to_owned(),
            token: trash_token(&name, &meta),
            partial: budget.exhausted,
        });
    }
}

fn scan_logs_dir(
    logs_dir: &Path,
    items: &mut Vec<StorageUsageItem>,
    notes: &mut Vec<String>,
    budget: &mut WalkBudget,
) {
    let entries = match fs::read_dir(logs_dir) {
        Ok(rd) => {
            let mut list = Vec::new();
            for e in rd.flatten() {
                list.push(e);
            }
            list.sort_by_key(|e| e.file_name());
            list
        }
        Err(err) => {
            notes.push(format!("could not read logs directory: {err}"));
            return;
        }
    };

    let mut active_stats = StatsAccum::default();

    for entry in entries {
        if !budget.take() {
            break;
        }
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy().into_owned();
        let full_path = entry.path();
        let meta = match fs::symlink_metadata(&full_path) {
            Ok(m) => m,
            Err(err) => {
                notes.push(format!("skipped unreadable log entry {name}: {err}"));
                continue;
            }
        };

        if meta.file_type().is_symlink() {
            notes.push(format!("skipped symlink in logs/: {name}"));
            continue;
        }

        if meta.is_file() && is_rotated_log_name(&name) {
            let mut stats = StatsAccum::default();
            stats.add_file(meta.len(), mtime_ns(&meta));
            let rel_path = format!("logs/{name}");
            let identity = FileIdentity::read(&full_path, &meta);
            let (state, reason) = match identity {
                Some(_) => (
                    StorageItemState::Removable,
                    "Rotated diagnostic log archive can be removed.",
                ),
                None => (
                    StorageItemState::NeedsAttention,
                    "GOAT could not confirm which file this is; delete it yourself if you no longer need it.",
                ),
            };
            let mut item = build_item(
                StorageItemKind::RotatedLogs,
                &rel_path,
                &full_path,
                format!("Rotated log ({name})"),
                state,
                reason.to_owned(),
                stats,
            );
            if let Some(identity) = identity {
                item.token = rotated_log_token(&rel_path, &identity);
            }
            items.push(item);
        } else if meta.is_file() {
            active_stats.add_file(meta.len(), mtime_ns(&meta));
        } else if meta.is_dir() {
            let sub = walk_dir_no_symlinks(&full_path, 2, budget, notes);
            active_stats.merge(sub);
        }
    }

    if active_stats.file_count > 0 {
        items.push(build_item(
            StorageItemKind::Logs,
            "logs",
            logs_dir,
            "Active logs".to_owned(),
            StorageItemState::Protected,
            "Active log files currently in use are protected.".to_owned(),
            active_stats,
        ));
    }
}

pub(super) fn is_rotated_log_name(name: &str) -> bool {
    if name.ends_with(".old") && name.len() > 4 {
        return true;
    }
    if let Some((stem, suffix)) = name.rsplit_once('.')
        && !stem.is_empty()
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
    {
        return stem.ends_with(".log")
            || stem.ends_with(".jsonl")
            || stem.ends_with(".ndjson")
            || stem.ends_with(".txt");
    }
    false
}

fn is_cards_db_name(name: &str) -> bool {
    name == "cards.sqlite" || name.starts_with("cards.sqlite-")
}

fn is_search_db_name(name: &str) -> bool {
    name == "search.sqlite" || name.starts_with("search.sqlite-")
}

struct WalkBudget {
    remaining: usize,
    exhausted: bool,
    deadline: Instant,
    taken: usize,
}

impl WalkBudget {
    fn new(limit: usize, deadline: Instant) -> Self {
        Self {
            remaining: limit,
            exhausted: false,
            deadline,
            taken: 0,
        }
    }

    fn take(&mut self) -> bool {
        // The clock is read once every 1,024 entries.
        let late = self.taken.is_multiple_of(1024) && Instant::now() >= self.deadline;
        if self.exhausted || self.remaining == 0 || late {
            self.exhausted = true;
            return false;
        }
        self.remaining -= 1;
        self.taken += 1;
        true
    }
}

#[derive(Default, Clone, Copy)]
struct StatsAccum {
    bytes: u64,
    file_count: u64,
    newest_mtime_ns: u128,
}

impl StatsAccum {
    fn add_file(&mut self, bytes: u64, mtime: u128) {
        self.bytes = self.bytes.saturating_add(bytes);
        self.file_count = self.file_count.saturating_add(1);
        if mtime > self.newest_mtime_ns {
            self.newest_mtime_ns = mtime;
        }
    }

    fn merge(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.file_count = self.file_count.saturating_add(other.file_count);
        if other.newest_mtime_ns > self.newest_mtime_ns {
            self.newest_mtime_ns = other.newest_mtime_ns;
        }
    }
}

fn walk_dir_no_symlinks(
    dir: &Path,
    depth: usize,
    budget: &mut WalkBudget,
    notes: &mut Vec<String>,
) -> StatsAccum {
    let mut accum = StatsAccum::default();
    if depth > MAX_WALK_DEPTH {
        notes.push(format!(
            "max directory depth reached while scanning {}",
            dir.display()
        ));
        return accum;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return accum;
    };
    for entry in rd.flatten() {
        if !budget.take() {
            break;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            notes.push(format!("skipped symlink during scan: {}", path.display()));
            continue;
        }
        if meta.is_file() {
            accum.add_file(meta.len(), mtime_ns(&meta));
        } else if meta.is_dir() {
            accum.merge(walk_dir_no_symlinks(&path, depth + 1, budget, notes));
        }
    }
    accum
}

fn mtime_ns(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

fn build_item(
    kind: StorageItemKind,
    rel_path: &str,
    full_path: &Path,
    label: String,
    state: StorageItemState,
    reason: String,
    stats: StatsAccum,
) -> StorageUsageItem {
    let id = format!("{}:{}", kind.as_str(), rel_path);
    let token = compute_item_token(
        kind,
        rel_path,
        stats.bytes,
        stats.file_count,
        stats.newest_mtime_ns,
    );
    StorageUsageItem {
        id,
        kind,
        path: full_path.display().to_string(),
        label,
        bytes: stats.bytes,
        file_count: stats.file_count,
        state,
        selected: state == StorageItemState::Removable,
        reason,
        token,
        partial: false,
    }
}

fn compute_item_token(
    kind: StorageItemKind,
    rel_path: &str,
    bytes: u64,
    file_count: u64,
    newest_mtime_ns: u128,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"storage-item:v1:");
    hasher.update(kind.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(rel_path.as_bytes());
    hasher.update(b"\0");
    hasher.update(bytes.to_le_bytes());
    hasher.update(file_count.to_le_bytes());
    hasher.update(newest_mtime_ns.to_le_bytes());
    hex_encode(&hasher.finalize())
}
