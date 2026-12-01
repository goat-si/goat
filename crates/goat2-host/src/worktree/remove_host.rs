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

use goat2_contracts::{InventoryNote, ProjectText, WorktreeRemoval};

use super::git::{Git, GitOptions};
use super::inventory::{InventoryError, host_context, scan, threads_within, unsaved_work};
use super::removal::{RemovalInput, RemovalOutcome, remove};

/// Why a removal was refused (C5-39 reasons), or that its outcome is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveRefusal {
    Busy(String),
    MainCheckout(String),
    ProjectFolder(String),
    UnsavedWork(String),
    InUse(String),
    NotAWorktree(String),
    Unavailable(String),
    /// A step after the folder was moved failed; never retried.
    Unknown(String),
}

#[derive(Debug, Clone, Default)]
pub struct RemoveRequest {
    pub path: Option<PathBuf>,
    pub thread_id: Option<String>,
    pub force: bool,
    pub delete_branch: bool,
    pub delete_unsaved_branch: bool,
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn note(text: String) -> InventoryNote {
    let mut t = text;
    while t.encode_utf16().count() > 1024 {
        t.pop();
    }
    InventoryNote(t)
}

/// The threads bound to `path` that would make a removal unsafe now: busy (a run, a queue, an ask)
/// or with a live engine session (its process may have files open there).
fn holder_now(host: &crate::core::Host, path: &Path) -> Option<String> {
    let ctx = host_context(host).ok()?;
    let alive: Vec<String> = host
        .inner
        .runtime
        .lock()
        .expect("runtime")
        .iter()
        .filter(|(_, rt)| rt.session_alive)
        .map(|(id, _)| id.as_str().to_string())
        .collect();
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

pub async fn host_remove_worktree(
    host: &crate::core::Host,
    request: &RemoveRequest,
) -> Result<WorktreeRemoval, RemoveRefusal> {
    let git = Git::default();
    let target = match (&request.path, &request.thread_id) {
        (Some(path), None) => path.clone(),
        (None, Some(id)) => {
            let card = host
                .inner
                .store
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
    let ctx = host_context(host).map_err(|e| match e {
        InventoryError::Unavailable(m) | InventoryError::InvalidRequest(m) => {
            RemoveRefusal::Unavailable(m)
        }
    })?;
    let key = real(&target);
    let facts = scan(&git, &ctx, Some(&target)).await.map_err(|e| match e {
        InventoryError::InvalidRequest(m) | InventoryError::Unavailable(m) => {
            RemoveRefusal::NotAWorktree(m)
        }
    })?;
    let Some(facts) = facts.into_iter().find(|f| real(&f.entry.path) == key) else {
        return Err(RemoveRefusal::NotAWorktree(format!(
            "{} is not a worktree of a GOAT project",
            target.display()
        )));
    };
    let shown = facts.entry.path.display().to_string();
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
    if let Some(busy) = facts.entry.threads.iter().find(|t| t.busy) {
        return Err(RemoveRefusal::Busy(format!(
            "Refused to remove {shown}: thread {} ({}) is running or has pending work; interrupt it or wait for it to finish.",
            busy.thread_id, busy.title
        )));
    }
    let work = unsaved_work(&git, &facts).await;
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
        && let Some(b) = &branch
        && work.is_err()
        && !request.delete_unsaved_branch
    {
        return Err(RemoveRefusal::UnsavedWork(format!(
            "Refused to remove {shown}: branch {b} holds commits on no remote or other branch. Pass deleteUnsavedBranch to delete it anyway."
        )));
    }
    let repository = facts.entry.repository.clone();
    let mut recoverable = None;
    if facts.entry.missing {
        // No folder to snapshot or move: only git's entry goes (v1 removed it the same way).
        super::remove::prune_worktrees(&git, &repository)
            .await
            .map_err(|e| {
                RemoveRefusal::Unknown(format!("git worktree prune failed: {}", e.detail))
            })?;
    } else {
        let data_dir = &host.inner.opts.data_dir;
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
        };
        let path = facts.entry.path.clone();
        match remove(&git, &host.inner.worktree_snapshots, &input, None, || {
            holder_now(host, &path)
        })
        .await
        {
            RemovalOutcome::Kept { reason } => {
                return Err(RemoveRefusal::InUse(format!(
                    "Refused to remove {shown}: {reason}."
                )));
            }
            RemovalOutcome::Removed { snapshot_ref, .. } => {
                notes.push(note(format!("A snapshot was saved as {snapshot_ref}.")));
            }
            RemovalOutcome::Retained {
                snapshot_ref,
                recoverable_path,
                reason,
                ..
            } => {
                notes.push(note(format!(
                    "The folder was moved to {} instead of deleted: {reason}. A snapshot was saved as {snapshot_ref}.",
                    recoverable_path.display()
                )));
                recoverable = Some(recoverable_path);
            }
            RemovalOutcome::Unknown {
                snapshot_ref,
                recoverable_path,
                reason,
            } => {
                return Err(RemoveRefusal::Unknown(format!(
                    "The removal of {shown} did not finish: {reason}. Snapshot {snapshot_ref}{}.",
                    recoverable_path
                        .map(|p| format!("; the folder is at {}", p.display()))
                        .unwrap_or_default()
                )));
            }
        }
        // The worktree's scratch folder goes with it.
        let scratch = super::directory::scratch_dir(
            &super::directory::scratch_root(&data_dir.join("worktrees")),
            &facts.entry.path,
        );
        if scratch.exists()
            && let Err(e) = std::fs::remove_dir_all(&scratch)
        {
            tracing::warn!(path = %scratch.display(), error = %e, "could not remove the worktree's scratch folder");
        }
    }
    let mut branch_deleted = false;
    if request.delete_branch
        && let Some(b) = &branch
    {
        match git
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
    Ok(WorktreeRemoval {
        removed: true,
        branch: branch.as_deref().and_then(|b| ProjectText::parse(b).ok()),
        branch_deleted,
        notes,
        recoverable_path: recoverable.and_then(|p| ProjectText::parse(&p.to_string_lossy()).ok()),
    })
}
