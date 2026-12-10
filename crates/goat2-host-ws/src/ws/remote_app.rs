//! Remote desktop app automation over Pen 2 (`screen.app({ host })`), both ends.
//!
//! Owner side ([serve]): a `PeerRpcBody::RemoteApp` on `/mesh/rpc` (the stream already proved the
//! peer has [crate::ws::peer::PeerCapability::ControlThreads]) runs on this machine's own desktop
//! engine only while this machine's person has computer use on and within its
//! `remoteLiveAccess.desktop`: `off` refuses every call (`live_access_off`), `view` refuses every call
//! that can change the desktop (`live_access_view_only`) and serves reads, `control` serves both. The
//! admission ticket is checked again right before the engine acts. A command naming a secret is
//! refused unsent (INV-4).
//!
//! Caller side ([PenRemoteAppTransport]): the transport [crate::screen::remote_app::RoutingAppEngine]
//! sends commands through. It dials the named machine, checks that its hello advertises
//! [REMOTE_APP_CAPABILITY] and waits for the one answer.

use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    LiveAccessSurface, REMOTE_APP_CAPABILITY, REMOTE_APP_MAX_TIMEOUT_MS, RemoteAppCommand,
    RemoteAppEffect, RemoteAppImage, RemoteAppOutcome, RemoteAppRefusal, RemoteAppReply, RunId,
    ThreadId, remote_app_carries_secret, remote_app_codes, remote_app_need, remote_app_owner_ids,
};
use goat2_host_kit::live_access::REMOTE_LIVE_TICKET;
use tokio_tungstenite::tungstenite::Message;

use crate::mcp::remote_dispatch::{PeerRpcBody, PeerRpcRequest, PeerRpcResponse};
use crate::screen::app_port::{AppBinding, AppCallCtx, AppLimits, AppMethod, AppReadiness, Effect};
use crate::screen::remote_app::{RemoteAppSendError, RemoteAppTransport};
use crate::ws::peer::{PEER_RPC_PATH, Peer};

use super::WsHost;

fn refused(code: &str) -> RemoteAppOutcome {
    RemoteAppOutcome::Refused(RemoteAppRefusal::not_sent(code))
}

fn wire_effect(effect: Effect) -> RemoteAppEffect {
    match effect {
        Effect::NotSent => RemoteAppEffect::NotSent,
        Effect::Started => RemoteAppEffect::Started,
        Effect::Unknown => RemoteAppEffect::Unknown,
    }
}

/// Whether this host serves remote app commands (a desktop engine and a live access fence).
pub(crate) fn serves_remote_app(host: &dyn WsHost) -> bool {
    host.live_access().is_some()
        && host
            .desktop_screen_supervisor()
            .is_some_and(|s| s.app_engine().is_some())
}

/// Serves one remote app command from `peer` on this machine's own engine.
pub(crate) async fn serve(
    host: &dyn WsHost,
    peer: &Peer,
    command: RemoteAppCommand,
) -> RemoteAppOutcome {
    let Some(method) = AppMethod::from_wire(&command.method) else {
        return refused(remote_app_codes::INVALID);
    };
    let args = match command.args {
        serde_json::Value::Null => serde_json::json!({}),
        serde_json::Value::Object(map) => serde_json::Value::Object(map),
        _ => return refused(remote_app_codes::INVALID),
    };
    // One hop only: a command never names another machine or carries a cell's targetRef.
    if args.get("host").is_some() || args.get("targetRef").is_some() {
        return refused(remote_app_codes::INVALID);
    }
    if matches!(method, AppMethod::FillSecret | AppMethod::FillLogin)
        || remote_app_carries_secret(&args)
        || command
            .target_ref
            .as_ref()
            .is_some_and(remote_app_carries_secret)
    {
        return refused(remote_app_codes::SECRET_REFUSED);
    }
    let targetless = matches!(
        method,
        AppMethod::ListApps
            | AppMethod::ListWindows
            | AppMethod::ListMenuBarExtras
            | AppMethod::BindApp
            | AppMethod::LaunchApp
    );
    let binding = command.binding.map(|b| AppBinding {
        pid: b.pid,
        window_id: b.window_id,
    });
    if targetless != binding.is_none() || binding.is_some_and(|b| b.pid <= 0) {
        return refused(remote_app_codes::INVALID);
    }
    // Computer use is the person's switch on this machine: agents never turn it on.
    match host
        .watch_settings()
        .map(|rx| rx.borrow().computer_use_enabled)
    {
        Some(true) => {}
        Some(false) => return refused(remote_app_codes::COMPUTER_USE_DISABLED),
        None => return refused(remote_app_codes::UNAVAILABLE),
    }
    // Fail closed: a host without the fence shares no desktop.
    let Some(fence) = host.live_access() else {
        return refused("live_access_off");
    };
    let need = remote_app_need(method.is_effecting());
    let ticket = match fence.admit(LiveAccessSurface::Desktop, need) {
        Ok(ticket) => ticket,
        Err(denied) => return refused(denied.reason()),
    };
    let Some(engine) = host
        .desktop_screen_supervisor()
        .and_then(|s| s.app_engine().cloned())
    else {
        return refused(remote_app_codes::UNAVAILABLE);
    };
    // The owner's own identity for this caller: the caller's thread and run ids are only asserted by
    // the peer, so they never name a thread or run of this machine (approvals, plan mode, leases and
    // live control are keyed by them in the desktop engine).
    let (owner_thread, owner_run) = remote_app_owner_ids(
        &peer.node_id,
        command.caller_thread_id.as_str(),
        &command.run_id,
    );
    let owner_thread = ThreadId::new(owner_thread);
    if let AppReadiness::NotReady { code, .. } = engine.readiness(&owner_thread).await {
        return refused(code);
    }
    let defaults = AppLimits::default();
    let timeout = command.timeout_ms.clamp(1, REMOTE_APP_MAX_TIMEOUT_MS);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout);
    let ctx = AppCallCtx {
        thread: owner_thread,
        run_id: RunId::new(owner_run),
        turn_id: command.turn_id,
        cell_id: format!("remote:{}", peer.node_id),
        call_id: 0,
        binding,
        target_ref: command.target_ref,
        limits: AppLimits {
            tree_bytes: command.tree_bytes.min(defaults.tree_bytes),
            return_bytes: command.return_bytes.min(defaults.return_bytes),
            image_bytes: command.image_bytes.min(defaults.image_bytes),
        },
        binding_hints: Default::default(),
        secret_requests: None,
        deadline,
    };
    // Subscribe first, then check: a lowering between the two is either seen by the check or
    // wakes the watch below, never missed.
    let mut changes = fence.subscribe();
    // The surface may have been lowered while readiness ran: check right before acting.
    if let Err(denied) = ticket.check() {
        return refused(denied.reason());
    }
    tracing::info!(target: "goat2_host_ws::ws::remote_app", node = %peer.node_id, method = method.wire_name(), "remote app call from another machine");
    // Watch the fence while the engine runs: a lowering ends the call at once.
    let watched = ticket.clone();
    let revoked = async move {
        loop {
            if changes.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            if let Err(denied) = watched.check() {
                return denied;
            }
        }
    };
    let call = REMOTE_LIVE_TICKET.scope(
        ticket,
        tokio::time::timeout_at(deadline, engine.call(ctx, method, args)),
    );
    let unknown_if_input = if method.is_effecting() {
        RemoteAppEffect::Unknown
    } else {
        RemoteAppEffect::NotSent
    };
    let finished = tokio::select! {
        finished = call => finished,
        denied = revoked => {
            return RemoteAppOutcome::Refused(RemoteAppRefusal {
                code: denied.reason().to_owned(),
                effect: unknown_if_input,
                raw_code: None,
                retry_after_ms: None,
            });
        }
    };
    match finished {
        Err(_) => RemoteAppOutcome::Refused(RemoteAppRefusal {
            code: "timeout".into(),
            effect: unknown_if_input,
            raw_code: None,
            retry_after_ms: None,
        }),
        Ok(Ok(reply)) => RemoteAppOutcome::Reply(RemoteAppReply {
            value: reply.value,
            effect: wire_effect(reply.effect),
            image: reply.image.map(|image| RemoteAppImage {
                image_ref: image.image_ref,
                mime_type: image.mime_type.to_owned(),
                data: base64::engine::general_purpose::STANDARD.encode(&image.bytes),
            }),
        }),
        Ok(Err(error)) => RemoteAppOutcome::Refused(RemoteAppRefusal {
            code: error.code().to_owned(),
            effect: wire_effect(error.effect()),
            raw_code: error.raw_code().map(|c| c.as_str().to_owned()),
            retry_after_ms: error.retry_after_ms(),
        }),
    }
}

/// The longest a dial plus hello may take before the call counts as unreachable (nothing sent).
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// Sends remote app commands to other machines over Pen 2 with this host's peer dialer.
pub struct PenRemoteAppTransport {
    host: Weak<dyn WsHost>,
}

impl PenRemoteAppTransport {
    pub fn new(host: &Arc<dyn WsHost>) -> Self {
        Self {
            host: Arc::downgrade(host),
        }
    }
}

/// Attaches [PenRemoteAppTransport] to this host's screen supervisor (once).
pub(crate) fn install(host: &Arc<dyn WsHost>) {
    if let Some(supervisor) = host.desktop_screen_supervisor() {
        supervisor.set_remote_app_transport(Arc::new(PenRemoteAppTransport::new(host)));
    }
}

#[async_trait]
impl RemoteAppTransport for PenRemoteAppTransport {
    async fn send(
        &self,
        target: &str,
        command: RemoteAppCommand,
        deadline: tokio::time::Instant,
    ) -> Result<RemoteAppOutcome, RemoteAppSendError> {
        let dialer = self
            .host
            .upgrade()
            .and_then(|host| host.peer_dialer())
            .ok_or(RemoteAppSendError::Unreachable)?;
        let open_until = deadline.min(tokio::time::Instant::now() + OPEN_TIMEOUT);
        let opened = tokio::time::timeout_at(open_until, async {
            let opened = dialer
                .open_rpc_stream(target)
                .await
                .map_err(|_| RemoteAppSendError::Unreachable)?;
            let (mut socket, _) = tokio_tungstenite::client_async_with_config(
                format!("ws://goat2{PEER_RPC_PATH}"),
                opened.stream,
                Some(goat2_host_peer::hello::ws_config()),
            )
            .await
            .map_err(|_| RemoteAppSendError::Unreachable)?;
            let hello = goat2_host_peer::hello::read_hello(
                &mut socket,
                &goat2_host_peer::hello::HelloCheck {
                    expect_device: opened.expect_device,
                },
            )
            .await
            .map_err(|_| RemoteAppSendError::Unreachable)?;
            if !hello
                .hello
                .capabilities
                .iter()
                .any(|c| c == REMOTE_APP_CAPABILITY)
            {
                return Err(RemoteAppSendError::Outdated);
            }
            Ok(socket)
        })
        .await;
        let mut socket = match opened {
            Ok(Ok(socket)) => socket,
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(RemoteAppSendError::Unreachable),
        };
        let req_id = format!("remote_app_{}", uuid::Uuid::new_v4().simple());
        let request = PeerRpcRequest::new(req_id.clone(), PeerRpcBody::RemoteApp { command });
        let encoded =
            serde_json::to_string(&request).map_err(|_| RemoteAppSendError::Unreachable)?;
        // A send that fails may still have left: from here on a missing answer is Lost.
        match tokio::time::timeout_at(deadline, socket.send(Message::Text(encoded.into()))).await {
            Ok(Ok(())) => {}
            _ => return Err(RemoteAppSendError::Lost),
        }
        let answer = tokio::time::timeout_at(deadline, async {
            while let Some(Ok(message)) = socket.next().await {
                match message {
                    Message::Text(text) => {
                        if let Ok(resp) = serde_json::from_str::<PeerRpcResponse>(&text)
                            && resp.req_id == req_id
                        {
                            return Some(resp);
                        }
                        // A ping or another frame: answer pings, keep waiting.
                        if let Ok(goat2_contracts::HostFrame::Ping { at }) =
                            serde_json::from_str::<goat2_contracts::HostFrame>(&text)
                        {
                            let pong = serde_json::json!({"type": "pong", "at": at}).to_string();
                            let _ = socket.send(Message::Text(pong.into())).await;
                        }
                    }
                    Message::Close(_) => return None,
                    _ => {}
                }
            }
            None
        })
        .await;
        let _ = tokio::time::timeout(Duration::from_millis(500), socket.close(None)).await;
        let resp = match answer {
            Ok(Some(resp)) => resp,
            _ => return Err(RemoteAppSendError::Lost),
        };
        if resp.ok {
            return resp
                .value
                .and_then(|value| serde_json::from_value::<RemoteAppOutcome>(value).ok())
                .ok_or(RemoteAppSendError::Lost);
        }
        // A definite refusal of the stream before dispatch (trust, bad frame, too many requests):
        // nothing ran. Any other failure (an answer too large to send, an internal error) can come
        // after the engine acted, so it is an unknown outcome.
        let reason = resp.error.map(|e| e.reason).unwrap_or_default();
        match reason.as_str() {
            "not_allowed" => Ok(refused(remote_app_codes::NOT_ALLOWED)),
            "bad_frame" => Ok(refused(remote_app_codes::INVALID)),
            "too_many_requests" => Ok(refused(remote_app_codes::UNAVAILABLE)),
            _ => Err(RemoteAppSendError::Lost),
        }
    }
}
