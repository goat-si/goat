//! The provider list and the worktree list, removal and cleanup: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl Host {
    /// The [McpHost::provider_list] effect.
    pub(super) async fn mcp_provider_list(
        &self,
        caller: &Caller,
        args: crate::api::ProviderListArgs,
    ) -> SurfaceResult {
        let search = match args.search.as_deref() {
            Some(value) if value.trim().is_empty() || value.trim().encode_utf16().count() > 200 => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "search must contain 1 to 200 characters",
                );
            }
            Some(value) => value.trim().to_lowercase(),
            None => String::new(),
        };
        let remote_target =
            match crate::control::remote_settings::resolve_target(self, args.host.as_deref()) {
                Ok(target) => target,
                Err(res) => return res,
            };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        let (providers, remote_machine) = if let Some(remote) = remote_target {
            match crate::control::remote_settings::fetch_remote_providers(self, &remote).await {
                Ok((list, machine)) => (list, Some(json!(machine))),
                Err(res) => return res,
            }
        } else {
            let Some(providers) = self
                .providers_ready(crate::providers::FIRST_LIST_WAIT)
                .await
            else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "providers_unavailable",
                    "Provider checks are still running; call again in a minute",
                    true,
                );
            };
            (providers, None)
        };
        let answer = crate::providers::mcp_list::build_mcp_provider_list(
            crate::providers::mcp_list::McpProviderListInput {
                providers: &providers,
                local_providers: &self.inner.providers,
                remote_machine,
                redaction_values: self.inner.providers.redaction_values(),
                parent_thread_id: card.id.as_str(),
                inherited: &card.engine.model_selection,
                runtime_mode: &card.engine.runtime_mode,
                is_plan_mode: self.is_thread_in_plan_mode(&card.id),
                caller_kind: caller.kind.clone(),
                search: &search,
            },
            crate::worktree::redact::redact_log_text,
        );
        SurfaceResult::ok(answer)
    }

    /// The [McpHost::worktree_list] effect.
    pub(super) async fn mcp_worktree_list(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeListArgs,
    ) -> SurfaceResult {
        // Only the caller's own thread or its own child (as workspace_root and thread.read):
        // another thread is refused before its card, project or worktree is read or git runs.
        let card = if outside_client_for_caller(caller).is_some() {
            let Some(id) = args.thread_id.as_ref() else {
                return err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass threadId: this MCP client is not running inside a GOAT thread.",
                );
            };
            match self.inner.store.card(id) {
                Some(card) => card,
                None => {
                    return err(ErrorCode::NotFound, "thread_not_found", "Thread not found");
                }
            }
        } else {
            match args.thread_id.as_ref() {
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
            }
        };
        let Some(project_id) = card.project_id.as_ref() else {
            return err(
                ErrorCode::NotFound,
                "project_not_found",
                "Project not found",
            );
        };
        let projects = match self.inner.forge.projects() {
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
        let has_worktree = card.workspace.as_ref().is_some_and(|w| {
            w.mode == goat2_contracts::ThreadEnvMode::Worktree
                || w.worktree_path
                    .as_deref()
                    .is_some_and(|p| !p.trim().is_empty())
        });
        let cwd = if has_worktree {
            match crate::worktree::wiring::resolve_thread_cwd(&card).await {
                Ok(path) => path,
                Err(e @ crate::worktree::wiring::WorktreeCwdError::WorktreeMissing { .. }) => {
                    return err(ErrorCode::Unavailable, "worktree_missing", e.to_string());
                }
                Err(e) => {
                    return err(
                        ErrorCode::Unavailable,
                        "workspace_unavailable",
                        e.to_string(),
                    );
                }
            }
        } else {
            root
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

    /// The [McpHost::worktree_remove] effect.
    pub(super) async fn mcp_worktree_remove(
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
            cleanup: false,
            // P5-W's host receipt is for the UI's keyed command; MCP settles through its own
            // durable router key (a removal stopped mid-way replays as unknown from that row).
            pending: None,
        };
        // Right before the removal: the Pool brain deadline of this call still holds.
        if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
            return refusal;
        }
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
                    e @ RemoveRefusal::RemoteBranchDeletionUnsupported => (
                        ErrorCode::FailedPrecondition,
                        "remote_branch_delete_unsupported",
                        e.message().to_owned(),
                    ),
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
                    RemoveRefusal::BrainFenced(m) => {
                        (ErrorCode::FailedPrecondition, "brain_fenced", m)
                    }
                };
                err(code, reason, message)
            }
        }
    }

    /// The [McpHost::worktree_cleanup] effect.
    pub(super) async fn mcp_worktree_cleanup(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeCleanupArgs,
    ) -> SurfaceResult {
        let _guard = if args.dry_run {
            None
        } else {
            if let Err(error) = self.authorize_worktree_remover(caller) {
                return (*error).into();
            }
            match self.fence(caller).await {
                Ok(guard) => Some(guard),
                Err(error) => return *error,
            }
        };
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        let swept = if args.dry_run {
            crate::worktree::inventory::cleanup_preview(&git, &ctx, repo).await
        } else {
            if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
                return refusal;
            }
            crate::worktree::remove_host::host_cleanup_sweep(self, &ctx, repo).await
        };
        match swept {
            Ok(preview) => {
                // Unconverted for the same reason as worktree_inventory.
                SurfaceResult::ok(json!({
                    "dryRun": args.dry_run,
                    "removed": preview.removed,
                    "kept": preview.kept,
                    "remaining": 0,
                }))
            }
            Err(error) => inventory_error(error),
        }
    }
}
