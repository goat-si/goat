//! Routing one authenticated peer RPC request to its handler.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 6); items keep their `remote_dispatch::` paths.

use super::*;

/// One authenticated peer RPC request after its brain fence (if any) was confirmed.
pub async fn handle_peer_rpc_body(
    host: &Host,
    peer: &Peer,
    req_id: String,
    body: PeerRpcBody,
    access: Option<&Arc<PeerAccess>>,
) -> PeerRpcResponse {
    let result = match body {
        PeerRpcBody::UiNewThreadOptions {} => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to read thread options on this machine",
                    false,
                );
            }
            // Only live projects: archived or soft-deleted ones (kept 30 days) never reach the picker.
            let projects: Vec<_> = match host.watch_projects() {
                Ok(rx) => rx
                    .borrow()
                    .iter()
                    .filter(|p| p.archived_at.is_none() && p.deleted_at.is_none())
                    .cloned()
                    .collect(),
                Err(reason) => {
                    return PeerRpcResponse::from_surface(
                        req_id,
                        SurfaceResult::err(ErrorCode::Unavailable, "not_available", reason, true),
                    );
                }
            };
            let mut provider_rx = host.watch_providers();
            let providers = if provider_rx.borrow().is_some() {
                provider_rx.borrow().clone()
            } else {
                match tokio::time::timeout(
                    Duration::from_secs(20),
                    provider_rx.wait_for(Option::is_some),
                )
                .await
                {
                    Ok(Ok(value)) => value.clone(),
                    _ => None,
                }
            };
            match providers {
                Some(providers) => {
                    let roots: Vec<_> = projects
                        .iter()
                        .map(|project| {
                            (
                                project.id.clone(),
                                project.workspace_root.as_str().to_owned(),
                            )
                        })
                        .collect();
                    let checks = futures_util::stream::iter(roots.into_iter().map(
                        |(id, root)| async move {
                            let result = crate::worktree::git::Git::default()
                                .run(
                                    "new_thread_options",
                                    std::path::Path::new(&root),
                                    &["rev-parse", "--is-inside-work-tree"],
                                    crate::worktree::git::GitOptions {
                                        allow_non_zero_exit: true,
                                        timeout: Some(Duration::from_secs(10)),
                                        ..Default::default()
                                    },
                                )
                                .await;
                            result.map(|out| (id, out.success() && out.stdout.trim() == "true"))
                        },
                    ))
                    .buffer_unordered(4)
                    .collect::<Vec<_>>()
                    .await;
                    let mut worktree_project_ids = Vec::new();
                    for check in checks {
                        // A folder git cannot check (removed, unmounted) offers no worktree; the
                        // other projects stay pickable.
                        if let Ok((id, true)) = check {
                            worktree_project_ids.push(id);
                        }
                    }
                    SurfaceResult::ok(
                        json!({ "projects": projects, "providers": providers.into_iter().filter(|p| p.enabled).map(|mut p| {
                            // The picker needs models only: no sign-in flow, install, usage or config names travel.
                            p.auth_flow = None;
                            p.install = None;
                            p.usage = None;
                            p.config = Vec::new();
                            p.environment = Vec::new();
                            p
                        }).collect::<Vec<_>>(), "worktreeProjectIds": worktree_project_ids }),
                    )
                }
                None => SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    goat2_host_ports::mcp::remote_dispatch::format_providers_loading_message(
                        "providers are still loading",
                        &host.inner.providers.pending_instances(),
                    ),
                    true,
                ),
            }
        }
        PeerRpcBody::UiListRefs { request } => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to list refs on this machine",
                    false,
                );
            }
            let cwd = request
                .cwd
                .trim_matches(goat2_contracts::is_ecmascript_whitespace);
            let query = match request.query {
                None => Ok(None),
                Some(raw) => {
                    let trimmed = raw.trim_matches(goat2_contracts::is_ecmascript_whitespace);
                    if trimmed.is_empty() || trimmed.encode_utf16().count() > 256 {
                        Err(())
                    } else {
                        Ok(Some(trimmed.to_owned()))
                    }
                }
            };
            if cwd.is_empty()
                || request
                    .limit
                    .is_some_and(|l| !(1..=goat2_contracts::VCS_LIST_REFS_MAX_LIMIT).contains(&l))
            {
                SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "invalid list_refs request",
                    false,
                )
            } else if let Ok(query) = query {
                match validate_peer_list_refs_cwd(host, cwd).await {
                    Ok(canonical_cwd) => {
                        let req = crate::vcs_refs::ListRefsRequest {
                            cwd: canonical_cwd,
                            query,
                            cursor: request.cursor,
                            include_matching_remote_refs: request.include_matching_remote_refs,
                            ref_kind: request.ref_kind,
                            limit: request.limit,
                        };
                        match tokio::task::spawn_blocking(move || crate::vcs_refs::list_refs(&req))
                            .await
                        {
                            Ok(Ok(list)) => {
                                SurfaceResult::ok(serde_json::to_value(list).unwrap_or_default())
                            }
                            Ok(Err(error)) => {
                                let err = crate::vcs_refs::error_reply(&error);
                                SurfaceResult::err(err.code, err.reason, err.message, err.retryable)
                            }
                            Err(error) => SurfaceResult::err(
                                ErrorCode::Internal,
                                "internal",
                                format!("list_refs stopped: {error}"),
                                false,
                            ),
                        }
                    }
                    Err(refused) => refused,
                }
            } else {
                SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "invalid list_refs request",
                    false,
                )
            }
        }
        PeerRpcBody::UiStartThread { request } => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to start threads on this machine",
                    false,
                );
            }
            handle_ui_start(host, peer, request).await
        }
        PeerRpcBody::UiAssetRead { token, offset, len } => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to read threads on this machine",
                    false,
                );
            }
            return ui_asset_read(host, req_id, token, offset, len).await;
        }
        PeerRpcBody::UiArtifactRead {
            artifact_id,
            version,
            offset,
            len,
        } => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to read artifacts on this machine",
                    false,
                );
            }
            return ui_artifact_read(host, req_id, artifact_id, version, offset, len).await;
        }
        PeerRpcBody::OpencodexChildSync { link_id } => {
            // Fleet maintenance from this machine's OpenCodex Home: full peers only (checked again here for
            // callers without the stream gate).
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteUpdate)) {
                return PeerRpcResponse::from_surface(
                    req_id,
                    SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "not_allowed",
                        "Only a full peer may ask this machine to sync OpenCodex",
                        false,
                    ),
                );
            }
            let outcome = crate::opencodex_child_sync::serve(host, &link_id).await;
            match serde_json::to_value(&outcome) {
                Ok(value) => SurfaceResult::ok(value),
                Err(err) => {
                    SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false)
                }
            }
        }
        PeerRpcBody::FleetUpdateReport { include_runtimes } => {
            // Another machine's Update dialog reads this machine's updates (#4264): full peers only (checked again
            // here for callers without the stream gate).
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteUpdate)) {
                return PeerRpcResponse::from_surface(
                    req_id,
                    SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "not_allowed",
                        "Only a full peer may read this machine's updates",
                        false,
                    ),
                );
            }
            let report = host.fleet_updater().member_report(include_runtimes).await;
            match serde_json::to_value(&report) {
                Ok(value) => SurfaceResult::ok(value),
                Err(err) => {
                    SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false)
                }
            }
        }
        PeerRpcBody::MachineDrain { action, if_fence } => {
            // Another machine sets this machine's own drain state (#4438): full peers only, the same trust as
            // changing this machine's settings (checked again here for callers without the stream gate).
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ManageSettings)) {
                return PeerRpcResponse::from_surface(
                    req_id,
                    SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "not_allowed",
                        "Only a full peer may change this machine's drain state",
                        false,
                    ),
                );
            }
            crate::control::machine::apply_peer_drain_action(host, action, if_fence.as_deref())
        }
        PeerRpcBody::MachineDecommission {
            step,
            confirm_device_id,
            request,
        } => {
            // The hub retiring this machine plans or runs its teardown (#4437): full peers only (checked again here
            // for callers without the stream gate).
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ManageSettings)) {
                return PeerRpcResponse::from_surface(
                    req_id,
                    SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "not_allowed",
                        "Only a full peer may decommission this machine or change its fleet",
                        false,
                    ),
                );
            }
            crate::control::decommission::handle_peer_decommission(
                host,
                step,
                &confirm_device_id,
                request,
            )
            .await
        }
        PeerRpcBody::MachineForget { device_id } => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ManageSettings)) {
                return PeerRpcResponse::from_surface(
                    req_id,
                    SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "not_allowed",
                        "Only a full peer may decommission this machine or change its fleet",
                        false,
                    ),
                );
            }
            crate::control::decommission::handle_peer_forget(host, &device_id)
        }
        PeerRpcBody::FleetUpdateApply {
            server_ids,
            runtime_ids,
            force,
        } => {
            // Another machine's Update dialog applies this machine's own updates: full peers only (checked again
            // here for callers without the stream gate). The answer is returned before a server update here
            // restarts this host (FleetBackend::start_staged_server_update).
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteUpdate)) {
                return PeerRpcResponse::from_surface(
                    req_id,
                    SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "not_allowed",
                        "Only a full peer may update this machine",
                        false,
                    ),
                );
            }
            let result = host
                .fleet_updater()
                .member_apply(server_ids, runtime_ids, force)
                .await;
            match serde_json::to_value(&result) {
                Ok(value) => SurfaceResult::ok(value),
                Err(err) => {
                    SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false)
                }
            }
        }
        PeerRpcBody::UiAttachmentOffer {
            thread_id,
            source_id,
            attachment,
            sha256,
        } => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to control threads on this machine",
                    false,
                );
            }
            crate::mcp::remote_attachments::offer(
                host, peer, thread_id, source_id, attachment, sha256,
            )
            .await
        }
        PeerRpcBody::UiAttachmentChunk {
            thread_id,
            attachment_id,
            offset,
            data,
            last,
        } => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to control threads on this machine",
                    false,
                );
            }
            crate::mcp::remote_attachments::chunk(
                host,
                peer,
                thread_id,
                attachment_id,
                offset,
                data,
                last,
            )
            .await
        }
        // Requests that run a command here take their own boxed frame ([route_peer_rpc_body]).
        routed @ (PeerRpcBody::UiThreadControl { .. }
        | PeerRpcBody::UiAssetOpen { .. }
        | PeerRpcBody::UiThreadPanel { .. }
        | PeerRpcBody::UiSettings { .. }
        | PeerRpcBody::UiProjects { .. }
        | PeerRpcBody::UiProviderFlow { .. }
        | PeerRpcBody::PhoneCall { .. }) => {
            return route_peer_rpc_body(host, peer, req_id, routed, access).await;
        }
        PeerRpcBody::UiPatchProviderInstance {
            client_request_id,
            instance_id,
            enabled,
            code_mode,
        } => {
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ManageSettings)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Peer is not permitted to manage settings on this machine",
                    false,
                );
            }
            let reply = Box::pin(
                crate::ws::remote_settings::execute_peer_patch_provider_instance(
                    host,
                    client_request_id,
                    instance_id,
                    enabled,
                    code_mode,
                ),
            )
            .await;
            return match serde_json::to_value(reply) {
                Ok(value) => PeerRpcResponse::ok(req_id, value),
                Err(_) => PeerRpcResponse::err(
                    req_id,
                    ErrorCode::UnknownOutcome,
                    "unknown_outcome",
                    "The provider patch result could not be encoded",
                    true,
                ),
            };
        }
        PeerRpcBody::LaunchThread {
            caller_thread_id,
            caller_runtime_mode,
            correlation_id,
            work_kind,
            title,
            project_id,
            cwd,
            scratch,
            model_selection,
            fallback_model_selection,
            runtime_mode,
            interaction_mode,
            workspace_strategy,
            message,
            notify_on_completion,
            report_delivery,
            client_request_id,
            caller_thread_title,
            launched_by,
            bot_work_kind,
            personal_origin,
            grant,
            attachments,
        } => {
            // Only an owner-trusted full peer (it may start and drive threads here) can vouch
            // that the launch came from its person's own unrestricted thread; a narrower role
            // (Worker) still launches, without the vouch, so the person's @mentions never reach it.
            let personal_origin = personal_origin
                && access
                    .is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads));
            // Boxed: the launch future is the largest branch, and keeping it out of this future
            // keeps every peer RPC (panels, git status) within a test thread's stack in debug.
            Box::pin(handle_remote_launch(
                host,
                peer,
                caller_thread_id,
                caller_runtime_mode,
                correlation_id,
                work_kind,
                title,
                project_id,
                cwd,
                scratch,
                model_selection,
                fallback_model_selection,
                runtime_mode,
                interaction_mode,
                workspace_strategy,
                message,
                notify_on_completion,
                report_delivery,
                client_request_id,
                caller_thread_title,
                launched_by,
                bot_work_kind,
                personal_origin,
                AgentFiles { grant, attachments },
            ))
            .await
        }
        PeerRpcBody::SendThread {
            caller_thread_id,
            caller_runtime_mode,
            thread_id,
            text,
            mode,
            client_request_id,
            reply_to: _,
            grant,
            attachments,
        } => {
            handle_remote_send(
                host,
                peer,
                caller_thread_id,
                caller_runtime_mode,
                thread_id,
                text,
                mode,
                client_request_id,
                access.map(Arc::as_ref),
                AgentFiles { grant, attachments },
            )
            .await
        }
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id,
            caller_runtime_mode,
            operation: op,
            key,
            manifest,
        } => {
            handle_agent_attachment_prepare(
                host,
                peer,
                caller_thread_id,
                caller_runtime_mode,
                op,
                key,
                manifest,
                access.map(Arc::as_ref),
            )
            .await
        }
        PeerRpcBody::AgentAttachmentOffer {
            grant,
            index,
            source_id,
            attachment,
            sha256,
        } => {
            crate::mcp::remote_attachments::agent_offer(
                host, peer, grant, index, source_id, attachment, sha256,
            )
            .await
        }
        PeerRpcBody::AgentAttachmentChunk {
            grant,
            attachment_id,
            offset,
            data,
            last,
        } => {
            crate::mcp::remote_attachments::agent_chunk(
                host,
                peer,
                grant,
                attachment_id,
                offset,
                data,
                last,
            )
            .await
        }
        PeerRpcBody::ArtifactOpen {
            caller_thread_id,
            thread_id,
            path,
        } => {
            artifact_transfer::owner_open(
                host,
                peer,
                caller_thread_id,
                thread_id,
                path,
                access.map(Arc::as_ref),
            )
            .await
        }
        PeerRpcBody::ArtifactRead {
            session,
            offset,
            len,
        } => artifact_transfer::owner_read(host, peer, session, offset, len).await,
        PeerRpcBody::ArtifactPutBegin {
            caller_thread_id,
            caller_runtime_mode,
            thread_id,
            name,
            size_bytes,
            sha256,
            key,
        } => {
            artifact_transfer::owner_put_begin(
                host,
                peer,
                caller_thread_id,
                caller_runtime_mode,
                thread_id,
                name,
                size_bytes,
                sha256,
                key,
                access.map(Arc::as_ref),
            )
            .await
        }
        PeerRpcBody::ArtifactPutChunk {
            session,
            offset,
            data,
            last,
        } => artifact_transfer::owner_put_chunk(host, peer, session, offset, data, last).await,
        PeerRpcBody::ReadThread {
            caller_thread_id,
            thread_id,
            before,
            limit,
        } => {
            handle_remote_read(
                host,
                peer,
                caller_thread_id,
                thread_id,
                before,
                limit,
                access.map(Arc::as_ref),
            )
            .await
        }
        PeerRpcBody::ReadThreadOptions {
            caller_thread_id,
            args,
        } => {
            handle_remote_read_options(host, peer, caller_thread_id, args, access.map(Arc::as_ref))
                .await
        }
        PeerRpcBody::ListThreads {
            caller_thread_id,
            args,
        } => handle_remote_list(host, peer, caller_thread_id, args, access.map(Arc::as_ref)).await,
        PeerRpcBody::WaitThread {
            caller_thread_id,
            args,
        } => handle_remote_wait(host, peer, caller_thread_id, args, access.map(Arc::as_ref)).await,
        PeerRpcBody::StatusThread {
            caller_thread_id,
            thread_id,
        } => handle_remote_status(
            host,
            peer,
            caller_thread_id,
            thread_id,
            access.map(Arc::as_ref),
        ),
        PeerRpcBody::StopThread {
            caller_thread_id,
            thread_id,
            caller_runtime_mode,
        } => {
            handle_remote_stop(
                host,
                peer,
                caller_thread_id,
                thread_id,
                caller_runtime_mode,
                access.map(Arc::as_ref),
                None,
            )
            .await
        }
        PeerRpcBody::ForceStopThread {
            caller_thread_id,
            thread_id,
            run_id,
            reason,
            caller_runtime_mode,
        } => {
            handle_remote_stop(
                host,
                peer,
                caller_thread_id,
                thread_id,
                caller_runtime_mode,
                access.map(Arc::as_ref),
                Some((run_id, reason)),
            )
            .await
        }
        PeerRpcBody::PackHandoff {
            caller_thread_id,
            action,
            handoff_id,
            payload,
        } => {
            if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
                e
            } else if !access
                .is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads))
            {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "not_authorized",
                    "Peer caller is not authorized for cross-machine pack handoff",
                    false,
                )
            } else {
                let mut roots = vec![host.inner.opts.data_dir.join("worktrees")];
                if let Ok(projects) = host.inner.forge.projects() {
                    for p in projects.list(false) {
                        roots.push(std::path::PathBuf::from(p.workspace_root.as_str()));
                        for m in p.member_roots {
                            roots.push(std::path::PathBuf::from(m.path));
                        }
                    }
                }
                match goat2_host_worktree::handle_pack_handoff_rpc(
                    &host.inner.opts.data_dir,
                    &roots,
                    &action,
                    &handoff_id,
                    payload,
                )
                .await
                {
                    Ok(val) => SurfaceResult::ok(val),
                    Err((code, msg)) => {
                        SurfaceResult::err(ErrorCode::InvalidRequest, code, msg, false)
                    }
                }
            }
        }
        PeerRpcBody::QueueRead {
            caller_thread_id,
            path,
            args,
        } => {
            let access = access.map(Arc::as_ref);
            handle_remote_queue(host, peer, caller_thread_id, None, path, args, access).await
        }
        PeerRpcBody::QueueWrite {
            caller_thread_id,
            caller_runtime_mode,
            path,
            args,
        } => {
            let access = access.map(Arc::as_ref);
            let mode = Some(caller_runtime_mode);
            handle_remote_queue(host, peer, caller_thread_id, mode, path, args, access).await
        }
        PeerRpcBody::ProjectRead {
            caller_thread_id,
            path,
            args,
        } => {
            let access = access.map(Arc::as_ref);
            handle_remote_projects(host, peer, caller_thread_id, path, args, access).await
        }
        PeerRpcBody::SurfaceRead {
            caller_thread_id,
            path,
            args,
        } => {
            let access = access.map(Arc::as_ref);
            handle_remote_surface(host, peer, caller_thread_id, None, path, args, access).await
        }
        PeerRpcBody::SurfaceWrite {
            caller_thread_id,
            caller_runtime_mode,
            path,
            args,
        } => {
            let (access, mode) = (access.map(Arc::as_ref), Some(caller_runtime_mode));
            handle_remote_surface(host, peer, caller_thread_id, mode, path, args, access).await
        }
        PeerRpcBody::HostDiagnostics {
            caller_thread_id,
            include_logs,
            log_limit,
            min_log_level,
            log_category,
        } => {
            handle_remote_diagnostics(
                host,
                peer,
                caller_thread_id,
                include_logs,
                log_limit,
                min_log_level,
                log_category,
            )
            .await
        }
        PeerRpcBody::CancelThread {
            caller_thread_id,
            thread_id,
            correlation_id,
            reason,
            stopped_by,
        } => {
            handle_remote_cancel(
                host,
                peer,
                caller_thread_id,
                thread_id,
                correlation_id,
                reason,
                stopped_by,
            )
            .await
        }
        PeerRpcBody::InterruptThread {
            caller_thread_id,
            thread_id,
            run_id,
            reason,
            ceiling,
            caller_runtime_mode,
        } => {
            handle_remote_interrupt(
                host,
                peer,
                caller_thread_id,
                thread_id,
                run_id,
                reason,
                ceiling,
                caller_runtime_mode,
                access.map(Arc::as_ref),
            )
            .await
        }
        PeerRpcBody::OrganizeThread {
            caller_thread_id,
            caller_runtime_mode,
            input,
        } => {
            handle_remote_organize(
                host,
                peer,
                caller_thread_id,
                caller_runtime_mode,
                input,
                access.map(Arc::as_ref),
            )
            .await
        }
        PeerRpcBody::ResendThread {
            caller_thread_id,
            caller_runtime_mode,
            thread_id,
            choice,
            client_request_id,
        } => {
            handle_remote_resend(
                host,
                peer,
                caller_thread_id,
                caller_runtime_mode,
                thread_id,
                choice,
                client_request_id,
                access.map(Arc::as_ref),
            )
            .await
        }
        PeerRpcBody::DecisionList {
            caller_thread_id,
            caller_runtime_mode,
            status,
            cursor,
            limit,
        } => {
            handle_remote_decision_list(
                host,
                peer,
                caller_thread_id,
                caller_runtime_mode,
                status,
                cursor,
                limit,
            )
            .await
        }
        PeerRpcBody::DecisionRead {
            caller_thread_id,
            caller_runtime_mode,
            id,
        } => handle_remote_decision_read(host, peer, caller_thread_id, caller_runtime_mode, id),
        PeerRpcBody::DecisionAnswer {
            caller_thread_id,
            caller_runtime_mode,
            caller_thread_title,
            input,
        } => {
            handle_remote_decision_answer(
                host,
                peer,
                caller_thread_id,
                caller_runtime_mode,
                caller_thread_title,
                input,
            )
            .await
        }
        PeerRpcBody::DeliverOriginReport {
            correlation_id,
            remote_thread_id,
            run_id,
            sequence,
            status,
            summary,
            source,
            idempotency_key,
            grant,
            attachments,
        } => {
            handle_deliver_origin_report(
                host,
                peer,
                correlation_id,
                remote_thread_id,
                run_id,
                sequence,
                status,
                summary,
                source,
                idempotency_key,
                AgentFiles { grant, attachments },
            )
            .await
        }
        PeerRpcBody::RemoteApp { .. } => goat2_host_peer::rpc::remote_app_off_socket(),
        b @ (PeerRpcBody::BoardCall { .. } | PeerRpcBody::BoardPushWake { .. }) => {
            board_rpc::receive(host, peer, access, b).await
        }
        PeerRpcBody::FleetHub { v, scope, request } => {
            return Box::pin(fleet_hub::receive(
                host, peer, access, req_id, v, scope, request,
            ))
            .await;
        }
        PeerRpcBody::PoolReplicaPush { replica } => {
            // Another desktop of the Pool replaces this machine's replica of the main bot: full
            // peers only (checked again here for callers without the stream gate); the Pool fence
            // is checked by the receiver.
            if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) {
                return PeerRpcResponse::err(
                    req_id,
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "Only a full peer may send this machine the Pool main bot's replica",
                    false,
                );
            }
            match crate::bot::pool_sync::receive(host, &peer.node_id, *replica).await {
                Ok(ack) => match serde_json::to_value(&ack) {
                    Ok(value) => SurfaceResult::ok(value),
                    Err(err) => {
                        SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false)
                    }
                },
                Err(refusal) => {
                    let (code, reason, retryable) = refusal.wire();
                    SurfaceResult::err(code, reason, refusal.to_string(), retryable)
                }
            }
        }
    };
    PeerRpcResponse::from_surface(req_id, result)
}
