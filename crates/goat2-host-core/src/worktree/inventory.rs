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
    let cleanup_by_path = if let Some(rules) = super::cleanup_run::rules(&host.inner.settings.get())
    {
        let decisions = super::cleanup_run::plan_facts(host, &git, &ctx, &facts, &rules, now).await;
        goat2_host_ports::core::worktree_inventory::cleanup_by_path(decisions)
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
    let ledger = host
        .inner
        .forge
        .worktree_snapshots()
        .rows()
        .map_err(InventoryError::Unavailable)?;
    Ok(
        goat2_host_ports::core::worktree_inventory::build_worktree_inventory(
            goat2_host_ports::core::worktree_inventory::WorktreeInventoryInputs {
                facts: &facts,
                projects: &projects,
                sizes: &sizes,
                last_used: &last_used,
                cleanup_by_path: &cleanup_by_path,
                artifacts: &artifacts,
                ledger: &ledger,
            },
        ),
    )
}
