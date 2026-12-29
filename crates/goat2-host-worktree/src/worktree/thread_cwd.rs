//! Fail-closed resolution of a thread's execution directory (moved from goat2-host
//! `worktree/wiring.rs`, PART_HOT Wave 2 W2-ports; it reads only the card).
//!
//! The disk check runs through [crate::fs_gate]: a folder that never answers gives
//! [WorktreeCwdError::NotResponding] within [crate::fs_gate::PROBE_TIMEOUT] instead of a hang.

use goat2_contracts::{ThreadCard, WorktreePreparation};

use super::fs_gate::{self, FsGateError};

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
    /// The folder did not answer in time (a stuck disk, share or permission prompt).
    #[error(transparent)]
    NotResponding(#[from] FsGateError),
}

/// What resolving needs: an answer from the card alone, or a disk check of the worktree folder.
enum Plan {
    Answer(Result<String, WorktreeCwdError>),
    Probe(String),
}

fn plan(card: &ThreadCard) -> Plan {
    if let Some(workspace) = &card.workspace {
        if workspace.mode == goat2_contracts::ThreadEnvMode::Worktree {
            if workspace.preparation == Some(WorktreePreparation::Preparing) {
                return Plan::Answer(Err(WorktreeCwdError::WorktreePreparing));
            }
            if workspace.preparation == Some(WorktreePreparation::Failed) {
                return Plan::Answer(Err(WorktreeCwdError::WorktreeMissing {
                    path: workspace
                        .worktree_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(workspace.root.as_str())
                        .to_owned(),
                }));
            }
        }
        if let Some(wt) = workspace
            .worktree_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Plan::Probe(wt.to_owned());
        }
        if workspace.mode == goat2_contracts::ThreadEnvMode::Worktree {
            return Plan::Answer(Err(WorktreeCwdError::WorktreeMissing {
                path: workspace.root.clone(),
            }));
        }
    }
    Plan::Answer(Ok(card.resolved_cwd().to_owned()))
}

/// The disk half: the worktree folder must exist, be a folder and be listable.
fn check_worktree_dir(wt: &str) -> Result<String, WorktreeCwdError> {
    if let Err(error) = goat2_host_kit::wsl::classify_path_locality(std::path::Path::new(wt)) {
        return Err(WorktreeCwdError::WorktreeUnreadable {
            path: wt.to_owned(),
            detail: format!("not a valid WSL path: {error}"),
        });
    }
    match std::fs::metadata(wt) {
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
    }
}

/// Resolve a thread's execution directory on disk with fail-closed worktree semantics.
///
/// When a thread has a worktree (`workspace.worktree_path` or `workspace.mode == Worktree`), that
/// directory must exist and be readable; a missing, unreadable, or still-preparing worktree
/// returns a typed [WorktreeCwdError] and never falls back to `workspace.root` or `engine.cwd`.
///
/// Blocks the calling thread for at most [fs_gate::PROBE_TIMEOUT] (the disk check runs on its
/// own thread). Async code uses [resolve_thread_cwd].
pub fn resolve_existing_thread_cwd(card: &ThreadCard) -> Result<String, WorktreeCwdError> {
    match plan(card) {
        Plan::Answer(answer) => answer,
        Plan::Probe(wt) => {
            let path = wt.clone();
            fs_gate::probe_blocking(&path, move || check_worktree_dir(&wt))?
        }
    }
}

/// [resolve_existing_thread_cwd] for async code: the disk check never runs on a runtime worker and
/// answers [WorktreeCwdError::NotResponding] within [fs_gate::PROBE_TIMEOUT].
pub async fn resolve_thread_cwd(card: &ThreadCard) -> Result<String, WorktreeCwdError> {
    match plan(card) {
        Plan::Answer(answer) => answer,
        Plan::Probe(wt) => {
            let path = wt.clone();
            fs_gate::probe(&path, move || check_worktree_dir(&wt)).await?
        }
    }
}

/// [resolve_thread_cwd] for a message or another request a person waits on: it looks again even while the folder's disk
/// counts as not responding, so a disk that came back works from the next message on.
pub async fn resolve_cwd_for_person(card: &ThreadCard) -> Result<String, WorktreeCwdError> {
    match plan(card) {
        Plan::Answer(answer) => answer,
        Plan::Probe(wt) => {
            let path = wt.clone();
            let look = move || check_worktree_dir(&wt);
            fs_gate::probe_for_person(path.as_ref(), look, Result::is_ok).await?
        }
    }
}

/// [resolve_thread_cwd] for work nobody asked for: a worktree on an external volume that macOS has not allowed is not read,
/// because macOS would ask a person.
pub async fn resolve_thread_cwd_in_background(
    card: &ThreadCard,
) -> Result<String, WorktreeCwdError> {
    if let Plan::Probe(path) = plan(card)
        && !goat2_engine_api::external_volume::background_may_read(std::path::Path::new(&path))
    {
        return Err(WorktreeCwdError::WorktreeUnreadable {
            path,
            detail: "macOS has not allowed GOAT to read this volume".to_owned(),
        });
    }
    resolve_thread_cwd(card).await
}

/// What [resolve_existing_thread_cwd] answers from the card alone (no disk access): the card's own
/// refusal, or the folder it would check on disk.
pub fn thread_cwd_on_card(card: &ThreadCard) -> Result<String, WorktreeCwdError> {
    match plan(card) {
        Plan::Answer(answer) => answer,
        Plan::Probe(wt) => Ok(wt),
    }
}

/// The folder [resolve_existing_thread_cwd] would answer if the disk agreed, worked out from the
/// card alone (no disk access); `None` when the card alone already refuses.
pub fn thread_cwd_candidate(card: &ThreadCard) -> Option<String> {
    thread_cwd_on_card(card).ok()
}
