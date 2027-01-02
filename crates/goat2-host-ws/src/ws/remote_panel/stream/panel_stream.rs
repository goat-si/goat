//! Live remote panel streams over `/mesh/panel_stream`: dialing, writes and the forwarding loop.

use super::*;

/// How long a remote preview may go without a sign of life from its machine (frames or its 1 s
/// keepalive ping) before this host wipes the picture and ends the stream.
pub(in crate::ws::remote_panel) const PREVIEW_SILENCE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
pub(in crate::ws::remote_panel) enum StreamKind {
    Terminal,
    Workspace,
    PullRequest,
    VcsStatus,
    VcsBranch,
    /// Live desktop preview frames (ui_remote_panels.preview/1).
    Preview,
    /// Live browser preview frames (ui_remote_panels.browser_preview/1).
    BrowserPreview,
}

pub(in crate::ws::remote_panel) enum OpenPanelError {
    Forbidden,
    Transport,
}

pub(in crate::ws::remote_panel) async fn open_panel_stream_detailed(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    path: &str,
) -> Result<(WebSocketStream<PeerIo>, crate::remote_links::PeerHello), OpenPanelError> {
    let opened = dialer
        .open_rpc_stream(&machine.node_id)
        .await
        .map_err(|_| OpenPanelError::Transport)?;
    if opened.expect_device.as_deref() != Some(machine.node_id.as_str()) {
        return Err(OpenPanelError::Transport);
    }
    let (mut socket, _) = match tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        opened.stream,
        Some(ws_config()),
    )
    .await
    {
        Ok(pair) => pair,
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) if resp.status().as_u16() == 403 => {
            return Err(OpenPanelError::Forbidden);
        }
        Err(_) => return Err(OpenPanelError::Transport),
    };
    let hello = read_hello(
        &mut socket,
        &HelloCheck {
            expect_device: opened.expect_device,
        },
    )
    .await
    .map_err(|_| OpenPanelError::Transport)?;
    Ok((socket, hello))
}

pub(in crate::ws::remote_panel) async fn write_message(
    socket: &mut WebSocketStream<PeerIo>,
    msg: Message,
) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(10), socket.send(msg)).await,
        Ok(Ok(()))
    )
}

/// A write that, when `bounded` (a live preview), gives up at `at`: the stream then counts as lost.
async fn within(
    bounded: bool,
    at: tokio::time::Instant,
    write: impl std::future::Future<Output = bool>,
) -> bool {
    if bounded {
        tokio::time::timeout_at(at, write).await.unwrap_or(false)
    } else {
        write.await
    }
}

pub(in crate::ws::remote_panel) async fn write_text(
    socket: &mut WebSocketStream<PeerIo>,
    text: String,
) -> bool {
    // A phone's stream reads its authority again before every write to the other machine (GOAT 1 #3148, review r2
    // P2): a phone removed after the dial writes nothing more, and the stream ends.
    if !goat2_host_mesh::caller_authority::still_allowed() {
        return false;
    }
    write_message(socket, Message::Text(text.into())).await
}

pub(in crate::ws::remote_panel) fn is_terminal_stream_error(
    kind: StreamKind,
    code: Option<&str>,
) -> bool {
    if code == Some("payload_too_large") {
        return false;
    }
    if matches!(kind, StreamKind::PullRequest) {
        // Local `serve_pull_request_subscription` keeps the lease open across transient poll
        // errors (`rate_limited`, `timeout`, `busy`, `not_available`, `internal`, etc.); only
        // stop forwarding on permanent setup/validation rejections.
        return matches!(code, Some("thread_not_found" | "not_allowed" | "bad_frame"));
    }
    if matches!(kind, StreamKind::VcsStatus | StreamKind::VcsBranch) {
        // Keep VCS subscriptions open across transient refresh errors; stop on permanent
        // setup/validation rejections, including a folder that has no repository to watch.
        return matches!(
            code,
            Some(
                "thread_not_found"
                    | "not_allowed"
                    | "bad_frame"
                    | "not_available"
                    | "invalid_request"
            )
        );
    }
    true
}

pub(super) fn extract_live_view_req_id(frame: &ClientFrame) -> Option<&str> {
    match frame {
        ClientFrame::LiveViewTakeControl { req_id, .. }
        | ClientFrame::LiveViewReleaseControl { req_id, .. }
        | ClientFrame::LiveViewInput { req_id, .. }
        | ClientFrame::LiveViewNavigate { req_id, .. } => Some(req_id.as_str()),
        _ => None,
    }
}

fn is_allowed_remote_live_view_value(
    value: Option<&CommandValue>,
    expected_thread: &ThreadId,
) -> bool {
    let Some(val) = value else {
        return true;
    };
    let mut stripped = val.clone();
    let control_ok = stripped
        .live_view_control
        .take()
        .is_none_or(|ctrl| ctrl.thread_id == *expected_thread);
    let _ = stripped.live_view_input.take();
    control_ok && stripped == CommandValue::default()
}

pub(super) enum StreamCommands {
    Terminal {
        queue: mpsc::Receiver<ClientFrame>,
        pending_resize: Arc<Mutex<Option<ClientFrame>>>,
        resize_notify: Arc<Notify>,
    },
    Workspace(watch::Receiver<Option<ClientFrame>>),
    Preview {
        queue: mpsc::Receiver<ClientFrame>,
        priority_release: Arc<Mutex<Option<ClientFrame>>>,
        priority_notify: Arc<Notify>,
    },
}

impl StreamCommands {
    pub(super) async fn recv(&mut self) -> Option<ClientFrame> {
        match self {
            Self::Terminal {
                queue,
                pending_resize,
                resize_notify,
            } => loop {
                let notified = resize_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if let Some(frame) = pending_resize
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .take()
                {
                    return Some(frame);
                }
                tokio::select! {
                    biased;
                    () = &mut notified => continue,
                    cmd = queue.recv() => return cmd,
                }
            },
            Self::Workspace(rx) => loop {
                if rx.changed().await.is_err() {
                    return None;
                }
                if let Some(frame) = rx.borrow_and_update().clone() {
                    return Some(frame);
                }
            },
            Self::Preview {
                queue,
                priority_release,
                priority_notify,
            } => loop {
                let notified = priority_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if let Some(frame) = priority_release
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .take()
                {
                    return Some(frame);
                }
                tokio::select! {
                    biased;
                    () = &mut notified => continue,
                    cmd = queue.recv() => return cmd,
                }
            },
        }
    }

    fn drain_live_view_req_ids(&mut self, pending_reqs: &mut HashSet<String>) {
        if let Self::Preview {
            queue,
            priority_release,
            ..
        } = self
        {
            if let Some(cmd) = priority_release
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
                && let Some(req_id) = extract_live_view_req_id(&cmd)
            {
                pending_reqs.insert(req_id.to_owned());
            }
            while let Ok(cmd) = queue.try_recv() {
                if let Some(req_id) = extract_live_view_req_id(&cmd) {
                    pending_reqs.insert(req_id.to_owned());
                }
            }
        }
    }
}

fn drain_failed_live_view_reqs(
    tx: &Tx,
    pending_reqs: &mut HashSet<String>,
    commands: &mut Option<StreamCommands>,
    subscribed_thread_id: Option<&ThreadId>,
    machine: &MachineRef,
    kind: StreamKind,
    (code, message): (&str, &str),
) {
    if !matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview) {
        return;
    }
    if let Some(cmds) = commands.as_mut() {
        cmds.drain_live_view_req_ids(pending_reqs);
    }
    let unbounded = tx.unbounded();
    for req_id in pending_reqs.drain() {
        send(
            &unbounded,
            HostFrame::command_err(
                req_id,
                CommandError {
                    code: AgentSurfaceErrorCode::Unavailable,
                    reason: code.to_owned(),
                    message: message.to_owned(),
                    retryable: false,
                    details: None,
                },
            ),
        );
    }
    if let Some(tid) = subscribed_thread_id {
        send(
            &unbounded,
            HostFrame::LiveViewControlChanged {
                control: LiveViewControlState {
                    thread_id: tid.clone(),
                    surface: match kind {
                        StreamKind::BrowserPreview => PreviewFrameSurface::Browser,
                        _ => PreviewFrameSurface::Desktop,
                    },
                    tab_id: None,
                    controller: LiveViewController::None,
                    can_operate: false,
                    generation: 0,
                    viewport_width: None,
                    viewport_height: None,
                },
                machine: Some(machine.clone()),
            },
        );
    }
}

fn extract_initial_sub_id(frame: &ClientFrame) -> &str {
    match frame {
        ClientFrame::SubscribeTerminal { sub_id, .. }
        | ClientFrame::SubscribeWorkspace { sub_id, .. }
        | ClientFrame::SubscribePreviewFrames { sub_id, .. }
        | ClientFrame::SubscribePullRequest { sub_id, .. }
        | ClientFrame::SubscribeVcsStatus { sub_id, .. }
        | ClientFrame::SubscribeVcsBranch { sub_id, .. } => sub_id.as_str(),
        _ => "",
    }
}

fn take_initial_sub_id(frame: ClientFrame) -> String {
    match frame {
        ClientFrame::SubscribeTerminal { sub_id, .. }
        | ClientFrame::SubscribeWorkspace { sub_id, .. }
        | ClientFrame::SubscribePreviewFrames { sub_id, .. }
        | ClientFrame::SubscribePullRequest { sub_id, .. }
        | ClientFrame::SubscribeVcsStatus { sub_id, .. }
        | ClientFrame::SubscribeVcsBranch { sub_id, .. } => sub_id,
        _ => String::new(),
    }
}

pub(super) async fn forward_panel_stream(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    initial: ClientFrame,
    mut commands: Option<StreamCommands>,
    kind: StreamKind,
) {
    // A remote preview fails closed: on any loss of the stream this host first wipes the picture
    // (Private, its gate closed) before the error, and B must show life (its 1 s preview keepalive)
    // within PREVIEW_SILENCE or the stream counts as lost.
    let subscribed_thread_id = match &initial {
        ClientFrame::SubscribePreviewFrames { thread_id, .. } => Some(thread_id.clone()),
        _ => None,
    };
    let preview = match (&kind, &subscribed_thread_id) {
        (StreamKind::Preview | StreamKind::BrowserPreview, Some(thread_id)) => {
            Some(crate::ws::PreviewRelay::new(
                extract_initial_sub_id(&initial).to_owned(),
                thread_id.clone(),
            ))
        }
        _ => None,
    };
    let mut pending_control_reqs: HashSet<String> = HashSet::new();
    let silence = if preview.is_some() {
        PREVIEW_SILENCE
    } else {
        Duration::from_secs(75)
    };
    // A preview's every wait in the loop ends by its silence deadline (fail closed on expiry).
    let bounded = preview.is_some();
    let fail = |sub_id_str: &str,
                code: &str,
                message: String,
                pending_reqs: &mut HashSet<String>,
                cmds: &mut Option<StreamCommands>| {
        if let Some(relay) = preview.as_ref() {
            relay.fail_closed(&tx.unbounded());
        }
        drain_failed_live_view_reqs(
            &tx,
            pending_reqs,
            cmds,
            subscribed_thread_id.as_ref(),
            &machine,
            kind,
            (code, &message),
        );
        error(
            &tx.unbounded(),
            Some(sub_id_str.to_owned()),
            None,
            code,
            message,
        );
    };
    let offline = || format!("{} is offline or unreachable", machine_label(&machine));
    let Some(dialer) = host.peer_dialer() else {
        fail(
            extract_initial_sub_id(&initial),
            "remote_unreachable",
            offline(),
            &mut pending_control_reqs,
            &mut commands,
        );
        return;
    };
    // One dial: the panel stream's own hello says whether the owner serves remote panels (and,
    // for live preview or live VCS status/branch streaming, its specific cap).
    let capability = match kind {
        StreamKind::Preview => MESH_CAP_UI_REMOTE_PREVIEW,
        StreamKind::BrowserPreview => MESH_CAP_UI_REMOTE_BROWSER_PREVIEW,
        StreamKind::VcsStatus | StreamKind::VcsBranch => MESH_CAP_UI_REMOTE_VCS_STATUS,
        _ => MESH_CAP_UI_REMOTE_PANELS,
    };
    let setup = open_capable(&*dialer, &machine, PEER_PANEL_STREAM_PATH, capability);
    let (mut socket, panel_hello, peer_supports_live_control, peer_supports_browser_navigate) =
        match tokio::time::timeout(Duration::from_secs(10), setup).await {
            Ok(Ok(opened))
                if matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                    || opened
                        .hello
                        .hello
                        .capabilities
                        .iter()
                        .any(|c| c == MESH_CAP_UI_REMOTE_PANELS) =>
            {
                let supports_ctrl = opened
                    .hello
                    .hello
                    .capabilities
                    .iter()
                    .any(|c| c == MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL);
                let supports_nav = opened
                    .hello
                    .hello
                    .capabilities
                    .iter()
                    .any(|c| c == MESH_CAP_UI_REMOTE_BROWSER_NAVIGATE);
                (opened.socket, opened.hello, supports_ctrl, supports_nav)
            }
            Ok(Ok(_)) | Ok(Err(OpenRefusal::Outdated)) => {
                let what = match kind {
                    StreamKind::BrowserPreview => "its live browser preview",
                    StreamKind::Preview => "its live preview",
                    _ => "remote Files, terminal and Git",
                };
                fail(
                    extract_initial_sub_id(&initial),
                    "remote_outdated",
                    format!(
                        "{} runs an older GOAT 2; update it to use {what}",
                        machine_label(&machine)
                    ),
                    &mut pending_control_reqs,
                    &mut commands,
                );
                return;
            }
            _ => {
                fail(
                    extract_initial_sub_id(&initial),
                    "remote_unreachable",
                    offline(),
                    &mut pending_control_reqs,
                    &mut commands,
                );
                return;
            }
        };
    let Ok(encoded) = serde_json::to_string(&initial) else {
        fail(
            extract_initial_sub_id(&initial),
            "remote_unreachable",
            offline(),
            &mut pending_control_reqs,
            &mut commands,
        );
        return;
    };
    let sub_id = take_initial_sub_id(initial);
    let initial_deadline = tokio::time::Instant::now() + silence;
    if !within(bounded, initial_deadline, write_text(&mut socket, encoded)).await {
        fail(
            &sub_id,
            "remote_unreachable",
            offline(),
            &mut pending_control_reqs,
            &mut commands,
        );
        return;
    }
    let deadline = tokio::time::sleep(silence);
    tokio::pin!(deadline);
    // Outbound UI frame parked while `tx` drains below half cap, so `wait_drained()` never
    // head-of-line blocks `commands.recv()` (e.g. Ctrl+C) or `deadline`.
    let mut pending_out: Option<(Value, bool)> = None;
    loop {
        tokio::select! {
            biased;
            _ = &mut deadline => {
                fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                break;
            }
            cmd = async {
                match &mut commands {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            }, if commands.is_some() => {
                let Some(cmd) = cmd else {
                    commands = None;
                    continue;
                };
                if matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                    && let Some(req_id) = extract_live_view_req_id(&cmd)
                {
                    let is_navigate = matches!(cmd, ClientFrame::LiveViewNavigate { .. });
                    let supported = if is_navigate {
                        peer_supports_browser_navigate
                    } else {
                        peer_supports_live_control
                    };
                    if !supported {
                        let what = if is_navigate {
                            "open or navigate its remote browser"
                        } else {
                            "control its live view"
                        };
                        send(
                            &tx.unbounded(),
                            HostFrame::command_err(
                                req_id.to_owned(),
                                CommandError {
                                    code: AgentSurfaceErrorCode::Unavailable,
                                    reason: "remote_outdated".into(),
                                    message: format!(
                                        "{} runs an older GOAT 2; update it to {what}",
                                        machine_label(&machine)
                                    ),
                                    retryable: false,
                                    details: None,
                                },
                            ),
                        );
                        continue;
                    }
                    pending_control_reqs.insert(req_id.to_owned());
                }
                let Ok(encoded) = serde_json::to_string(&cmd) else { continue };
                if !within(bounded, deadline.deadline(), write_text(&mut socket, encoded)).await {
                    fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                    break;
                }
            }
            () = tx.wait_drained(), if pending_out.is_some() => {
                if let Some((value, terminal_error)) = pending_out.take() {
                    send(&tx.unbounded(), value);
                    tx.burst_done();
                    if terminal_error {
                        break;
                    }
                }
            }
            incoming = socket.next(), if pending_out.is_none() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Ping(payload))) => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + silence);
                        if !within(bounded, deadline.deadline(), write_message(&mut socket, Message::Pong(payload))).await {
                            fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                            break;
                        }
                        continue;
                    }
                    Some(Ok(Message::Pong(_))) => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + silence);
                        continue;
                    }
                    _ => {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    }
                };
                let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
                    fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                    break;
                };
                let frame_type = value.get("type").and_then(Value::as_str).unwrap_or("");
                if frame_type == "ping" {
                    let at = value.get("at").and_then(Value::as_str).unwrap_or("");
                    deadline.as_mut().reset(tokio::time::Instant::now() + silence);
                    let pong = write_text(&mut socket, serde_json::json!({"type":"pong", "at":at}).to_string());
                    if !within(bounded, deadline.deadline(), pong).await {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    }
                    continue;
                }
                let allowed = match kind {
                    StreamKind::Terminal => {
                        matches!(frame_type, "terminal_output" | "terminal_exited" | "terminal_resized" | "terminal_status" | "terminal_resume" | "error")
                    }
                    StreamKind::Workspace => matches!(frame_type, "workspace_watching" | "workspace_changed" | "error"),
                    StreamKind::PullRequest => matches!(frame_type, "pull_request_changed" | "error"),
                    StreamKind::VcsStatus => matches!(frame_type, "vcs_status_changed" | "error"),
                    StreamKind::VcsBranch => matches!(frame_type, "vcs_branch_changed" | "error"),
                    StreamKind::Preview | StreamKind::BrowserPreview => matches!(
                        frame_type,
                        "preview_frame" | "command_result" | "live_view_control_changed" | "error"
                    ),
                };
                if !allowed {
                    fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                    break;
                }
                let frame_sub = value.get("subId").and_then(Value::as_str);
                let unsubscribed_control_reply =
                    matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                        && matches!(frame_type, "command_result" | "live_view_control_changed");
                if frame_type != "error"
                    && !unsubscribed_control_reply
                    && frame_sub != Some(sub_id.as_str())
                {
                    fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                    break;
                }
                if frame_type == "error" && frame_sub.is_some() && frame_sub != Some(sub_id.as_str()) {
                    continue;
                }
                let terminal_error = frame_type == "error"
                    && frame_sub == Some(sub_id.as_str())
                    && is_terminal_stream_error(kind, value.get("code").and_then(Value::as_str));
                let is_vcs_frame = matches!(frame_type, "vcs_status_changed" | "vcs_branch_changed");
                let is_preview_frame = frame_type == "preview_frame";
                let is_command_result = frame_type == "command_result";
                let is_control_changed = frame_type == "live_view_control_changed";
                if is_vcs_frame
                    && let Some(obj) = value.as_object_mut()
                    && let Ok(machine_val) = serde_json::to_value(&panel_hello.machine)
                {
                    obj.insert("machine".to_owned(), machine_val);
                }
                deadline.as_mut().reset(tokio::time::Instant::now() + silence);
                if matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                    && is_command_result
                {
                    let Ok(frame) = serde_json::from_value::<HostFrame>(value) else {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    let HostFrame::CommandResult {
                        ref req_id,
                        ok,
                        ref value,
                        ..
                    } = frame
                    else {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    let Some(expected_tid) = subscribed_thread_id.as_ref() else {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    if !pending_control_reqs.remove(req_id)
                        || (ok && !is_allowed_remote_live_view_value(value.as_ref(), expected_tid))
                    {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    }
                    send(&tx.unbounded(), frame);
                    tx.burst_done();
                    continue;
                }
                if matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                    && is_control_changed
                {
                    let Ok(frame) = serde_json::from_value::<HostFrame>(value) else {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    let HostFrame::LiveViewControlChanged { control, .. } = frame else {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    if subscribed_thread_id.as_ref() != Some(&control.thread_id) {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    }
                    send(
                        &tx.unbounded(),
                        HostFrame::LiveViewControlChanged {
                            control,
                            machine: Some(panel_hello.machine.clone()),
                        },
                    );
                    tx.burst_done();
                    continue;
                }
                if let Some(relay) = preview.as_ref()
                    && is_preview_frame
                {
                    // Never queue pictures: the slot keeps the newest event only, and any refusal
                    // from the owner (Paused, Private, Stopped, ...) closes the gate first, so a
                    // queued JPEG from before it is dropped here too. One whose write has begun ends first.
                    let Ok(frame) = serde_json::from_value::<HostFrame>(value) else {
                        fail(&sub_id, "remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    relay.put(&tx.unbounded(), frame);
                    continue;
                }
                // A preview never waits on this host's queue: its few non-picture frames (errors) are
                // small, and waiting here would stop the silence limit from being watched.
                // Non-preview streams park the frame in `pending_out` and wait in the outer select
                // so `commands.recv()` (e.g. Ctrl+C) and `deadline` are never HoL-blocked.
                if !bounded && !tx.has_burst_room() {
                    pending_out = Some((value, terminal_error));
                    continue;
                }
                send(&tx.unbounded(), value);
                tx.burst_done();
                if terminal_error {
                    break;
                }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
}
