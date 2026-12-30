//! Interactive WebSocket input channel for physical iOS (live touches and discrete actions).

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use axum::extract::ws::{Message, WebSocket};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::super::{
    InputSource, PhysicalActionRequest, PhysicalInputCommand, PhysicalIosService,
    PhysicalLiveTouchEvent, Revocations,
};
use super::framing::any_revoked;
use super::invalid;
use crate::device::DeviceService;

static NEXT_INPUT_CONN_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_input_conn_id() -> u64 {
    NEXT_INPUT_CONN_ID.fetch_add(1, Ordering::Relaxed)
}

pub(super) struct InputSocketContext {
    pub(super) service: Arc<PhysicalIosService>,
    pub(super) id: String,
    pub(super) owner: String,
    pub(super) agent_epoch: u64,
    pub(super) source: InputSource,
    pub(super) conn_id: u64,
    pub(super) person: Option<Arc<DeviceService>>,
}

async fn send_reply_or_revoked(
    socket: &mut WebSocket,
    response: Value,
    revocations: &mut Revocations,
    media_revocations: &mut Option<watch::Receiver<u64>>,
    ticket: &mut Option<watch::Receiver<bool>>,
) -> bool {
    tokio::select! {
        biased;
        _ = any_revoked(revocations, media_revocations, ticket) => false,
        result = socket.send(Message::Text(response.to_string().into())) => result.is_ok(),
    }
}

pub(super) async fn input_socket(
    mut socket: WebSocket,
    ctx: InputSocketContext,
    mut ticket: Option<watch::Receiver<bool>>,
    revocations: &mut Revocations,
    media_revocations: &mut Option<watch::Receiver<u64>>,
) {
    let InputSocketContext {
        service,
        id,
        owner,
        agent_epoch,
        source,
        conn_id,
        person,
    } = ctx;
    let mut abnormal_exit = false;
    let mut release_hid_after_lift = false;
    loop {
        tokio::select! {
            biased;
            _ = any_revoked(revocations, media_revocations, &mut ticket) => {
                abnormal_exit = true;
                break;
            }
            msg = socket.recv() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Close(_))) => break,
                    Some(Err(_)) | None => { abnormal_exit = true; break; }
                    _ => continue,
                };
                let policy = service.device_policy(&id);
                if policy.paused || !policy.allow_control {
                    abnormal_exit = true;
                    break;
                }
                if let Ok(live_event) = serde_json::from_str::<PhysicalLiveTouchEvent>(&text) {
                    let phase = live_event.phase();
                    if let Some(device_service) = person.as_ref()
                        && matches!(live_event, PhysicalLiveTouchEvent::TouchBegin { .. })
                    {
                        release_hid_after_lift |= device_service.note_human_device_input(&id, false);
                    }
                    let lifts = matches!(live_event, PhysicalLiveTouchEvent::TouchEnd { .. });
                    let result = tokio::select! {
                        biased;
                        _ = any_revoked(revocations, media_revocations, &mut ticket) => {
                            abnormal_exit = true;
                            break;
                        }
                        r = service.send_socket_touch(&id, &owner, live_event, agent_epoch, source, conn_id) => r,
                    };
                    // The first tap of a person's episode lets go of the agent's HID session, so the
                    // phone's own soft keyboard and AutoFill come up if that tap focused a text field.
                    if lifts && result.is_ok() && std::mem::take(&mut release_hid_after_lift) {
                        let _ = service.release_hid(&id).await;
                    }
                    let response = match result {
                        Ok(()) => json!({"ok":true,"phase":phase}),
                        Err(e) => json!({"ok":false,"code":e.code(),"message":e.public_message()}),
                    };
                    if !send_reply_or_revoked(
                        &mut socket,
                        response,
                        revocations,
                        media_revocations,
                        &mut ticket,
                    )
                    .await
                    {
                        abnormal_exit = true;
                        break;
                    }
                    continue;
                }
                let req = serde_json::from_str::<PhysicalActionRequest>(&text).or_else(|_| {
                    serde_json::from_str::<PhysicalInputCommand>(&text).map(|command| {
                        PhysicalActionRequest {
                            command,
                            expected_observation_id: None,
                            control_lease_id: None,
                            call_guard: true,
                            banner_guard: true,
                            observe_after: false,
                            settle_before_observe: true,
                            observe_options: None,
                            orientation: None,
                        }
                    })
                });
                if let (Some(device_service), Ok(req)) = (person.as_ref(), req.as_ref()) {
                    let typing = matches!(
                        req.command,
                        PhysicalInputCommand::TypeText { .. } | PhysicalInputCommand::KeyPress { .. }
                    );
                    device_service.note_human_device_input(&id, typing);
                }
                let result = match req {
                    Ok(req) => tokio::select! {
                        biased;
                        _ = any_revoked(revocations, media_revocations, &mut ticket) => {
                            abnormal_exit = true;
                            break;
                        }
                        r = async {
                            match source {
                                InputSource::Operator => service.operator_action(&id, req).await,
                                InputSource::Agent => {
                                    service
                                        .execute_action_with_agent_epoch(&id, &owner, req, agent_epoch)
                                        .await
                                }
                            }
                        } => r,
                    },
                    Err(_) => Err(invalid()),
                };
                let response = match result {
                    Ok(value) => json!({"ok":true,"result":value}),
                    Err(e) => json!({"ok":false,"code":e.code(),"message":e.public_message()}),
                };
                if !send_reply_or_revoked(
                    &mut socket,
                    response,
                    revocations,
                    media_revocations,
                    &mut ticket,
                )
                .await
                {
                    abnormal_exit = true;
                    break;
                }
            }
        }
    }
    service
        .cancel_active_live_touches_for_connection(&id, conn_id, abnormal_exit)
        .await;
}
