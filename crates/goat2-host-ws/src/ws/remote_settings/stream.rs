//! Remote settings and providers streams over `/mesh/panel_stream`, with queued provider refreshes.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StreamKind {
    Settings,
    Providers,
}

async fn open_stream(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    path: &str,
) -> Result<(WebSocketStream<PeerIo>, crate::remote_links::PeerHello), ()> {
    let opened = dialer
        .open_rpc_stream(&machine.node_id)
        .await
        .map_err(|_| ())?;
    if opened.expect_device.as_deref() != Some(machine.node_id.as_str()) {
        return Err(());
    }
    let (mut socket, _) = tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        opened.stream,
        Some(ws_config()),
    )
    .await
    .map_err(|_| ())?;
    let hello = read_hello(
        &mut socket,
        &HelloCheck {
            expect_device: opened.expect_device,
        },
    )
    .await
    .map_err(|_| ())?;
    Ok((socket, hello))
}

async fn write_message(socket: &mut WebSocketStream<PeerIo>, msg: Message) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(10), socket.send(msg)).await,
        Ok(Ok(()))
    )
}

async fn write_text(socket: &mut WebSocketStream<PeerIo>, text: String) -> bool {
    // A phone's stream reads its authority again before every write to the other machine (GOAT 1 #3148, review r2
    // P2): a phone removed after the dial writes nothing more, and the stream ends.
    if !goat2_host_mesh::caller_authority::still_allowed() {
        return false;
    }
    write_message(socket, Message::Text(text.into())).await
}

fn fail_queued_refreshes(
    pending: &mut PendingRefreshes,
    refresh_rx: &mut Option<mpsc::UnboundedReceiver<StreamRefreshReq>>,
    err: &CommandError,
) {
    for (_, (reply, _)) in pending.drain() {
        let _ = reply.send(Err(Box::new(err.clone())));
    }
    if let Some(rx) = refresh_rx.as_mut() {
        rx.close();
        while let Ok(req) = rx.try_recv() {
            let _ = req.reply.send(Err(Box::new(err.clone())));
        }
    }
}

fn parse_stream_command_result(value: &Value, machine: &MachineRef) -> RefreshOutcome {
    let Some(ok) = value.get("ok").and_then(Value::as_bool) else {
        return Err(Box::new(invalid_settings_reply_error(machine)));
    };
    if ok {
        match value.get("value") {
            None | Some(Value::Null) => Ok(CommandValue::default()),
            Some(v) => serde_json::from_value::<CommandValue>(v.clone())
                .map_err(|_| Box::new(invalid_settings_reply_error(machine))),
        }
    } else {
        match value.get("error") {
            Some(v) => serde_json::from_value::<CommandError>(v.clone())
                .map_err(|_| Box::new(invalid_settings_reply_error(machine)))
                .and_then(|err| Err(Box::new(err))),
            None => Err(Box::new(invalid_settings_reply_error(machine))),
        }
    }
}

#[allow(clippy::too_many_arguments)] // reason: stream task takes owned handles for host, tx, subscription, refresh receiver, and optional OAuth relay
pub(super) async fn forward_settings_stream(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    sub_id: String,
    initial: ClientFrame,
    kind: StreamKind,
    mut refresh_rx: Option<mpsc::UnboundedReceiver<StreamRefreshReq>>,
    oauth_relay: Option<Arc<crate::provider_oauth_relay::ProviderOAuthRelay>>,
    local_ui: bool,
) {
    let mut pending_refreshes: PendingRefreshes = HashMap::new();
    let mut providers_frames_forwarded: u64 = 0;
    let fail = |code: &str, message: String| {
        error(&tx.unbounded(), Some(sub_id.clone()), None, code, message);
    };
    let offline = || format!("{} is offline or unreachable", machine_label(&machine));
    let Some(dialer) = host.peer_dialer() else {
        fail("remote_unreachable", offline());
        fail_queued_refreshes(
            &mut pending_refreshes,
            &mut refresh_rx,
            &remote_unreachable_error(&machine),
        );
        return;
    };
    let setup = async {
        let (cards, hello) = open_stream(&*dialer, &machine, PEER_CARDS_PATH)
            .await
            .map_err(|_| false)?;
        drop(cards);
        if !hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_REMOTE_SETTINGS)
        {
            return Err(true);
        }
        open_stream(&*dialer, &machine, PEER_PANEL_STREAM_PATH)
            .await
            .map_err(|_| false)
    };
    let (mut socket, hello) = match tokio::time::timeout(Duration::from_secs(10), setup).await {
        Ok(Ok(result))
            if result
                .1
                .hello
                .capabilities
                .iter()
                .any(|c| c == MESH_CAP_UI_REMOTE_SETTINGS) =>
        {
            result
        }
        Ok(Err(true)) => {
            let err = remote_outdated_error(&machine);
            fail("remote_outdated", err.message.clone());
            fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
            return;
        }
        _ => {
            let err = remote_unreachable_error(&machine);
            fail("remote_unreachable", err.message.clone());
            fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
            return;
        }
    };
    let actual_machine = hello.machine;
    let Ok(actual_machine_value) = serde_json::to_value(&actual_machine) else {
        let err = remote_unreachable_error(&machine);
        fail("remote_unreachable", err.message.clone());
        fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
        return;
    };
    let Ok(encoded) = serde_json::to_string(&initial) else {
        let err = remote_unreachable_error(&machine);
        fail("remote_unreachable", err.message.clone());
        fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
        return;
    };
    if !write_text(&mut socket, encoded).await {
        let err = remote_unreachable_error(&machine);
        fail("remote_unreachable", err.message.clone());
        fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
        return;
    }

    let mut terminal_err = remote_unreachable_error(&machine);
    let deadline = tokio::time::sleep(Duration::from_secs(75));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => {
                fail("remote_unreachable", offline());
                break;
            }
            req = async {
                match &mut refresh_rx {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            }, if refresh_rx.is_some() => {
                let Some(req) = req else {
                    refresh_rx = None;
                    continue;
                };
                if pending_refreshes.len() >= MAX_PENDING_STREAM_REFRESHES {
                    let _ = req.reply.send(Err(Box::new(CommandError {
                        code: AgentSurfaceErrorCode::Unavailable,
                        reason: "busy".to_owned(),
                        message: "too many concurrent provider refreshes on this stream".to_owned(),
                        retryable: true,
                        details: None,
                    })));
                    continue;
                }
                let Ok(encoded) = serde_json::to_string(&req.frame) else {
                    let _ = req.reply.send(Err(Box::new(command_error(
                        Reason::Internal,
                        "failed to serialize remote refresh request",
                    ))));
                    continue;
                };
                if !write_text(&mut socket, encoded).await {
                    let _ = req.reply.send(Err(Box::new(remote_unreachable_error(&machine))));
                    fail("remote_unreachable", offline());
                    break;
                }
                pending_refreshes.insert(req.req_id, (req.reply, providers_frames_forwarded));
            }
            incoming = socket.next() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Ping(payload))) => {
                        if !write_message(&mut socket, Message::Pong(payload)).await {
                            fail("remote_unreachable", offline());
                            break;
                        }
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                        continue;
                    }
                    Some(Ok(Message::Pong(_))) => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                        continue;
                    }
                    _ => {
                        fail("remote_unreachable", offline());
                        break;
                    }
                };
                let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
                    fail("remote_unreachable", offline());
                    break;
                };
                let frame_type = value.get("type").and_then(Value::as_str).unwrap_or("");
                if frame_type == "ping" {
                    let at = value.get("at").and_then(Value::as_str).unwrap_or("");
                    if !write_text(&mut socket, serde_json::json!({"type":"pong", "at":at}).to_string()).await {
                        fail("remote_unreachable", offline());
                        break;
                    }
                    deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                    continue;
                }
                if kind == StreamKind::Providers && frame_type == "command_result" {
                    let Some(reply_req_id) = value.get("reqId").and_then(Value::as_str) else {
                        terminal_err = invalid_settings_reply_error(&machine);
                        fail("remote_unreachable", offline());
                        break;
                    };
                    let Some((reply_tx, sent_seq)) = pending_refreshes.remove(reply_req_id) else {
                        terminal_err = invalid_settings_reply_error(&machine);
                        fail("remote_unreachable", offline());
                        break;
                    };
                    let parsed = match parse_stream_command_result(&value, &machine) {
                        Ok(cmd_val) if providers_frames_forwarded > sent_seq => Ok(cmd_val),
                        Ok(_) => Err(Box::new(invalid_settings_reply_error(&machine))),
                        Err(err) => Err(err),
                    };
                    let _ = reply_tx.send(parsed);
                    deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                    continue;
                }
                let allowed = match kind {
                    StreamKind::Settings => matches!(frame_type, "settings" | "error"),
                    StreamKind::Providers => matches!(frame_type, "providers" | "error"),
                };
                if !allowed {
                    fail("remote_unreachable", offline());
                    break;
                }
                let frame_sub = value.get("subId").and_then(Value::as_str);
                if frame_type != "error" && frame_sub != Some(sub_id.as_str()) {
                    fail("remote_unreachable", offline());
                    break;
                }
                if frame_type == "error" && frame_sub.is_some() && frame_sub != Some(sub_id.as_str()) {
                    continue;
                }
                let terminal_error = frame_type == "error" && frame_sub == Some(sub_id.as_str());
                if terminal_error && value.get("code").and_then(Value::as_str) == Some("not_allowed") {
                    terminal_err = command_error(
                        Reason::NotAllowed,
                        value
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("Peer is not permitted to manage settings on this machine"),
                    );
                }
                let is_providers = frame_type == "providers";
                let should_tag_machine = matches!(frame_type, "settings" | "providers");
                if is_providers && let Some(relay) = oauth_relay.as_ref() {
                    relay.sync_providers_frame_json(
                        Arc::clone(&host),
                        &actual_machine,
                        &mut value,
                        local_ui,
                    );
                }
                if should_tag_machine
                    && let Some(obj) = value.as_object_mut()
                {
                    obj.insert("machine".to_owned(), actual_machine_value.clone());
                }
                deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                tx.wait_drained().await;
                send(&tx.unbounded(), value);
                tx.burst_done();
                if is_providers {
                    providers_frames_forwarded = providers_frames_forwarded.wrapping_add(1);
                }
                if terminal_error {
                    break;
                }
            }
        }
    }
    fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &terminal_err);
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
}
