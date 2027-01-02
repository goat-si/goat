//! `remove_worktree` (C5-39) on this host: one worktree removed on a person's request.
//!
//! v1 `WorktreeInventoryService.removeChecked` (`apps/server/src/mcp/WorktreeInventoryService.ts`
//! :634-720 @ `916b5ccc1b2`): find the worktree among the projects' repositories on fresh facts,
//! refuse a main checkout, a project folder or a busy thread whatever the flags, refuse unsaved
//! work unless `force`, refuse deleting a branch whose commits nothing else holds unless
//! `deleteUnsavedBranch`, recheck the holders right before the removal, then remove and delete the
//! branch if asked. The removal itself is the owner's snapshot + rename-to-trash
//! (`worktree/removal.rs`), so even a forced removal keeps a restorable snapshot.

use std::path::{Path, PathBuf};

use goat2_contracts::{ProjectText, WorktreeRemoval};

use super::checkout_id::{CheckedDeleteRequest, CheckoutId, WorktreeDeleteRefusal, remove_checked};
use super::git::{Git, GitOptions};
use super::inventory::{
    CleanupEntry, CleanupPreview, InventoryError, WorktreeFacts, host_context, scan_one, scan_with,
    sweep_blocker, threads_within, unsaved_work,
};
use super::multi_repo_preflight::preflight_multi_repo_deletion_async;
use super::removal::{BRAIN_PERMIT_RAN_OUT, RemovalInput, RemovalOutcome};

pub use super::remove_core::*;

/// Stop only eligible bound sessions, and only when every observed holder belongs to one of
/// their process groups. The normal removal still acquires its lease and checks holders again.
async fn stop_cleanup_sessions(
    host: &crate::core::Host,
    facts: &WorktreeFacts,
) -> Result<(), RemoveRefusal> {
    let ctx = match host_context(host) {
        Ok(ctx) => ctx,
        Err(_) => return Ok(()),
    };
    let threads = threads_within(&ctx.threads, &facts.entry.path);
    if threads
        .iter()
        .any(|t| t.busy || (t.unfinished && !t.archived))
    {
        return Ok(());
    }
    let ids: Vec<_> = threads
        .iter()
        .map(|t| goat2_contracts::ThreadId::from(t.thread_id.as_str()))
        .collect();
    let sessions: Vec<_> = {
        let sessions = host
            .sessions_table()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ids.iter()
            .filter_map(|id| {
                sessions.get(id).map(|(generation, session)| {
                    (id.clone(), *generation, session.process_group_id())
                })
            })
            .collect()
    };
    if sessions.is_empty() {
        return Ok(());
    }
    let groups: Vec<i32> = sessions
        .iter()
        .filter_map(|(_, _, group)| *group)
        .filter(|g| *g > 0)
        .collect();
    let handles = super::handles::find_open_handles().await;
    if !handles.complete {
        return Ok(());
    }
    let root = real(&facts.entry.path);
    for (pid, path) in &handles.holders {
        if !path.starts_with(&root) {
            continue;
        }
        #[cfg(unix)]
        {
            let Ok(pid) = i32::try_from(*pid) else {
                return Ok(());
            };
            // SAFETY: getpgid only reads the process group for this PID.
            let group = unsafe { libc::getpgid(pid) };
            if !groups.contains(&group) {
                return Ok(());
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (pid, &groups);
            return Ok(());
        }
    }
    for (id, generation, _) in sessions {
        // Right before each stop (the handle scan above may have taken a while).
        brain_holds()?;
        if host
            .stop_idle_session_for_workspace_generation(&id, Some(generation))
            .await
            .is_err()
        {
            return Ok(());
        }
    }
    Ok(())
}

pub use goat2_host_core::worktree::remove_host::{PendingReceipt, RemoveRequest};

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn resolve_user_home(host: &crate::core::Host) -> Option<PathBuf> {
    host.options()
        .skills_home_dir
        .clone()
        .filter(|h| !h.as_os_str().is_empty())
        .or_else(goat2_host_service::config::home_dir)
}

/// The threads bound to `path` that would make a removal unsafe now: busy (a run, a queue, an ask)
/// or with a live engine session (its process may have files open there).
fn holder_now(host: &crate::core::Host, path: &Path) -> Option<String> {
    let ctx = host_context(host).ok()?;
    let alive = host.session_alive_thread_ids();
    threads_within(&ctx.threads, path)
        .into_iter()
        .find_map(|t| {
            if t.busy {
                Some(format!(
                    "thread {} ({}) is running or has pending work",
                    t.thread_id, t.title
                ))
            } else if alive.contains(&t.thread_id) {
                Some(format!(
                    "thread {} ({}) still has its agent session open",
                    t.thread_id, t.title
                ))
            } else {
                None
            }
        })
}

/// A removing `worktree.cleanup` sweep (v1 `sweep`). The repository's worktrees are listed without
/// probing them; what needs no git probe to keep (the main checkout, a project folder, a busy or
/// unfinished thread, a folder outside GOAT's worktrees) is kept here, and every other worktree is
/// removed as `remove_worktree {cleanup}` removes one, which probes it, refuses unsaved work and
/// rechecks it under the lease (GOAT 1 #3757 / PR #4032: before, the sweep probed every worktree and
/// each removal scanned the whole repository twice). A dry run still probes every one
/// (`cleanup_preview`).
/// Right before a removal step: the Pool brain deadline of the MCP call this task runs (none for
/// a person's removal) still holds.
fn brain_holds() -> Result<(), RemoveRefusal> {
    if goat2_engine_api::brain_deadline::call_brain_deadline_passed() {
        return Err(RemoveRefusal::BrainFenced(BRAIN_PERMIT_RAN_OUT.into()));
    }
    Ok(())
}

pub async fn host_cleanup_sweep(
    host: &crate::core::Host,
    ctx: &super::inventory::InventoryContext,
    repo: Option<&Path>,
) -> Result<CleanupPreview, InventoryError> {
    let facts = scan_with(&Git::default(), ctx, repo, false).await?;
    let mut preview = CleanupPreview {
        removed: Vec::new(),
        kept: Vec::new(),
    };
    for fact in facts.iter().filter(|f| !f.entry.main) {
        let mut entry = CleanupEntry {
            path: fact.entry.path.clone(),
            branch: fact.entry.branch.clone(),
            reason: String::new(),
        };
        // The brain permit of this call ran out (GOAT2_POOL=1): no further worktree is touched.
        if goat2_engine_api::brain_deadline::call_brain_deadline_passed() {
            entry.reason = BRAIN_PERMIT_RAN_OUT.into();
            preview.kept.push(entry);
            continue;
        }
        if let Some(blocker) = sweep_blocker(fact) {
            entry.reason = blocker;
            preview.kept.push(entry);
            continue;
        }
        let request = RemoveRequest {
            path: Some(entry.path.clone()),
            cleanup: true,
            expected_checkout_id: fact.entry.checkout_id.clone(),
            ..Default::default()
        };
        match host_remove_worktree(host, &request).await {
            Ok(result) => match result.recoverable_path {
                None => {
                    entry.reason = "removed; a snapshot of it was saved first".into();
                    preview.removed.push(entry);
                }
                Some(path) => {
                    entry.reason = format!("folder retained at {}", path.as_str());
                    preview.kept.push(entry);
                }
            },
            Err(error) => {
                entry.reason = error.message().to_owned();
                preview.kept.push(entry);
            }
        }
    }
    Ok(preview)
}

pub async fn host_remove_worktree(
    host: &crate::core::Host,
    request: &RemoveRequest,
) -> Result<WorktreeRemoval, RemoveRefusal> {
    host_remove_worktree_with_path(host, request)
        .await
        .map(|(_, removal)| removal)
}

/// Remove and return the exact inventory path selected for the operation.
pub async fn host_remove_worktree_with_path(
    host: &crate::core::Host,
    request: &RemoveRequest,
) -> Result<(String, WorktreeRemoval), RemoveRefusal> {
    Box::pin(host_remove_worktree_with_path_inner(host, request, false)).await
}

async fn host_remove_worktree_with_path_inner(
    host: &crate::core::Host,
    request: &RemoveRequest,
    require_managed: bool,
) -> Result<(String, WorktreeRemoval), RemoveRefusal> {
    let git = Git::default();
    let _workspace_change = if require_managed {
        let id =
            goat2_contracts::ThreadId::from(request.thread_id.as_deref().ok_or_else(|| {
                RemoveRefusal::NotAWorktree("remote removal requires a thread ID".into())
            })?);
        Some(
            super::wiring::WorkspaceChangeGuard::acquire(host, &id).ok_or_else(|| {
                RemoveRefusal::InUse("another workspace change is in progress".into())
            })?,
        )
    } else {
        None
    };
    let target = match (&request.path, &request.thread_id) {
        (Some(path), None) => path.clone(),
        (None, Some(id)) => {
            let card = host
                .store()
                .card(&goat2_contracts::ThreadId::from(id.as_str()))
                .ok_or_else(|| RemoveRefusal::NotAWorktree(format!("no thread {id}")))?;
            let path = card
                .workspace
                .and_then(|w| w.worktree_path)
                .ok_or_else(|| {
                    RemoveRefusal::NotAWorktree(format!("thread {id} has no worktree"))
                })?;
            PathBuf::from(path)
        }
        _ => {
            return Err(RemoveRefusal::NotAWorktree(
                "give exactly one of path and threadId".into(),
            ));
        }
    };
    let peer_record = if require_managed {
        let records = super::managed_record::load(&host.options().data_dir).map_err(|e| {
            RemoveRefusal::Unavailable(format!("cannot read managed worktree records: {e}"))
        })?;
        Some(
            records
                .into_iter()
                .find(|r| super::managed_record::owns(r, &target))
                .ok_or_else(|| {
                    RemoveRefusal::NotAWorktree(
                        "thread worktree is not owned by GOAT or its identity changed".into(),
                    )
                })?,
        )
    } else {
        None
    };
    let ctx = host_context(host).map_err(|e| match e {
        InventoryError::Unavailable(m) | InventoryError::InvalidRequest(m) => {
            RemoveRefusal::Unavailable(m)
        }
    })?;
    // Only this worktree is probed (GOAT 1 #3757 / PR #4032), not every one of the repository.
    let facts = scan_one(&git, &ctx, &target).await.map_err(|e| match e {
        InventoryError::InvalidRequest(m) | InventoryError::Unavailable(m) => {
            RemoveRefusal::NotAWorktree(m)
        }
    })?;
    let Some(facts) = facts else {
        return Err(RemoveRefusal::NotAWorktree(format!(
            "{} is not a worktree of a GOAT project",
            target.display()
        )));
    };
    let shown = facts.entry.path.display().to_string();
    let expected_managed = ctx
        .managed_records
        .iter()
        .find(|r| super::managed_record::matches_path(r, &facts.entry.path))
        .cloned();
    if require_managed && facts.entry.missing {
        return Err(RemoveRefusal::NotAWorktree(
            "managed worktree folder is missing".into(),
        ));
    }
    if request.cleanup {
        if sweep_blocker(&facts).is_some() {
            return Err(RemoveRefusal::InUse(
                "worktree is no longer eligible for cleanup".into(),
            ));
        }
        // The normal removal's repository-wide prune could remove unrelated missing entries.
        if facts.entry.missing {
            return Err(RemoveRefusal::InUse(
                "its folder is already gone; its registration was left intact".into(),
            ));
        }
    }
    if facts.entry.main {
        return Err(RemoveRefusal::MainCheckout(format!(
            "Refused to remove {shown}: it is the repository's main checkout."
        )));
    }
    if facts.holds_project {
        return Err(RemoveRefusal::ProjectFolder(format!(
            "Refused to remove {shown}: it is, or contains, a GOAT project's folder."
        )));
    }
    // Atomic multi-repo nested-worktree preflight: check this worktree (and any companion
    // member repositories of a multi-repo project) against registered workspace roots without
    // waking unmounted external volumes or stopped WSL distributions.
    let target_real = real(&facts.entry.path);
    let mut companion_repos = vec![facts.entry.path.clone()];
    let mut companion_self_roots: Vec<PathBuf> = vec![target_real.clone()];
    if let Ok(projects) = host.forge_state().projects() {
        let repo_real = real(&facts.entry.repository);
        for project in projects.list(false) {
            if project.member_roots.is_empty() {
                continue;
            }
            let primary_real = real(Path::new(project.workspace_root.as_str()));
            let matches_project = primary_real == repo_real
                || project
                    .member_roots
                    .iter()
                    .any(|m| real(Path::new(m.path.as_str())) == repo_real);
            if matches_project {
                for member in &project.member_roots {
                    let member_path = PathBuf::from(member.path.as_str());
                    let member_real = real(&member_path);
                    if member_real != repo_real {
                        companion_self_roots.push(member_real);
                        companion_repos.push(member_path);
                    }
                }
            }
        }
    }
    let registered_roots: Vec<PathBuf> = ctx
        .project_roots
        .iter()
        .filter(|root| !companion_self_roots.iter().any(|s| s == &real(root)))
        .cloned()
        .collect();
    if let Err(refusal) =
        preflight_multi_repo_deletion_async(companion_repos, registered_roots).await
    {
        return Err(RemoveRefusal::ProjectFolder(refusal.to_string()));
    }
    if let Some(busy) = facts.entry.threads.iter().find(|t| t.busy) {
        return Err(RemoveRefusal::Busy(format!(
            "Refused to remove {shown}: thread {} ({}) is running or has pending work; interrupt it or wait for it to finish.",
            busy.thread_id, busy.title
        )));
    }
    let repo_git = goat2_host_worktree::managed_repo::git_for_verified_root(
        &git,
        &host.options().data_dir,
        &facts.entry.repository,
    );
    let work = unsaved_work(&repo_git, &facts).await;
    let mut notes = Vec::new();
    match &work {
        Err(blocker) if !request.force => {
            return Err(RemoveRefusal::UnsavedWork(format!(
                "Refused to remove {shown}: {blocker}. Pass force to remove it anyway (a snapshot is saved first)."
            )));
        }
        Err(blocker) => notes.push(note(format!("Forced past: {blocker}."))),
        Ok(_) => {}
    }
    let branch = facts.entry.branch.clone();
    if request.delete_branch
        && let Some(refusal) =
            branch_blocker(&repo_git, &facts, request.delete_unsaved_branch).await
    {
        return Err(match refusal {
            BranchRefusal::Default(why) => {
                RemoveRefusal::DefaultBranch(format!("Refused to remove {shown}: {why}."))
            }
            BranchRefusal::Unsaved(why) => {
                RemoveRefusal::UnsavedWork(format!("Refused to remove {shown}: {why}."))
            }
        });
    }
    let expected_checkout_id = request
        .expected_checkout_id
        .as_deref()
        .map(CheckoutId::new)
        .or_else(|| {
            (!facts.entry.main && !facts.entry.missing)
                .then(|| facts.entry.checkout_id.as_deref().map(CheckoutId::new))
                .flatten()
        });
    let repository = facts.entry.repository.clone();
    let mut recoverable = None;
    let mut retained = false;
    if facts.entry.missing {
        if request.cleanup {
            stop_cleanup_sessions(host, &facts).await?;
        }
        #[cfg(test)]
        test_hooks::run(&facts.entry.path, "after_probe");
        brain_holds()?;
        // No folder to snapshot or move: only git's entry goes (v1 removed it the same way).
        super::remove::prune_worktrees(&git, &repository)
            .await
            // Nothing was changed when the prune fails: a passing refusal (review P3).
            .map_err(|e| {
                RemoveRefusal::Unavailable(format!("git worktree prune failed: {}", e.detail))
            })?;
        // Reap any lingering terminals pointing into the pruned worktree path.
        if let Err(err) = host
            .files_state()
            .terminals()
            .close_under_path(&facts.entry.path)
            .await
        {
            tracing::warn!(
                path = %facts.entry.path.display(),
                error = %err,
                "could not close terminals in pruned worktree"
            );
        }
        super::cleanup_core::retire_preview_path_async(
            &host.options().data_dir,
            host.forge_state().storage_cleanup(),
            &facts.entry.path,
        )
        .await;
    } else {
        brain_holds()?;
        let data_dir = &host.options().data_dir;
        let home = resolve_user_home(host);
        // Compute both cache and legacy scratch paths before removing the worktree so path
        // canonicalization resolves the real worktree location.
        let scratch_dirs = worktree_scratch_dirs(home.as_deref(), data_dir, &facts.entry.path);
        let input = RemovalInput {
            thread_id: facts
                .entry
                .threads
                .first()
                .map(|t| t.thread_id.clone())
                .unwrap_or_else(|| "worktree".into()),
            project_id: None,
            worktree_path: facts.entry.path.clone(),
            branch: branch.clone(),
            base_ref: None,
            reason: "removed on request".into(),
            trash_root: data_dir.join("trash").join("worktrees"),
            // A GOAT-made worktree: the folder that moves must still be the recorded one.
            moved_check: expected_managed
                .as_ref()
                .and_then(super::managed_record::moved_check),
        };
        let path = facts.entry.path.clone();
        let cleanup = request.cleanup;
        let force = request.force;
        let expected_head = facts.head.clone();
        let expected_branch = branch.clone();
        let pending = request.pending.clone();
        // Captured: the recheck below may run where this task's call deadline is not visible.
        let brain = goat2_engine_api::brain_deadline::call_brain_deadline();
        let peer_thread = require_managed.then(|| request.thread_id.clone()).flatten();
        let selected_target = target.clone();
        let repo_git = goat2_host_worktree::managed_repo::git_for_verified_root(
            &git,
            data_dir,
            &facts.entry.repository,
        );
        let checked = CheckedDeleteRequest::new(input, expected_checkout_id);
        let cleanup_hook = request.cleanup;
        let hook_facts = facts.clone();
        let outcome = match remove_checked(
            &repo_git,
            host.forge_state().worktree_snapshots(),
            &checked,
            None,
            async move || {
                if cleanup_hook {
                    stop_cleanup_sessions(host, &hook_facts)
                        .await
                        .map_err(|e| e.message().to_owned())?;
                }
                #[cfg(test)]
                test_hooks::run(&hook_facts.entry.path, "after_probe");
                Ok(())
            },
            async move || {
                if let Some(id) = peer_thread {
                    let bound = host
                        .store()
                        .card(&goat2_contracts::ThreadId::from(id.as_str()))
                        .and_then(|card| card.workspace)
                        .and_then(|workspace| workspace.worktree_path)
                        .map(PathBuf::from);
                    if bound.as_deref() != Some(selected_target.as_path()) {
                        return Some("thread workspace binding changed".into());
                    }
                }
                if let Some(expected) = peer_record {
                    let current = match super::managed_record::load(&host.options().data_dir) {
                        Ok(records) => records,
                        Err(e) => {
                            return Some(format!("cannot recheck managed worktree records: {e}"));
                        }
                    };
                    if !current
                        .iter()
                        .any(|r| r == &expected && super::managed_record::owns(r, &path))
                    {
                        return Some("managed worktree record or identity changed".into());
                    }
                }
                if expected_managed
                    .as_ref()
                    .is_some_and(|r| !super::managed_record::owns(r, &path))
                {
                    return Some("managed worktree identity changed".into());
                }
                if let Some(reason) = holder_now(host, &path) {
                    return Some(if cleanup {
                        "worktree is in use".into()
                    } else {
                        reason
                    });
                }
                if cleanup || require_managed {
                    let ctx = match host_context(host) {
                        Ok(ctx) => ctx,
                        Err(e) => return Some(format!("could not recheck worktree: {e}")),
                    };
                    let current = match scan_one(&Git::default(), &ctx, &path).await {
                        Ok(facts) => facts,
                        Err(e) => return Some(format!("could not recheck worktree: {e}")),
                    };
                    let Some(current) = current else {
                        return Some("it is no longer a registered worktree".into());
                    };
                    if cleanup && sweep_blocker(&current).is_some() {
                        return Some("worktree is no longer eligible for cleanup".into());
                    }
                    if current.entry.missing
                        || (require_managed && current.entry.branch != expected_branch)
                        || (current.head != expected_head
                            && (cleanup || (require_managed && !force)))
                    {
                        return Some("its folder, branch or HEAD changed during removal".into());
                    }
                    if (cleanup || (require_managed && !force))
                        && let Err(reason) = unsaved_work(
                            &goat2_host_worktree::managed_repo::git_for_verified_root(
                                &Git::default(),
                                &host.options().data_dir,
                                &current.entry.repository,
                            ),
                            &current,
                        )
                        .await
                    {
                        return Some(reason);
                    }
                }
                // The last step before the folder moves: a pending receipt, so a host that stops now
                // replays unknown for this key.
                if let Some(p) = pending {
                    let receipt = Receipt {
                        key: p.key,
                        args: p.args,
                        at_ms: super::snapshot::now_ms(),
                        removal: None,
                        unknown: Some(PENDING.into()),
                    };
                    let dir = p.data_dir.clone();
                    let guard = p.key_guard;
                    let written = tokio::task::spawn_blocking(move || {
                        let _guard = guard;
                        record_receipt(&dir, receipt)
                    })
                    .await;
                    match written {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => {
                            return Some(format!("its removal could not be recorded ({e})"));
                        }
                        Err(e) => return Some(format!("its removal could not be recorded ({e})")),
                    }
                }
                // Under the exclusive workspace lease and after snapshot/verify + holder_now +
                // pending receipt all succeeded: reap active host-owned terminals inside `path`
                // right before `move_aside` so refused removals never kill terminals.
                if let Err(err) = host.files_state().terminals().close_under_path(&path).await {
                    tracing::warn!(
                        path = %path.display(),
                        error = %err,
                        "could not close terminals in worktree before removal"
                    );
                }
                // The last check before the folder moves (after the terminal close, which may
                // wait): the Pool brain permit still holds.
                if brain.is_some_and(|d| d.passed()) {
                    return Some(BRAIN_PERMIT_RAN_OUT.into());
                }
                None
            },
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(WorktreeDeleteRefusal::WorktreeChanged { reason, .. }) => {
                return Err(RemoveRefusal::WorktreeChanged(reason));
            }
            Err(WorktreeDeleteRefusal::VerificationTimedOut { reason, .. }) => {
                return Err(RemoveRefusal::Unavailable(reason));
            }
            Err(WorktreeDeleteRefusal::HookFailed(reason)) => {
                if reason == BRAIN_PERMIT_RAN_OUT {
                    return Err(RemoveRefusal::BrainFenced(reason));
                }
                return Err(RemoveRefusal::Unavailable(reason));
            }
        };
        match outcome {
            // The brain permit ran out during the removal's checks: typed, so its key is released.
            RemovalOutcome::Kept { reason } if reason == BRAIN_PERMIT_RAN_OUT => {
                return Err(RemoveRefusal::BrainFenced(reason));
            }
            RemovalOutcome::Kept { reason } => {
                return Err(RemoveRefusal::InUse(format!(
                    "Refused to remove {shown}: {reason}."
                )));
            }
            RemovalOutcome::Removed {
                snapshot_ref,
                deleting_in_background,
                ..
            } => {
                let storage = host.forge_state().storage_cleanup();
                super::cleanup_core::retire_removed_worktree(
                    data_dir,
                    storage,
                    &facts.entry.path,
                    super::removal::DELETE_WAIT,
                )
                .await;
                notes.push(note(format!("A snapshot was saved as {snapshot_ref}.")));
                if let Some(path) = deleting_in_background {
                    notes.push(note(format!(
                        "The folder is still being deleted in the background from {}.",
                        path.display()
                    )));
                }
            }
            RemovalOutcome::Retained {
                snapshot_ref,
                recoverable_path,
                reason,
                ..
            } => {
                let storage = host.forge_state().storage_cleanup();
                super::cleanup_core::retire_preview_path_async(
                    data_dir,
                    storage,
                    &facts.entry.path,
                )
                .await;
                if request.cleanup {
                    return Err(RemoveRefusal::Unknown(format!(
                        "The folder was moved to trash at {} instead of deleted: {reason}. Snapshot {snapshot_ref}.",
                        recoverable_path.display()
                    )));
                }
                notes.push(note(format!(
                    "The folder was moved to {} instead of deleted: {reason}. A snapshot was saved as {snapshot_ref}.",
                    recoverable_path.display()
                )));
                recoverable = Some(recoverable_path);
                // The folder changed during the removal: its branch may hold commits made since the
                // snapshot, so it stays, and so does the scratch folder (review P3).
                retained = true;
            }
            RemovalOutcome::Unknown {
                snapshot_ref,
                recoverable_path,
                reason,
            } => {
                let storage = host.forge_state().storage_cleanup();
                super::cleanup_core::retire_preview_path_async(
                    data_dir,
                    storage,
                    &facts.entry.path,
                )
                .await;
                return Err(RemoveRefusal::Unknown(format!(
                    "The removal of {shown} did not finish: {reason}. Snapshot {snapshot_ref}{}.",
                    recoverable_path
                        .map(|p| format!("; the folder was moved to trash at {}", p.display()))
                        .unwrap_or_default()
                )));
            }
        }
        // Explicit removal also removes scratch; a cleanup sweep only removes its candidate.
        if !retained && !request.cleanup {
            // Off the runtime (a scratch folder can be large), waited for no longer than the
            // moved folder's deletion; a slower one finishes in the background.
            let deletion = tokio::task::spawn_blocking(move || {
                for scratch in scratch_dirs {
                    if let Err(e) = std::fs::remove_dir_all(&scratch)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        tracing::warn!(
                            path = %scratch.display(),
                            error = %e,
                            "could not remove the worktree's scratch folder"
                        );
                    }
                }
            });
            if tokio::time::timeout(super::removal::DELETE_WAIT, deletion)
                .await
                .is_err()
            {
                tracing::info!(
                    "the worktree's scratch folders are still being deleted in the background"
                );
            }
        }
    }
    let mut branch_deleted = false;
    if request.delete_branch
        && retained
        && let Some(b) = &branch
    {
        notes.push(note(format!(
            "Branch {b} was kept: the folder changed while it was removed."
        )));
    } else if request.delete_branch
        && let Some(b) = &branch
    {
        let repo_git = goat2_host_worktree::managed_repo::git_for_verified_root(
            &git,
            &host.options().data_dir,
            &facts.entry.repository,
        );
        match repo_git
            .run(
                "worktree.remove",
                &repository,
                &["branch", "-D", "--", b],
                GitOptions::default(),
            )
            .await
        {
            Ok(_) => branch_deleted = true,
            Err(e) => notes.push(note(format!("Branch {b} was kept: {}", e.detail))),
        }
    }
    Ok((
        shown,
        WorktreeRemoval {
            removed: true,
            branch: branch.as_deref().and_then(|b| ProjectText::parse(b).ok()),
            branch_deleted,
            notes,
            recoverable_path: recoverable
                .and_then(|p| ProjectText::parse(&p.to_string_lossy()).ok()),
        },
    ))
}

/// Text of a pending receipt: written right before the folder moves, replaced by the outcome.
const PENDING: &str = "the host stopped while this worktree was being removed; its folder may be in the trash folder under the data dir";

/// `remove_worktree` under its clientRequestId (lane E and cc-03 review of the receipts): a stored
/// outcome replays (other args under the key conflict); a pending receipt is written right before
/// the folder moves, so a host that stops between the move and the outcome replays unknown, never
/// "not a worktree"; a refusal before the move forgets the key, so a retry runs again.
pub async fn host_remove_worktree_keyed(
    host: &crate::core::Host,
    key: &str,
    args: &str,
    request: &RemoveRequest,
) -> Result<WorktreeRemoval, RemoveRefusal> {
    host_remove_worktree_keyed_inner(host, key, args, request, false).await
}

/// Peer-only constraint: the caller must authorize ManageThreads before calling this.
/// The constraint is internal and cannot be selected by a wire request.
pub async fn host_remove_worktree_peer_keyed(
    host: &crate::core::Host,
    key: &str,
    args: &str,
    request: &RemoveRequest,
) -> Result<WorktreeRemoval, RemoveRefusal> {
    if request.delete_branch || request.delete_unsaved_branch {
        return Err(RemoveRefusal::RemoteBranchDeletionUnsupported);
    }
    if request.path.is_some() || request.thread_id.is_none() || request.cleanup {
        return Err(RemoveRefusal::NotAWorktree(
            "remote removal requires a thread ID".into(),
        ));
    }
    host_remove_worktree_keyed_inner(host, key, args, request, true).await
}

async fn host_remove_worktree_keyed_inner(
    host: &crate::core::Host,
    key: &str,
    args: &str,
    request: &RemoveRequest,
    require_managed: bool,
) -> Result<WorktreeRemoval, RemoveRefusal> {
    let data_dir = host.options().data_dir.clone();
    let key_guard = std::sync::Arc::new(
        REMOVAL_KEYS[removal_key_stripe(&data_dir, key)]
            .clone()
            .lock_owned()
            .await,
    );
    let found = {
        let (data_dir, key) = (data_dir.clone(), key.to_string());
        tokio::task::spawn_blocking(move || find_receipt(&data_dir, &key))
            .await
            .map_err(|e| RemoveRefusal::Unavailable(e.to_string()))?
            .map_err(RemoveRefusal::Unavailable)?
    };
    if let Some(receipt) = found {
        if receipt.args != args {
            return Err(RemoveRefusal::Conflict(
                "this clientRequestId was used for another removal".into(),
            ));
        }
        return match (receipt.removal, receipt.unknown) {
            (Some(removal), _) => Ok(removal),
            (None, unknown) => {
                Err(RemoveRefusal::Unknown(unknown.unwrap_or_else(|| {
                    "the removal's outcome is unknown".into()
                })))
            }
        };
    }
    let mut keyed = request.clone();
    keyed.pending = Some(PendingReceipt {
        data_dir: data_dir.clone(),
        key: key.to_string(),
        args: args.to_string(),
        key_guard: key_guard.clone(),
    });
    let result = Box::pin(host_remove_worktree_with_path_inner(
        host,
        &keyed,
        require_managed,
    ))
    .await
    .map(|(_, removal)| removal);
    let receipt = |removal: Option<WorktreeRemoval>, unknown: Option<String>| Receipt {
        key: key.to_string(),
        args: args.to_string(),
        at_ms: super::snapshot::now_ms(),
        removal,
        unknown,
    };
    let write = match &result {
        Ok(removal) => Some(receipt(Some(removal.clone()), None)),
        Err(RemoveRefusal::Unknown(m)) => Some(receipt(None, Some(m.clone()))),
        Err(_) => None,
    };
    let (dir, key) = (data_dir, key.to_string());
    let stored = tokio::task::spawn_blocking(move || {
        let _guard = key_guard;
        match write {
            Some(r) => record_receipt(&dir, r),
            None => forget_receipt(&dir, &key),
        }
    })
    .await;
    match stored {
        Ok(Ok(())) => {}
        // The outcome stands; only a same-key retry after a restart could then run again.
        Ok(Err(e)) => tracing::warn!(error = %e, "could not update a worktree removal receipt"),
        Err(e) => tracing::warn!(error = %e, "could not update a worktree removal receipt"),
    }
    result
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::{
        collections::HashMap,
        path::{Path, PathBuf},
        sync::{LazyLock, Mutex},
    };
    type Hook = Box<dyn FnOnce() + Send>;
    static HOOKS: LazyLock<Mutex<HashMap<(PathBuf, &'static str), Hook>>> =
        LazyLock::new(Default::default);
    fn key(path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
    #[cfg(unix)]
    pub fn install(path: &Path, point: &'static str, hook: Hook) {
        HOOKS.lock().unwrap().insert((key(path), point), hook);
    }
    pub fn run(path: &Path, point: &'static str) {
        let hook = HOOKS.lock().unwrap().remove(&(key(path), point));
        if let Some(hook) = hook {
            hook();
        }
    }
}
