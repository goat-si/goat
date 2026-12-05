//! Fail-closed resolution of a thread's execution directory (moved from goat2-host
//! `worktree/wiring.rs`, PART_HOT Wave 2 W2-ports; it reads only the card).

use goat2_contracts::{ThreadCard, WorktreePreparation};

/// Typed error returned when a worktree thread's directory is missing, unreadable, or still being
/// prepared. Callers must never fall back to `workspace.root` or `engine.cwd` when this error is
/// returned.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorktreeCwdError {
    #[error(
        "The worktree for this thread no longer exists ({path}); recreate or restore it from the workspace banner if shown, start in a new worktree, or start a new thread in the project folder."
    )]
    WorktreeMissing { path: String },
    #[error(
        "The worktree for this thread is unreadable ({path}: {detail}); restore access, recreate or restore it from the workspace banner if shown, start in a new worktree, or start a new thread in the project folder."
    )]
    WorktreeUnreadable { path: String, detail: String },
    #[error("The worktree for this thread is still being prepared.")]
    WorktreePreparing,
}

/// Resolve a thread's execution directory on disk with fail-closed worktree semantics.
///
/// When a thread has a worktree (`workspace.worktree_path` or `workspace.mode == Worktree`), that
/// directory must exist and be readable; a missing, unreadable, or still-preparing worktree
/// returns a typed [`WorktreeCwdError`] and never falls back to `workspace.root` or `engine.cwd`.
pub fn resolve_existing_thread_cwd(card: &ThreadCard) -> Result<String, WorktreeCwdError> {
    if let Some(workspace) = &card.workspace {
        if workspace.mode == goat2_contracts::ThreadEnvMode::Worktree {
            if workspace.preparation == Some(WorktreePreparation::Preparing) {
                return Err(WorktreeCwdError::WorktreePreparing);
            }
            if workspace.preparation == Some(WorktreePreparation::Failed) {
                return Err(WorktreeCwdError::WorktreeMissing {
                    path: workspace
                        .worktree_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(workspace.root.as_str())
                        .to_owned(),
                });
            }
        }
        if let Some(wt) = workspace
            .worktree_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            super::fs_gate::maybe_block(std::path::Path::new(wt));
            return match std::fs::metadata(wt) {
                Ok(meta) if meta.is_dir() => match std::fs::read_dir(wt) {
                    Ok(_) => Ok(wt.to_owned()),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        Err(WorktreeCwdError::WorktreeMissing {
                            path: wt.to_owned(),
                        })
                    }
                    Err(err) => Err(WorktreeCwdError::WorktreeUnreadable {
                        path: wt.to_owned(),
                        detail: err.to_string(),
                    }),
                },
                Ok(_) => Err(WorktreeCwdError::WorktreeUnreadable {
                    path: wt.to_owned(),
                    detail: "path is not a directory".to_owned(),
                }),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    Err(WorktreeCwdError::WorktreeMissing {
                        path: wt.to_owned(),
                    })
                }
                Err(err) => Err(WorktreeCwdError::WorktreeUnreadable {
                    path: wt.to_owned(),
                    detail: err.to_string(),
                }),
            };
        }
        if workspace.mode == goat2_contracts::ThreadEnvMode::Worktree {
            return Err(WorktreeCwdError::WorktreeMissing {
                path: workspace.root.clone(),
            });
        }
    }
    Ok(card.resolved_cwd().to_owned())
}
