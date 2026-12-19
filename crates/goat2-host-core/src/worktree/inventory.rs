//! The host halves of the worktree inventory: the scan context from this host's cards, projects and
//! managed records, and the `worktree.inventory`, `worktree.cleanup {dryRun}` and `list_worktrees`
//! answers. The host-free scan and preview rules are in goat2-host-worktree's `inventory_core`
//! (PART_HOT_W4 Wave A), re-exported here at their old paths.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::directory::managed_worktrees_directories;
use super::git::Git;
pub use super::inventory_core::*;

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
    let home = goat2_engine_api::home::home_dir();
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
        managed_repos_root: Some(super::managed_repo::managed_repos_root(
            &host.inner.opts.data_dir,
        )),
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
/// scanned facts; `sizeBytes` is measured within a time budget (`disk_usage`, null when unmeasured).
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
    // P5-09: the same linked worktrees' build output (folders, bytes within 1 s, .dSYM count).
    let linked = facts.iter().filter(|f| !f.entry.main && !f.entry.missing);
    let items = linked
        .map(|f| (f.entry.path.clone(), f.entry.repository.clone()))
        .collect();
    let artifacts =
        super::build_artifacts::scan_many(&git, items, std::time::Duration::from_secs(1)).await;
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
            super::cleanup_run::plan_facts(host, &git, &ctx, &facts, &rules, now)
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
