//! Thread workspace changes: checkout matching, canonical folders, branch records and phone
//! workspace authorization.

use super::*;

pub(super) struct ThreadCheckout {
    raw_cwd: String,
    canonical_cwd: std::path::PathBuf,
    workspace: goat2_contracts::ThreadWorkspace,
}

pub(super) async fn matching_thread_checkout(
    host: &Host,
    thread_id: Option<&ThreadId>,
    repo_root: Option<&std::path::Path>,
) -> Option<ThreadCheckout> {
    let id = thread_id?;
    let card = host.inner.store.card(id)?;
    let workspace = card.workspace.clone()?;
    let raw_cwd = card.resolved_cwd().to_owned();
    let warn = |stage: &'static str| {
        tracing::warn!(target: "goat2_host_core::core::commands", thread_id = %id, stage, "could not determine thread checkout");
    };
    let cwd = canonical_bounded(std::path::Path::new(&raw_cwd))
        .await
        .map_err(|_| warn("thread_cwd"))
        .ok()?;
    let root = host
        .inner
        .forge
        .host()
        .git_worktree_root(&cwd)
        .await
        .map_err(|_| warn("thread_git_root"))
        .ok()?;
    let root = canonical_bounded(&root)
        .await
        .map_err(|_| warn("thread_git_root_path"))
        .ok()?;
    let command_root = canonical_bounded(repo_root?)
        .await
        .map_err(|_| warn("command_git_root_path"))
        .ok()?;
    (root == command_root).then_some(ThreadCheckout {
        raw_cwd,
        canonical_cwd: cwd,
        workspace,
    })
}

/// `std::fs::canonicalize` off the runtime workers and bounded (fs_gate); a folder that does not
/// answer in time is an `io::ErrorKind::TimedOut` error.
pub(super) async fn canonical_bounded(
    path: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let probe_path = path.to_path_buf();
    goat2_host_worktree::fs_gate::probe(path, move || std::fs::canonicalize(&probe_path))
        .await
        .unwrap_or_else(|err| {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                err.to_string(),
            ))
        })
}

/// [canonical_bounded] for code that cannot await (a store write's decision): blocks the caller at
/// most the probe bound, and answers at once for a folder known not to answer.
pub(super) fn canonical_blocking(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let probe_path = path.to_path_buf();
    goat2_host_worktree::fs_gate::probe_blocking(path, move || std::fs::canonicalize(&probe_path))
        .unwrap_or_else(|err| {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                err.to_string(),
            ))
        })
}

/// A folder from a request made canonical, bounded: `workspace_not_responding` when it does not
/// answer, else `unavailable` as before.
pub(super) async fn canonical_request_folder(
    path: &std::path::Path,
) -> Result<std::path::PathBuf, Refused> {
    canonical_bounded(path).await.map_err(|err| {
        Refused::passing_error(if err.kind() == std::io::ErrorKind::TimedOut {
            command_error(Reason::WorkspaceNotResponding, err.to_string())
        } else {
            command_error(Reason::NotAvailable, "Workspace folder is unavailable.")
        })
    })
}

pub(super) fn worktree_target_error(err: std::io::Error) -> CommandError {
    if err.kind() == std::io::ErrorKind::TimedOut {
        command_error(Reason::WorkspaceNotResponding, err.to_string())
    } else {
        command_error(Reason::InvalidRequest, "worktree path does not exist")
    }
}

pub(super) async fn record_git_branch(
    host: &Host,
    thread_id: Option<&ThreadId>,
    checkout: Option<&ThreadCheckout>,
    branch: &str,
) -> Result<(), StoreError> {
    let Some(id) = thread_id else {
        return Ok(());
    };
    let Some(checkout) = checkout else {
        return Ok(());
    };
    // A folder that does not answer records nothing; this bounded probe off the workers also marks
    // it, so the check under the store's write below answers at once instead of waiting.
    if let Some(card) = host.inner.store.card(id)
        && let Err(err) = canonical_bounded(std::path::Path::new(card.resolved_cwd())).await
        && err.kind() == std::io::ErrorKind::TimedOut
    {
        return Ok(());
    }
    host.append_decided(id, |card| {
        let Some(mut workspace) = card.workspace.clone() else {
            return Vec::new();
        };
        let matches = card.resolved_cwd() == checkout.raw_cwd
            && workspace.root == checkout.workspace.root
            && workspace.worktree_path == checkout.workspace.worktree_path
            && workspace.mode == checkout.workspace.mode
            && workspace.managed == checkout.workspace.managed
            && workspace.repository == checkout.workspace.repository;
        // Resolved where the record is decided, as before the bounded probes: a link retargeted
        // since the checkout (or since the probe above) is caught. Bounded (fs_gate): a folder that
        // stopped answering refuses within the probe bound, at once when it is known not to answer.
        let same_checkout = match canonical_blocking(std::path::Path::new(card.resolved_cwd())) {
            Ok(current) => current == checkout.canonical_cwd,
            Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        };
        if !matches || !same_checkout || workspace.branch.as_deref() == Some(branch) {
            return Vec::new();
        }
        workspace.branch = Some(branch.to_owned());
        vec![crate::worktree::wiring::workspace_changed(workspace)]
    })?;
    Ok(())
}

pub(super) async fn change_thread_workspace(
    host: &Host,
    thread_id: &ThreadId,
    strategy: goat2_contracts::WorkspaceStrategy,
    expected_path: Option<Option<goat2_contracts::AbsoluteWorktreePath>>,
    expected_branch: Option<Option<goat2_contracts::GitRefName>>,
    restrict_workspace: bool,
) -> Executed {
    use goat2_contracts::{ThreadEnvMode, ThreadWorkspace, WorkspaceStrategy, WorktreePreparation};
    let _change = crate::worktree::wiring::WorkspaceChangeGuard::acquire(host, thread_id)
        .ok_or_else(|| {
            Refused::passing(
                Reason::ThreadRunning,
                "Another workspace change is in progress",
            )
        })?;
    let card = host
        .inner
        .store
        .card(thread_id)
        .ok_or_else(|| Refused::passing(Reason::ThreadNotFound, "no such thread"))?;
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&card)
        .map_err(|error| Refused::from(*error))?;
    if card.archived_at.is_some() {
        return Err(Refused::passing(Reason::NotAllowed, "thread is archived"));
    }
    let previous = card.workspace.clone();
    let initial_root = previous
        .as_ref()
        .map_or_else(|| card.resolved_cwd().to_owned(), |w| w.root.clone());
    let (path, branch, local) = match strategy {
        WorkspaceStrategy::ExistingWorktree {
            worktree_path,
            branch,
        } => (std::path::PathBuf::from(worktree_path), branch, false),
        WorkspaceStrategy::Root { branch } => {
            (std::path::PathBuf::from(&initial_root), branch, true)
        }
        _ => {
            return Err(Refused::passing(
                Reason::InvalidRequest,
                "select an existing worktree",
            ));
        }
    };
    let source = std::path::PathBuf::from(card.resolved_cwd());
    let path = if local {
        host.inner
            .forge
            .host()
            .git_worktree_root(&path)
            .await
            .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?
    } else {
        path
    };
    let target = canonical_bounded(&path)
        .await
        .map_err(|err| Refused::passing_error(worktree_target_error(err)))?;
    let target_text = target.to_str().ok_or_else(|| {
        Refused::passing(Reason::InvalidRequest, "worktree path is not valid UTF-8")
    })?;
    if restrict_workspace
        && !crate::forge::ws::inside_known_workspace(host, std::path::Path::new(target_text))
            .await
            .map_err(Refused::passing_error)?
    {
        return Err(Refused::passing(
            Reason::NotAllowed,
            "target is outside known workspaces",
        ));
    }
    let lock = host
        .inner
        .forge
        .host()
        .git_repository_lock(&source)
        .await
        .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?
        .ok_or_else(|| Refused::passing(Reason::InvalidRequest, "thread is not in a repository"))?;
    let _repo_guard = lock.lock_owned().await;
    let git = crate::worktree::git::Git::default();
    let source_common = crate::forge::git_actions::resolve_common_dir(&git, &source)
        .await
        .map_err(|_| {
            Refused::passing(Reason::InvalidRequest, "cannot resolve source repository")
        })?;
    let target_common = crate::forge::git_actions::resolve_common_dir(&git, &target)
        .await
        .map_err(|_| {
            Refused::passing(Reason::InvalidRequest, "cannot resolve target repository")
        })?;
    if source_common.is_none() || source_common != target_common {
        return Err(Refused::passing(
            Reason::InvalidRequest,
            "target is not in the thread's repository",
        ));
    }
    let records = crate::worktree::list::list_worktrees(&git, "thread.workspace.rebind", &source)
        .await
        .map_err(|_| {
            Refused::passing(Reason::InvalidRequest, "cannot list repository worktrees")
        })?;
    let deadline = tokio::time::Instant::now() + 2 * goat2_host_worktree::fs_gate::PROBE_TIMEOUT;
    let scan = async {
        let mut skipped = None;
        for r in records.iter().filter(|r| !r.bare && !r.prunable) {
            match canonical_bounded(&r.path).await {
                Ok(path) if path == target => return Ok(Some(r)),
                Err(err) if err.kind() == std::io::ErrorKind::TimedOut => skipped = Some(err),
                _ => {}
            }
        }
        match skipped {
            Some(err) => Err(err),
            None => Ok(None),
        }
    };
    let found = tokio::time::timeout_at(deadline, scan)
        .await
        .map_err(|_| {
            Refused::passing(
                Reason::WorkspaceNotResponding,
                "Worktree list did not respond in time.",
            )
        })?
        .map_err(|err| Refused::passing_error(worktree_target_error(err)))?;
    let record = found.ok_or_else(|| {
        Refused::passing(
            Reason::InvalidRequest,
            "target is not a registered worktree of this repository",
        )
    })?;
    if branch
        .as_ref()
        .is_some_and(|b| record.branch.as_deref() != Some(b.as_str()))
    {
        return Err(Refused::passing(
            Reason::InvalidRequest,
            "target worktree branch changed",
        ));
    }
    host.stop_idle_session_for_workspace(thread_id)
        .await
        .map_err(|_| {
            Refused::passing(
                Reason::ThreadRunning,
                "Stop the thread before changing its worktree.",
            )
        })?;
    let _fence = host.fence_lock(thread_id).lock_owned().await;
    if host
        .inner
        .runtime
        .lock()
        .expect("runtime")
        .get(thread_id)
        .is_some_and(|rt| rt.fenced.is_some())
    {
        return Err(Refused::passing(
            Reason::RestartRequired,
            "The thread log failed to write; restart the host.",
        ));
    }
    let mut refusal = None;
    host.append_decided(thread_id, |current| {
        let mut workspace = current
            .workspace
            .clone()
            .unwrap_or_else(|| ThreadWorkspace {
                mode: ThreadEnvMode::Local,
                root: initial_root.clone(),
                worktree_path: None,
                branch: None,
                base_ref: None,
                managed: false,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            });
        if current.archived_at.is_some() {
            refusal = Some((Reason::NotAllowed, "thread is archived"));
            return vec![];
        }
        if crate::worktree::restore::card_is_busy(host, current) {
            refusal = Some((
                Reason::ThreadRunning,
                "Stop the thread before changing its worktree.",
            ));
            return vec![];
        }
        if current.workspace != previous
            || current.resolved_cwd() != card.resolved_cwd()
            || expected_path.as_ref().is_some_and(|v| {
                v.as_ref().map(|p| p.0.as_str()) != workspace.worktree_path.as_deref()
            })
            || expected_branch
                .as_ref()
                .is_some_and(|v| v.as_ref().map(|b| b.as_str()) != workspace.branch.as_deref())
        {
            refusal = Some((Reason::InvalidRequest, "thread workspace changed; retry"));
            return vec![];
        }
        workspace.mode = if local {
            ThreadEnvMode::Local
        } else {
            ThreadEnvMode::Worktree
        };
        workspace.worktree_path = (!local).then(|| target.to_string_lossy().into_owned());
        workspace.branch.clone_from(&record.branch);
        workspace.managed = false;
        workspace.note = None;
        workspace.preparation = Some(WorktreePreparation::Ready);
        workspace.same_repository = Some(true);
        vec![crate::worktree::wiring::workspace_changed(workspace)]
    })
    .map_err(store_error)?;
    if let Some((reason, message)) = refusal {
        return Err(Refused::passing(reason, message));
    }
    Ok(CommandValue::default())
}

/// Phone authorization is checked before command dedupe, so a local UI's cached result cannot
/// grant a phone access to an unknown checkout using the same request id.
pub(super) async fn authorize_phone_workspace_change(
    host: &Host,
    frame: &Command,
) -> Result<(), CommandError> {
    let Command::ChangeThreadWorkspace {
        thread_id,
        workspace_strategy,
        ..
    } = frame
    else {
        return Ok(());
    };
    let card = host
        .inner
        .store
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "no such thread"))?;
    let path = match workspace_strategy {
        goat2_contracts::WorkspaceStrategy::ExistingWorktree { worktree_path, .. } => {
            std::path::PathBuf::from(worktree_path)
        }
        goat2_contracts::WorkspaceStrategy::Root { .. } => {
            let root = card
                .workspace
                .as_ref()
                .map_or_else(|| card.resolved_cwd(), |workspace| workspace.root.as_str());
            host.inner
                .forge
                .host()
                .git_worktree_root(std::path::Path::new(root))
                .await
                .map_err(crate::forge::ws::map_forge_error)?
        }
        _ => {
            return Err(command_error(
                Reason::InvalidRequest,
                "select an existing worktree",
            ));
        }
    };
    let target = canonical_bounded(&path)
        .await
        .map_err(worktree_target_error)?;
    let target = target
        .to_str()
        .ok_or_else(|| command_error(Reason::InvalidRequest, "worktree path is not valid UTF-8"))?;
    if !crate::forge::ws::inside_known_workspace(host, std::path::Path::new(target)).await? {
        return Err(command_error(
            Reason::NotAllowed,
            "target is outside known workspaces",
        ));
    }
    Ok(())
}
