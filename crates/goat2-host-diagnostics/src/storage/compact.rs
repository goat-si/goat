//! Previews a cleanup, asks a person for it, and carries out exactly what they approved.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::json;

use super::removal::{RemoveRefusal, remove_rotated_log};
use super::scan::{TRASH_ID, TRASHED_WORKTREES, is_trash_name, trash_token};
use super::tickets::{StoredTicket, persist_tickets_atomic, prune_old_tickets};
use super::{
    DEFAULT_TICKET_TTL_SECS, MAX_PENDING_TICKETS, StorageCleanItemResult, StorageCleanSelection,
    StorageCompactionOutcome, StorageConsentGuard, StorageConsentTicket, StorageItemKind,
    StorageItemState, StorageUsageItem, StorageUsageReport,
};
use crate::diagnostics::host_log::{HostLogLevel, HostLogWriter};
use crate::util::{new_id, token_eq};

impl StorageConsentGuard {
    /// Deletes one approved item, which the scan just now still listed with the approved token.
    fn remove_item(
        &self,
        canonical_root: &Path,
        item: &StorageUsageItem,
        now: DateTime<Utc>,
    ) -> Result<(u64, u64, String), RemoveRefusal> {
        let approved = "Removed approved item.".to_owned();
        if let Some(area) = item.kind.area() {
            let report = self
                .inner
                .reclaimer
                .remove_offered(area, &item.token, now.into())
                .ok_or(RemoveRefusal::Changed)?;
            if report.removed == 0 {
                return Err(RemoveRefusal::Unsafe(format!(
                    "Nothing was removed: {}.",
                    skipped_text(&report.skipped)
                )));
            }
            let reason = if report.skipped.is_empty() {
                approved
            } else {
                format!("Removed; kept {}.", skipped_text(&report.skipped))
            };
            return Ok((report.bytes_reclaimed, report.removed, reason));
        }
        if item.kind == StorageItemKind::Trash {
            let root = canonical_root.join("trash").join(TRASHED_WORKTREES);
            let name = item
                .id
                .strip_prefix(TRASH_ID)
                .filter(|name| is_trash_name(name))
                .ok_or_else(|| RemoveRefusal::Unsafe("Not a trash entry.".to_owned()))?;
            let same = |path: &Path| {
                fs::symlink_metadata(path).is_ok_and(|meta| {
                    meta.is_dir() && token_eq(&trash_token(name, &meta), &item.token)
                })
            };
            let removed = self
                .inner
                .reclaimer
                .remove_chosen(&root.join(name), &root, same);
            return match removed {
                Ok((bytes, files)) => Ok((bytes, files, approved)),
                Err(why) if why == "changed" => Err(RemoveRefusal::Changed),
                Err(why) => Err(RemoveRefusal::Io(why)),
            };
        }
        remove_rotated_log(canonical_root, &item.id, &item.token).map(|bytes| (bytes, 1, approved))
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
                let mut tickets = self.tickets();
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
                    return StorageCompactionOutcome::refused(
                        "ticket_persist_failed",
                        format!("Could not persist storage approval ticket: {err}"),
                    );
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
            let mut tickets = self.tickets();
            let Some(stored) = tickets.get_mut(approval_id) else {
                return StorageCompactionOutcome::refused(
                    "ticket_not_found",
                    "Approval ticket was not found; request a new approval.",
                );
            };
            if stored.ticket.consumed {
                return StorageCompactionOutcome::refused(
                    "ticket_already_consumed",
                    "Approval ticket has already been used; request a new approval.",
                );
            }
            if stored.ticket.revoked {
                return StorageCompactionOutcome::refused(
                    "ticket_revoked",
                    "Approval ticket has been revoked; request a new approval.",
                );
            }
            if now > stored.expires_at_dt {
                return StorageCompactionOutcome::refused(
                    "ticket_expired",
                    "Approval ticket has expired; request a new approval.",
                );
            }
            if !stored.ticket.approved {
                return StorageCompactionOutcome::refused(
                    "ticket_not_approved",
                    "Approval ticket has not been approved by a person yet.",
                );
            }
            if stored.ticket.environment_id != self.inner.environment_id
                || !token_eq(&stored.ticket.binding_digest, &digest)
            {
                return StorageCompactionOutcome::refused(
                    "binding_mismatch",
                    "Approval ticket does not match the requested items or their current state.",
                );
            }
            stored.ticket.consumed = true;
            if let Err(err) = persist_tickets_atomic(&self.tickets_path(), &tickets) {
                if let Some(entry) = tickets.get_mut(approval_id) {
                    entry.ticket.consumed = false;
                }
                return StorageCompactionOutcome::refused(
                    "ticket_persist_failed",
                    format!("Could not persist consumed storage approval ticket: {err}"),
                );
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
                return StorageCompactionOutcome::refused(
                    "data_dir_unavailable",
                    format!("Could not resolve host data directory: {err}"),
                );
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
                results.push(StorageCleanItemResult::kept(
                    live_item,
                    "refused_unsafe",
                    "Item is not removable.".to_owned(),
                ));
                continue;
            }

            if !token_eq(&live_item.token, &sel.token) {
                results.push(StorageCleanItemResult::kept(
                    live_item,
                    "skipped_changed",
                    "Item changed on disk after approval; skipped.".to_owned(),
                ));
                continue;
            }

            match self.remove_item(&canonical_root, live_item, now) {
                Ok((bytes, removed_files, reason)) => {
                    freed_bytes = freed_bytes.saturating_add(bytes);
                    results.push(StorageCleanItemResult {
                        id: live_item.id.clone(),
                        kind: live_item.kind,
                        path: live_item.path.clone(),
                        outcome: "removed".to_owned(),
                        reason,
                        bytes,
                        removed_files,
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
                    results.push(StorageCleanItemResult::kept(live_item, outcome, reason));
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
                    item.selected
                        && item.state == StorageItemState::Removable
                        && item.kind.is_removable_kind()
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

fn skipped_text(skipped: &std::collections::BTreeMap<String, u64>) -> String {
    let parts: Vec<String> = skipped
        .iter()
        .map(|(why, n)| format!("{n} {}", why.replace('_', " ")))
        .collect();
    parts.join(", ")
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
