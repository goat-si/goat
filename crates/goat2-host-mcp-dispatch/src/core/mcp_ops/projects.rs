//! Projects, handoff reads and the caller lookup: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl McpSurface {
    /// The [McpHost::project_list] effect.
    pub(super) async fn mcp_project_list(
        &self,
        caller: &Caller,
        args: ProjectListArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.input.host.as_ref().map(|h| h.as_str()),
        ) {
            Ok(Some(peer)) => {
                let args = serde_json::to_value(&args).unwrap_or_default();
                let args = goat2_host_ports::remote_symmetry::without_host(args);
                let path = "project.list";
                return crate::mcp::remote_dispatch::project_remote(
                    self, caller, &peer, path, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(refused) => return refused,
        }
        let projects = match self.forge_state().projects() {
            Ok(projects) => projects.list(false),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let detail = args.detail.unwrap_or_default();
        let total = projects.len();
        let start = usize::try_from(args.input.cursor.unwrap_or(0)).unwrap_or(usize::MAX);
        let limit = args.input.limit.unwrap_or(20) as usize;
        let candidates: Vec<_> = projects.iter().skip(start).take(limit).collect();
        let candidate_count = candidates.len();

        let build_payload = |packed: &[serde_json::Value]| {
            let returned = packed.len();
            let end = start.saturating_add(returned);
            let has_more = end < total;
            let next_cursor = has_more.then_some(end as u64);
            let truncated_by_budget = returned < candidate_count;
            json!({
                "projects": packed,
                "nextCursor": next_cursor,
                "detail": detail.as_str(),
                "returned": returned,
                "total": total,
                "hasMore": has_more,
                "truncatedByBudget": truncated_by_budget,
            })
        };

        let mut packed: Vec<serde_json::Value> = Vec::with_capacity(candidate_count);
        // Reserve envelope bytes plus small integer/boolean headroom for fast incremental packing.
        let mut used_bytes = build_payload(&[]).to_string().len() + 32;
        for project in candidates {
            let item = match detail {
                ListDetail::Summary => project_summary_json(project),
                ListDetail::Full => serde_json::to_value(project).expect("project serialization"),
            };
            let item_bytes = item.to_string().len();
            let added = item_bytes + usize::from(!packed.is_empty());
            if !packed.is_empty() && used_bytes + added > MCP_LIST_PAGE_MAX_BYTES {
                break;
            }
            used_bytes += added;
            packed.push(item);
        }
        let mut payload = build_payload(&packed);
        while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
            packed.pop();
            payload = build_payload(&packed);
        }
        SurfaceResult::ok(payload)
    }

    /// The [McpHost::project_create] effect.
    pub(super) async fn mcp_project_create(
        &self,
        caller: &Caller,
        args: crate::api::ProjectCreateArgs,
    ) -> SurfaceResult {
        use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
        use sha2::{Digest, Sha256};
        if let Err(error) =
            crate::bot::capabilities::authorize_local_owner(self, caller, "Creating a project")
        {
            return (*error).into();
        }
        let projects = match self.forge_state().projects() {
            Ok(projects) => projects.clone(),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let digest = Sha256::digest(
            serde_json::to_vec(&(
                caller.thread_id.as_str(),
                "project.create",
                &args.client_request_id,
            ))
            .expect("serializable key"),
        );
        let key = format!(
            "mcp-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut frame = serde_json::to_value(&args.input).expect("serializable input");
        let fields = frame.as_object_mut().expect("project input object");
        fields.insert("type".into(), json!("create_project"));
        fields.insert("clientRequestId".into(), json!(key));
        let decoded = match ProjectFrame::decode(&frame).expect("create frame") {
            Ok(decoded) => decoded,
            Err(error) => {
                return SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into();
            }
        };
        let threads = HostThreads::new(self.0.clone());
        let fenced = crate::mcp::fenced_paths::fenced(caller);
        let run = move || decoded.run_for(&projects, &threads, fenced.as_ref());
        match tokio::task::spawn_blocking(run).await {
            Ok(Ok(FrameAnswer::Created(result))) => SurfaceResult::ok(result),
            Ok(Err(error)) => SurfaceError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            }
            .into(),
            Ok(Ok(_)) => internal("unexpected project frame answer"),
            Err(error) => internal(error),
        }
    }

    /// The [McpHost::project_update] effect.
    pub(super) async fn mcp_project_update(
        &self,
        caller: &Caller,
        args: crate::api::ProjectUpdateArgs,
    ) -> SurfaceResult {
        use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
        use sha2::{Digest, Sha256};
        if args.input.repository_actions_enabled.is_some() {
            return err(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change repository actions",
            );
        }
        // P15-PR5: project secrets choose which vault items a script's environment gets; an agent that
        // could set them could bind any item into a script it also writes.
        if args.input.secrets.is_some()
            || (args.input.member_roots.iter().flatten()).any(|member| member.secrets.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change project secrets",
            );
        }
        if let Err(error) =
            crate::bot::capabilities::authorize_local_owner(self, caller, "Updating a project")
        {
            return (*error).into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(error) =
            crate::bot::capabilities::authorize_local_owner(self, caller, "Updating a project")
        {
            return (*error).into();
        }
        let projects = match self.forge_state().projects() {
            Ok(projects) => projects.clone(),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        // P15-PR5: once a project has secrets, its scripts (a member's included) get them when they
        // run; an agent that rewrote one could hand them on. A person changes them then.
        let has_secrets = |project: &goat2_contracts::Project| {
            project.secrets.as_ref().is_some_and(|s| !s.env.is_empty())
                || (project.member_roots.iter())
                    .any(|m| m.secrets.as_ref().is_some_and(|s| !s.env.is_empty()))
        };
        if (args.input.scripts.is_some() || args.input.member_roots.is_some())
            && projects
                .get(&args.input.project_id, false)
                .is_some_and(|project| has_secrets(&project))
        {
            return err(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change the scripts or folders of a project that has secrets",
            );
        }
        let digest = Sha256::digest(
            serde_json::to_vec(&(
                caller.thread_id.as_str(),
                "project.update",
                &args.client_request_id,
            ))
            .expect("serializable key"),
        );
        let key = format!(
            "mcp-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut frame = serde_json::to_value(&args.input).expect("serializable input");
        let fields = frame.as_object_mut().expect("project input object");
        fields.insert("type".into(), json!("update_project"));
        fields.insert("clientRequestId".into(), json!(key));
        let decoded = match ProjectFrame::decode(&frame).expect("update frame") {
            Ok(decoded) => decoded,
            Err(error) => {
                return SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into();
            }
        };
        let threads = HostThreads::new(self.0.clone());
        // The guard above is the run's. This is the Vault fence.
        let behind_fence = crate::mcp::fenced_paths::fenced(caller);
        match tokio::task::spawn_blocking(move || {
            let _fenced = _fenced;
            decoded.run_for(&projects, &threads, behind_fence.as_ref())
        })
        .await
        {
            Ok(Ok(FrameAnswer::Project(result))) => SurfaceResult::ok(result),
            Ok(Err(error)) => SurfaceError {
                code: error.code,
                reason: if error.reason == "project_not_found" {
                    "not_found".into()
                } else {
                    error.reason
                },
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            }
            .into(),
            Ok(Ok(_)) => internal("unexpected project frame answer"),
            Err(error) => internal(error),
        }
    }

    /// The [McpHost::handoff_read] effect.
    pub(super) async fn mcp_handoff_read(
        &self,
        thread: &ThreadId,
        handoff_id: &str,
    ) -> Result<HandoffObservation, SurfaceError> {
        let store = self.store().clone();
        let thread = thread.clone();
        let request_id = RequestId::new(handoff_id.to_owned());
        tokio::task::spawn_blocking(move || -> Result<_, Box<SurfaceError>> {
            if store.fold(&thread).is_some_and(|fold| {
                fold.open_requests
                    .iter()
                    .any(|request| request.request_id == request_id)
            }) {
                return Ok(HandoffObservation::Pending);
            }
            // No request-id history index exists. Search backwards only after the fold says it is
            // closed or missing; never ask the actor, which may be busy or have no active run.
            let mut before = store.last_seq(&thread).unwrap_or(0).saturating_add(1);
            let mut outcome = None;
            while before > 1 {
                let page = store.read_page_cursor(&thread, before, 256).map_err(|_| {
                    Box::new(SurfaceError::new(
                        ErrorCode::Unavailable,
                        "log_unreadable",
                        "Cannot read the handoff",
                        true,
                    ))
                })?;
                let (lines, has_more, first_seq) = page;
                let first = first_seq.filter(|first| *first < before);
                for line in lines.into_iter().rev() {
                    match line.event {
                        LogEvent::RequestResolved(resolved)
                            if resolved.request_id == request_id && outcome.is_none() =>
                        {
                            outcome = Some(resolved.outcome)
                        }
                        LogEvent::RequestOpened(opened) if opened.request_id == request_id => {
                            return Ok(match outcome {
                                None => HandoffObservation::Pending,
                                Some(
                                    goat2_contracts::RequestOutcome::Decline
                                    | goat2_contracts::RequestOutcome::Cancel
                                    | goat2_contracts::RequestOutcome::Expired
                                    | goat2_contracts::RequestOutcome::Withdrawn,
                                ) => HandoffObservation::Cancelled,
                                Some(_) => HandoffObservation::Unknown,
                            });
                        }
                        _ => {}
                    }
                }
                match first {
                    Some(first) if has_more => before = first,
                    _ => break,
                }
            }
            Err(Box::new(SurfaceError::new(
                ErrorCode::NotFound,
                "not_found",
                "This thread has no handoff with that id",
                false,
            )))
        })
        .await
        .map_err(|_| {
            SurfaceError::new(
                ErrorCode::Unavailable,
                "log_unreadable",
                "Cannot read the handoff",
                true,
            )
        })?
        .map_err(|error| *error)
    }

    /// The [McpHost::caller] effect.
    pub(super) async fn mcp_caller(&self, grant: &McpGrant) -> Result<Caller, SurfaceError> {
        if self.is_shutting_down() {
            return Err(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            ));
        }
        if let Some(remote) = crate::auth::active_remote_mcp() {
            let expected_id = format!("remote:{}", remote.grant_id);
            if !self.mcp_state().remote_mcp().config().enabled
                || grant
                    .client
                    .as_ref()
                    .is_none_or(|c| c.token_id != expected_id)
            {
                return Err(SurfaceError::new(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "Remote MCP Connect has been disabled or revoked.",
                    false,
                ));
            }
            return Ok(Caller {
                thread_id: ThreadId::from(format!("client:{expected_id}")),
                run_id: goat2_contracts::RunId::from("client:none"),
                process_generation: 0,
                kind: ThreadKind::User,
            });
        }
        if let Some(client) = &grant.client {
            if !self
                .secrets_state()
                .client_tokens()
                .is_active(&client.token_id)
            {
                return Err(SurfaceError::new(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "This GOAT MCP client token has been revoked or expired.",
                    false,
                ));
            }
            // It is a caller only as the thread whose turn it names.
            if client.is_aside_connection() {
                return Err(SurfaceError::new(
                    ErrorCode::Unauthenticated,
                    "thread_credential_required",
                    "Aside's connection to GOAT acts only for a running GOAT turn.",
                    false,
                ));
            }
            return Ok(Caller {
                thread_id: ThreadId::from(format!("client:{}", client.token_id)),
                run_id: goat2_contracts::RunId::from("client:none"),
                process_generation: 0,
                kind: ThreadKind::User,
            });
        }
        if grant.host_generation != self.options().host_generation {
            return Err(SurfaceError::new(
                ErrorCode::Unauthenticated,
                "stale_host_generation",
                "token from an older host start",
                false,
            ));
        }
        let stale = || {
            SurfaceError::new(
                ErrorCode::Unauthenticated,
                "stale_process_generation",
                "token from an older engine process of this thread",
                false,
            )
        };
        let mut rt = self.runtime_of(&grant.thread_id).unwrap_or_default();
        if rt.process_generation != grant.process_generation || !rt.session_alive {
            return Err(stale());
        }
        // A start in flight on an engine that reports TurnStarted: the call may have raced
        // ahead of the event, so it waits (bounded) for the turn to be bound or refused.
        if rt.active_run.is_none() && rt.start_gate.is_some() {
            self.await_start_gate(&grant.thread_id, grant.process_generation)
                .await;
            rt = self.runtime_of(&grant.thread_id).unwrap_or_default();
            if rt.process_generation != grant.process_generation || !rt.session_alive {
                return Err(stale());
            }
        }
        let Some(run_id) = rt.active_run else {
            return Err(SurfaceError::new(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "no run is active in this thread, so nothing was written",
                false,
            ));
        };
        if let Some(turn) = &grant.aside_turn
            && let Some(refusal) = self.aside_turn_refusal(grant, turn, &run_id)
        {
            return Err(refusal);
        }
        Ok(Caller {
            thread_id: grant.thread_id.clone(),
            run_id,
            process_generation: grant.process_generation,
            kind: rt.kind.unwrap_or(ThreadKind::User),
        })
    }
}
