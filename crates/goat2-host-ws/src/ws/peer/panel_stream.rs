//! The `/mesh/panel_stream` connection loop: thread panels (artifacts, terminals, workspace,
//! pull request, VCS branch), live previews and their control, settings and git actions.

use super::*;
use crate::ws::board;

pub(super) async fn panel_stream_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
) {
    let mut members = app.access.subscribe_members();
    let (mut sink, mut stream) = socket.split();
    if !panel_stream_allowed(&app, &peer, &device_id) {
        let _ = sink.close().await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        let _ = sink.close().await;
        return;
    };
    let this_machine = machine.clone();
    let git_action_busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let panel_stream_open = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let _panel_stream_open_guard = StreamOpenGuard(Arc::clone(&panel_stream_open));
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<crate::ws::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    send(
        &tx,
        HostFrame::MeshHello {
            hello: hello_for_host(app.host.as_ref()),
            machine,
        },
    );
    let mut subs: HashMap<String, (crate::ws::Sub, PeerCapability)> = HashMap::new();
    let providers_subs: crate::ws::ProvidersFlush = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let refresh_permits = Arc::new(tokio::sync::Semaphore::new(MAX_PEER_RPC_IN_FLIGHT));
    let (terminal_tx, mut terminal_rx) =
        crate::terminal::ws::outbox::outbox(crate::terminal::ws::outbox::Limits::default());
    let mut terminal_conn = crate::terminal::ws::Conn::new(terminal_tx);
    let mut files_conn = crate::files::ws::Conn::default();
    let (terminal_ctrl_tx, mut terminal_ctrl_rx) = mpsc::unbounded_channel::<crate::ws::Tagged>();
    let (peer_input_tx, peer_input_rx) =
        mpsc::channel::<PeerTerminalInput>(crate::terminal::ws::INPUT_QUEUE);
    let mut peer_input_gate = PeerTerminalInputGate::new(peer_input_tx);
    let _peer_input_guard = AbortGuard(tokio::spawn(peer_terminal_input_worker(
        peer_input_rx,
        app.clone(),
        peer.clone(),
        device_id.clone(),
        app.access.subscribe_members(),
        terminal_ctrl_tx.clone(),
    )));
    let mut verified_terminals: HashMap<String, goat2_contracts::ThreadId> = HashMap::new();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    // A live preview on this stream: a ping every second tells the person's host this machine is
    // still there, so a stalled link wipes the picture there within its silence limit.
    let mut preview_keepalive = false;
    let mut preview_tick = tokio::time::interval(PREVIEW_KEEPALIVE);
    let live_control_conn_id = crate::ws::next_live_view_conn_id();
    let live_control_guard = PeerLiveControlGuard {
        browser_hub: app.host.browser_preview_frames(),
        desktop_hub: app.host.preview_frames(),
        conn_id: live_control_conn_id,
        alive: std::sync::Mutex::new(Arc::new(std::sync::atomic::AtomicBool::new(true))),
    };
    let peer_live_view_queue = crate::ws::LiveViewControlQueue::spawn(
        app.host.clone(),
        tx.clone(),
        live_control_conn_id,
        Some(goat2_contracts::LiveViewRemoteViewer::Machine),
    );
    // Remote live access (owner 2026-12-09, opt-out): a lowering clears this stream's control tokens
    // of that surface synchronously (inside the settings write) and drops its previews of surfaces
    // it may no longer watch (the select arm below).
    let live_access_fence = app.host.live_access();
    let _live_access_listener = live_access_fence
        .as_ref()
        .map(|fence| fence.on_lowered(peer_live_view_queue.surface_revoker()));
    let mut live_access_rx = live_access_fence.as_ref().map(|fence| fence.subscribe());
    // Active preview subscriptions on this peer stream, each holding a viewer slot under the same
    // per-connection and host-wide caps as the local UI socket (Part 6A-4). They enforce
    // Privacy Rule 5 on the receiving host for both browser and desktop live views: remote
    // takeover/input requires an open preview stream for that exact surface and releases
    // automatically when that subscription closes or is revoked. Dropped with the stream, which
    // frees every slot it held.
    let mut preview_subs = PeerPreviewViewers::new();
    let release_preview_sub = |viewers: &mut PeerPreviewViewers,
                               queue: &crate::ws::LiveViewControlQueue,
                               sub_id: &str| {
        if let Some((removed_tid, removed_surface)) = viewers.remove(sub_id) {
            queue.release_thread_now(&removed_tid, removed_surface, None);
        }
    };
    let mut board_hub = None;
    let mut boards = board::BoardConn::default();
    let mut panel_peer = PanelPeer {
        serves_boards: false,
        app: &app,
        peer: &peer,
        device_id: &device_id,
    };
    loop {
        if !panel_peer.allowed() {
            break;
        }
        tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !panel_peer.allowed() { break; }
                if !panel_peer_allowed(&app, &peer, &device_id) {
                    peer_live_view_queue.revoke_all_thread_tokens();
                    live_control_guard.revoke_and_rotate();
                }
                let revoked_ids: Vec<String> = subs
                    .iter()
                    .filter(|(_, (_, cap))| !app.access.peer_may(&peer.node_id, *cap))
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in revoked_ids {
                    subs.remove(&id);
                    release_preview_sub(&mut preview_subs, &peer_live_view_queue, &id);
                    providers_subs
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(&id);
                    error(
                        &tx,
                        Some(id),
                        None,
                        "not_allowed",
                        "Peer is not permitted to access this feed on this machine",
                    );
                }
            }
            state = crate::ws::live_access::changed(&mut live_access_rx) => {
                for surface in crate::ws::live_access::unwatchable(&state) {
                    for id in preview_subs.sub_ids_on(surface) {
                        subs.remove(&id);
                        release_preview_sub(&mut preview_subs, &peer_live_view_queue, &id);
                        error(&tx, Some(id), None, "live_access_off", "This machine no longer shares this live view with other devices.");
                    }
                }
            }
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeBoard { req_id, machine, .. }
                            | ClientFrame::UnsubscribeBoard { req_id, machine, .. }
                            | ClientFrame::BoardAction { req_id, machine, .. })
                            if !panel_peer_allowed(&app, &peer, &device_id) || machine.is_some() => {
                                send(&tx, HostFrame::command_err(req_id, crate::api::command_error(
                                    crate::api::Reason::NotAllowed, "Peer cannot access or forward this board on this machine")));
                        }
                        Ok(frame @ (ClientFrame::SubscribeBoard { .. }
                            | ClientFrame::UnsubscribeBoard { .. }
                            | ClientFrame::BoardAction { .. })) => {
                            if board_hub.is_none() {
                                board_hub = app.host.board().map(board::BoardHub::new);
                            }
                            panel_peer.serves_boards = board_hub.is_some();
                            if let Ok(taken) = board::take_frame(frame) {
                                board::serve(board_hub.as_ref(), app.host.clone(), &tx, &mut boards, taken, 0);
                            }
                        }
                        Ok(ClientFrame::SubscribeArtifacts { sub_id, machine: None }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access artifacts on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            match app.host.watch_artifacts() {
                                Some(rx) => {
                                    let tx = tx.for_subscription();
                                    let live = tx.live.clone();
                                    let id = sub_id.clone();
                                    let handle = tokio::spawn(async move { crate::ws::artifacts_feed(rx, tx, id).await });
                                    subs.insert(sub_id, (crate::ws::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "artifacts are not turned on on this host"),
                            }
                        }
                        Ok(ClientFrame::SubscribeTerminal { sub_id, terminal_id, after, cols, rows, thread_id: Some(tid), machine: None, resize_notifications }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            if let Err(err) = crate::ws::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            verified_terminals.insert(terminal_id.clone(), tid);
                            peer_input_gate.resume_input(&terminal_id);
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            let mut spawn_sub = |id: String, handle: tokio::task::JoinHandle<()>, live: Option<Arc<std::sync::atomic::AtomicBool>>| {
                                subs.insert(id, (crate::ws::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                            };
                            let _ = crate::terminal::ws::handle(
                                ClientFrame::SubscribeTerminal { sub_id, terminal_id, after, cols, rows, thread_id: None, machine: None, resize_notifications },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut terminal_conn,
                                &mut spawn_sub,
                            );
                        }
                        Ok(ClientFrame::TerminalInput { terminal_id, data, thread_id: Some(tid), machine: None }) => {
                            if let Some(problem) = crate::terminal::ws::input_problem(&data) {
                                error(&tx, None, None, "terminal_error", format!("{terminal_id}: {problem}"));
                                continue;
                            }
                            if verified_terminals.get(&terminal_id) != Some(&tid) {
                                if let Err(err) = crate::ws::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                    error(&tx, None, None, "terminal_error", format!("{terminal_id}: {}", err.message));
                                    continue;
                                }
                                verified_terminals.insert(terminal_id.clone(), tid);
                            }
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                break;
                            }
                            if matches!(
                                peer_input_gate.enqueue(PeerTerminalInput::Write {
                                    terminal_id: terminal_id.clone(),
                                    data: data.into_bytes(),
                                }),
                                PeerEnqueueOutcome::Overflowed
                            ) {
                                error(
                                    &tx,
                                    None,
                                    None,
                                    "terminal_error",
                                    format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
                                );
                            }
                        }
                        Ok(ClientFrame::TerminalResize { terminal_id, cols, rows, thread_id: Some(tid), machine: None }) => {
                            if let Some(problem) = crate::terminal::ws::grid_problem(cols, rows) {
                                error(&tx, None, None, "terminal_error", format!("{terminal_id}: {problem}"));
                                continue;
                            }
                            if verified_terminals.get(&terminal_id) != Some(&tid) {
                                if let Err(err) = crate::ws::remote_panel::validate_peer_terminal_owner(&*app.host, &tid, &terminal_id).await {
                                    error(&tx, None, None, "terminal_error", format!("{terminal_id}: {}", err.message));
                                    continue;
                                }
                                verified_terminals.insert(terminal_id.clone(), tid);
                            }
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                break;
                            }
                            if matches!(
                                peer_input_gate.enqueue(PeerTerminalInput::Resize {
                                    terminal_id: terminal_id.clone(),
                                    cols,
                                    rows,
                                }),
                                PeerEnqueueOutcome::Overflowed
                            ) {
                                error(
                                    &tx,
                                    None,
                                    None,
                                    "terminal_error",
                                    format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
                                );
                            }
                        }
                        // ui_remote_panels.preview/1: a person on another machine watches one of this
                        // machine's threads' browser or computer-use live view. Same hub, slot and
                        // gate as the local UI socket; the writer drops/cancels any JPEG the gate closed on.
                        Ok(ClientFrame::SubscribePreviewFrames { sub_id, thread_id, machine: None, surface, tab_id, bundle_id, target, max_width, frame_interval_ms }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let watched_surface =
                                surface.unwrap_or(goat2_contracts::PreviewFrameSurface::Desktop);
                            let view_ticket = match crate::ws::live_access::admit(&*app.host, watched_surface, goat2_contracts::LiveAccessMode::View) {
                                Ok(ticket) => ticket,
                                Err(denied) => {
                                    error(&tx, Some(sub_id), None, denied.reason(), denied.message());
                                    continue;
                                }
                            };
                            if let Err(err) = crate::ws::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &thread_id,
                                None,
                                crate::ws::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            // An opt-out that landed during the await above stops this subscription.
                            if let Some(denied) = crate::ws::live_access::ticket_refusal(view_ticket.as_ref()) {
                                error(&tx, Some(sub_id), None, denied.reason(), denied.message());
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            let host_slot = match preview_subs.reserve() {
                                Ok(slot) => slot,
                                Err((reason, message)) => {
                                    error(&tx, Some(sub_id), None, reason, message);
                                    continue;
                                }
                            };
                            preview_keepalive = true;
                            let effective_surface =
                                surface.unwrap_or(goat2_contracts::PreviewFrameSurface::Desktop);
                            let sub_tid = thread_id.clone();
                            if let Some(sub) = crate::ws::subscribe_preview_frames(
                                &app.host, &tx, sub_id.clone(), thread_id, surface, tab_id, bundle_id, target, max_width, frame_interval_ms,
                            ) {
                                // Ends when this member loses thread control, like the other panel streams.
                                subs.insert(sub_id.clone(), (sub, PeerCapability::ControlThreads));
                                preview_subs.insert(sub_id, sub_tid, effective_surface, host_slot);
                            }
                        }
                        Ok(ClientFrame::LiveViewTakeControl { req_id, client_request_id: _, thread_id, machine: None, surface, tab_id }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            if !preview_subs.watches(&thread_id, surface) {
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_available", "Open remote live view before taking control.")));
                                continue;
                            }
                            let ticket = match crate::ws::live_access::admit(&*app.host, surface, goat2_contracts::LiveAccessMode::Control) {
                                Ok(ticket) => ticket,
                                Err(denied) => {
                                    send(&tx, HostFrame::command_err(req_id, crate::ws::live_access::denied_error(denied)));
                                    continue;
                                }
                            };
                            if let Err(err) = crate::ws::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &thread_id,
                                None,
                                crate::ws::remote_panel::WorkspaceAccess::Write,
                            )
                            .await
                            {
                                send(&tx, HostFrame::command_err(req_id, err));
                                continue;
                            }
                            // Re-check peer authorization AFTER async CWD validation (P0-4).
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            peer_live_view_queue.enqueue_take(
                                req_id,
                                ticket,
                                live_control_guard.current_alive(),
                                thread_id,
                                surface,
                                tab_id,
                            );
                        }
                        Ok(ClientFrame::LiveViewReleaseControl { req_id, client_request_id: _, thread_id, machine: None, surface, tab_id }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            peer_live_view_queue.enqueue_release(
                                req_id,
                                thread_id,
                                surface,
                                tab_id,
                            );
                        }
                        Ok(ClientFrame::LiveViewInput { req_id, thread_id, machine: None, surface, tab_id, event }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            if !preview_subs.watches(&thread_id, surface) {
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_available", "Open remote live view before sending input.")));
                                continue;
                            }
                            let ticket = match crate::ws::live_access::admit(&*app.host, surface, goat2_contracts::LiveAccessMode::Control) {
                                Ok(ticket) => ticket,
                                Err(denied) => {
                                    send(&tx, HostFrame::command_err(req_id, crate::ws::live_access::denied_error(denied)));
                                    continue;
                                }
                            };
                            peer_live_view_queue.enqueue_input(
                                req_id,
                                ticket,
                                thread_id,
                                surface,
                                tab_id,
                                event,
                            );
                        }
                        Ok(ClientFrame::LiveViewNavigate { req_id, client_request_id: _, thread_id, machine: None, tab_id, url, open_new_tab }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            if !preview_subs.watches(&thread_id, goat2_contracts::PreviewFrameSurface::Browser) {
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_available", "Open remote browser live view before navigating.")));
                                continue;
                            }
                            let ticket = match crate::ws::live_access::admit(&*app.host, goat2_contracts::PreviewFrameSurface::Browser, goat2_contracts::LiveAccessMode::Control) {
                                Ok(ticket) => ticket,
                                Err(denied) => {
                                    send(&tx, HostFrame::command_err(req_id, crate::ws::live_access::denied_error(denied)));
                                    continue;
                                }
                            };
                            if let Err(err) = crate::ws::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &thread_id,
                                None,
                                crate::ws::remote_panel::WorkspaceAccess::Write,
                            )
                            .await
                            {
                                send(&tx, HostFrame::command_err(req_id, err));
                                continue;
                            }
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                peer_live_view_queue.revoke_all_thread_tokens();
                                live_control_guard.revoke_and_rotate();
                                send(&tx, HostFrame::command_err(req_id, crate::ws::live_view_control_err("not_allowed", "Peer is not permitted to control live views on this machine")));
                                continue;
                            }
                            peer_live_view_queue.spawn_navigate(
                                crate::ws::live_view_control::SpawnNavigateRequest {
                                    req_id,
                                    ticket,
                                    conn_alive: live_control_guard.current_alive(),
                                    thread_id,
                                    tab_id,
                                    url,
                                    open_new_tab: open_new_tab.unwrap_or(false),
                                },
                            );
                        }
                        Ok(ClientFrame::SubscribeWorkspace { sub_id, cwd, directories, thread_id: Some(tid), machine: None }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match crate::ws::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(&cwd),
                                crate::ws::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            let mut spawn_sub = |id: String, handle: tokio::task::JoinHandle<()>, live: Option<Arc<std::sync::atomic::AtomicBool>>| {
                                subs.insert(id, (crate::ws::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                            };
                            let _ = crate::files::ws::handle(
                                ClientFrame::SubscribeWorkspace { sub_id, cwd: ws.canonical_cwd, directories, thread_id: None, machine: None },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut files_conn,
                                &mut spawn_sub,
                            );
                        }
                        Ok(ClientFrame::SubscribePullRequest { sub_id, cwd, pull_request, thread_id: Some(tid), machine: None }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match crate::ws::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(cwd.as_str()),
                                crate::ws::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            if let Err(err) = crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            match app.host.forge() {
                                Some(forge) => {
                                    let host = app.host.clone();
                                    let sub_tx = tx.tagged();
                                    let live = sub_tx.live.clone();
                                    let id = sub_id.clone();
                                    let cwd_path = std::path::PathBuf::from(ws.canonical_cwd);
                                    let handle = tokio::spawn(async move {
                                        crate::forge::ws::serve_pull_request_subscription(
                                            host,
                                            forge,
                                            id,
                                            cwd_path,
                                            pull_request,
                                            Some(tid),
                                            move |frame| send(&sub_tx, frame),
                                        )
                                        .await
                                    });
                                    subs.insert(sub_id, (crate::ws::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "forge is not available on this host"),
                            }
                        }
                        Ok(ClientFrame::SubscribeVcsStatus {
                            sub_id,
                            cwd,
                            thread_id: Some(tid),
                            include_pr,
                            include_branch_changes,
                            machine: None,
                        }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match crate::ws::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(cwd.as_str()),
                                crate::ws::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            if let Err(err) = crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            match app.host.forge() {
                                Some(forge) => {
                                    let host = app.host.clone();
                                    let sub_tx = tx.tagged();
                                    let live = sub_tx.live.clone();
                                    let id = sub_id.clone();
                                    let cwd_wire = cwd.as_str().to_owned();
                                    let cwd_path = std::path::PathBuf::from(ws.canonical_cwd);
                                    let handle = tokio::spawn(async move {
                                        crate::forge::ws::serve_vcs_status_subscription(
                                            host,
                                            forge,
                                            id,
                                            cwd_path,
                                            cwd_wire,
                                            Some(tid),
                                            include_pr == Some(true),
                                            include_branch_changes == Some(true),
                                            move |frame| send(&sub_tx, frame),
                                        )
                                        .await
                                    });
                                    subs.insert(sub_id, (crate::ws::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "live VCS status is not available on this host"),
                            }
                        }
                        Ok(ClientFrame::SubscribeVcsBranch {
                            sub_id,
                            cwd,
                            thread_id: Some(tid),
                            machine: None,
                        }) => {
                            if !panel_peer_allowed(&app, &peer, &device_id) {
                                error(&tx, Some(sub_id), None, "not_allowed", "Peer is not permitted to access thread panels on this machine");
                                continue;
                            }
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many panel subscriptions on this stream");
                                continue;
                            }
                            let ws = match crate::ws::remote_panel::validate_peer_thread_cwd(
                                &*app.host,
                                &tid,
                                Some(cwd.as_str()),
                                crate::ws::remote_panel::WorkspaceAccess::Read,
                            )
                            .await
                            {
                                Ok(Some(ws)) => ws,
                                Ok(None) => {
                                    error(&tx, Some(sub_id), None, "not_available", "Thread has no workspace folder.");
                                    continue;
                                }
                                Err(err) => {
                                    error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                    continue;
                                }
                            };
                            if let Err(err) = crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws).await {
                                error(&tx, Some(sub_id), None, &err.reason, &err.message);
                                continue;
                            }
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            match app.host.forge() {
                                Some(forge) => {
                                    let host = app.host.clone();
                                    let sub_tx = tx.tagged();
                                    let live = sub_tx.live.clone();
                                    let id = sub_id.clone();
                                    let cwd_wire = cwd.as_str().to_owned();
                                    let cwd_path = std::path::PathBuf::from(ws.canonical_cwd);
                                    let handle = tokio::spawn(async move {
                                        crate::forge::ws::serve_vcs_branch_subscription(
                                            host,
                                            forge,
                                            id,
                                            cwd_path,
                                            cwd_wire,
                                            Some(tid),
                                            move |frame| send(&sub_tx, frame),
                                        )
                                        .await
                                    });
                                    subs.insert(sub_id, (crate::ws::Sub::new(handle, None, live), PeerCapability::ControlThreads));
                                }
                                None => error(&tx, Some(sub_id), None, "not_available", "live VCS branch status is not available on this host"),
                            }
                        }
                        Ok(
                            frame @ (ClientFrame::SubscribeSettings { machine: None, .. }
                            | ClientFrame::SubscribeProviders { machine: None, .. }
                            | ClientFrame::RefreshProviders { machine: None, .. }),
                        ) => {
                            let replaced_sub_id = match &frame {
                                ClientFrame::SubscribeSettings { sub_id, .. }
                                | ClientFrame::SubscribeProviders { sub_id, .. }
                                    // The handler replaces an existing subId only once settings
                                    // access passes; a refused frame leaves a live preview under that
                                    // subId streaming, so its viewer slot must stay held.
                                    if settings_peer_allowed(&app, &peer, &device_id) =>
                                {
                                    Some(sub_id.clone())
                                }
                                _ => None,
                            };
                            handle_peer_settings_stream_frame(
                                frame,
                                &app,
                                &peer,
                                &device_id,
                                &tx,
                                &mut subs,
                                &providers_subs,
                                &refresh_permits,
                            );
                            if let Some(sub_id) = replaced_sub_id {
                                release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            }
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => {
                            let mut spawn_sub = |_: String, _: tokio::task::JoinHandle<()>, _: Option<Arc<std::sync::atomic::AtomicBool>>| {};
                            let _ = crate::files::ws::handle(
                                ClientFrame::Unsubscribe { sub_id: sub_id.clone() },
                                &app.host,
                                &terminal_ctrl_tx,
                                &mut files_conn,
                                &mut spawn_sub,
                            );
                            subs.remove(&sub_id);
                            release_preview_sub(&mut preview_subs, &peer_live_view_queue, &sub_id);
                            providers_subs
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .remove(&sub_id);
                        }
                        Ok(frame @ ClientFrame::GitRunAction { thread_id: Some(_), machine: None, .. }) => {
                            if matches!(
                                handle_peer_git_run_action(frame, &panel_peer, &tx, &git_action_busy, &this_machine, &panel_stream_open).await,
                                PanelFlow::Break
                            ) {
                                break;
                            }
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                let len = out.len();
                if out.retired() {
                    tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                    tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                // A live preview slot pops its newest event right before the write: a JPEG whose
                // gate changed is dropped, a pending Private wipe is confirmed only once written.
                let (text, gate, commit) = match out.body {
                    crate::ws::Body::PreviewFrame { slot } => match slot.take_admitted() {
                        Some((text, cancel, commit)) => {
                            let gate = match cancel {
                                Some(crate::ws::WriteCancel::PreviewGate(signal, expected)) => Some((signal, expected)),
                                _ => None,
                            };
                            (text, gate, commit)
                        }
                        None => {
                            tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                            tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                            continue;
                        }
                    },
                    body => (crate::ws::Outgoing { body, live: None }.into_text(), None, None),
                };
                let ok = write_panel_frame(
                    &mut sink,
                    text,
                    &panel_peer,
                    &mut members,
                    &mut timer,
                    last_seen,
                    gate,
                )
                .await;
                if ok && let Some(commit) = commit {
                    commit.confirm();
                }
                tx.queued.fetch_sub(len, std::sync::atomic::Ordering::SeqCst);
                tx.sent.fetch_add(len as u64, std::sync::atomic::Ordering::SeqCst);
                if !ok { break; }
                last_seen = Instant::now();
            }
            Some((frame, live)) = terminal_rx.recv(usize::MAX) => {
                if !crate::ws::retired(&live) {
                    let ok = write_panel_frame(
                        &mut sink,
                        crate::ws::within_frame_cap(frame.into_json_value(false).to_string()),
                        &panel_peer,
                        &mut members,
                        &mut timer,
                        last_seen,
                        None,
                    )
                    .await;
                    if !ok { break; }
                    last_seen = Instant::now();
                }
            }
            Some((value, live)) = terminal_ctrl_rx.recv() => {
                if !crate::ws::retired(&live) {
                    let ok = write_panel_frame(
                        &mut sink,
                        crate::ws::within_frame_cap(value.to_string()),
                        &panel_peer,
                        &mut members,
                        &mut timer,
                        last_seen,
                        None,
                    )
                    .await;
                    if !ok { break; }
                    last_seen = Instant::now();
                }
            }
            _ = preview_tick.tick(), if preview_keepalive => {
                let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() }) else {
                    break;
                };
                if !write_panel_frame(&mut sink, ping, &panel_peer, &mut members, &mut timer, last_seen, None).await {
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break; }
                let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() }) else {
                    break;
                };
                if !write_panel_frame(
                    &mut sink,
                    ping,
                    &panel_peer,
                    &mut members,
                    &mut timer,
                    last_seen,
                    None,
                )
                .await {
                    break;
                }
            }
        }
    }
    drop(boards);
    drop(board_hub);
    drop(subs);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}
