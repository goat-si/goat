//! Pure contract-row assembly for `list_worktrees` (`WorktreeInventory`), moved out of
//! `goat2-host-core::worktree::inventory` (host free).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use goat2_contracts::{
    InventoryReason, InventoryTitle, IsoDateTime, McpThreadStatus, ProjectId, ProjectText,
    SafeInteger, ThreadId, WorktreeInventory, WorktreeInventoryCleanup, WorktreeInventoryRow,
    WorktreeInventoryThread, WorktreeSnapshotRow, limits::WORKTREE_INVENTORY_MAX_BYTES,
};
use goat2_host_worktree::{
    build_artifacts::Found as BuildArtifactsFound,
    cleanup_core::Decision as CleanupDecision,
    disk_usage::Usage as DiskUsage,
    inventory_core::{WorktreeFacts, real},
    snapshot::SnapshotRow,
};

const MAX_ROWS: usize = 1000;
const MAX_THREADS: usize = 200;
const MAX_PATH: usize = 4096;

/// Maps cleanup decisions by worktree path with UTF-16-bounded reasons.
pub fn cleanup_by_path(
    decisions: Vec<CleanupDecision>,
) -> HashMap<PathBuf, WorktreeInventoryCleanup> {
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
    decisions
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
}

/// Host-collected inputs needed to assemble a bounded [WorktreeInventory] payload.
pub struct WorktreeInventoryInputs<'a> {
    pub facts: &'a [WorktreeFacts],
    pub projects: &'a [(PathBuf, ProjectId)],
    pub sizes: &'a HashMap<PathBuf, DiskUsage>,
    pub last_used: &'a HashMap<PathBuf, i64>,
    pub cleanup_by_path: &'a HashMap<PathBuf, WorktreeInventoryCleanup>,
    pub artifacts: &'a HashMap<PathBuf, BuildArtifactsFound>,
    pub ledger: &'a [SnapshotRow],
}

/// Assembles a bounded `WorktreeInventory` contract payload from scanned worktree facts,
/// measured sizes, build artifacts, cleanup decisions, and snapshot ledger rows.
pub fn build_worktree_inventory(inputs: WorktreeInventoryInputs<'_>) -> WorktreeInventory {
    let WorktreeInventoryInputs {
        facts,
        projects,
        sizes,
        last_used,
        cleanup_by_path,
        artifacts,
        ledger,
    } = inputs;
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
    for fact in facts {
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
            build_artifacts: artifacts.get(&e.path).map(|found| found.to_contract()),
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
    WorktreeInventory {
        worktrees,
        snapshots,
        truncated,
    }
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
