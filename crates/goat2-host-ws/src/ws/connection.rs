//! WebSocket connection lifecycle and frame dispatch.

use super::flow_marks::FlowMarks;
use super::lanes::Lanes;
use super::writer::{Written, count_written, wire_len, write_queued};
use super::*;
use goat2_engine_api::vault_fence::run_as_own_device;

mod dispatch;
mod dispatch_rest;

/// Returns `true` when an authenticated remote client frame represents active interaction that
/// should extend the session's bounded keep-awake lease. Server keepalive `Pong` frames and
/// unfocused/background presence heartbeats never extend the TTL.
fn refreshes_keep_awake_lease(frame: &ClientFrame) -> bool {
    match frame {
        ClientFrame::Pong { .. } | ClientFrame::ClientPing { .. } => false,
        ClientFrame::SetClientPresence {
            focused, visible, ..
        } => *focused && *visible,
        _ => true,
    }
}

/// The connection locals that a frame reaching the end of the frame path reads or changes.
struct FrameCx<'a> {
    app: &'a App,
    tx: &'a Tx,
    /// The queue of opened threads' frames (lanes.rs).
    thread_tx: &'a Tx,
    subs: &'a mut HashMap<String, Sub>,
    push_policy: &'a Arc<push::PushPolicy>,
    preview_sub_counts: &'a PreviewSubCounts,
    live_view_queue: &'a Arc<LiveViewControlQueue>,
    vcs_slots: &'a Arc<tokio::sync::Semaphore>,
    find_slots: &'a Arc<tokio::sync::Semaphore>,
    find_cancels: &'a mut HashMap<ThreadId, Arc<AtomicBool>>,
    relay_seq: Option<u64>,
    providers_subs: &'a ProvidersFlush,
    dismiss_forwarder: &'a mut Option<Sub>,
    conn_alive: &'a Arc<AtomicBool>,
    conn_id: u64,
    phone: &'a Option<phone::PhoneSession>,
    /// The window of this computer, and not a browser that this host cannot place.
    local_window: bool,
}

pub(super) async fn connection(
    socket: WebSocket,
    probe: Option<tcp_drain::Probe>,
    app: App,
    mut phone: Option<phone::PhoneSession>,
    sealed_sender: crate::api::SealedSender,
) {
    let conn_id = NEXT_UI_CONN_ID.fetch_add(1, Ordering::Relaxed);
    let local_window = matches!(sealed_sender, crate::api::SealedSender::LocalWindow);
    let conn_alive = Arc::new(AtomicBool::new(true));
    let own_device = sealed_sender.may_pick_saved_item();
    let _ui_conn_guard = UiConnGuard {
        host: app.host.clone(),
        conn_id,
        alive: conn_alive.clone(),
        provider_oauth_relay: app.provider_oauth_relay.clone(),
    };
    let remote_activity_lease = phone
        .as_ref()
        .filter(|session| session.allows_keep_awake_lease())
        .and_then(|_| app.host.acquire_remote_keep_awake_lease());
    let (sink, mut stream) = socket.split();
    let silence_limit = app.options.ping_interval.saturating_mul(3);
    let stalled_host = app.host.clone();
    let mut sink = tcp_drain::DrainGuard::new(
        sink,
        probe,
        silence_limit,
        Box::new(move |since| Duration::from_millis(stalled_host.stalled_ms_since(since))),
    );
    let mut lanes = Lanes::new(app.options.queue_cap_bytes, phone.is_some());
    let (tx, thread_tx) = (lanes.tx(), lanes.thread_tx());
    let live_view_queue = Arc::new(LiveViewControlQueue::spawn(
        app.host.clone(),
        tx.clone(),
        conn_id,
        phone
            .is_some()
            .then_some(goat2_contracts::LiveViewRemoteViewer::Phone),
    ));
    let preview_sub_counts: PreviewSubCounts = Arc::new(std::sync::Mutex::new(HashMap::new()));
    // A paired phone is a remote viewer: this host's remote live access governs its live views
    // (live_access.rs). A lowering clears its control tokens synchronously and drops previews of
    // surfaces it may no longer watch. The local UI is this machine's person: not fenced.
    let live_access_fence = phone.as_ref().and(app.host.live_access());
    let _live_access_listener = live_access_fence
        .as_ref()
        .map(|fence| fence.on_lowered(live_view_queue.surface_revoker()));
    let mut live_access_rx = live_access_fence.as_ref().map(|fence| fence.subscribe());
    // This connection's desktop tab relay attachment, once it attached with the relay credential.
    let mut relay_seq: Option<u64> = None;
    // SchemaBinary (Part 9 P9-1) and client_ws.zstd/1 (Part 14 P14-3) negotiation:
    // binary frames close with 1003 until a matching grant exists.
    let mut transport = super::transport_negotiation::ConnTransport::new_with(
        app.options.schema_binary,
        // On loopback there is no wire to save: compressing only costs this host and the window's UI thread.
        app.options.client_ws_zstd && !local_window,
    )
    .with_adaptive_window(app.options.terminal_adaptive_window);
    // What a phone has not confirmed reading; at its limit the writer arms below wait (flow_marks.rs).
    let mut flow = FlowMarks::for_connection(&app.options, phone.is_some());
    // Set by a newer socket of the same phone (phone_sockets.rs).
    let mut challenge = phone.as_mut().and_then(phone::PhoneSession::take_challenge);
    let mut subs: HashMap<String, Sub> = HashMap::new();
    // The notification_dismissed forwarder, started by this connection's first set_client_presence.
    let mut dismiss_forwarder: Option<Sub> = None;
    // This connection's set_push and open threads (lane goat2_perf_host_push).
    let push_policy = Arc::new(push::PushPolicy::default());
    // Dropping the set aborts this connection's outstanding location probes.
    let mut locate_tasks = tokio::task::JoinSet::new();
    if let Some(pause) = &app.pause {
        pause
            .queued
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(tx.enqueued.clone());
    }
    // This connection's providers subscription ids (see the refresh_providers answer below).
    let providers_subs: ProvidersFlush = Arc::default();
    let mut last_seen = Instant::now();
    // Terminal output has its own bounded queue: a slow client makes terminal streams wait and catch
    // up from their buffers, never grows this process (lane P3-T), and a busy terminal does not hold
    // up typing in another ([crate::terminal::ws::outbox]).
    let (terminal_tx, mut terminal_rx) =
        crate::terminal::ws::outbox::outbox(crate::terminal::ws::outbox::Limits::default());
    let mut terminal_conn = crate::terminal::ws::Conn::new(terminal_tx);
    // Changes tab reads in flight on this connection (lane P3-D): at most VCS_READS_IN_FLIGHT, and
    // each answer waits for the client to read the queue down before it is queued.
    let vcs_slots = Arc::new(tokio::sync::Semaphore::new(VCS_READS_IN_FLIGHT));
    // In-thread Cmd+F scans on this connection: bounded concurrency + per-thread supersede cancel.
    let find_slots = Arc::new(tokio::sync::Semaphore::new(2));
    let roster_slots = Arc::new(tokio::sync::Semaphore::new(2));
    let mut find_cancels = FindCancels::default();
    // Thread searches on this connection: two running, eight waiting, then search_busy (P5-S).
    let search_gate = crate::search::ws::Gate::default();
    // Workspace listings and open-folder watches (lane P3-F); their frames share the control channel.
    let mut files_conn = crate::files::ws::Conn::default();
    // Boards this connection watches (ws/board.rs); dropping it at the end ends their tasks.
    let mut board_conn = board::BoardConn::default();
    let (mut remote_boards, mut board_events) = remote_board::RemoteBoardConn::new();
    // Remote-thread Files, terminal and Git panel streams (lane N9).
    let mut remote_panel_conn = Box::new(remote_panel::RemotePanelConn::default());
    // Machine-scoped remote settings and providers streams/RPCs.
    let mut remote_settings_conn = Box::new(remote_settings::RemoteSettingsConn::default());
    let mut remote_projects_conn = remote_projects::RemoteProjectsConn::default();
    // Terminal command results and errors: small control frames, never dropped.
    let (terminal_ctrl_tx, mut terminal_ctrl_rx) = mpsc::unbounded_channel::<Tagged>();
    struct AbortOnDrop(JoinHandle<()>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    // Push the live host-wide computer-use emergency stop state on local UI and paired phone
    // connect and on every transition (dropped/aborted when this connection ends).
    let _cua_state_task = app.host.watch_computer_use_state().map(|mut cua_rx| {
        let tx = tx.clone();
        let handle = tokio::spawn(async move {
            loop {
                let state = cua_rx.borrow_and_update().clone();
                send(&tx, HostFrame::computer_use_state(state));
                if cua_rx.changed().await.is_err() {
                    break;
                }
            }
        });
        AbortOnDrop(handle)
    });
    // Push `appearance_updated` frames to connected local UI clients whenever `AppearanceStore`
    // mutates (e.g. via `appearance.theme_set` / `machine.color_set`). Mark the current value seen
    // synchronously before spawning so mutations right after connect are never missed and connect
    // does not emit an unsolicited frame ahead of `computer_use_state`.
    // A paired phone gets the same push while its pairing holds orchestration:read (checked before
    // every frame, so a revoked pairing or scope stops it at once).
    let appearance_allowed: Box<dyn Fn() -> bool + Send + Sync> = match phone.as_ref() {
        None => Box::new(|| true),
        Some(session) => Box::new(session.scope_check("orchestration:read")),
    };
    let _appearance_task = app.host.watch_appearance().map(|mut appearance_rx| {
        appearance_rx.borrow_and_update();
        let tx = tx.clone();
        let handle = tokio::spawn(async move {
            while appearance_rx.changed().await.is_ok() {
                let appearance = appearance_rx.borrow_and_update().clone();
                if appearance_allowed() {
                    send(&tx, HostFrame::appearance_updated(appearance));
                }
            }
        });
        AbortOnDrop(handle)
    });
    // Push `keybindings_updated` to local UI clients after every saved keybindings change (any
    // window's `keybindings_save`), so each open window recompiles its shortcuts. The current value is
    // marked seen first: a client reads it with `keybindings_get`, connect sends nothing.
    let _keybindings_task = if phone.is_none() {
        app.host.watch_keybindings().map(|mut keybindings_rx| {
            keybindings_rx.borrow_and_update();
            let tx = tx.clone();
            let handle = tokio::spawn(async move {
                while keybindings_rx.changed().await.is_ok() {
                    let rules = keybindings_rx.borrow_and_update().clone();
                    send(&tx, HostFrame::keybindings_updated(rules));
                }
            });
            AbortOnDrop(handle)
        })
    } else {
        None
    };
    // Push `sign_in_changed` to this machine's own UI the moment an MCP server sign-in or the
    // GitHub App sign-in changes (a browser callback landed, a device code was approved, a
    // sign-out), so an open Settings page re-reads that status at once instead of on its next
    // poll. Never to phones. Connect sends nothing: a client reads the status when it opens.
    let _sign_in_tasks: Vec<AbortOnDrop> = if phone.is_none() {
        let mut watches = Vec::new();
        if let Some(account) = &app.account {
            watches.push((goat2_contracts::SignInChangeKind::Account, account.watch()));
        }
        if let Some(rx) = app.host.mcp_oauth_api().and_then(|api| api.watch_changes()) {
            watches.push((goat2_contracts::SignInChangeKind::McpOAuth, rx));
        }
        if let Some(rx) = app
            .host
            .forge()
            .and_then(|forge| forge.github_app().map(|app| app.watch_changes()))
        {
            watches.push((goat2_contracts::SignInChangeKind::GithubApp, rx));
        }
        watches
            .into_iter()
            .map(|(kind, mut rx)| {
                let mut generation = *rx.borrow_and_update();
                let tx = tx.clone();
                AbortOnDrop(tokio::spawn(async move {
                    while rx.changed().await.is_ok() {
                        let current = *rx.borrow_and_update();
                        let signal = if kind == goat2_contracts::SignInChangeKind::Account
                            && current != generation
                        {
                            goat2_contracts::SignInChangeKind::AccountSignedOut
                        } else {
                            kind
                        };
                        generation = current;
                        send(&tx, HostFrame::sign_in_changed(signal));
                    }
                }))
            })
            .collect()
    } else {
        Vec::new()
    };
    // Push `live_view_remote_changed` to this machine's own UI whenever a phone or another machine
    // takes or loses control of a browser tab here, or the person pauses, resumes or cuts it (the
    // "Remote viewer active" indicator). Never to phones. The current value is marked seen first: a
    // client reads it with `live_view_remote_guard` action `status`, connect sends nothing.
    let _live_view_remote_task = if phone.is_none() {
        app.host.browser_preview_frames().map(|hub| {
            let mut remote_rx = hub.subscribe_remote();
            remote_rx.borrow_and_update();
            let tx = tx.clone();
            let handle = tokio::spawn(async move {
                while remote_rx.changed().await.is_ok() {
                    let state = remote_rx.borrow_and_update().clone();
                    send(&tx, HostFrame::LiveViewRemoteChanged { state });
                }
            });
            AbortOnDrop(handle)
        })
    } else {
        None
    };
    // Push real-time `temporary_web_session_alert` frames to local Desktop UI AND connected listed
    // Owner phones whenever a new temporary web session connects on this host. Never sent to
    // temporary web sessions or non-owner phones.
    let _temp_web_alert_task = {
        let hub = match &phone {
            None => app.temp_web_sessions.clone(),
            Some(session) => session.owner_temp_web_sessions(),
        };
        hub.map(|sessions| {
            let mut rx = sessions.subscribe_alerts();
            let tx = tx.clone();
            let handle = tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(alert) => send(&tx, HostFrame::TemporaryWebSessionAlert { alert }),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
            AbortOnDrop(handle)
        })
    };
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        terminal_rx.set_chunk(transport.vt_chunk());
        // Tests only ([WriterPause]): every writer arm holds its frames, as they do at the flow limit.
        let paused = app.pause.as_ref().is_some_and(|p| p.held());
        let full = flow.full();
        let held = paused || full;
        // A lowering that landed while this task was busy is applied before anything else is
        // written (the select below is unbiased).
        if let Some(rx) = live_access_rx.as_mut()
            && rx.has_changed().unwrap_or(false)
        {
            let state = *rx.borrow_and_update();
            drop_unwatchable_previews(&mut subs, &tx, &state);
        }
        tokio::select! {
            _ = locate_tasks.join_next(), if !locate_tasks.is_empty() => {}
            Some(event) = board_events.recv() => remote_boards.receive(&tx, event),
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break }; last_seen = Instant::now();
                if let Some(challenge) = &challenge { challenge.heard(); }
                if phone.as_ref().is_some_and(|session| !session.is_still_active()) {
                    break;
                }
                let msg = match msg {
                    Message::Binary(bytes) => match transport.inbound_binary_off_runtime(bytes.to_vec()).await {
                        super::codec::Inbound::Text { text, ack } => {
                            if let Some(ack) = ack
                                && sink.send(Message::Binary(ack.into())).await.is_err()
                            {
                                break;
                            }
                            Message::Text(text.into())
                        }
                        super::codec::Inbound::Handled => continue,
                        super::codec::Inbound::Close(frame) => {
                            let _ = tokio::time::timeout(Duration::from_secs(1), sink.send(Message::Close(Some(frame)))).await;
                            break;
                        }
                    },
                    other => other,
                };
                match msg {
                    Message::Text(text) => {
                        let value: Value = match serde_json::from_str(&text) { Ok(v) => v, Err(e) => { error(&tx,None,None,"bad_frame",bad_frame_message(None,Some(&e))); continue; } };
                        // The relay attach carries a secret: answered here from the raw frame (credential
                        // first, then version), never through the command path or its cache.
                        if value.get("type").and_then(Value::as_str) == Some("desktop_screen_attach") {
                            if phone.is_some() {
                                phone::deny_raw_frame(&tx, &value);
                            } else {
                                relay_attach(&app, &tx, &value, &mut relay_seq);
                            }
                            continue;
                        }
                        if value.get("type").and_then(Value::as_str) == Some(super::transport_negotiation::NEGOTIATE) {
                            let reply = transport.negotiate(&value);
                            // Written now, ahead of queued frames: no binary frame reaches the client
                            // before the grant that allows it.
                            if sink.send(Message::Text(reply.to_string().into())).await.is_err() { break; }
                            continue;
                        }
                        let req_id = value.get("reqId").and_then(Value::as_str).map(str::to_owned);
                        let frame: ClientFrame = match serde_json::from_value(value.clone()) { Ok(f) => f, Err(_) => {
                            if let Some(req_id) = overlong_worktree_path(&value) {
                                send(&tx, HostFrame::command_err(req_id, crate::api::command_error(crate::api::Reason::InvalidRequest, "worktree path is too long")));
                            } else if let Some(req_id) = unknown_send_mode(&value) {
                                send(&tx, HostFrame::command_err(req_id, crate::api::command_error(crate::api::Reason::InvalidParams, UNKNOWN_SEND_MODE)));
                            } else {
                                let bad_sub_id = extract_client_frame_id(&value, "subId");
                                let bad_req_id = extract_client_frame_id(&value, "reqId");
                                error(&tx, bad_sub_id, bad_req_id, "bad_frame", bad_frame_message(Some(&value), None));
                            }
                            continue;
                        } };
                        // Answered at once, ahead of queued frames: it measures the link, not the queue. It is no
                        // activity of the person, so it never extends the keep-awake lease below.
                        if let ClientFrame::ClientPing { id, client_ts_ms } = frame {
                            let pong = HostFrame::ClientPong { id, client_ts_ms, host_ts_ms: u64::try_from(goat2_host_ports::thread_rules::now_ms()).unwrap_or(0) };
                            let Ok(text) = serde_json::to_string(&pong) else { continue };
                            if sink.send(Message::Text(text.into())).await.is_err() { break; }
                            continue;
                        }
                        if let ClientFrame::Pong { at } = &frame { flow.answered(at, Instant::now()); continue; }
                        let send_trace = match &frame {
                            ClientFrame::SendInput { client_request_id, .. } => {
                                let trace = crate::send_trace::SendTrace::new(client_request_id.clone());
                                if let Some(trace) = &trace { trace.mark("frame_decoded"); }
                                trace
                            }
                            _ => None,
                        };
                        if let Some(ref p) = phone
                            && !p.frame_allowed(&frame)
                        {
                            let sub_id = value.get("subId").and_then(Value::as_str).map(str::to_owned);
                            phone::deny_frame(&tx, &frame, req_id, sub_id);
                            continue;
                        }
                        // A test can bring up a 1Password prompt, so this is for the person's own devices, also when it
                        // is about another machine.
                        if let ClientFrame::SecretProviders { req_id, .. } = &frame
                            && !own_device
                        {
                            let error = crate::api::command_error(crate::api::Reason::NotAllowed, "open GOAT on this computer or a paired phone to change its accounts");
                            send(&tx, HostFrame::command_err(req_id.clone(), error));
                            continue;
                        }
                        // Lane W2-B12: a chat approval, and a click on a change to GOAT itself, need a listed owner-trust pairing.
                        if let Some(ref p) = phone
                            && phone::policy::needs_owner_trust(&frame)
                            && !p.may_answer_chat_approval()
                        {
                            let sub_id = value.get("subId").and_then(Value::as_str).map(str::to_owned);
                            phone::deny_frame(&tx, &frame, req_id, sub_id);
                            continue;
                        }
                        if let Some(ref lease) = remote_activity_lease
                            && refreshes_keep_awake_lease(&frame)
                        {
                            lease.refresh_default();
                        }
                        // Consume every phone list here, before generic settings or local dispatch.
                        if let Some(ref p) = phone
                            && let ClientFrame::ListBots { req_id, machine, .. } = &frame
                        {
                            p.list_hub_bots(&app.host, &tx, &conn_alive, &roster_slots, req_id, machine.as_ref());
                            continue;
                        }
                        if let Some(ref p) = phone
                            && matches!(&frame, ClientFrame::UpdateBot { machine: Some(_), .. })
                        {
                            p.update_hub_bot_model(&app.host, &tx, &conn_alive, &roster_slots, frame);
                            continue;
                        }
                        if let Some(ref p) = phone
                            && phone::roster::is_hub_relay_frame(&frame)
                        {
                            p.relay_hub_bot_action(&app.host, &tx, &conn_alive, &roster_slots, conn_id, frame);
                            continue;
                        }
                        if let ClientFrame::UpdateBot { req_id, .. } = &frame
                            && let Some(error) = phone::roster::stray_expected_owner(&frame)
                        {
                            send(&tx, HostFrame::command_err(req_id.clone(), error));
                            continue;
                        }
                        // Before a settings frame goes to another machine or to the command path.
                        if let Some(refused) = remote_settings::vault_fence_refusal(&frame, &*app.host, own_device) {
                            send(&tx, refused);
                            continue;
                        }
                        // Remote-thread Files, terminal and Git/Version Control frames route to the
                        // thread's owning machine over authenticated Pen 2 links before local guards run.
                        // A phone's panel and settings writes run in tasks of their own: they carry the phone's live
                        // authority, read again right before each request leaves this host (GOAT 1 #3148).
                        let phone_authority = phone.as_ref().map(phone::PhoneSession::authority);
                        let with_authority = |f: &mut dyn FnMut() -> Option<ClientFrame>| match phone_authority.clone() {
                            Some(authority) => authority.sync_scope(f),
                            None => f(),
                        };
                        let mut taken = Some(frame);
                        let Some(mut frame) = with_authority(&mut || remote_panel::handle_ui_frame(taken.take()?, &app.host, &tx, &mut remote_panel_conn, &mut subs)) else { continue };
                        // Machine-scoped settings and provider frames route to the named peer over Pen 2.
                        if remote_settings::is_settings_frame(&frame) {
                            let mut taken = Some(frame);
                            let local_ui = phone.is_none();
                            let Some(next) = with_authority(&mut || remote_settings::handle_ui_frame(taken.take()?, &app.host, &tx, &mut remote_settings_conn, &mut subs, conn_id, local_ui, &app.provider_oauth_relay)) else { continue };
                            frame = next;
                        }
                        // A person's Add project on another machine goes to that machine (lane RP), and another
                        // machine's project list is read there (ui_remote_panels.projects/1), never answered here.
                        if remote_projects::names_a_machine(&frame) {
                            let mut taken = Some(frame);
                            let Some(next) = with_authority(&mut || remote_projects::handle_ui_frame(taken.take()?, &app.host, &tx, &mut remote_projects_conn, &mut subs)) else { continue };
                            frame = next;
                        }
                        // Several filesystem/process frames bypass core command dispatch below.
                        // Apply the same thread ownership check before any of their handlers run.
                        if matches!(
                            frame,
                            ClientFrame::TerminalOpen { .. }
                                | ClientFrame::TerminalList { .. }
                                | ClientFrame::TerminalClose { .. }
                                | ClientFrame::TerminalClear { .. }
                                | ClientFrame::TerminalRestart { .. }
                                | ClientFrame::SubscribeTerminal { .. }
                                | ClientFrame::TerminalInput { .. }
                                | ClientFrame::TerminalResize { .. }
                                | ClientFrame::SubscribeWorkspace { .. }
                                | ClientFrame::VcsCommits { .. }
        | ClientFrame::VcsDiff { .. }
                                | ClientFrame::VcsPatch { .. }
                                | ClientFrame::VcsDiffFileContents { .. }
                                | ClientFrame::CheckpointRestore { .. }
                                | ClientFrame::CheckpointRedo { .. }
                                | ClientFrame::GitStatus { .. }
                                | ClientFrame::VcsRefreshUpstream { .. }
                                | ClientFrame::ThreadPullRequest { .. }
                                | ClientFrame::SubscribePullRequest { .. }
                                | ClientFrame::SubscribeVcsStatus { .. }
                                | ClientFrame::SubscribeVcsBranch { .. }
                                | ClientFrame::WorkspaceListEntries { .. }
                                | ClientFrame::WorkspaceReadFile { .. }
                                | ClientFrame::WorkspaceAssetUrl { .. }
                                | ClientFrame::WorkspaceGitStatus { .. }
                                | ClientFrame::WorkspaceSearchEntries { .. }
                                | ClientFrame::WorkspaceSearchContents { .. }
                                | ClientFrame::ListRefs {
                                    thread_id: Some(_),
                                    ..
                                }
                                | ClientFrame::ForgeProviders { .. }
                                | ClientFrame::PullRequestList { .. }
                                | ClientFrame::PullRequestSearch { .. }
                                | ClientFrame::PullRequestGet { .. }
                                | ClientFrame::IssueWrite { .. }
                                | ClientFrame::PullRequestRunAction { .. }
                                | ClientFrame::PullRequestUpdate { .. }
                                | ClientFrame::PullRequestComment { .. }
                                | ClientFrame::PullRequestUpdateComment { .. }
                                | ClientFrame::PullRequestSubmitReview { .. }
                                | ClientFrame::PullRequestReplyThread { .. }
                                | ClientFrame::PullRequestSetThreadResolution { .. }
                                | ClientFrame::PullRequestSetReaction { .. }
                                | ClientFrame::PullRequestSetFileViewed { .. }
                                | ClientFrame::PullRequestRequestReviewers { .. }
                                | ClientFrame::PullRequestSetLabels { .. }
                                | ClientFrame::PullRequestSetMilestone { .. }
                                | ClientFrame::PullRequestSetAssignees { .. }
                                | ClientFrame::PullRequestCapabilities { .. }
                                | ClientFrame::PullRequestReviewerCandidates { .. }
                                | ClientFrame::PullRequestLabelCandidates { .. }
                                | ClientFrame::PullRequestBaseCandidates { .. }
                                | ClientFrame::PullRequestMilestoneCandidates { .. }
                                | ClientFrame::PullRequestAssigneeCandidates { .. }
                                | ClientFrame::PullRequestCheckLog { .. }
                                | ClientFrame::IssueGet { .. }
                                | ClientFrame::IssueComments { .. }
                                | ClientFrame::IssueSearch { .. }
                                | ClientFrame::PullRequestWorkflowRuns { .. }
                                | ClientFrame::PullRequestDeployments { .. }
                                | ClientFrame::PullRequestTimeline { .. }
                                | ClientFrame::PullRequestViewedFiles { .. }
                                | ClientFrame::PullRequestDiff { .. }
                                | ClientFrame::PullRequestDiffFileContents { .. }
                                | ClientFrame::PullRequestLinkedThreads { .. }
                                | ClientFrame::LiveViewNavigate { .. }
                                | ClientFrame::LiveViewCloseTab { .. }
                        )
                            && let Err(refusal) = crate::core::commands::require_local_thread_for_command(&*app.host, &frame) {
                            if matches!(frame, ClientFrame::WorkspaceReadFile { .. } | ClientFrame::WorkspaceAssetUrl { .. } | ClientFrame::WorkspaceGitStatus { .. } | ClientFrame::WorkspaceSearchEntries { .. } | ClientFrame::WorkspaceSearchContents { .. }) {
                                // A workspace read decodes with its reqId and read key, so the else only answers a frame
                                // that breaks that contract.
                                let args = serde_json::to_value(&frame).ok().and_then(|mut args| { args.as_object_mut()?.remove("reqId"); Some(args) });
                                let (Some(args), Some(key), Some(read_req_id)) = (args, frame.client_request_id(), req_id.as_deref()) else {
                                    error(&tx, None, req_id, "bad_frame", "not a valid workspace read");
                                    continue;
                                };
                                if let Err(error) = app.host.reserve_read(key, args).await {
                                    send(&tx, HostFrame::command_err(read_req_id.to_owned(), error));
                                    continue;
                                }
                            }
                            if matches!(
                                frame,
                                ClientFrame::GitStatus { .. }
                                    | ClientFrame::VcsRefreshUpstream { .. }
                                    | ClientFrame::ForgeProviders { .. }
                                    | ClientFrame::PullRequestList { .. }
                                    | ClientFrame::PullRequestSearch { .. }
                                    | ClientFrame::PullRequestGet { .. }
                                    | ClientFrame::PullRequestCapabilities { .. }
                                    | ClientFrame::PullRequestReviewerCandidates { .. }
                                    | ClientFrame::PullRequestLabelCandidates { .. }
                                    | ClientFrame::PullRequestBaseCandidates { .. }
                                    | ClientFrame::PullRequestMilestoneCandidates { .. }
                                    | ClientFrame::PullRequestAssigneeCandidates { .. }
                                    | ClientFrame::PullRequestCheckLog { .. }
                                    | ClientFrame::IssueGet { .. }
                                    | ClientFrame::IssueComments { .. }
                                    | ClientFrame::IssueSearch { .. }
                                    | ClientFrame::PullRequestWorkflowRuns { .. }
                                    | ClientFrame::PullRequestDeployments { .. }
                                | ClientFrame::PullRequestTimeline { .. }
                                | ClientFrame::PullRequestViewedFiles { .. }
                                    | ClientFrame::PullRequestDiff { .. }
                                    | ClientFrame::PullRequestDiffFileContents { .. }
                                    | ClientFrame::PullRequestLinkedThreads { .. }
                                    | ClientFrame::ThreadPullRequest { .. }
                            ) || matches!(&frame, ClientFrame::IssueWrite { input, .. } if !input.is_mutation()) {
                                // Every frame named above is a forge read with a reqId and read key, so the else only
                                // answers a frame that breaks that contract.
                                let (Ok(taken), Some(key), Some(read_req_id)) = (crate::forge::ws::take_read_frame(frame.clone()), frame.client_request_id(), req_id.as_deref()) else {
                                    error(&tx, None, req_id, "bad_frame", "not a valid forge read");
                                    continue;
                                };
                                if let Err(error) = app.host.reserve_read(key, taken.args()).await {
                                    send(&tx, HostFrame::command_err(read_req_id.to_owned(), error));
                                    continue;
                                }
                            }
                            if matches!(
                                frame,
                                ClientFrame::VcsCommits { .. }
                                    | ClientFrame::VcsDiff { .. }
                                    | ClientFrame::VcsPatch { .. }
                                    | ClientFrame::VcsDiffFileContents { .. }
                                    | ClientFrame::CheckpointRestore { .. }
                                    | ClientFrame::CheckpointRedo { .. }
                            ) {
                                error(&tx, None, req_id, &refusal.reason, &refusal.message);
                            } else if let ClientFrame::SubscribePullRequest { sub_id, .. }
                                | ClientFrame::SubscribeVcsStatus { sub_id, .. }
                                | ClientFrame::SubscribeVcsBranch { sub_id, .. }
                                | ClientFrame::SubscribeWorkspace { sub_id, .. }
                                | ClientFrame::SubscribeTerminal { sub_id, .. } = &frame
                            {
                                subs.remove(sub_id);
                                error(&tx, Some(sub_id.clone()), None, &refusal.reason, &refusal.message);
                            } else if matches!(frame, ClientFrame::TerminalInput { .. } | ClientFrame::TerminalResize { .. }) {
                                error(&tx, None, None, &refusal.reason, &refusal.message);
                            } else if let Some(req_id) = req_id {
                                send(&tx, HostFrame::command_err(req_id, refusal));
                            }
                            continue;
                        }
                        // Terminal frames (lane P3-T) and workspace frames (lane P3-F) are served by their
                        // modules, outside the command lock.
                        let frame = { let mut spawn_sub = |sub_id: String, handle: JoinHandle<()>, live: Option<Arc<AtomicBool>>| { subs.insert(sub_id,Sub::new(handle,None,live)); };
                            let Some(frame) = crate::terminal::ws::handle(frame, &app.host, &terminal_ctrl_tx, &mut terminal_conn, &mut spawn_sub) else { continue };
                            match crate::files::ws::handle(frame, &app.host, &terminal_ctrl_tx, &mut files_conn, &mut spawn_sub) { Some(frame) => frame, None => continue } };
                        // list_refs (lane R-REF, remote N7) is a git read: answered outside the command lock.
                        let frame = match crate::vcs_refs::take_frame(frame) {
                            Ok((req_id, machine, request)) => {
                                let (tx, host) = (tx.clone(), app.host.clone());
                                tokio::spawn(async move {
                                    send(
                                        &tx,
                                        crate::vcs_refs::reply_for_host(
                                            &*host, req_id, machine, request,
                                        )
                                        .await,
                                    )
                                });
                                continue;
                            }
                            Err(frame) => frame,
                        };
                        if matches!(frame, ClientFrame::LocateThread { .. }) {
                            let Ok(permit) = app.locate_slots.clone().try_acquire_owned() else {
                                send(&tx, locate_thread::busy(&*app.host, &frame).await);
                                continue;
                            };
                            let (tx, host, cache) = (tx.clone(), app.host.clone(), app.locate_cache.clone());
                            locate_tasks.spawn(async move {
                                let _permit = permit;
                                send(&tx, locate_thread::serve(host, cache, frame).await)
                            });
                            continue;
                        }
                        // search_threads (P5-S) is an index read: answered by the search module, outside the command lock.
                        let frame = match crate::search::ws::take_frame(frame) {
                            Ok(taken) => {
                                let Some(admitted) = search_gate.admit() else { send(&tx, crate::search::ws::busy(taken.req_id)); continue; };
                                let (tx, host) = (tx.clone(), app.host.clone());
                                tokio::spawn(async move {
                                    if let Some(_slot) = admitted.slot().await { send(&tx, crate::search::ws::serve(&*host, taken).await) }
                                });
                                continue;
                            }
                            Err(frame) => frame,
                        };
                        // The person's orchestration changes (P15-6: thread groups, force stop): answered through
                        // the MCP tool surface, outside the command lock.
                        let frame = match thread_groups::take_frame(frame) {
                            Ok(taken) => { let (tx, tools) = (tx.clone(), app.options.orchestration.clone()); tokio::spawn(async move { send(&tx, thread_groups::serve(tools.as_deref(), taken).await) }); continue; }
                            Err(frame) => frame,
                        };
                        // External job reads (external_jobs/1): from the job store and the cards, outside the command lock.
                        let frame = match external_jobs::take_frame(frame) {
                            Ok(read) => { let (tx, host, ui) = (tx.clone(), app.host.clone(), app.options.orchestration.clone()); tokio::spawn(async move { send(&tx, external_jobs::serve(&*host, ui.as_deref(), read).await) }); continue; }
                            Err(frame) => frame,
                        };
                        // Thread boards run outside the command lock. Scope new peer links to the phone.
                        let mut taken = Some(frame);
                        let Some(frame) = with_authority(&mut || remote_boards.route(taken.take()?, &app.host, &tx, &mut board_conn)) else { continue };
                        let frame = match board::take_frame(frame) {
                            Ok(taken) => { board::serve(app.board.as_ref(), app.host.clone(), &tx, &mut board_conn, taken, remote_boards.count()); continue; }
                            Err(frame) => frame,
                        };
                        // Codex lifecycle hook discovery and trust updates: served directly through WsHost,
                        // outside the command lock (remote-addressed frames were already forwarded above).
                        let frame = match codex_hooks::take_frame(frame) {
                            Ok(taken) => {
                                let (tx, host) = (tx.clone(), app.host.clone());
                                tokio::spawn(async move {
                                    let served = codex_hooks::serve(&*host, taken);
                                    send(&tx, if own_device { run_as_own_device(served).await } else { served.await })
                                });
                                continue;
                            }
                            Err(frame) => frame,
                        };
                        // Forge & Git status reads (P3-G): answered outside the command lock.
                        let frame = match crate::forge::ws::take_read_frame(frame) {
                            Ok(taken) => { let (tx, host) = (tx.clone(), app.host.clone()); tokio::spawn(async move { send(&tx, crate::forge::ws::serve_read(&*host, taken).await) }); continue; }
                            Err(frame) => frame,
                        };
                        if is_command(&frame) && !matches!(frame, ClientFrame::CloneProject { .. } | ClientFrame::CancelProjectClone { .. }) {
                            // A machine the UI shows keeps a warm thread stream (warm_thread.rs); the command itself
                            // still sets the Pen link interest below.
                            if let ClientFrame::SetMachineInterest { machine, level, .. } = &frame
                                && remote_thread::is_remote(&*app.host, Some(machine))
                                && let Some(dialer) = app.host.peer_dialer()
                            {
                                warm_thread::hold(&dialer, conn_id, machine, matches!(level, goat2_contracts::MachineInterest::Focus | goat2_contracts::MachineInterest::Visible));
                            }
                            let Some(req_id) = req_id else { error(&tx,None,None,"bad_frame","missing reqId"); continue; };
                            // A sent message is answered beside its thread's frames, not after a card sync.
                            let reply_lane = if matches!(frame, ClientFrame::SendInput { .. }) { &thread_tx } else { &tx };
                            let host=app.host.clone(); let tx=reply_lane.clone();
                            // refresh_providers: before the answer, every providers subscription
                            // this connection has at that moment sends the current list from its
                            // own task (the only sender of its frames, so a list never arrives
                            // after a newer one), so the client has it when the answer arrives.
                            let refresh = matches!(frame, ClientFrame::RefreshProviders { .. }).then(|| providers_subs.clone());
                            let git_progress: Option<crate::forge::git_actions::progress::GitActionProgressSink> =
                                match &frame {
                                    ClientFrame::GitRunAction { cwd, action, .. } => Some(
                                        make_bounded_git_progress_sink(
                                            tx.clone(),
                                            req_id.clone(),
                                            cwd.as_str().to_owned(),
                                            *action,
                                            None,
                                        ),
                                    ),
                                    _ => None,
                                };
                            let conn_alive = conn_alive.clone();
                            let authority = phone.as_ref().map(phone::PhoneSession::authority);
                            let from_phone = phone.is_some();
                            let job_ui = app.options.orchestration.clone();
                            // Removing the phone later has to find the answer it sent.
                            let answered_by = phone.as_ref().filter(|_| matches!(frame, ClientFrame::AnswerSecretRequest { .. })).and_then(phone::PhoneSession::plain_sender);
                            let machine_check_sender = matches!(frame, ClientFrame::MachineCheck { .. }).then(|| sealed_sender.clone());
                            let sealed_sender = matches!(frame, ClientFrame::OpenSecretIntake { .. } | ClientFrame::AnswerSecretEnvelope { .. } | ClientFrame::RemoteVault { .. })
                                .then(|| sealed_sender.clone());
                            let marked = own_device && remote_settings::needs_own_device(&frame);
                            let refused_pick = !own_device && matches!(&frame, ClientFrame::AnswerSecretRequest { answer, .. } if answer.picks_saved_item());
                            tokio::spawn(async move {
                                let run_cmd = async {
                                    let execute = async {
                                        // B-08: Settings > Bots > API is answered here (keys never reach the command path).
                                        if matches!(frame, ClientFrame::BotApi { .. }) { Box::pin(crate::bot_api_ws::command(&*host, frame)).await }
                                        else if matches!(frame, ClientFrame::MarkGroupRead { .. }) { Box::pin(super::project_pages_rollups::mark_group_read(&host, frame)).await }
                                        else if external_jobs::is_action(&frame) { Box::pin(external_jobs::command(&*host, job_ui.as_deref(), external_jobs::From { conn_id, conn_alive, phone: from_phone }, frame)).await }
                                        else if let Some(sender) = machine_check_sender { crate::machine_check_ws::command(host.phones().as_deref(), &sender, frame) }
                                        else if refused_pick { Err(crate::api::command_error(crate::api::Reason::NotAllowed, "a saved item can only be chosen in GOAT on this computer or on your own phone")) }
                                        else if let Some(sender) = sealed_sender { Box::pin(host.sealed_secret_command(sender, frame)).await }
                                        else if from_phone {
                                            let command = Box::pin(host.command_from_phone_connection(conn_id, conn_alive, frame));
                                            match answered_by { Some(sender) => sender.scope(command).await, None => command.await }
                                        }
                                        else { Box::pin(host.command_from_connection(conn_id, conn_alive, frame)).await }
                                    };
                                    if let Some(trace) = send_trace {
                                        crate::send_trace::ACTIVE.scope(trace, Box::pin(execute)).await
                                    } else {
                                        Box::pin(execute).await
                                    }
                                };
                                // This is the only place that knows it, and nothing that the command spawns has the mark.
                                let run_cmd = async move {
                                    if marked { run_as_own_device(Box::pin(run_cmd)).await } else { run_cmd.await }
                                };
                                // A phone's command carries the phone's live authority (GOAT 1 #3148): a message to
                                // another machine reads it again right before it leaves this host.
                                let run_cmd = async move {
                                    match authority {
                                        Some(authority) => authority.scope(run_cmd).await,
                                        None => run_cmd.await,
                                    }
                                };
                                let reply = if let Some(sink) = git_progress {
                                    crate::forge::git_actions::progress::ACTIVE_GIT_ACTION_PROGRESS
                                        .scope(sink, run_cmd)
                                        .await
                                } else {
                                    run_cmd.await
                                };
                                match reply {
                                    Ok(mut value) => {
                                        if let Some(item) = value.turn_item.as_deref_mut() {
                                            goat2_host_kit::genui_sanitize::sanitize_turn_item(item);
                                        }
                                        if from_phone {
                                            goat2_host_ports::scheduled_tasks::edit::strip_nonlocal_scheduled_task_fields(&mut value);
                                        }
                                        if let Some(subs) = refresh { flush_providers(&subs).await; }
                                        send(&tx,HostFrame::command_ok(req_id,value))
                                    }
                                    Err(e) => send(&tx,HostFrame::command_err(req_id,e)),
                                }
                            });
                            continue;
                        }
                        dispatch::dispatch(frame, FrameCx { app: &app, tx: &tx, thread_tx: &thread_tx, subs: &mut subs, push_policy: &push_policy, preview_sub_counts: &preview_sub_counts, live_view_queue: &live_view_queue, vcs_slots: &vcs_slots, find_slots: &find_slots, find_cancels: &mut find_cancels.0, relay_seq, providers_subs: &providers_subs, dismiss_forwarder: &mut dismiss_forwarder, conn_alive: &conn_alive, conn_id, phone: &phone, local_window }).await;
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            _ = async { if let Some(pause) = &app.pause { pause.resumed_or_tick().await } }, if paused => {
                if let Some(pause) = &app.pause { pause.note_side(terminal_rx.len() + terminal_ctrl_rx.len()); }
            }
            // Silent for the whole wait at the limit: this client does not answer pings, so it has no limit.
            () = tokio::time::sleep_until(flow.gives_up_at().into()), if full => flow.give_up(),
            next = lanes.next(), if !held => {
                let Some((out, lane)) = next else { break };
                // Not a frame (never counted in the queue): every frame before it is written.
                if out.is(AFTER_CARDS_SENT) { if !out.retired() { app.host.cards_caught_up(); } continue; }
                match write_queued(&mut sink, lane, &transport, out).await {
                    Written::Bytes(bytes) => if !count_written(&mut sink, &mut flow, bytes).await { break; },
                    Written::Dropped => {}
                    Written::Closed => break,
                }
            }
            // An ended subscription's terminal output or workspace frame is not written ([Sub]).
            // With a binary grant terminal output is S2: taken only while the credit window has room,
            // so a client that stops acknowledging makes the terminal streams wait (P9-1).
            Some((frame, live)) = terminal_rx.recv(transport.vt_chunk()), if !held && transport.vt_ready() => {
                if !retired(&live) {
                    let msg = match frame {
                        TerminalOutFrame::Output {
                            sub_id,
                            terminal_id,
                            epoch,
                            position,
                            seq,
                            gap,
                            reset,
                            data,
                        } if transport.terminal_ws_binary() => {
                            match crate::terminal::ws::binary::encode_terminal_output(
                                &sub_id,
                                &terminal_id,
                                epoch,
                                position,
                                transport.terminal_seq().then_some(seq),
                                gap,
                                reset,
                                &data,
                            ) {
                                Some(bytes) => Message::Binary(bytes.into()),
                                None => {
                                    let wire_bytes = crate::terminal::ws::binary::HEADER_LEN
                                        .saturating_add(sub_id.len())
                                        .saturating_add(terminal_id.len())
                                        .saturating_add(data.len());
                                    let refusal = over_cap_refusal(
                                        Some("terminal_output"),
                                        wire_bytes,
                                        Some(sub_id),
                                        None,
                                    );
                                    Message::Text(
                                        serde_json::to_string(&refusal)
                                            .expect("a refusal frame serializes")
                                            .into(),
                                    )
                                }
                            }
                        }
                        other => {
                            let (text, rest) = transport.fit_vt(other);
                            // The rest waits for credit like any other frame.
                            if let Some(rest) = rest {
                                terminal_rx.put_back((rest, live.clone()));
                            }
                            transport.outbound_vt(within_frame_cap(text))
                        }
                    };
                    let bytes = wire_len(&msg);
                    if sink.send(msg).await.is_err() || !count_written(&mut sink, &mut flow, bytes).await {
                        break;
                    }
                }
            }
            Some((value, live)) = terminal_ctrl_rx.recv(), if !held => {
                if retired(&live) { continue; }
                let text = within_frame_cap(value.to_string());
                let bytes = text.len();
                if sink.send(Message::Text(text.into())).await.is_err() || !count_written(&mut sink, &mut flow, bytes).await { break; }
            }
            () = async {
                if let Some(p) = phone.as_mut() {
                    p.wait_closed().await;
                }
            }, if phone.is_some() => {
                break;
            }
            () = phone::challenged(&mut challenge) => if !phone::send_ping(&mut sink, &challenge, flow.behind()).await { break; },
            state = live_access::changed(&mut live_access_rx) => {
                drop_unwatchable_previews(&mut subs, &tx, &state);
            }
            _ = timer.tick() => {
                let silence=last_seen.elapsed().saturating_sub(Duration::from_millis(app.host.stalled_ms_since(last_seen)));
                if silence >= silence_limit { break; }
                send(&thread_tx,HostFrame::Ping {at:util::now_rfc3339()});
            }
        }
    }
    // Every subscription's task stops with the connection ([Sub]).
    drop(remote_boards);
    drop(board_conn);
    drop(subs);
    if let (Some(seq), Some(relay)) = (relay_seq, app.host.screen_relay()) {
        relay.detach(seq);
    }
    if phone.is_some() {
        let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
    }
}

#[cfg(test)]
mod keep_awake_lease_tests {
    use super::*;

    #[test]
    fn pong_and_unfocused_presence_do_not_refresh_keep_awake_lease() {
        let pong: ClientFrame = serde_json::from_value(
            serde_json::json!({"type": "pong", "at": "2026-12-20T00:00:00Z"}),
        )
        .unwrap();
        assert!(!refreshes_keep_awake_lease(&pong));

        let bg_presence: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "set_client_presence",
            "seq": 1,
            "deviceKind": "mobile",
            "focused": false,
            "visible": true,
            "activeThreadIds": [],
            "voiceActive": false,
            "bannersDeliverable": true
        }))
        .unwrap();
        assert!(!refreshes_keep_awake_lease(&bg_presence));

        let fg_presence: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "set_client_presence",
            "seq": 2,
            "deviceKind": "mobile",
            "focused": true,
            "visible": true,
            "activeThreadIds": [],
            "voiceActive": false,
            "bannersDeliverable": true
        }))
        .unwrap();
        assert!(refreshes_keep_awake_lease(&fg_presence));

        let sub: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "subscribe_projects",
            "subId": "s1"
        }))
        .unwrap();
        assert!(refreshes_keep_awake_lease(&sub));
    }

    #[test]
    fn phone_policy_rejects_a_public_webhook_address_update() {
        let allowed = |patch: serde_json::Value| {
            let mut frame = serde_json::json!({
                "type": "update_settings", "reqId": "r1", "clientRequestId": "c1", "promptSuggestions": true
            });
            frame
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            phone::phone_frame_allowed_for_grant(
                &serde_json::from_value(frame).unwrap(),
                goat2_contracts::PhoneTrustLevel::Owner,
                &crate::phones::default_owner_scopes(),
            )
        };
        assert!(allowed(serde_json::json!({})));
        assert!(!allowed(
            serde_json::json!({"publicWebhookBaseUrl": "https://hooks.example.com"})
        ));
        assert!(!allowed(serde_json::json!({"publicWebhookBaseUrl": ""})));
    }

    #[test]
    fn phone_policy_rejects_keep_awake_display_update() {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r1",
            "clientRequestId": "c1",
            "keepAwakeDisplay": true
        }))
        .unwrap();
        assert!(!phone::phone_frame_allowed_for_grant(
            &frame,
            goat2_contracts::PhoneTrustLevel::Owner,
            &crate::phones::default_owner_scopes(),
        ));
    }
}
