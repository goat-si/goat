//! Read-only thread subscriptions forwarded over authenticated, bound Pen peers.
use super::{Tx, WsHost, error, send};
use crate::mcp::remote_dispatch::PeerDialer;
use crate::remote_links::{HelloCheck, read_hello, ws_config};
use crate::ws::peer::{MESH_CAP_UI_THREAD_VIEW, PEER_CARDS_PATH, PEER_THREAD_PATH};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, ItemId, MachineRef};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

pub(super) fn is_remote(host: &dyn WsHost, machine: Option<&MachineRef>) -> bool {
    machine.is_some_and(|m| {
        host.this_machine()
            .is_none_or(|local| local.node_id != m.node_id)
    })
}

async fn open(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    path: &str,
) -> Result<
    (
        WebSocketStream<crate::ws::peer::PeerIo>,
        crate::remote_links::PeerHello,
    ),
    (),
> {
    let opened = dialer
        .open_rpc_stream(&machine.node_id)
        .await
        .map_err(|_| ())?;
    // A peer must already be bound to exactly this device; never bind from a request or hello.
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

async fn write(socket: &mut WebSocketStream<crate::ws::peer::PeerIo>, text: String) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(10),
            socket.send(Message::Text(text.into()))
        )
        .await,
        Ok(Ok(()))
    )
}

pub(super) async fn forward(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    frame: ClientFrame,
    mut resync: Option<mpsc::UnboundedReceiver<ItemId>>,
) {
    let (sub, req, thread) = match &frame {
        ClientFrame::SubscribeThread {
            sub_id, thread_id, ..
        } => (Some(sub_id.clone()), None, thread_id.to_string()),
        ClientFrame::ReadPage {
            req_id, thread_id, ..
        } => (None, Some(req_id.clone()), thread_id.to_string()),
        _ => return,
    };
    let fail = |code: &str, message: String| {
        error(&tx.unbounded(), sub.clone(), req.clone(), code, message)
    };
    let offline = || format!("{} is offline or unreachable", machine.name);
    let Some(dialer) = host.peer_dialer() else {
        fail("remote_unreachable", offline());
        return;
    };
    // Query the established cards endpoint first: an older host has no thread endpoint to
    // upgrade, but its hello still tells us whether an update is needed.
    let setup = async {
        let (cards, hello) = open(&*dialer, &machine, PEER_CARDS_PATH)
            .await
            .map_err(|_| false)?;
        drop(cards);
        if !hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_THREAD_VIEW)
        {
            return Err(true);
        }
        open(&*dialer, &machine, PEER_THREAD_PATH)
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
                .any(|c| c == MESH_CAP_UI_THREAD_VIEW) =>
        {
            result
        }
        Ok(Err(true)) => {
            fail(
                "remote_outdated",
                format!(
                    "{} runs an older GOAT 2; update it to open its threads",
                    machine.name
                ),
            );
            return;
        }
        _ => {
            fail("remote_unreachable", offline());
            return;
        }
    };
    let Ok(encoded) = serde_json::to_string(&frame) else {
        fail("remote_unreachable", offline());
        return;
    };
    if !write(&mut socket, encoded).await {
        fail("remote_unreachable", offline());
        return;
    }
    let actual_machine = hello.machine;
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    let mut got_first = false;
    loop {
        tokio::select! {
            _ = &mut deadline => { fail("remote_unreachable", offline()); break; }
            requested = async { match &mut resync { Some(rx) => rx.recv().await, None => std::future::pending().await } }, if resync.is_some() => {
                let Some(item_id) = requested else { resync = None; continue };
                let message = ClientFrame::ResyncItem { sub_id: sub.clone().expect("subscription"), item_id };
                let Ok(text) = serde_json::to_string(&message) else { continue };
                if !write(&mut socket, text).await { fail("remote_unreachable", offline()); break; }
            }
            incoming = socket.next() => {
                let Some(Ok(Message::Text(text))) = incoming else { fail("remote_unreachable", offline()); break };
                let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) else { fail("remote_unreachable", offline()); break };
                let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                if kind == "ping" {
                    let at = value.get("at").and_then(|v| v.as_str()).unwrap_or("");
                    if !write(&mut socket, serde_json::json!({"type":"pong", "at":at}).to_string()).await { fail("remote_unreachable", offline()); break; }
                    if got_first { deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75)); }
                    continue;
                }
                let valid = if kind == "error" {
                    value.get("subId").and_then(|v| v.as_str()) == sub.as_deref() && value.get("reqId").and_then(|v| v.as_str()) == req.as_deref()
                } else if req.is_some() {
                    kind == "page" && value.get("reqId").and_then(|v| v.as_str()) == req.as_deref() && value.get("threadId").and_then(|v| v.as_str()) == Some(thread.as_str())
                } else {
                    matches!(kind.as_str(), "thread_reset" | "thread_event" | "thread_event_batch" | "thread_caught_up" | "thread_usage" | "text_append" | "item_started" | "agent_cursor")
                        && value.get("subId").and_then(|v| v.as_str()) == sub.as_deref() && value.get("threadId").and_then(|v| v.as_str()) == Some(thread.as_str())
                };
                if !valid { fail("remote_unreachable", offline()); break; }
                // C5-28: payload_too_large leaves the subscription open (the one line is skipped), so it never ends the view.
                let terminal_error = kind == "error" && value.get("code").and_then(|v| v.as_str()) != Some("payload_too_large");
                let done = req.is_some() || terminal_error || (kind == "thread_reset" && value.get("reason").and_then(|v| v.as_str()) == Some("thread_missing"));
                if kind != "error" { value["machine"] = serde_json::to_value(&actual_machine).expect("machine serializes"); }
                got_first |= kind == "thread_caught_up";
                deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(if got_first { 75 } else { 10 }));
                // Backpressure the peer rather than dropping a replay or live frame silently.
                tx.wait_drained().await;
                send(&tx.unbounded(), value);
                tx.burst_done();
                if done { break; }
            }
        }
    }
}
