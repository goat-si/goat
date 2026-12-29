//! Workspace confinement and thread-cwd validation for forge/git WebSocket handlers.

use std::path::{Path, PathBuf};

use goat2_contracts::{CommandError, ThreadId, ThreadKind};

use crate::api::{Reason, WsHost, command_error};
use crate::worktree::fs_gate::{self, FsGateError};
use crate::worktree::wiring::WorktreeCwdError;
use crate::ws::remote_panel::validate::{fs_gate_error, thread_cwd_error};

/// The disk probes the confinement scan runs at once for roots that do not lexically hold the cwd.
const KNOWN_ROOT_PROBES: usize = 8;

/// One root a cwd may lie in: a live thread's folder (from its card; it counts only once
/// [resolve_thread_cwd] confirms it on disk) or a live registered project's root.
struct KnownRoot {
    path: PathBuf,
    card: Option<goat2_contracts::ThreadCard>,
}

/// Every known workspace root on this host from the cards and projects alone, without touching
/// the disk (live user threads, live thread worktrees and live registered projects; mirrors v1
/// `KnownWorkspaces` and `core/commands.rs` P3-F).
fn known_roots(host: &dyn WsHost) -> Vec<KnownRoot> {
    let mut known: Vec<KnownRoot> = host
        .store()
        .cards()
        .into_iter()
        .filter(|card| {
            card.archived_at.is_none()
                && (card.kind == ThreadKind::User || card.workspace.is_some())
        })
        .filter_map(|card| {
            let path = crate::worktree::wiring::thread_cwd_candidate(&card)?;
            (!path.trim().is_empty()).then(|| KnownRoot {
                path: PathBuf::from(path),
                card: Some(card),
            })
        })
        .collect();
    if let Ok(projects_rx) = host.watch_projects() {
        for project in projects_rx.borrow().iter() {
            if project.archived_at.is_none() && !project.workspace_root.as_str().is_empty() {
                known.push(KnownRoot {
                    path: PathBuf::from(project.workspace_root.as_str()),
                    card: None,
                });
            }
        }
    }
    known
}

/// The root as `known_workspace` compares it (canonical, else lexical), after confirming a thread's
/// folder as [resolve_thread_cwd] does: `Ok(None)` when it does not count, `Err` when its folder
/// does not answer. Every disk touch is bounded (fs_gate).
async fn confirmed_root(root: KnownRoot) -> Result<Option<PathBuf>, FsGateError> {
    let path = match &root.card {
        Some(card) => match crate::worktree::wiring::resolve_thread_cwd(card).await {
            Ok(path) if !path.trim().is_empty() => PathBuf::from(path),
            Ok(_) => return Ok(None),
            Err(WorktreeCwdError::NotResponding(err)) => return Err(err),
            Err(_) => return Ok(None),
        },
        None => root.path,
    };
    let probe_path = path.clone();
    fs_gate::probe(path, move || {
        crate::files::file_io::canonical_known_root(&probe_path)
    })
    .await
}

/// Whether the canonical `real` lies inside one of `roots` (v1 `KnownWorkspaces.contains`). The
/// roots that lexically hold `cwd` go first (the usual match, found without probing unrelated
/// folders), then the rest a few at a time within a bound. A root whose folder does not answer is
/// skipped; when nothing matched and one was skipped, the answer is "not responding" (the skipped
/// one might have held it).
async fn inside_known_roots(
    cwd: &Path,
    real: &Path,
    roots: Vec<KnownRoot>,
) -> Result<bool, FsGateError> {
    let (near, far): (Vec<KnownRoot>, Vec<KnownRoot>) = roots
        .into_iter()
        .partition(|root| cwd.starts_with(&root.path));
    let mut skipped: Option<FsGateError> = None;
    let matches = |resolved: &PathBuf| {
        crate::files::file_io::inside_known_root(real, std::slice::from_ref(resolved))
    };
    for root in near {
        match confirmed_root(root).await {
            Ok(Some(resolved)) if matches(&resolved) => return Ok(true),
            Ok(_) => {}
            Err(err) => {
                skipped.get_or_insert(err);
            }
        }
    }
    let mut pending = far.into_iter();
    let mut running = tokio::task::JoinSet::new();
    let deadline = tokio::time::Instant::now() + 2 * fs_gate::PROBE_TIMEOUT;
    loop {
        while running.len() < KNOWN_ROOT_PROBES
            && let Some(root) = pending.next()
        {
            running.spawn(confirmed_root(root));
        }
        let next = match tokio::time::timeout_at(deadline, running.join_next()).await {
            Ok(Some(next)) => next,
            Ok(None) => break,
            Err(_) => {
                return Err(FsGateError::Busy {
                    path: cwd.display().to_string(),
                });
            }
        };
        match next {
            Ok(Ok(Some(resolved))) if matches(&resolved) => return Ok(true),
            Ok(Ok(_)) => {}
            Ok(Err(err)) => {
                skipped.get_or_insert(err);
            }
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_) => {}
        }
    }
    match skipped {
        Some(err) => Err(err),
        None => Ok(false),
    }
}

/// Whether `path` lies inside a known workspace root on this host (live thread folders and live
/// registered project roots; v1 `KnownWorkspaces.contains`). Every disk touch is bounded and off
/// the runtime workers (fs_gate): a folder that does not answer gives `workspace_not_responding`.
/// A path that does not resolve on disk is not inside any root.
#[allow(clippy::result_large_err)] // reason: returns wire CommandError directly to match WsHost API
pub async fn inside_known_workspace(host: &dyn WsHost, path: &Path) -> Result<bool, CommandError> {
    if !path.is_absolute() {
        return Ok(false);
    }
    let probe_path = path.to_path_buf();
    let Ok(Some(real)) = fs_gate::probe(path.to_path_buf(), move || {
        if !std::fs::metadata(&probe_path)?.is_dir() {
            return Ok::<_, std::io::Error>(None);
        }
        std::fs::canonicalize(&probe_path).map(Some)
    })
    .await
    .map_err(fs_gate_error)?
    else {
        return Ok(false);
    };
    inside_known_roots(path, &real, known_roots(host))
        .await
        .map_err(fs_gate_error)
}

/// Whether `cwd` is exactly a registered root (a live project root, or a live thread's folder
/// that still resolves to it).
async fn registered_root(host: &dyn WsHost, cwd: &Path) -> Result<bool, FsGateError> {
    for root in known_roots(host)
        .into_iter()
        .filter(|root| root.path == cwd)
    {
        let Some(card) = root.card else {
            return Ok(true);
        };
        match crate::worktree::wiring::resolve_thread_cwd(&card).await {
            Ok(path) if Path::new(&path) == cwd => return Ok(true),
            Err(WorktreeCwdError::NotResponding(err)) => return Err(err),
            _ => {}
        }
    }
    Ok(false)
}

/// Resolve the thread's primary workspace path (preferring worktree, then workspace root, then
/// user thread engine cwd). `Ok(None)` when a worktree thread's directory is missing or
/// unreadable on disk; `workspace_not_responding` when its disk does not answer in time.
#[allow(clippy::result_large_err)] // reason: returns wire CommandError directly to match WsHost API
pub async fn thread_cwd_for_card(
    card: &goat2_contracts::ThreadCard,
) -> Result<Option<PathBuf>, CommandError> {
    let has_workspace = card.workspace.as_ref().is_some_and(|w| {
        w.worktree_path
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
            || !w.root.trim().is_empty()
    });
    if !(has_workspace || card.kind == ThreadKind::User) {
        return Ok(None);
    }
    match crate::worktree::wiring::resolve_thread_cwd(card).await {
        Ok(cwd) => Ok((!cwd.trim().is_empty()).then(|| PathBuf::from(cwd))),
        Err(WorktreeCwdError::NotResponding(err)) => Err(fs_gate_error(err)),
        Err(_) => Ok(None),
    }
}

/// Enforce workspace confinement (`known_workspace`) and optional thread workspace binding on
/// `cwd` before running any git/forge operation or opening a PR surface lease. Every disk touch is
/// bounded and off the runtime workers (fs_gate): a folder that does not answer gives
/// `workspace_not_responding`.
#[allow(clippy::result_large_err)] // reason: returns wire CommandError directly to match WsHost API
pub async fn validate_cwd_and_thread(
    host: &dyn WsHost,
    cwd: PathBuf,
    thread_id: Option<&ThreadId>,
) -> Result<(), CommandError> {
    if !cwd.is_absolute() {
        return Err(command_error(
            Reason::InvalidRequest,
            "cwd must be an absolute path.",
        ));
    }
    let Some(cwd_str) = cwd.to_str().map(str::to_owned) else {
        return Err(command_error(
            Reason::InvalidRequest,
            "cwd must be valid UTF-8.",
        ));
    };

    // `Some(root)` when a thread is named: its folder, or `None` when it has none to bind to.
    let thread_root: Option<Option<PathBuf>> = match thread_id {
        Some(tid) => {
            let Some(card) = host.store().card(tid) else {
                return Err(command_error(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(command_error(Reason::NotAllowed, "thread is archived"));
            }
            let resolved = crate::worktree::wiring::resolve_thread_cwd(&card)
                .await
                .map_err(thread_cwd_error)?;
            Some(
                ((card.kind == ThreadKind::User || card.workspace.is_some())
                    && !resolved.trim().is_empty())
                .then(|| PathBuf::from(resolved)),
            )
        }
        None => None,
    };

    let probe_cwd = cwd_str.clone();
    let real = fs_gate::probe(cwd.clone(), move || {
        crate::files::file_io::canonical_workspace_cwd(&probe_cwd)
    })
    .await
    .map_err(fs_gate_error)?;
    let known = match &real {
        Some(real) => inside_known_roots(&cwd, real, known_roots(host))
            .await
            .map_err(fs_gate_error)?,
        None => false,
    };
    if !known {
        // Canonicalization cannot establish confinement for a missing folder. Only classify
        // an exact registered root (and, when supplied, exact thread root) as unavailable;
        // this remains a refusal and never authorizes an operation on a lexical path.
        let bound = thread_root
            .as_ref()
            .is_none_or(|root| root.as_ref() == Some(&cwd));
        if bound && registered_root(host, &cwd).await.map_err(fs_gate_error)? {
            let probe_cwd = cwd.clone();
            let missing = fs_gate::probe(cwd.clone(), move || !probe_cwd.is_dir())
                .await
                .map_err(fs_gate_error)?;
            if missing {
                return Err(command_error(
                    Reason::NotAvailable,
                    "Workspace folder is unavailable.",
                ));
            }
        }
        return Err(command_error(
            Reason::NotAllowed,
            "cwd is outside known workspaces",
        ));
    }
    if let Some(root) = thread_root {
        let inside = match (root, &real) {
            (Some(root), Some(real)) => {
                let probe_root = root.clone();
                fs_gate::probe(root, move || {
                    crate::files::file_io::canonical_known_root(&probe_root)
                })
                .await
                .map_err(fs_gate_error)?
                .is_some_and(|resolved| {
                    crate::files::file_io::inside_known_root(real, std::slice::from_ref(&resolved))
                })
            }
            _ => false,
        };
        if !inside {
            return Err(command_error(
                Reason::NotAllowed,
                "cwd does not belong to the specified thread",
            ));
        }
    }
    Ok(())
}
