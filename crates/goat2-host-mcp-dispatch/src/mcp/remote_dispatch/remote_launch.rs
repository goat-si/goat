//! Launching a child thread on a remote Pen 2 peer.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

#[allow(clippy::too_many_arguments)] // reason: one operation's fields, as its callers hold them (moved unchanged)
pub(super) async fn launch_on_remote_peer(
    host: &Host,
    caller: &Caller,
    caller_card: Option<&ThreadCard>,
    caller_runtime_mode: RuntimeMode,
    peer_host: &str,
    work_kind: RemoteWorkKind,
    title: String,
    project_id: Option<ProjectId>,
    cwd: Option<String>,
    scratch: Option<bool>,
    model_selection: Option<ModelSelection>,
    account_selector: Option<goat2_contracts::AccountSelector>,
    pins: Option<&SentLaunch>,
    runtime_mode: Option<RuntimeMode>,
    interaction_mode: goat2_contracts::ProviderInteractionMode,
    workspace_strategy: Option<WorkspaceStrategy>,
    message: Option<String>,
    notify_on_completion: bool,
    report_delivery: ReportDeliveryMode,
    client_request_id: Option<String>,
    bot_work_kind: Option<goat2_contracts::BotWorkKind>,
    mut lane: Option<crate::bot::work_ledger::RemoteLaneHold>,
    requires_session_caps: bool,
    admitted: Option<Result<Vec<crate::assets::agent_files::AdmittedFile>, SurfaceResult>>,
) -> SurfaceResult {
    // Check caller run liveness and IMMEDIATELY drop fence_lock before any network I/O (P0-1).
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }

    let dispatch = host.mesh_state().remote_dispatch();
    let correlation_id = new_id("corr");
    let local_placer = WsHost::this_machine(host)
        .map(|m| m.node_id)
        .unwrap_or_else(|| "local".to_owned());

    // Pre-dial outbound drain check: fail closed before dialing if `peer_host` (or its resolved
    // bound device id) is cordoned/draining/drained in this host's registry or cached peer status.
    if let Err(refused) =
        check_target_placement_admission(host, peer_host, &local_placer, &correlation_id)
    {
        return refused;
    }
    let resolved_device_id = host
        .mesh_state()
        .with_pen_links(|links| links.and_then(|links| links.resolve_host_target(peer_host).ok()))
        .map(|(_, device_id)| device_id);
    if let Some(ref device_id) = resolved_device_id
        && device_id != peer_host
        && let Err(refused) =
            check_target_placement_admission(host, device_id, &local_placer, &correlation_id)
    {
        return refused;
    }

    // Phase 1: Dial & handshake BEFORE inserting provisional dispatched entry so we bind the exact
    // authenticated Pen `peer_node_id` (no hijackable `peer.name` fallback; works for deviceId and
    // case-insensitive aliases; pre-send errors cleanly release keyed clientRequestId) (P0-3, P1-2).
    let mut client = match open_and_handshake_peer_rpc(dispatch, peer_host).await {
        Ok(c) => c,
        Err(err) => return err,
    };
    let requests_plan = matches!(
        interaction_mode,
        goat2_contracts::ProviderInteractionMode::Plan
    );
    let supported = match check_remote_launch_peer_capabilities(
        peer_host,
        requires_session_caps,
        client.supports_session_caps,
        workspace_strategy.as_ref(),
        client.supports_remote_repo_bootstrap,
        requests_plan,
        client.supports_interaction_mode,
    ) {
        Ok(()) => check_workspace_snapshot_capability(
            peer_host,
            workspace_strategy.as_ref(),
            client.supports_workspace_snapshot,
        ),
        refused => refused,
    };
    if let Err(refused) = supported {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return refused;
    }
    if !client.supports_interaction_mode
        && model_selection
            .as_ref()
            .or(caller_card.map(|card| &card.engine.model_selection))
            .is_some_and(|selection| {
                crate::core::is_plan_mode_selection(
                    &start_runtime_mode(runtime_mode.clone(), Some(&caller_runtime_mode)),
                    selection,
                )
            })
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            format!("Peer '{peer_host}' cannot preserve the requested interaction mode."),
            false,
        );
    }
    let peer_chooses = client.supports_multi_account_settings;
    let left_to_peer = account_selector.is_some();
    let account_selector =
        match SentLaunch::pin_account_choice(pins, host, account_selector.filter(|_| peer_chooses))
        {
            Ok(selector) => selector,
            Err(refused) => {
                let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None))
                    .await;
                return refused;
            }
        };
    let could_not_choose = left_to_peer && account_selector.is_none();
    // The stamp is taken under the same fence as the mode check, before any ledger entry.
    let stamp = {
        let _fenced = match fence_caller(host, caller).await {
            Ok(guard) => guard,
            Err(error) => return error,
        };
        // An outside MCP client has no calling thread whose modes could change.
        let current = match caller_card {
            Some(_) => match host.store().card(&caller.thread_id) {
                Some(card) => Some(card),
                None => {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "calling thread not found",
                        false,
                    );
                }
            },
            None => None,
        };
        if current.is_some_and(|current| {
            host.is_thread_in_plan_mode(&caller.thread_id)
                || current.engine.runtime_mode != caller_runtime_mode
        }) {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "The calling thread's modes changed during remote launch; retry the request.",
                false,
            );
        }
        match caller_brain_stamp(host, caller) {
            Ok(stamp) => stamp,
            Err(error) => return error,
        }
    };
    if let Err(error) = client.stamp(stamp).await {
        return error;
    }
    // An agent's files (lane AT): staged on the peer before the launch, on this stream, before any
    // ledger entry, so a refused transfer leaves nothing behind.
    let files = match admitted {
        None => AgentFiles::default(),
        Some(admitted) => {
            let key = client_request_id
                .clone()
                .unwrap_or_else(|| correlation_id.clone());
            match carry_agent_files(
                host,
                &mut client,
                caller,
                caller_runtime_mode.clone(),
                goat2_host_peer::rpc::AgentAttachmentOp::Launch {
                    correlation_id: correlation_id.clone(),
                },
                &key,
                client_request_id.is_some(),
                admitted,
            )
            .await
            {
                Ok(files) => files,
                Err(refusal) => return refusal,
            }
        }
    };
    let peer_node_id = client.peer_node_id.clone();
    let peer_device_id = client.peer_device_id.clone();
    let peer_name = client.peer_name.clone();
    // The machine the peer's verified mesh hello named: the thread_created item carries it so a
    // client finds the child's machine from the item alone, after a reload too.
    let peer_machine = client.peer_machine.clone();

    // Post-handshake outbound drain check against the peer's verified MeshHello device id and Pen
    // node id so aliases / names also fail closed before sending `LaunchThread`.
    for target_id in [&peer_device_id, &peer_node_id] {
        if let Err(refused) =
            check_target_placement_admission(host, target_id, &local_placer, &correlation_id)
        {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return refused;
        }
    }
    // Pre-register provisional dispatched entry pinned to exact `peer_node_id` before sending the
    // RPC frame so fast completion wakes cannot race ahead of the RPC reply.
    // A bot's lane records this frame first (bot::work_ledger::RemoteLaneHold): from here the
    // work may start on the peer, so only its report, a refusal or the silence bound settles the
    // lane. A frame the ledger could not record does not leave.
    if let Some(lane) = lane.as_mut()
        && let Err(err) = lane.sending(&correlation_id)
    {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "work_ledger_unavailable",
            format!("the bot work ledger could not be written; nothing was sent: {err}"),
            true,
        );
    }
    {
        let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.persisted.record_dispatch(DispatchedThread {
            correlation_id: correlation_id.clone(),
            origin_thread_id: caller.thread_id.clone(),
            remote_peer_node_id: peer_node_id.clone(),
            remote_peer_name: peer_name.clone(),
            remote_thread_id: None,
            remote_device_id: Some(peer_device_id.clone()),
            work_kind,
            notify_on_completion,
            report_delivery,
            created_at: now_rfc3339(),
        });
        dispatch.persist_locked(&guard.persisted);
    }
    if notify_on_completion && report_delivery == ReportDeliveryMode::Wake {
        dispatch.await_result(host, &correlation_id, &caller.thread_id, None);
    }

    // Only send `callerThreadTitle` and `launchedBy` when the peer explicitly advertises
    // `remote_dispatch.lineage/1`: older `remote_dispatch/1` peers decode `PeerRpcBody` with
    // `deny_unknown_fields` and would otherwise reject the frame.
    let (caller_thread_title, outbound_launched_by) = if client.supports_lineage
        && let Some(card) = caller_card
    {
        let title = normalized_launcher_title(&card.title);
        let this_machine = crate::api::WsHost::this_machine(host);
        let launched = ProjectText::parse(caller.thread_id.as_str())
            .ok()
            .map(|thread_id| LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id,
                environment_id: this_machine
                    .as_ref()
                    .and_then(|m| ProjectText::parse(&m.node_id).ok()),
                environment_label: this_machine
                    .as_ref()
                    .map(|m| m.name.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                thread_title: title.clone(),
                via: Some(match work_kind {
                    RemoteWorkKind::Launch => LaunchLineageVia::ThreadLaunch,
                    RemoteWorkKind::Task => LaunchLineageVia::DelegateTask,
                }),
                work_kind: None,
                run_id: None,
            });
        (title, launched)
    } else {
        (None, None)
    };
    // S1b: only a peer that advertises remote_dispatch.bot_work_kind/1 reads `botWorkKind` (older
    // peers refuse unknown fields). An older peer's card stays unclassified, which clients never
    // count as coding.
    let outbound_bot_work_kind = bot_work_kind.and_then(Option::<BotWorkKindKnown>::from);
    let outbound_bot_work_kind = if client.supports_bot_work_kind {
        outbound_bot_work_kind
    } else {
        if outbound_bot_work_kind.is_some() {
            tracing::info!(target: "goat2_host_core::mcp::remote_dispatch",
                peer = %peer_name,
                "peer does not advertise remote_dispatch.bot_work_kind/1; its card stays unclassified"
            );
        }
        None
    };
    let target_title = title.clone();
    // Vouch for a person's own unrestricted thread only (requires_remote_session_capabilities
    // refuses bots, workers, side chats, forks, launched threads and any capability below
    // personal); an outside MCP client has no caller card. An older peer gets no field and
    // records no personal origin. The live card is checked again under the capability send
    // fence, held until the frame that carries the vouch is written: a bot capability, memory or
    // ceiling change takes that fence exclusively (`send_fence_pause`), so no restriction lands
    // between this check and that frame (the local launch holds it across creation). It is not
    // held while the peer answers: the peer keeps the vouch it received whatever changes here, and
    // a change must not wait on a slow peer (Spot-Check P1 #15).
    let may_vouch =
        client.supports_personal_origin && !requires_session_caps && caller_card.is_some();
    // Whether the launched thread may use apps without the per-app card there: this run must pass
    // the same check here, and its lineage again right before the frame. It takes no fence: a launch
    // without the personal vouch never waits for one.
    let may_vouch_inside = client.supports_inside_origin
        && caller_card.is_some()
        && crate::cua::desk::is_full_access_app_run(host, &caller.thread_id, &caller.run_id, None)
            .await;
    let capability_fence = if may_vouch {
        Some(host.secrets_state().memory().send_fence_read().await)
    } else {
        None
    };
    let personal_origin = may_vouch
        && host
            .store()
            .card(&caller.thread_id)
            .is_some_and(|live| !requires_remote_session_capabilities(host, Some(&live), None));
    let inside_origin =
        may_vouch_inside && crate::cua::desk::is_full_access_app_thread(host, &caller.thread_id);
    // Tests hold a launch here: its vouch is decided and its frame not yet written.
    let point = client_request_id.as_deref().unwrap_or_default();
    dispatch
        .pause_point(&format!("remote-launch-vouched:{point}"))
        .await;
    let fallback_model_selection = caller_card
        .map(|card| card.engine.model_selection.without_persistence())
        .or_else(|| resolve_outside_client_model_selection(host, None));
    let outbound_workspace_strategy = normalize_outbound_workspace_strategy(workspace_strategy);
    let place = (goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_none()
        && client.supports(goat2_host_peer::peer::MESH_CAP_BOT_EXCHANGE))
    .then(|| {
        goat2_host_bot::bot::board_collab::launch_place(
            host,
            &caller.thread_id,
            &caller.run_id,
            &client.peer_node_id,
            &correlation_id,
        )
    })
    .flatten();
    let body = PeerRpcBody::LaunchThread {
        caller_thread_id: caller.thread_id.clone(),
        caller_runtime_mode,
        correlation_id: correlation_id.clone(),
        work_kind,
        title,
        project_id,
        cwd,
        scratch,
        model_selection,
        fallback_model_selection,
        account_selector,
        runtime_mode,
        interaction_mode: client.supports_interaction_mode.then_some(interaction_mode),
        workspace_strategy: outbound_workspace_strategy,
        message,
        notify_on_completion,
        report_delivery,
        client_request_id,
        caller_thread_title,
        launched_by: outbound_launched_by,
        bot_work_kind: outbound_bot_work_kind,
        personal_origin,
        inside_origin,
        grant: files.grant,
        attachments: files.attachments,
        exchange: place.map(Box::new),
    };
    // Phase 2: Send RPC frame. If transport fails post-send (uncertain outcome), KEEP the
    // provisional dispatched entry so reports from a remotely-started thread are still accepted!
    let sent = send_peer_rpc_releasing(client, body, capability_fence).await;
    let (resp, peer_node_id, peer_name) = match sent {
        Ok(ok) => ok,
        Err(err) => {
            // The provisional ledger remains on uncertain outcomes. The caller saw an error, so it
            // does not wait on this result: its own completion wake is not held for it.
            dispatch.record_card_hold_for_node(host, &peer_node_id);
            dispatch.settle_awaited(host, &correlation_id);
            return err;
        }
    };

    if !resp.ok {
        if let Some(lane) = lane.take() {
            lane.failed();
        }
        // Explicit refusal from Peer B: nothing started, clean up provisional entry.
        let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.persisted.forget_dispatch(&correlation_id);
        dispatch.persist_locked(&guard.persisted);
        drop(guard);
        dispatch.settle_awaited(host, &correlation_id);
        return resp.into_surface();
    }

    dispatch.record_card_hold_for_node(host, &peer_node_id);

    let mut value = resp.value.unwrap_or_else(|| json!({}));
    if could_not_choose && let Some(answer) = value.as_object_mut() {
        answer.insert(
            "accountNote".to_owned(),
            json!("This machine's GOAT is older and cannot choose an account, so it used the one shown."),
        );
    }
    let remote_thread_id = value
        .get("threadId")
        .and_then(Value::as_str)
        .map(ThreadId::new);
    let deduplicated = value
        .get("deduplicated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // Use the correlationId returned by Peer B (which may be the original one on an idempotent
    // replay!) so our dispatched ledger matches Peer B's binding.
    let final_correlation_id = value
        .get("report")
        .and_then(|r| r.get("correlationId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| correlation_id.clone());
    if let Some(lane) = lane.take() {
        lane.started(&final_correlation_id, remote_thread_id.as_ref());
    }

    // Where the launcher's log stands now: a wait of an unwatched dispatch is settled there.
    let settled_seq = host.store().last_seq(&caller.thread_id).unwrap_or(0);
    {
        let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        if final_correlation_id != correlation_id {
            guard.persisted.forget_dispatch(&correlation_id);
            // A cancel queued while the launch was in flight follows the id the peer kept.
            if let Some(cancel) = guard.persisted.pending_cancels.remove(&correlation_id) {
                guard
                    .persisted
                    .pending_cancels
                    .insert(final_correlation_id.clone(), cancel);
            }
            // So does this launch's wait on its result.
            guard
                .persisted
                .rename_wait(&correlation_id, &final_correlation_id);
        }
        guard.persisted.record_dispatch(DispatchedThread {
            correlation_id: final_correlation_id.clone(),
            origin_thread_id: caller.thread_id.clone(),
            remote_peer_node_id: peer_node_id.clone(),
            remote_peer_name: peer_name.clone(),
            remote_thread_id: remote_thread_id.clone(),
            remote_device_id: Some(peer_device_id.clone()),
            work_kind,
            notify_on_completion,
            report_delivery,
            created_at: now_rfc3339(),
        });
        // A retry the peer answered with an unwatched dispatch's correlation brings no wait back:
        // the one it takes over is settled in this same write.
        guard
            .persisted
            .settle_unwatched_wait(&final_correlation_id, settled_seq);
        dispatch.persist_locked(&guard.persisted);
    }
    if let Some(launched) = &remote_thread_id {
        let (launcher, run) = (&caller.thread_id, &caller.run_id);
        goat2_host_bot::bot::board_collab::thread_launched(host, launcher, run, launched);
    }
    // Lane goat2_p7_host_events S1b (review R2 P1): the launcher's bot narrowed its tools while
    // this launch was in flight, so the stop it sent could not name the remote thread yet.
    // A cancel queued while it was in flight runs now that the remote thread is known.
    if remote_thread_id.is_some()
        && let Some(reason) = crate::bot::tools::narrowed_reason(host, &caller.thread_id)
    {
        dispatch.queue_cancel(
            &final_correlation_id,
            &reason,
            Some(goat2_contracts::StoppedBy::ToolsChanged),
        );
    }
    if remote_thread_id.is_some() && dispatch.has_pending_cancel(&final_correlation_id) {
        let h = host.clone();
        tokio::spawn(async move {
            run_pending_cancels(&h, chrono::Utc::now().timestamp_millis(), true).await;
        });
    }
    // A thread a person has open just launched onto this machine: keep its link.
    dispatch.refresh_child_machines(host);
    if work_kind == RemoteWorkKind::Launch
        && !deduplicated
        && let Some(card) = caller_card
        && let Some(target_tid) = remote_thread_id.as_ref()
    {
        let target_run_id = value.get("runId").and_then(Value::as_str).map(RunId::new);
        let target_selection = value
            .get("modelSelection")
            .and_then(|v| serde_json::from_value::<ModelSelection>(v.clone()).ok())
            .unwrap_or_else(|| card.engine.model_selection.without_persistence());
        emit_thread_created_item(
            host,
            caller,
            target_tid,
            &target_title,
            target_run_id,
            &target_selection,
            &final_correlation_id,
            Some((peer_machine, peer_node_id.clone())),
        );
    }
    if let Some(card) = caller_card
        && !deduplicated
        && let Some(target_tid) = remote_thread_id.as_ref()
    {
        let full_peer = host
            .secrets_state()
            .memory()
            .peer_access()
            .is_some_and(|a| a.peer_may(&peer_node_id, PeerCapability::ControlThreads));
        let parts = (
            goat2_host_peer::rpc::remote_partition(full_peer),
            crate::bot::capabilities::board_partition(host, &caller.thread_id),
        );
        let _hub_guard = if card.bot_id.is_some() {
            host.bot_runtime().begin_bot_write(host).await.ok()
        } else {
            None
        };
        if card.bot_id.is_none() || _hub_guard.is_some() {
            let _ = host
                .board()
                .enrol_remote_child_if_board_exists(
                    caller.thread_id.clone(),
                    target_tid.clone(),
                    parts,
                )
                .await;
        }
    }
    if let Some(obj) = value.as_object_mut() {
        obj.insert("host".to_owned(), json!(peer_name));
        obj.insert("peerNodeId".to_owned(), json!(peer_node_id));
        if caller_card.is_some() {
            obj.insert(
                "boardId".to_owned(),
                json!(goat2_contracts::BoardId::for_owner(&caller.thread_id)),
            );
        }
    }
    SurfaceResult::ok(value)
}
