//! MCP `worktree.*` handlers (`list`, `inventory`, `remove`, `cleanup`).

use goat2_contracts::ThreadId;
use serde_json::json;

use super::helpers::{authorize_worktree_preview, err, inventory_error};
use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;

impl Host {
    /// The inventory context worktree.inventory and the cleanup preview read for this caller: only
    /// the project roots of the caller's own thread and its own direct children (none when neither
    /// has a project). An absolute `repo` must sit inside one of those roots or a worktree folder
    /// recorded on one of those projects' threads; anything else answers
    /// `permission_denied`/`not_your_project` before git runs. A relative `repo` is left to
    /// `scan`, which refuses it before git too.
    fn caller_inventory_context(
        &self,
        caller: &Caller,
        repo: Option<&std::path::Path>,
    ) -> Result<crate::worktree::inventory::InventoryContext, Box<SurfaceResult>> {
        use std::path::{Path, PathBuf};
        let mut ctx = crate::worktree::inventory::host_context(self)
            .map_err(|error| Box::new(inventory_error(error)))?;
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
        let roots: Vec<PathBuf> = match &self.inner.projects {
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

    pub(super) async fn op_worktree_list(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeListArgs,
    ) -> SurfaceResult {
        // Only the caller's own thread or its own child (as workspace_root and thread.read):
        // another thread is refused before its card, project or worktree is read or git runs.
        let card = match args.thread_id.as_ref() {
            Some(id) if id != &caller.thread_id => match self.own_child(caller, id) {
                Ok(card) => card,
                Err(refusal) => return *refusal,
            },
            _ => match self.inner.store.card(&caller.thread_id) {
                Some(card) => card,
                None => {
                    return err(ErrorCode::NotFound, "thread_not_found", "Thread not found");
                }
            },
        };
        let Some(project_id) = card.project_id.as_ref() else {
            return err(
                ErrorCode::NotFound,
                "project_not_found",
                "Project not found",
            );
        };
        let projects = match &self.inner.projects {
            Ok(projects) => projects,
            Err(_) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    "Projects service unavailable",
                );
            }
        };
        let Some(project) = projects.get(project_id, false) else {
            return err(
                ErrorCode::NotFound,
                "project_not_found",
                "Project not found",
            );
        };
        let root = project.workspace_root.as_str().to_owned();
        let cwd = match card.workspace.and_then(|w| w.worktree_path) {
            Some(path) => match std::fs::metadata(&path) {
                Ok(_) => path,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => root,
                Err(e) => {
                    return err(
                        ErrorCode::Unavailable,
                        "workspace_unavailable",
                        e.to_string(),
                    );
                }
            },
            None => root,
        };
        let request = crate::vcs_refs::ListRefsRequest {
            cwd,
            query: args.query.map(|q| q.as_str().to_owned()),
            cursor: args.cursor,
            limit: args.limit,
            ref_kind: args.ref_kind,
            include_matching_remote_refs: args.include_matching_remote_refs.unwrap_or(false),
        };
        let listing_cwd = request.cwd.clone();
        match tokio::task::spawn_blocking(move || crate::vcs_refs::list_refs(&request)).await {
            Ok(Ok(result)) => {
                let mut value = json!(result);
                if result.is_repo {
                    let records = match crate::worktree::list::list_worktrees(
                        &crate::worktree::git::Git::default(),
                        "worktree.list",
                        std::path::Path::new(&listing_cwd),
                    )
                    .await
                    {
                        Ok(records) => records,
                        Err(error) => {
                            return err(
                                ErrorCode::Unavailable,
                                "refs_unavailable",
                                error.to_string(),
                            );
                        }
                    };
                    if let Some(refs) = value["refs"].as_array_mut() {
                        for reference in refs {
                            if reference["isRemote"] == true {
                                continue;
                            }
                            let Some(name) = reference["name"].as_str() else {
                                continue;
                            };
                            if let Some(record) = records.iter().find(|r| {
                                !r.prunable && r.branch.as_deref() == Some(name) && r.path.exists()
                            }) {
                                reference["worktreePath"] = json!(record.path);
                            }
                        }
                    }
                }
                SurfaceResult::ok(value)
            }
            Ok(Err(e)) => err(ErrorCode::Unavailable, "refs_unavailable", e.to_string()),
            Err(e) => err(ErrorCode::Unavailable, "refs_unavailable", e.to_string()),
        }
    }

    pub(super) async fn op_worktree_inventory(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeInventoryArgs,
    ) -> SurfaceResult {
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        match crate::worktree::inventory::scan(&git, &ctx, repo).await {
            Ok(facts) => {
                let entries: Vec<_> = facts.into_iter().map(|f| f.entry).collect();
                // Sent as the host serializes it: WorktreeMcpInventoryResult's ProjectText would
                // trim a real path that ends in a space (review P2). tests/mcp_worktree.rs checks
                // the shape still decodes as the contract type.
                SurfaceResult::ok(json!({"worktrees": entries}))
            }
            Err(error) => inventory_error(error),
        }
    }

    pub(super) async fn op_authorize_worktree_remove(
        &self,
        caller: &Caller,
        _: &crate::api::WorktreeRemoveArgs,
    ) -> Result<(), SurfaceError> {
        self.authorize_worktree_remover(caller)
            .map_err(|error| *error)
    }

    pub(super) async fn op_worktree_remove(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeRemoveArgs,
    ) -> SurfaceResult {
        use crate::worktree::remove_host::{
            RemoveRefusal, RemoveRequest, host_remove_worktree_with_path,
        };
        let _guard = match self.fence(caller).await {
            Ok(g) => g,
            Err(e) => return *e,
        };
        if let Err(e) = self.authorize_worktree_remover(caller) {
            return (*e).into();
        }
        let explicit_path = args.path.is_some();
        let mut selected_path = args.path;
        if let Some(id) = &args.thread_id {
            let target = self
                .inner
                .store
                .card(&ThreadId::from(id.as_str()))
                .and_then(|card| card.workspace)
                .and_then(|workspace| workspace.worktree_path);
            let Some(target) = target else {
                return err(
                    ErrorCode::NotFound,
                    "not_a_worktree",
                    "Thread has no worktree",
                );
            };
            let ctx = match crate::worktree::inventory::host_context(self) {
                Ok(ctx) => ctx,
                Err(error) => {
                    return err(
                        ErrorCode::Unavailable,
                        "not_available",
                        format!("{error:?}"),
                    );
                }
            };
            if !crate::worktree::directory::is_managed_worktree_path(
                std::path::Path::new(&target),
                &ctx.managed_roots,
            ) {
                return err(
                    ErrorCode::NotFound,
                    "not_a_worktree",
                    "Thread worktree is outside managed worktrees",
                );
            }
            selected_path = Some(target);
        }
        let ctx = match crate::worktree::inventory::host_context(self) {
            Ok(ctx) => ctx,
            Err(error) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    format!("{error:?}"),
                );
            }
        };
        let target = selected_path.as_deref().map(std::path::Path::new);
        let facts = match crate::worktree::inventory::scan(
            &crate::worktree::git::Git::default(),
            &ctx,
            None,
        )
        .await
        {
            Ok(facts) => facts,
            Err(error) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    format!("{error:?}"),
                );
            }
        };
        let real =
            |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let selected =
            target.and_then(|path| facts.iter().find(|f| real(&f.entry.path) == real(path)));
        if selected.is_none() {
            return err(
                ErrorCode::NotFound,
                "not_a_worktree",
                "Not a worktree of a GOAT project",
            );
        }
        if explicit_path
            && let (Some(path), Some(facts)) = (target, selected)
            && path != facts.entry.path
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                format!(
                    "{} is an alias of the worktree at {}. Pass the worktree's own path.",
                    path.display(),
                    facts.entry.path.display()
                ),
            );
        }
        let bound: Vec<_> = selected
            .into_iter()
            .flat_map(|f| &f.entry.threads)
            .filter(|t| !t.archived)
            .map(|t| t.thread_id.clone())
            .collect();
        let request = RemoveRequest {
            path: selected.map(|facts| facts.entry.path.clone()),
            thread_id: None,
            force: args.force.unwrap_or(false),
            delete_branch: args.delete_branch.unwrap_or(false),
            delete_unsaved_branch: args.delete_unsaved_branch.unwrap_or(false),
            // P5-W's host receipt is for the UI's keyed command; MCP settles through its own
            // durable router key (a removal stopped mid-way replays as unknown from that row).
            pending: None,
        };
        match host_remove_worktree_with_path(self, &request).await {
            Ok((path, result)) => {
                let mut value = json!(result);
                value["path"] = json!(path);
                if !bound.is_empty() {
                    let branch = if result.branch_deleted {
                        "was deleted"
                    } else if result.branch.is_some() {
                        "was kept"
                    } else {
                        "was absent"
                    };
                    let ids = bound.join(", ");
                    let subject = if ids.encode_utf16().count() > 700 {
                        format!("{} bound threads still point", bound.len())
                    } else {
                        format!("Thread {ids} still points")
                    };
                    value["notes"].as_array_mut().expect("notes array").push(json!(format!(
                        "{subject} at this path; the removed worktree's branch {branch}. Restore the checkout before running the thread again."
                    )));
                }
                SurfaceResult::ok(value)
            }
            Err(e) => {
                let (code, reason, message) = match e {
                    RemoveRefusal::Busy(m) => (ErrorCode::FailedPrecondition, "busy", m),
                    RemoveRefusal::MainCheckout(m) => {
                        (ErrorCode::FailedPrecondition, "main_checkout", m)
                    }
                    RemoveRefusal::ProjectFolder(m) => {
                        (ErrorCode::FailedPrecondition, "project_folder", m)
                    }
                    RemoveRefusal::UnsavedWork(m) => {
                        (ErrorCode::FailedPrecondition, "unsaved_work", m)
                    }
                    RemoveRefusal::InUse(m) => (ErrorCode::Conflict, "in_use", m),
                    RemoveRefusal::NotAWorktree(m) => (ErrorCode::NotFound, "not_a_worktree", m),
                    RemoveRefusal::Unavailable(m) => (ErrorCode::Unavailable, "not_available", m),
                    RemoveRefusal::DefaultBranch(m) => {
                        (ErrorCode::FailedPrecondition, "default_branch", m)
                    }
                    // Only P5-W's keyed host receipt raises this (a reused receipt key with other
                    // arguments); the MCP path is unkeyed there, so it is mapped as the UI maps it.
                    RemoveRefusal::Conflict(m) => (ErrorCode::Conflict, "idempotency_conflict", m),
                    RemoveRefusal::Unknown(m) => (ErrorCode::UnknownOutcome, "unknown_outcome", m),
                };
                err(code, reason, message)
            }
        }
    }

    pub(super) async fn op_authorize_worktree_cleanup(
        &self,
        caller: &Caller,
        args: &crate::api::WorktreeCleanupArgs,
    ) -> Result<(), SurfaceError> {
        authorize_worktree_preview(caller, args).map_err(|error| *error)
    }

    pub(super) async fn op_worktree_cleanup(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeCleanupArgs,
    ) -> SurfaceResult {
        if let Err(error) = authorize_worktree_preview(caller, &args) {
            return (*error).into();
        }
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        match crate::worktree::inventory::cleanup_preview(&git, &ctx, repo).await {
            Ok(preview) => {
                // Unconverted for the same reason as worktree_inventory.
                SurfaceResult::ok(json!({
                    "dryRun": true,
                    "removed": preview.removed,
                    "kept": preview.kept,
                    "remaining": 0,
                }))
            }
            Err(error) => inventory_error(error),
        }
    }
}
