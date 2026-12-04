//! Sending-host UI socket bridge for machine-scoped settings and provider frames
//! (`MESH_CAP_UI_REMOTE_SETTINGS`, `PeerRpcBody::UiSettings`, and `/mesh/panel_stream`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, CommandValue, HostFrame, MachineRef, ServerProviderEntry};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use goat2_host_peer::remote_settings::settings_machine;

use crate::api::{Reason, command_error};
use crate::mcp::remote_dispatch::PeerDialer;
use crate::remote_links::{HelloCheck, read_hello, ws_config};
use crate::ws::peer::{
    MESH_CAP_UI_REMOTE_SETTINGS, PEER_CARDS_PATH, PEER_PANEL_STREAM_PATH, PeerIo,
};
use crate::ws::{Sub, Tx, WsHost, error, send};

type RemoteProvidersPush = (Vec<ServerProviderEntry>, bool, oneshot::Sender<()>);
type RemoteProvidersSubs =
    Arc<Mutex<HashMap<String, (String, mpsc::UnboundedSender<RemoteProvidersPush>)>>>;

/// Per-UI-connection remote settings/provider subscription registry.
#[derive(Default)]
pub(crate) struct RemoteSettingsConn {
    providers_subs: RemoteProvidersSubs,
}

impl RemoteSettingsConn {
    pub(crate) fn unsubscribe(&mut self, sub_id: &str) {
        self.providers_subs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(sub_id);
    }
}

fn machine_label(machine: &MachineRef) -> &str {
    let name = machine.name.trim();
    if name.is_empty() {
        &machine.node_id
    } else {
        name
    }
}

fn clear_reused_local_sub(conn: &mut RemoteSettingsConn, frame: &ClientFrame) {
    if let ClientFrame::SubscribeProviders { sub_id, .. }
    | ClientFrame::SubscribeSettings { sub_id, .. } = frame
    {
        conn.unsubscribe(sub_id);
    }
}

/// Intercepts remote-addressed settings and provider frames on the UI socket.
/// Returns `None` if handled, or `Some(frame)` for local processing.
pub(in crate::ws) fn handle_ui_frame(
    frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut RemoteSettingsConn,
    subs: &mut HashMap<String, Sub>,
) -> Option<ClientFrame> {
    if let ClientFrame::Unsubscribe { ref sub_id } = frame {
        conn.unsubscribe(sub_id);
        return Some(frame);
    }
    let Some(machine) = settings_machine(&frame).cloned() else {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    };
    if !crate::ws::remote_thread::is_remote(&**host, Some(&machine)) {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    }

    match frame {
        ClientFrame::SubscribeSettings { sub_id, .. } => {
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let initial = ClientFrame::SubscribeSettings {
                sub_id: id.clone(),
                machine: None,
            };
            let handle = tokio::spawn(async move {
                forward_settings_stream(
                    host,
                    sub_tx,
                    machine,
                    id,
                    initial,
                    StreamKind::Settings,
                    None,
                )
                .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        ClientFrame::SubscribeProviders { sub_id, .. } => {
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let (push_tx, push_rx) = mpsc::unbounded_channel();
            conn.providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(sub_id.clone(), (machine.node_id.clone(), push_tx));
            let cleanup_map = conn.providers_subs.clone();
            let cleanup_sub_id = sub_id.clone();
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let initial = ClientFrame::SubscribeProviders {
                sub_id: id.clone(),
                machine: None,
            };
            let handle = tokio::spawn(async move {
                forward_settings_stream(
                    host,
                    sub_tx,
                    machine,
                    id,
                    initial,
                    StreamKind::Providers,
                    Some(push_rx),
                )
                .await;
                cleanup_map
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&cleanup_sub_id);
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        other => {
            let req_id = match &other {
                ClientFrame::UpdateSettings { req_id, .. }
                | ClientFrame::SetProviderInstance { req_id, .. }
                | ClientFrame::DeleteProviderInstance { req_id, .. }
                | ClientFrame::RefreshProviders { req_id, .. } => req_id.clone(),
                _ => return Some(other),
            };
            let refresh_subs = matches!(other, ClientFrame::RefreshProviders { .. })
                .then(|| conn.providers_subs.clone());
            let (host, tx) = (host.clone(), tx.clone());
            let boxed = Box::new(other);
            tokio::spawn(async move {
                forward_unary(host, tx, machine, req_id, boxed, refresh_subs).await;
            });
            None
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProvidersRefreshReply {
    providers: Vec<ServerProviderEntry>,
    #[serde(default)]
    provider_handoff: bool,
}

async fn flush_remote_providers(
    subs: &RemoteProvidersSubs,
    node_id: &str,
    providers: Vec<ServerProviderEntry>,
    provider_handoff: bool,
) {
    let targets: Vec<mpsc::UnboundedSender<RemoteProvidersPush>> = subs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .filter(|(nid, _)| nid == node_id)
        .map(|(_, tx)| tx.clone())
        .collect();
    for sender in targets {
        let (done_tx, done_rx) = oneshot::channel();
        if sender
            .send((providers.clone(), provider_handoff, done_tx))
            .is_ok()
        {
            let _ = tokio::time::timeout(Duration::from_secs(2), done_rx).await;
        }
    }
}

async fn forward_unary(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    req_id: String,
    frame: Box<ClientFrame>,
    refresh_subs: Option<RemoteProvidersSubs>,
) {
    match Box::pin(host.remote_settings_rpc(&machine, *frame)).await {
        Ok((value, actual_machine)) => {
            if let Some(subs) = refresh_subs {
                if let Ok(reply) = serde_json::from_value::<ProvidersRefreshReply>(value) {
                    flush_remote_providers(
                        &subs,
                        &actual_machine.node_id,
                        reply.providers,
                        reply.provider_handoff,
                    )
                    .await;
                }
                send(&tx, HostFrame::command_ok(req_id, CommandValue::default()));
            } else {
                match serde_json::from_value::<CommandValue>(value) {
                    Ok(cmd_val) => send(&tx, HostFrame::command_ok(req_id, cmd_val)),
                    Err(_) => send(
                        &tx,
                        HostFrame::command_err(
                            req_id,
                            command_error(
                                Reason::Internal,
                                format!(
                                    "{} returned an invalid settings response",
                                    machine_label(&machine)
                                ),
                            ),
                        ),
                    ),
                }
            }
        }
        Err(err) => send(&tx, HostFrame::command_err(req_id, err)),
    }
}

#[derive(Clone, Copy)]
enum StreamKind {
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
    write_message(socket, Message::Text(text.into())).await
}

async fn forward_settings_stream(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    sub_id: String,
    initial: ClientFrame,
    kind: StreamKind,
    mut push_rx: Option<mpsc::UnboundedReceiver<RemoteProvidersPush>>,
) {
    let fail = |code: &str, message: String| {
        error(&tx.unbounded(), Some(sub_id.clone()), None, code, message);
    };
    let offline = || format!("{} is offline or unreachable", machine_label(&machine));
    let Some(dialer) = host.peer_dialer() else {
        fail("remote_unreachable", offline());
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
            fail(
                "remote_outdated",
                format!(
                    "{} runs an older GOAT 2; update it to change its settings",
                    machine_label(&machine)
                ),
            );
            return;
        }
        _ => {
            fail("remote_unreachable", offline());
            return;
        }
    };
    let actual_machine = hello.machine;
    let Ok(actual_machine_value) = serde_json::to_value(&actual_machine) else {
        fail("remote_unreachable", offline());
        return;
    };
    let Ok(encoded) = serde_json::to_string(&initial) else {
        fail("remote_unreachable", offline());
        return;
    };
    if !write_text(&mut socket, encoded).await {
        fail("remote_unreachable", offline());
        return;
    }

    let deadline = tokio::time::sleep(Duration::from_secs(75));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => {
                fail("remote_unreachable", offline());
                break;
            }
            push = async {
                match &mut push_rx {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            }, if push_rx.is_some() => {
                let Some((providers, provider_handoff, done)) = push else {
                    push_rx = None;
                    continue;
                };
                send(
                    &tx.unbounded(),
                    HostFrame::Providers {
                        sub_id: sub_id.clone(),
                        machine: Some(actual_machine.clone()),
                        providers,
                        provider_handoff,
                    },
                );
                let _ = done.send(());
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
                if matches!(frame_type, "settings" | "providers")
                    && let Some(obj) = value.as_object_mut()
                {
                    obj.insert("machine".to_owned(), actual_machine_value.clone());
                }
                deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                tx.wait_drained().await;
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
