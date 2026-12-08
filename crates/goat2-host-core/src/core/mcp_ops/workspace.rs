//! Workspace roots, inventory context and agent path refusals.

use super::*;

impl Host {
    /// The inventory context worktree.inventory and the cleanup preview read for this caller: only
    /// the project roots of the caller's own thread and its own direct children (none when neither
    /// has a project). An absolute `repo` must sit inside one of those roots or a worktree folder
    /// recorded on one of those projects' threads; anything else answers
    /// `permission_denied`/`not_your_project` before git runs. A relative `repo` is left to
    /// `scan`, which refuses it before git too.
    pub(super) fn caller_inventory_context(
        &self,
        caller: &Caller,
        repo: Option<&std::path::Path>,
    ) -> Result<crate::worktree::inventory::InventoryContext, Box<SurfaceResult>> {
        use std::path::{Path, PathBuf};
        let mut ctx = crate::worktree::inventory::host_context(self)
            .map_err(|error| Box::new(inventory_error(error)))?;
        if outside_client_for_caller(caller).is_some() {
            return Ok(ctx);
        }
        let cards = self.inner.store.cards();
        let mut own: Vec<goat2_contracts::ProjectId> = Vec::new();
        for card in &cards {
            let mine = card.id == caller.thread_id
                || card.parent.as_ref().map(|p| &p.thread_id) == Some(&caller.thread_id);
            if let Some(project) = card.project_id.as_ref().filter(|_| mine)
                && !own.contains(project)
            {
                own.push(project.clone());
            }
        }
        let roots: Vec<PathBuf> = match self.inner.forge.projects() {
            Ok(projects) => own
                .iter()
                .filter_map(|id| projects.get(id, false))
                .map(|p| PathBuf::from(p.workspace_root.as_str()))
                .collect(),
            Err(_) => Vec::new(),
        };
        if let Some(repo) = repo.filter(|r| r.is_absolute()) {
            // Resolve existing prefixes through symlinks and fold `.` / `..` even on a
            // nonexistent tail, so `own/../other/missing` or `own/link-to-other/missing`
            // never bypasses the ownership check before `scan` runs.
            let real = |p: &Path| {
                let mut out = PathBuf::new();
                for component in p.components() {
                    match component {
                        std::path::Component::Prefix(prefix) => out.push(prefix.as_os_str()),
                        std::path::Component::RootDir => out.push(component.as_os_str()),
                        std::path::Component::CurDir => {}
                        std::path::Component::ParentDir => {
                            out.pop();
                        }
                        std::path::Component::Normal(part) => {
                            out.push(part);
                            if let Ok(canon) = std::fs::canonicalize(&out) {
                                out = canon;
                            }
                        }
                    }
                }
                out
            };
            let target = real(repo);
            let worktrees = cards
                .iter()
                .filter(|c| c.project_id.as_ref().is_some_and(|p| own.contains(p)))
                .filter_map(|c| c.workspace.as_ref()?.worktree_path.clone())
                .filter(|p| !p.is_empty())
                .map(PathBuf::from);
            if !roots
                .iter()
                .cloned()
                .chain(worktrees)
                .any(|folder| target.starts_with(real(&folder)))
            {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "not_your_project",
                    "a thread may only read worktrees of its own projects",
                )));
            }
        }
        let allowed_threads: std::collections::HashSet<&str> = cards
            .iter()
            .filter(|c| {
                c.id == caller.thread_id
                    || c.parent.as_ref().map(|p| &p.thread_id) == Some(&caller.thread_id)
                    || c.project_id.as_ref().is_some_and(|p| own.contains(p))
            })
            .map(|c| c.id.as_str())
            .collect();
        ctx.threads
            .retain(|t| allowed_threads.contains(t.thread_id.as_str()));
        ctx.project_roots = roots;
        Ok(ctx)
    }

    pub(super) async fn workspace_root(
        &self,
        caller: &Caller,
        thread: Option<&ThreadId>,
        project: Option<&goat2_contracts::ProjectId>,
    ) -> Result<(String, Vec<std::path::PathBuf>), Box<SurfaceResult>> {
        if outside_client_for_caller(caller).is_some() {
            let mut known = resolved_thread_roots(
                self.inner
                    .store
                    .cards()
                    .into_iter()
                    .filter(|card| card.kind == ThreadKind::User || card.workspace.is_some())
                    .collect(),
            )
            .await;
            let root = if let Some(project) = project {
                let projects = self.inner.forge.projects().as_ref().map_err(|_| {
                    Box::new(err(
                        ErrorCode::Unavailable,
                        "projects_unavailable",
                        "Projects service unavailable",
                    ))
                })?;
                let project = projects.get(project, false).ok_or_else(|| {
                    Box::new(err(ErrorCode::NotFound, "not_found", "Project not found"))
                })?;
                let root = project.workspace_root.as_str().to_owned();
                known.push(root.clone().into());
                root
            } else if let Some(tid) = thread {
                let card = self.readable_local_thread(tid)?;
                if card.workspace.is_some() || card.kind == ThreadKind::User {
                    card.resolved_cwd().to_owned()
                } else {
                    return Err(Box::new(err(
                        ErrorCode::FailedPrecondition,
                        "workspace_unavailable",
                        "Thread has no workspace",
                    )));
                }
            } else {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass projectId or threadId: this MCP client is not running inside a GOAT thread.",
                )));
            };
            return Ok(order_known_roots(root, known));
        }
        let caller_card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ))
        })?;
        let card = match thread {
            Some(id) if id != &caller.thread_id => self.own_child(caller, id)?,
            _ => caller_card.clone(),
        };
        let mut known = resolved_thread_roots(
            self.inner
                .store
                .cards()
                .into_iter()
                .filter(|card| card.kind == ThreadKind::User || card.workspace.is_some())
                .collect(),
        )
        .await;
        let root = if let Some(project) = project {
            if caller_card.project_id.as_ref() != Some(project) {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "not_your_project",
                    "a thread may only access its own project",
                )));
            }
            let projects = self.inner.forge.projects().as_ref().map_err(|_| {
                Box::new(err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    "Projects service unavailable",
                ))
            })?;
            let project = projects.get(project, false).ok_or_else(|| {
                Box::new(err(ErrorCode::NotFound, "not_found", "Project not found"))
            })?;
            let root = project.workspace_root.as_str().to_owned();
            known.push(root.clone().into());
            root
        } else if card.workspace.is_some() || card.kind == ThreadKind::User {
            card.resolved_cwd().to_owned()
        } else {
            return Err(Box::new(err(
                ErrorCode::FailedPrecondition,
                "workspace_unavailable",
                "Thread has no workspace",
            )));
        };
        Ok(order_known_roots(root, known))
    }

    pub(super) async fn workspace_write_root(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(String, Vec<std::path::PathBuf>), Box<SurfaceResult>> {
        let root = self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await?;
        let card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ))
        })?;
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::AutoAcceptEdits
                | goat2_contracts::RuntimeMode::Auto
                | goat2_contracts::RuntimeMode::FullAccess
        ) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "edit_mode_required",
                "An edit-permitting runtime mode is required",
            )));
        }
        Ok(root)
    }
}

/// The MCP answer for a path the agent check refused: a missing entry is not_found; a path that
/// escapes the workspace, enters Git metadata or cannot be resolved safely is refused.
pub(super) fn agent_path_refusal(e: crate::mcp::workspace_path::AgentPathError) -> SurfaceResult {
    match e {
        crate::mcp::workspace_path::AgentPathError::Io(io)
            if io.kind() == std::io::ErrorKind::NotFound =>
        {
            err(ErrorCode::NotFound, "not_found", "Path not found")
        }
        _ => err(
            ErrorCode::PermissionDenied,
            "invalid_workspace_path",
            "The workspace path could not be read safely",
        ),
    }
}

/// The host data folder guard for agent workspace calls; an unresolvable data folder refuses.
pub(super) fn private_data(
    data_dir: &std::path::Path,
) -> Result<crate::mcp::workspace_path::PrivateData, Box<SurfaceResult>> {
    crate::mcp::workspace_path::PrivateData::new(data_dir).map_err(|_| {
        Box::new(err(
            ErrorCode::Internal,
            "operation_failed",
            "The host data folder could not be resolved",
        ))
    })
}

pub(super) fn private_data_refusal() -> SurfaceResult {
    err(
        ErrorCode::PermissionDenied,
        "workspace_path_outside_root",
        "Private host data",
    )
}

/// Every live thread folder that resolves on disk (as `resolve_existing_thread_cwd`: a missing,
/// unreadable or preparing worktree is no root), checked a few at a time with bounded probes
/// (fs_gate). A folder that does not answer is left out (narrower confinement, never wider), and so
/// is every folder not checked within twice the probe bound.
pub(super) async fn resolved_thread_roots(
    cards: Vec<goat2_contracts::ThreadCard>,
) -> Vec<std::path::PathBuf> {
    const AT_ONCE: usize = 8;
    let mut roots = Vec::new();
    let mut pending = cards.into_iter();
    let mut running = tokio::task::JoinSet::new();
    let deadline = tokio::time::Instant::now() + 2 * goat2_host_worktree::fs_gate::PROBE_TIMEOUT;
    loop {
        while running.len() < AT_ONCE
            && let Some(card) = pending.next()
        {
            running.spawn(async move {
                crate::worktree::wiring::resolve_thread_cwd(&card)
                    .await
                    .ok()
                    .filter(|path| !path.trim().is_empty())
            });
        }
        match tokio::time::timeout_at(deadline, running.join_next()).await {
            Ok(Some(Ok(Some(root)))) => roots.push(std::path::PathBuf::from(root)),
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    roots
}

/// The MCP workspace roots with the ones holding `root` first and those whose folder is known not
/// to answer left out, so the confinement check in the blocking task neither waits on a stuck
/// unrelated folder nor reaches one before the match.
pub(super) fn order_known_roots(
    root: String,
    known: Vec<std::path::PathBuf>,
) -> (String, Vec<std::path::PathBuf>) {
    let mut known: Vec<std::path::PathBuf> = known
        .into_iter()
        .filter(|path| !goat2_host_worktree::fs_gate::is_not_responding(path))
        .collect();
    known.sort_by_key(|path| !std::path::Path::new(&root).starts_with(path));
    (root, known)
}

/// The MCP workspace root's folder answers a bounded disk check (fs_gate) before the workspace
/// tool's blocking task touches it: a folder that never answers refuses the call within the
/// probe bound instead of holding a blocking thread and the call forever.
pub(super) async fn workspace_root_answers(root: &str) -> Result<(), SurfaceResult> {
    let probe = std::path::PathBuf::from(root);
    goat2_host_worktree::fs_gate::probe(root, move || probe.is_dir())
        .await
        .map(|_| ())
        .map_err(|failure| {
            err(
                ErrorCode::Unavailable,
                "workspace_not_responding",
                failure.to_string(),
            )
        })
}
