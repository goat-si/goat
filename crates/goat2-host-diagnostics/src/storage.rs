//! Host storage usage scanner and person-approved compaction consent guard.
//!
//! Scans `<data_dir>` without traversing symlinks, classifies known host storage areas, and only
//! marks rotated log files (`RotatedLogs`) as `Removable`. Temp folders are reported as needing a
//! person's attention: GOAT 1 offered one only after proving nothing used it (thread bindings, other
//! servers, process working directories; `storageScan.ts` @916b5ccc1b2), which GOAT 2 cannot prove.
//! Deletions require a single-use, time-bounded, digest-bound person approval ticket. A rotated
//! log's token binds its file identity (device, inode, length, modification and change times), and
//! deletion re-checks that identity through a no-follow handle on `logs/` right before unlinking.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::diagnostics::host_log::{HostLogLevel, HostLogWriter};
use crate::util::{new_id, token_eq};

/// Default validity period for a storage cleanup approval ticket (60 minutes).
pub const DEFAULT_TICKET_TTL_SECS: u64 = 60 * 60;

/// Filename inside `<data_dir>` used to atomically persist diagnostic consent tickets.
pub const CONSENT_TICKETS_FILENAME: &str = "diagnostics-consent-tickets.json";
const CONSENT_TICKETS_SCHEMA_VERSION: u32 = 1;

/// Maximum number of active pending consent tickets retained in memory and on disk.
pub const MAX_PENDING_TICKETS: usize = 64;
/// Maximum persisted consent ticket file size accepted on load (2 MiB).
const MAX_TICKET_FILE_BYTES: u64 = 2 * 1024 * 1024;

const MAX_WALK_DEPTH: usize = 32;
const MAX_WALK_ENTRIES: usize = 100_000;

/// Category of a scanned storage area under `<data_dir>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageItemKind {
    Threads,
    Blobs,
    Logs,
    RotatedLogs,
    Temp,
    CardsIndex,
    SearchIndex,
    McpKeys,
    Worktrees,
    Other,
}

impl StorageItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Threads => "threads",
            Self::Blobs => "blobs",
            Self::Logs => "logs",
            Self::RotatedLogs => "rotated_logs",
            Self::Temp => "temp",
            Self::CardsIndex => "cards_index",
            Self::SearchIndex => "search_index",
            Self::McpKeys => "mcp_keys",
            Self::Worktrees => "worktrees",
            Self::Other => "other",
        }
    }

    fn is_removable_kind(self) -> bool {
        matches!(self, Self::RotatedLogs)
    }
}

/// Cleanup eligibility state of a scanned storage item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageItemState {
    Removable,
    NeedsAttention,
    Protected,
    ReportOnly,
}

/// One scanned item under `<data_dir>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsageItem {
    pub id: String,
    pub kind: StorageItemKind,
    pub path: String,
    pub label: String,
    pub bytes: u64,
    pub file_count: u64,
    pub state: StorageItemState,
    pub selected: bool,
    pub reason: String,
    pub token: String,
}

/// Summary of a storage usage scan of `<data_dir>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsageReport {
    pub scanned_at: String,
    pub duration_ms: u64,
    pub data_dir: String,
    pub total_bytes: u64,
    pub removable_bytes: u64,
    pub items: Vec<StorageUsageItem>,
    pub notes: Vec<String>,
}

/// Caller-provided selection referencing a specific scanned item and its identity token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanSelection {
    pub id: String,
    pub token: String,
}

/// Single-use consent ticket binding a specific environment and exact set of `(id, token)` items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageConsentTicket {
    pub approval_id: String,
    pub binding_digest: String,
    pub environment_id: String,
    pub items: Vec<StorageCleanSelection>,
    pub total_bytes: u64,
    pub summary: String,
    pub created_at: String,
    pub expires_at: String,
    pub approved: bool,
    pub consumed: bool,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTicketStore {
    version: u32,
    #[serde(default)]
    tickets: Vec<StorageConsentTicket>,
}

/// Per-item execution outcome during storage compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanItemResult {
    pub id: String,
    pub kind: StorageItemKind,
    pub path: String,
    pub outcome: String,
    pub reason: String,
    pub bytes: u64,
    pub removed_files: u64,
}

/// Outcome of requesting or executing a storage compaction operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum StorageCompactionOutcome {
    Preview {
        items: Vec<StorageUsageItem>,
        bytes: u64,
    },
    NeedsConsent {
        ticket: StorageConsentTicket,
    },
    Executed {
        results: Vec<StorageCleanItemResult>,
        freed_bytes: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_path: Option<String>,
    },
    Refused {
        code: String,
        message: String,
    },
}

#[derive(Clone)]
struct StoredTicket {
    ticket: StorageConsentTicket,
    created_at_dt: DateTime<Utc>,
    expires_at_dt: DateTime<Utc>,
    insertion_seq: u64,
}

type ClockFn = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

struct Inner {
    data_dir: PathBuf,
    environment_id: String,
    ticket_ttl: Duration,
    clock: ClockFn,
    scan_lock: Mutex<()>,
    latest_report: Mutex<Option<StorageUsageReport>>,
    tickets: Mutex<HashMap<String, StoredTicket>>,
    next_ticket_seq: AtomicU64,
}

/// Scans `<data_dir>` usage and enforces person-approved, digest-bound compaction consent.
#[derive(Clone)]
pub struct StorageConsentGuard {
    inner: Arc<Inner>,
}

impl StorageConsentGuard {
    /// Create a storage consent guard for `data_dir` and `environment_id` with default 60m TTL.
    pub fn new(data_dir: PathBuf, environment_id: String) -> Self {
        Self::with_ttl_and_clock(
            data_dir,
            environment_id,
            Duration::from_secs(DEFAULT_TICKET_TTL_SECS),
            Arc::new(Utc::now),
        )
    }

    /// Create a storage consent guard with custom ticket TTL and clock (for tests).
    pub fn with_ttl_and_clock(
        data_dir: PathBuf,
        environment_id: String,
        ticket_ttl: Duration,
        clock: ClockFn,
    ) -> Self {
        let now = (clock)();
        let (loaded, next_seq) =
            load_persisted_tickets(&data_dir.join(CONSENT_TICKETS_FILENAME), now);
        Self {
            inner: Arc::new(Inner {
                data_dir,
                environment_id,
                ticket_ttl,
                clock,
                scan_lock: Mutex::new(()),
                latest_report: Mutex::new(None),
                tickets: Mutex::new(loaded),
                next_ticket_seq: AtomicU64::new(next_seq),
            }),
        }
    }

    /// Path where consent tickets are atomically persisted on disk.
    pub fn tickets_path(&self) -> PathBuf {
        self.inner.data_dir.join(CONSENT_TICKETS_FILENAME)
    }

    /// Return the most recent cached scan report, if any.
    pub fn latest_report(&self) -> Option<StorageUsageReport> {
        self.inner
            .latest_report
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Return a stored ticket by `approval_id`, if present.
    pub fn get_ticket(&self, approval_id: &str) -> Option<StorageConsentTicket> {
        self.inner
            .tickets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(approval_id)
            .map(|stored| stored.ticket.clone())
    }

    /// Compute the deterministic SHA-256 binding digest for a set of selections in `environment_id`.
    pub fn binding_digest(environment_id: &str, selections: &[StorageCleanSelection]) -> String {
        let mut pairs: Vec<String> = selections
            .iter()
            .map(|sel| format!("{}\0{}", sel.id, sel.token))
            .collect();
        pairs.sort();

        let mut hasher = Sha256::new();
        hasher.update(b"storage-compact:v1:");
        hasher.update(environment_id.as_bytes());
        hasher.update(b":");
        for pair in pairs {
            hasher.update(pair.as_bytes());
            hasher.update(b"\n");
        }
        hex_encode(&hasher.finalize())
    }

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
        let mut budget = WalkBudget::new(MAX_WALK_ENTRIES);

        let entries = match fs::read_dir(data_dir) {
            Ok(rd) => {
                let mut collected = Vec::new();
                for entry in rd.flatten() {
                    collected.push(entry);
                }
                collected.sort_by_key(|e| e.file_name());
                collected
            }
            Err(err) => {
                notes.push(format!("could not read data directory: {err}"));
                let report = StorageUsageReport {
                    scanned_at,
                    duration_ms: started.elapsed().as_millis() as u64,
                    data_dir: data_dir.display().to_string(),
                    total_bytes: 0,
                    removable_bytes: 0,
                    items,
                    notes,
                };
                *self
                    .inner
                    .latest_report
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
                return report;
            }
        };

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

            items.push(build_item(
                kind, &name, &full_path, label, state, reason, stats,
            ));
        }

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

        if budget.exhausted {
            notes.push(format!(
                "storage scan reached entry cap ({MAX_WALK_ENTRIES}); totals may be partial"
            ));
        }

        items.sort_by(|a, b| a.id.cmp(&b.id));

        let total_bytes: u64 = items.iter().map(|i| i.bytes).sum();
        let removable_bytes: u64 = items
            .iter()
            .filter(|i| i.state == StorageItemState::Removable)
            .map(|i| i.bytes)
            .sum();

        let report = StorageUsageReport {
            scanned_at,
            duration_ms: started.elapsed().as_millis() as u64,
            data_dir: data_dir.display().to_string(),
            total_bytes,
            removable_bytes,
            items,
            notes,
        };

        *self
            .inner
            .latest_report
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
        report
    }

    /// Mark an open, unexpired, unconsumed, unrevoked consent ticket as person-approved and persist.
    pub fn approve_ticket(&self, approval_id: &str) -> Result<StorageConsentTicket, String> {
        let now = (self.inner.clock)();
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let Some(stored) = tickets.get_mut(approval_id) else {
            return Err("approval ticket not found".to_owned());
        };
        if stored.ticket.consumed {
            return Err("approval ticket already consumed".to_owned());
        }
        if stored.ticket.revoked {
            return Err("approval ticket revoked".to_owned());
        }
        if now > stored.expires_at_dt {
            return Err("approval ticket expired".to_owned());
        }
        let prev_approved = stored.ticket.approved;
        stored.ticket.approved = true;
        let updated = stored.ticket.clone();
        if let Err(err) = persist_tickets_atomic(&self.tickets_path(), &tickets) {
            if let Some(entry) = tickets.get_mut(approval_id) {
                entry.ticket.approved = prev_approved;
            }
            return Err(format!("could not persist approved ticket: {err}"));
        }
        Ok(updated)
    }

    /// Revoke a consent ticket so it can never be approved or executed (even across restarts).
    pub fn revoke_ticket(&self, approval_id: &str) -> Result<StorageConsentTicket, String> {
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let Some(stored) = tickets.get_mut(approval_id) else {
            return Err("approval ticket not found".to_owned());
        };
        if stored.ticket.consumed {
            return Err("approval ticket already consumed".to_owned());
        }
        let prev_revoked = stored.ticket.revoked;
        stored.ticket.revoked = true;
        let updated = stored.ticket.clone();
        if let Err(err) = persist_tickets_atomic(&self.tickets_path(), &tickets) {
            if let Some(entry) = tickets.get_mut(approval_id) {
                entry.ticket.revoked = prev_revoked;
            }
            return Err(format!("could not persist revoked ticket: {err}"));
        }
        Ok(updated)
    }

    /// Preview, request person consent for, or execute storage compaction for removable items.
    pub fn request_or_execute(
        &self,
        dry_run: bool,
        selections: Option<Vec<StorageCleanSelection>>,
        approval_id: Option<&str>,
        actor: &str,
        host_log: Option<&HostLogWriter>,
    ) -> StorageCompactionOutcome {
        let report = match self.latest_report() {
            Some(existing) => existing,
            None => self.scan(),
        };

        let matched_items = match resolve_selections(&report, selections) {
            Ok(items) => items,
            Err((code, message)) => {
                if dry_run && code == "nothing_removable" {
                    return StorageCompactionOutcome::Preview {
                        items: Vec::new(),
                        bytes: 0,
                    };
                }
                return StorageCompactionOutcome::Refused { code, message };
            }
        };

        let total_bytes: u64 = matched_items.iter().map(|i| i.bytes).sum();

        if dry_run {
            return StorageCompactionOutcome::Preview {
                items: matched_items,
                bytes: total_bytes,
            };
        }

        let resolved_selections: Vec<StorageCleanSelection> = matched_items
            .iter()
            .map(|item| StorageCleanSelection {
                id: item.id.clone(),
                token: item.token.clone(),
            })
            .collect();
        let digest = Self::binding_digest(&self.inner.environment_id, &resolved_selections);
        let now = (self.inner.clock)();

        let Some(approval_id) = approval_id else {
            let expires_at_dt = now
                + chrono::Duration::from_std(self.inner.ticket_ttl)
                    .unwrap_or_else(|_| chrono::Duration::seconds(DEFAULT_TICKET_TTL_SECS as i64));
            let ticket = StorageConsentTicket {
                approval_id: new_id("stg"),
                binding_digest: digest,
                environment_id: self.inner.environment_id.clone(),
                items: resolved_selections,
                total_bytes,
                summary: build_approval_summary(&matched_items, total_bytes),
                created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
                expires_at: expires_at_dt.to_rfc3339_opts(SecondsFormat::Millis, true),
                approved: false,
                consumed: false,
                revoked: false,
            };

            {
                let mut tickets = self.inner.tickets.lock().unwrap_or_else(|e| e.into_inner());
                let prev_tickets = tickets.clone();
                prune_old_tickets(&mut tickets, now, MAX_PENDING_TICKETS.saturating_sub(1));
                let insertion_seq = self.inner.next_ticket_seq.fetch_add(1, Ordering::Relaxed);
                tickets.insert(
                    ticket.approval_id.clone(),
                    StoredTicket {
                        ticket: ticket.clone(),
                        created_at_dt: now,
                        expires_at_dt,
                        insertion_seq,
                    },
                );
                if let Err(err) = persist_tickets_atomic(&self.tickets_path(), &tickets) {
                    *tickets = prev_tickets;
                    return StorageCompactionOutcome::Refused {
                        code: "ticket_persist_failed".to_owned(),
                        message: format!("Could not persist storage approval ticket: {err}"),
                    };
                }
            }

            if let Some(log) = host_log {
                log.record(
                    HostLogLevel::Info,
                    "diagnostics.storage",
                    format!(
                        "storage compaction consent requested approval_id={} items={} bytes={}",
                        ticket.approval_id,
                        ticket.items.len(),
                        ticket.total_bytes
                    ),
                    Some(json!({
                        "approvalId": ticket.approval_id,
                        "actor": actor,
                        "itemCount": ticket.items.len(),
                        "totalBytes": ticket.total_bytes,
                    })),
                );
            }

            return StorageCompactionOutcome::NeedsConsent { ticket };
        };

        // Verify and atomically consume the single-use consent ticket.
        {
            let mut tickets = self.inner.tickets.lock().unwrap_or_else(|e| e.into_inner());
            let Some(stored) = tickets.get_mut(approval_id) else {
                return StorageCompactionOutcome::Refused {
                    code: "ticket_not_found".to_owned(),
                    message: "Approval ticket was not found; request a new approval.".to_owned(),
                };
            };
            if stored.ticket.consumed {
                return StorageCompactionOutcome::Refused {
                    code: "ticket_already_consumed".to_owned(),
                    message: "Approval ticket has already been used; request a new approval."
                        .to_owned(),
                };
            }
            if stored.ticket.revoked {
                return StorageCompactionOutcome::Refused {
                    code: "ticket_revoked".to_owned(),
                    message: "Approval ticket has been revoked; request a new approval.".to_owned(),
                };
            }
            if now > stored.expires_at_dt {
                return StorageCompactionOutcome::Refused {
                    code: "ticket_expired".to_owned(),
                    message: "Approval ticket has expired; request a new approval.".to_owned(),
                };
            }
            if !stored.ticket.approved {
                return StorageCompactionOutcome::Refused {
                    code: "ticket_not_approved".to_owned(),
                    message: "Approval ticket has not been approved by a person yet.".to_owned(),
                };
            }
            if stored.ticket.environment_id != self.inner.environment_id
                || !token_eq(&stored.ticket.binding_digest, &digest)
            {
                return StorageCompactionOutcome::Refused {
                    code: "binding_mismatch".to_owned(),
                    message:
                        "Approval ticket does not match the requested items or their current state."
                            .to_owned(),
                };
            }
            stored.ticket.consumed = true;
            if let Err(err) = persist_tickets_atomic(&self.tickets_path(), &tickets) {
                if let Some(entry) = tickets.get_mut(approval_id) {
                    entry.ticket.consumed = false;
                }
                return StorageCompactionOutcome::Refused {
                    code: "ticket_persist_failed".to_owned(),
                    message: format!("Could not persist consumed storage approval ticket: {err}"),
                };
            }
        }

        // Re-scan live filesystem and re-verify each item's token and canonical containment.
        let live_report = self.scan();
        let live_by_id: HashMap<&str, &StorageUsageItem> = live_report
            .items
            .iter()
            .map(|item| (item.id.as_str(), item))
            .collect();

        let canonical_root = match fs::canonicalize(&self.inner.data_dir) {
            Ok(root) => root,
            Err(err) => {
                return StorageCompactionOutcome::Refused {
                    code: "data_dir_unavailable".to_owned(),
                    message: format!("Could not resolve host data directory: {err}"),
                };
            }
        };

        let mut results = Vec::with_capacity(resolved_selections.len());
        let mut freed_bytes = 0u64;

        for sel in &resolved_selections {
            let Some(live_item) = live_by_id.get(sel.id.as_str()).copied() else {
                results.push(StorageCleanItemResult {
                    id: sel.id.clone(),
                    kind: StorageItemKind::Other,
                    path: String::new(),
                    outcome: "skipped_missing".to_owned(),
                    reason: "Item no longer exists on disk.".to_owned(),
                    bytes: 0,
                    removed_files: 0,
                });
                continue;
            };

            if live_item.state != StorageItemState::Removable || !live_item.kind.is_removable_kind()
            {
                results.push(StorageCleanItemResult {
                    id: live_item.id.clone(),
                    kind: live_item.kind,
                    path: live_item.path.clone(),
                    outcome: "refused_unsafe".to_owned(),
                    reason: "Item is not removable.".to_owned(),
                    bytes: 0,
                    removed_files: 0,
                });
                continue;
            }

            if !token_eq(&live_item.token, &sel.token) {
                results.push(StorageCleanItemResult {
                    id: live_item.id.clone(),
                    kind: live_item.kind,
                    path: live_item.path.clone(),
                    outcome: "skipped_changed".to_owned(),
                    reason: "Item changed on disk after approval; skipped.".to_owned(),
                    bytes: 0,
                    removed_files: 0,
                });
                continue;
            }

            match remove_rotated_log(&canonical_root, &live_item.id, &sel.token) {
                Ok(bytes) => {
                    freed_bytes = freed_bytes.saturating_add(bytes);
                    results.push(StorageCleanItemResult {
                        id: live_item.id.clone(),
                        kind: live_item.kind,
                        path: live_item.path.clone(),
                        outcome: "removed".to_owned(),
                        reason: "Removed approved item.".to_owned(),
                        bytes,
                        removed_files: 1,
                    });
                }
                Err(refusal) => {
                    let (outcome, reason) = match refusal {
                        RemoveRefusal::Changed => (
                            "skipped_changed",
                            "Item changed on disk after approval; skipped.".to_owned(),
                        ),
                        RemoveRefusal::Unsafe(message) => ("refused_unsafe", message),
                        RemoveRefusal::Io(message) => ("failed", message),
                    };
                    results.push(StorageCleanItemResult {
                        id: live_item.id.clone(),
                        kind: live_item.kind,
                        path: live_item.path.clone(),
                        outcome: outcome.to_owned(),
                        reason,
                        bytes: 0,
                        removed_files: 0,
                    });
                }
            }
        }

        // Refresh cached report after compaction.
        let _ = self.scan();

        let log_path = host_log.map(|log| {
            log.record(
                HostLogLevel::Info,
                "diagnostics.storage",
                format!(
                    "storage compaction executed approval_id={} freed_bytes={}",
                    approval_id, freed_bytes
                ),
                Some(json!({
                    "approvalId": approval_id,
                    "actor": actor,
                    "freedBytes": freed_bytes,
                    "results": results.iter().map(|r| json!({
                        "id": r.id,
                        "kind": r.kind.as_str(),
                        "outcome": r.outcome,
                        "bytes": r.bytes,
                        "removedFiles": r.removed_files,
                    })).collect::<Vec<_>>(),
                })),
            );
            log.path().display().to_string()
        });

        StorageCompactionOutcome::Executed {
            results,
            freed_bytes,
            log_path,
        }
    }
}

fn resolve_selections(
    report: &StorageUsageReport,
    selections: Option<Vec<StorageCleanSelection>>,
) -> Result<Vec<StorageUsageItem>, (String, String)> {
    let by_id: HashMap<&str, &StorageUsageItem> = report
        .items
        .iter()
        .map(|item| (item.id.as_str(), item))
        .collect();

    match selections {
        None => {
            let removable: Vec<StorageUsageItem> = report
                .items
                .iter()
                .filter(|item| {
                    item.state == StorageItemState::Removable && item.kind.is_removable_kind()
                })
                .cloned()
                .collect();
            if removable.is_empty() {
                return Err((
                    "nothing_removable".to_owned(),
                    "No removable storage items were found.".to_owned(),
                ));
            }
            Ok(removable)
        }
        Some(sels) => {
            if sels.is_empty() {
                return Err((
                    "empty_selection".to_owned(),
                    "At least one storage item must be selected.".to_owned(),
                ));
            }
            let mut seen = HashSet::new();
            let mut matched = Vec::with_capacity(sels.len());
            for sel in sels {
                if !seen.insert(sel.id.clone()) {
                    return Err((
                        "duplicate_selection".to_owned(),
                        format!("Duplicate storage item selection: {}", sel.id),
                    ));
                }
                let Some(item) = by_id.get(sel.id.as_str()).copied() else {
                    return Err((
                        "item_not_found".to_owned(),
                        format!(
                            "Storage item '{}' was not found in the latest scan.",
                            sel.id
                        ),
                    ));
                };
                if item.state != StorageItemState::Removable || !item.kind.is_removable_kind() {
                    return Err((
                        "item_not_removable".to_owned(),
                        format!(
                            "Storage item '{}' is protected and cannot be deleted.",
                            sel.id
                        ),
                    ));
                }
                if !token_eq(&item.token, &sel.token) {
                    return Err((
                        "stale_token".to_owned(),
                        format!(
                            "Storage item '{}' changed since the scan; rescan and retry.",
                            sel.id
                        ),
                    ));
                }
                matched.push(item.clone());
            }
            Ok(matched)
        }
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

fn is_rotated_log_name(name: &str) -> bool {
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
}

impl WalkBudget {
    fn new(limit: usize) -> Self {
        Self {
            remaining: limit,
            exhausted: false,
        }
    }

    fn take(&mut self) -> bool {
        if self.remaining == 0 {
            self.exhausted = true;
            return false;
        }
        self.remaining -= 1;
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

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn build_approval_summary(items: &[StorageUsageItem], total_bytes: u64) -> String {
    let noun = if items.len() == 1 { "item" } else { "items" };
    let mut lines = vec![format!(
        "Delete {} removable storage {} ({} bytes):",
        items.len(),
        noun,
        total_bytes
    )];
    for item in items {
        lines.push(format!(
            "- [{}] {} ({} bytes)",
            item.kind.as_str(),
            item.path,
            item.bytes
        ));
    }
    lines.join("\n")
}

fn is_pending_ticket(stored: &StoredTicket, now: DateTime<Utc>) -> bool {
    !stored.ticket.consumed && !stored.ticket.revoked && now <= stored.expires_at_dt
}

fn prune_old_tickets(
    tickets: &mut HashMap<String, StoredTicket>,
    now: DateTime<Utc>,
    max_pending: usize,
) {
    // Retain recently expired/consumed/revoked tickets briefly while the table is below capacity
    // so replay/revoke/expiry calls return specific refusal codes; once at capacity, drop
    // inactive entries first before evicting any live pending ticket.
    if tickets.len() >= MAX_PENDING_TICKETS {
        tickets.retain(|_, stored| is_pending_ticket(stored, now));
    }

    let pending_count = tickets
        .values()
        .filter(|stored| is_pending_ticket(stored, now))
        .count();
    if pending_count <= max_pending {
        return;
    }

    // Evict oldest unapproved pending tickets first, then oldest approved pending tickets,
    // keeping both memory and persisted JSON strictly O(1) bounded.
    let mut pending_keys: Vec<(bool, DateTime<Utc>, u64, String)> = tickets
        .iter()
        .filter(|(_, stored)| is_pending_ticket(stored, now))
        .map(|(id, stored)| {
            (
                stored.ticket.approved,
                stored.created_at_dt,
                stored.insertion_seq,
                id.clone(),
            )
        })
        .collect();
    pending_keys.sort();

    let to_evict = pending_count - max_pending;
    for (_, _, _, id) in pending_keys.into_iter().take(to_evict) {
        tickets.remove(&id);
    }
}

fn load_persisted_tickets(path: &Path, now: DateTime<Utc>) -> (HashMap<String, StoredTicket>, u64) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (HashMap::new(), 0);
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_TICKET_FILE_BYTES {
        return (HashMap::new(), 0);
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(_) => return (HashMap::new(), 0),
    };
    let Ok(fd_meta) = file.metadata() else {
        return (HashMap::new(), 0);
    };
    if !fd_meta.is_file() || fd_meta.len() > MAX_TICKET_FILE_BYTES {
        return (HashMap::new(), 0);
    }

    let mut bytes = Vec::with_capacity((fd_meta.len() as usize).min(64 * 1024));
    let mut limited = file.take(MAX_TICKET_FILE_BYTES + 1);
    if limited.read_to_end(&mut bytes).is_err() || (bytes.len() as u64) > MAX_TICKET_FILE_BYTES {
        return (HashMap::new(), 0);
    }

    let store: PersistedTicketStore = match serde_json::from_slice(&bytes) {
        Ok(store) => store,
        Err(_) => return (HashMap::new(), 0),
    };
    if store.version != CONSENT_TICKETS_SCHEMA_VERSION {
        return (HashMap::new(), 0);
    }
    let mut map = HashMap::with_capacity(store.tickets.len().min(MAX_PENDING_TICKETS));
    let mut next_seq = 0u64;
    for ticket in store.tickets {
        let Ok(parsed_exp) = DateTime::parse_from_rfc3339(&ticket.expires_at) else {
            continue;
        };
        let expires_at_dt = parsed_exp.with_timezone(&Utc);
        let created_at_dt = DateTime::parse_from_rfc3339(&ticket.created_at)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or(expires_at_dt);
        let insertion_seq = next_seq;
        next_seq = next_seq.saturating_add(1);
        map.insert(
            ticket.approval_id.clone(),
            StoredTicket {
                ticket,
                created_at_dt,
                expires_at_dt,
                insertion_seq,
            },
        );
    }
    prune_old_tickets(&mut map, now, MAX_PENDING_TICKETS);
    (map, next_seq)
}

fn persist_tickets_atomic(
    path: &Path,
    tickets: &HashMap<String, StoredTicket>,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut list: Vec<StorageConsentTicket> = tickets.values().map(|s| s.ticket.clone()).collect();
    list.sort_by(|a, b| a.approval_id.cmp(&b.approval_id));

    let payload = PersistedTicketStore {
        version: CONSENT_TICKETS_SCHEMA_VERSION,
        tickets: list,
    };
    let body = serde_json::to_vec(&payload).map_err(std::io::Error::other)?;

    let tmp_name = format!(".{CONSENT_TICKETS_FILENAME}.tmp.{}", Uuid::new_v4());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let write_result = (|| -> std::io::Result<()> {
        let mut file = options.open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&body)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }

    Ok(())
}

/// Identity of one regular file. Unix: device, inode, length, modification and change times;
/// rewriting, touching or replacing the file changes it (user space cannot set the change time
/// back, and a replacement is a new inode). Elsewhere stable std has no inode or change time, so the
/// length, both timestamps and a SHA-256 of the contents stand in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    dev: u64,
    ino: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    content: [u8; 32],
}

/// Largest rotated log whose contents are hashed for its identity off Unix; a larger one is
/// reported for a person instead of offered for deletion.
#[cfg(not(unix))]
const MAX_HASHED_LOG_BYTES: u64 = 64 * 1024 * 1024;

impl FileIdentity {
    /// The identity of the regular file at `path` described by `meta`; None when it cannot be
    /// established (then the file is never offered for deletion).
    #[cfg(unix)]
    fn read(_path: &Path, meta: &fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            content: [0; 32],
        })
    }

    #[cfg(not(unix))]
    fn read(path: &Path, meta: &fs::Metadata) -> Option<Self> {
        fn split(time: std::io::Result<std::time::SystemTime>) -> Option<(i64, i64)> {
            let d = time.ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((
                i64::try_from(d.as_secs()).ok()?,
                i64::from(d.subsec_nanos()),
            ))
        }
        if !meta.is_file() || meta.len() > MAX_HASHED_LOG_BYTES {
            return None;
        }
        let modified = split(meta.modified())?;
        let changed = split(meta.created())?;
        let mut file = File::open(path).ok()?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut read_total = 0u64;
        loop {
            let n = file.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            read_total += n as u64;
            hasher.update(&buf[..n]);
        }
        if read_total != meta.len() {
            return None;
        }
        Some(Self {
            dev: 0,
            ino: 0,
            len: meta.len(),
            modified,
            changed,
            content: hasher.finalize().into(),
        })
    }

    #[cfg(unix)]
    // `libc::stat` field types differ by platform (dev_t is i32 on macOS, nsec fields are c_long);
    // the casts match what `std::os::unix::fs::MetadataExt` returns on each.
    // discipline-allow: suppression-reason the casts are needed where libc::stat field types differ
    #[allow(clippy::unnecessary_cast)]
    fn of_stat(st: &libc::stat) -> Self {
        Self {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
            len: st.st_size as u64,
            modified: (st.st_mtime as i64, st.st_mtime_nsec as i64),
            changed: (st.st_ctime as i64, st.st_ctime_nsec as i64),
            content: [0; 32],
        }
    }
}

fn rotated_log_token(rel_path: &str, identity: &FileIdentity) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"storage-item:v2:rotated_logs\0");
    hasher.update(rel_path.as_bytes());
    hasher.update(b"\0");
    for part in [identity.dev, identity.ino, identity.len] {
        hasher.update(part.to_le_bytes());
    }
    for part in [
        identity.modified.0,
        identity.modified.1,
        identity.changed.0,
        identity.changed.1,
    ] {
        hasher.update(part.to_le_bytes());
    }
    hasher.update(identity.content);
    hex_encode(&hasher.finalize())
}

/// Why one approved rotated log was not deleted.
enum RemoveRefusal {
    /// It is a different file, or the same file with other contents, than the person approved.
    Changed,
    Unsafe(String),
    Io(String),
}

/// The file name of a rotated log item id (`rotated_logs:logs/<name>`): one plain name directly
/// inside `logs/`, never a path.
fn rotated_log_name(id: &str) -> Option<&str> {
    let name = id.strip_prefix("rotated_logs:logs/")?;
    let plain = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && is_rotated_log_name(name);
    plain.then_some(name)
}

/// A private name inside `logs/` an approved file is moved to before it is checked and deleted.
fn quarantine_name() -> String {
    format!(".storage-clean-{}", Uuid::new_v4().simple())
}

/// Where a moved file goes back when the original name was taken again meanwhile.
fn kept_name(name: &str) -> String {
    format!("{name}.storage-kept-{}", Uuid::new_v4().simple())
}

/// Deletes one approved rotated log, Unix. `logs/` is opened without following links below the
/// canonical data dir; through that handle the entry is read with `fstatat(AT_SYMLINK_NOFOLLOW)`
/// and must give the approved token, then it is moved (one atomic rename) to a private name and
/// unlinked there only when the moved entry is that same inode, unchanged (a rename changes only
/// its change time). Whatever the rename caught otherwise goes back under its name
/// (never over a file that took the name meanwhile), so a swapped folder, a link, a rotation or a
/// replaced file is never deleted.
#[cfg(unix)]
fn remove_rotated_log(
    canonical_root: &Path,
    id: &str,
    approved_token: &str,
) -> Result<u64, RemoveRefusal> {
    use std::ffi::{CStr, CString};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt;

    fn c_name(name: &str) -> Result<CString, RemoveRefusal> {
        CString::new(name)
            .map_err(|_| RemoveRefusal::Unsafe("Refusing to delete an invalid name.".to_owned()))
    }
    fn exists(dir: i32, name: &CStr) -> bool {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        unsafe { libc::fstatat(dir, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) == 0 }
    }
    /// Puts a moved entry back: a hard link (never replaces), else a rename when the name is
    /// still free, else a kept name beside it. Nothing is deleted on this path.
    fn restore(dir: i32, moved: &CStr, name: &str) {
        let Ok(original) = CString::new(name) else {
            return;
        };
        if unsafe { libc::linkat(dir, moved.as_ptr(), dir, original.as_ptr(), 0) } == 0 {
            unsafe { libc::unlinkat(dir, moved.as_ptr(), 0) };
            return;
        }
        let target = if exists(dir, &original) {
            match CString::new(kept_name(name)) {
                Ok(kept) => kept,
                Err(_) => return,
            }
        } else {
            original
        };
        unsafe { libc::renameat(dir, moved.as_ptr(), dir, target.as_ptr()) };
    }

    let Some(name) = rotated_log_name(id) else {
        return Err(RemoveRefusal::Unsafe(
            "Refusing to delete an entry that is not a rotated log.".to_owned(),
        ));
    };
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(canonical_root)
        .map_err(|e| RemoveRefusal::Io(format!("could not open host data directory: {e}")))?;
    let logs_fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            c"logs".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if logs_fd < 0 {
        return Err(RemoveRefusal::Unsafe(format!(
            "Refusing to delete: logs is not a plain folder ({}).",
            std::io::Error::last_os_error()
        )));
    }
    let logs = unsafe { OwnedFd::from_raw_fd(logs_fd) };
    let dir = logs.as_raw_fd();
    let name_c = c_name(name)?;
    // The approved file, checked in full where it is (a rename changes the change time).
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir, name_c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(RemoveRefusal::Changed);
    }
    if st.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(RemoveRefusal::Unsafe(
            "Refusing to delete an entry that is not a regular file.".to_owned(),
        ));
    }
    let approved = FileIdentity::of_stat(&st);
    if !token_eq(
        &rotated_log_token(&format!("logs/{name}"), &approved),
        approved_token,
    ) {
        return Err(RemoveRefusal::Changed);
    }
    let moved = c_name(&quarantine_name())?;
    if unsafe { libc::renameat(dir, name_c.as_ptr(), dir, moved.as_ptr()) } != 0 {
        let err = std::io::Error::last_os_error();
        return Err(if err.kind() == std::io::ErrorKind::NotFound {
            RemoveRefusal::Changed
        } else {
            RemoveRefusal::Io(format!("could not move file aside: {err}"))
        });
    }
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir, moved.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        restore(dir, &moved, name);
        return Err(RemoveRefusal::Changed);
    }
    if st.st_mode & libc::S_IFMT != libc::S_IFREG {
        restore(dir, &moved, name);
        return Err(RemoveRefusal::Unsafe(
            "Refusing to delete an entry that is not a regular file.".to_owned(),
        ));
    }
    // What the rename caught must be that same inode, unchanged (all but the change time).
    let caught = FileIdentity::of_stat(&st);
    if (caught.dev, caught.ino, caught.len, caught.modified)
        != (approved.dev, approved.ino, approved.len, approved.modified)
    {
        restore(dir, &moved, name);
        return Err(RemoveRefusal::Changed);
    }
    if unsafe { libc::unlinkat(dir, moved.as_ptr(), 0) } != 0 {
        let err = std::io::Error::last_os_error();
        restore(dir, &moved, name);
        return Err(RemoveRefusal::Io(format!("could not remove file: {err}")));
    }
    Ok(approved.len)
}

/// Other platforms: the same move-aside, check and delete by path. The check of the moved file
/// includes its contents, so at worst an identical copy of the approved file is deleted.
#[cfg(not(unix))]
fn remove_rotated_log(
    canonical_root: &Path,
    id: &str,
    approved_token: &str,
) -> Result<u64, RemoveRefusal> {
    fn restore(logs: &Path, moved: &Path, name: &str) {
        let original = logs.join(name);
        if fs::hard_link(moved, &original).is_ok() {
            let _ = fs::remove_file(moved);
        } else if fs::symlink_metadata(&original).is_err() {
            let _ = fs::rename(moved, &original);
        } else {
            let _ = fs::rename(moved, logs.join(kept_name(name)));
        }
    }

    let Some(name) = rotated_log_name(id) else {
        return Err(RemoveRefusal::Unsafe(
            "Refusing to delete an entry that is not a rotated log.".to_owned(),
        ));
    };
    let logs = canonical_root.join("logs");
    let logs_meta = fs::symlink_metadata(&logs)
        .map_err(|e| RemoveRefusal::Io(format!("could not inspect logs folder: {e}")))?;
    if !logs_meta.is_dir() || logs_meta.file_type().is_symlink() {
        return Err(RemoveRefusal::Unsafe(
            "Refusing to delete: logs is not a plain folder.".to_owned(),
        ));
    }
    let moved = logs.join(quarantine_name());
    if let Err(err) = fs::rename(logs.join(name), &moved) {
        return Err(if err.kind() == std::io::ErrorKind::NotFound {
            RemoveRefusal::Changed
        } else {
            RemoveRefusal::Io(format!("could not move file aside: {err}"))
        });
    }
    let Ok(meta) = fs::symlink_metadata(&moved) else {
        restore(&logs, &moved, name);
        return Err(RemoveRefusal::Changed);
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        restore(&logs, &moved, name);
        return Err(RemoveRefusal::Unsafe(
            "Refusing to delete an entry that is not a regular file.".to_owned(),
        ));
    }
    let matches = FileIdentity::read(&moved, &meta).is_some_and(|identity| {
        token_eq(
            &rotated_log_token(&format!("logs/{name}"), &identity),
            approved_token,
        )
    });
    if !matches {
        restore(&logs, &moved, name);
        return Err(RemoveRefusal::Changed);
    }
    if let Err(err) = fs::remove_file(&moved) {
        restore(&logs, &moved, name);
        return Err(RemoveRefusal::Io(format!("could not remove file: {err}")));
    }
    Ok(meta.len())
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use chrono::TimeZone;

    fn make_removable_data_dir(dir: &Path) {
        fs::create_dir_all(dir.join("logs")).unwrap();
        fs::write(dir.join("logs/host.jsonl"), "{\"ok\":true}\n").unwrap();
        fs::write(dir.join("logs/host.jsonl.1"), "rotated-data\n").unwrap();
    }

    #[test]
    fn pending_tickets_stay_bounded_within_ttl_by_evicting_oldest() {
        let dir = tempfile::tempdir().unwrap();
        make_removable_data_dir(dir.path());

        let base_time = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
        let clock = Arc::new(Mutex::new(base_time));
        let clock_ref = clock.clone();
        let guard = StorageConsentGuard::with_ttl_and_clock(
            dir.path().to_path_buf(),
            "env-bound".to_owned(),
            Duration::from_secs(DEFAULT_TICKET_TTL_SECS),
            Arc::new(move || *clock_ref.lock().unwrap()),
        );

        let report = guard.scan();
        let rotated = report
            .items
            .iter()
            .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
            .unwrap()
            .clone();
        let sel = vec![StorageCleanSelection {
            id: rotated.id.clone(),
            token: rotated.token.clone(),
        }];

        let cap = MAX_PENDING_TICKETS;
        let total_issued = cap + 5;
        let mut issued_ids = Vec::with_capacity(total_issued);
        for i in 0..total_issued {
            *clock.lock().unwrap() = base_time + chrono::Duration::seconds(i as i64);
            match guard.request_or_execute(false, Some(sel.clone()), None, "agent", None) {
                StorageCompactionOutcome::NeedsConsent { ticket } => {
                    issued_ids.push(ticket.approval_id);
                }
                other => panic!("expected NeedsConsent on issue {i}, got {other:?}"),
            }
        }

        let in_mem_count = guard.inner.tickets.lock().unwrap().len();
        assert!(
            in_mem_count <= cap,
            "pending tickets in memory must stay <= {cap}, got {in_mem_count}"
        );

        let raw = fs::read(guard.tickets_path()).unwrap();
        let persisted: PersistedTicketStore = serde_json::from_slice(&raw).unwrap();
        assert!(
            persisted.tickets.len() <= cap,
            "persisted pending tickets must stay <= {cap}, got {}",
            persisted.tickets.len()
        );

        // Oldest 5 tickets must have been evicted; newest `cap` tickets must still exist.
        for evicted_id in &issued_ids[..5] {
            assert!(
                guard.get_ticket(evicted_id).is_none(),
                "oldest ticket {evicted_id} should have been evicted"
            );
        }
        for retained_id in &issued_ids[5..] {
            assert!(
                guard.get_ticket(retained_id).is_some(),
                "recent ticket {retained_id} should still be retained"
            );
        }

        // An approved pending ticket must survive an unapproved ticket burst within TTL.
        let approved_id = issued_ids[5].clone();
        guard.approve_ticket(&approved_id).unwrap();
        for i in 0..10 {
            *clock.lock().unwrap() =
                base_time + chrono::Duration::seconds((total_issued + i) as i64);
            assert!(matches!(
                guard.request_or_execute(false, Some(sel.clone()), None, "agent", None),
                StorageCompactionOutcome::NeedsConsent { .. }
            ));
        }
        assert!(
            guard.get_ticket(&approved_id).is_some(),
            "approved pending ticket should be retained over older unapproved tickets"
        );
        assert!(guard.inner.tickets.lock().unwrap().len() <= cap);
    }

    #[cfg(unix)]
    #[test]
    fn load_persisted_tickets_rejects_symlink_ticket_file() {
        use std::os::unix::fs::symlink;

        let outer = tempfile::tempdir().unwrap();
        let data_dir = outer.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let outside_file = outer.path().join("outside-tickets.json");
        let now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
        let payload = PersistedTicketStore {
            version: CONSENT_TICKETS_SCHEMA_VERSION,
            tickets: vec![StorageConsentTicket {
                approval_id: "stg_symlink_target".to_owned(),
                binding_digest: "0".repeat(64),
                environment_id: "env-sym".to_owned(),
                items: Vec::new(),
                total_bytes: 0,
                summary: "symlink test".to_owned(),
                created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
                expires_at: (now + chrono::Duration::hours(1))
                    .to_rfc3339_opts(SecondsFormat::Millis, true),
                approved: true,
                consumed: false,
                revoked: false,
            }],
        };
        fs::write(&outside_file, serde_json::to_vec(&payload).unwrap()).unwrap();
        symlink(&outside_file, data_dir.join(CONSENT_TICKETS_FILENAME)).unwrap();

        let guard = StorageConsentGuard::new(data_dir, "env-sym".to_owned());
        assert!(
            guard.get_ticket("stg_symlink_target").is_none(),
            "symlinked consent ticket file must be rejected"
        );
    }

    #[test]
    fn load_persisted_tickets_rejects_oversized_file_above_2mib() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
        let padding = "x".repeat(2 * 1024 * 1024 + 4096);
        let payload = PersistedTicketStore {
            version: CONSENT_TICKETS_SCHEMA_VERSION,
            tickets: vec![StorageConsentTicket {
                approval_id: "stg_oversized".to_owned(),
                binding_digest: "0".repeat(64),
                environment_id: "env-big".to_owned(),
                items: Vec::new(),
                total_bytes: 0,
                summary: padding,
                created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
                expires_at: (now + chrono::Duration::hours(1))
                    .to_rfc3339_opts(SecondsFormat::Millis, true),
                approved: true,
                consumed: false,
                revoked: false,
            }],
        };
        let encoded = serde_json::to_vec(&payload).unwrap();
        assert!(encoded.len() > 2 * 1024 * 1024);
        fs::write(dir.path().join(CONSENT_TICKETS_FILENAME), encoded).unwrap();

        let guard = StorageConsentGuard::new(dir.path().to_path_buf(), "env-big".to_owned());
        assert!(
            guard.get_ticket("stg_oversized").is_none(),
            "ticket file exceeding 2 MiB must be refused/ignored"
        );
    }
}
