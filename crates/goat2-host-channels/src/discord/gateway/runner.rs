use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

use super::super::SecretToken;
use super::parser::parse_gateway_frame;
use super::state::GatewaySessionState;
use super::{GatewayAction, GatewayLoopEvent};

const INITIAL_RECONNECT_BACKOFF_MS: u64 = 1_000;
const MAX_RECONNECT_BACKOFF_MS: u64 = 30_000;

pub fn ensure_gateway_query(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.contains("v=10") && trimmed.contains("encoding=json") {
        return trimmed.to_owned();
    }
    if trimmed.contains('?') {
        format!("{trimmed}&v=10&encoding=json")
    } else {
        format!("{trimmed}/?v=10&encoding=json")
    }
}

pub fn is_fatal_gateway_close_code(code: u16) -> bool {
    matches!(code, 4004 | 4010 | 4011 | 4012 | 4013 | 4014)
}

pub async fn run_gateway_loop(
    initial_gateway_url: String,
    token: SecretToken,
    intents: u64,
    initial_bot_user_id: Option<String>,
    events_tx: mpsc::Sender<GatewayLoopEvent>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut state = GatewaySessionState::new(initial_bot_user_id);
    let mut backoff_ms = INITIAL_RECONNECT_BACKOFF_MS;

    loop {
        if *shutdown_rx.borrow() {
            let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
            return;
        }

        let dial_url = state.next_dial_url(&initial_gateway_url);
        let ws_stream = tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
                    return;
                }
                continue;
            }
            conn = tokio_tungstenite::connect_async(&dial_url) => match conn {
                Ok((stream, _)) => {
                    backoff_ms = INITIAL_RECONNECT_BACKOFF_MS;
                    stream
                }
                Err(err) => {
                    let _ = events_tx
                        .send(GatewayLoopEvent::Reconnecting {
                            reason: format!("gateway connect failed: {err}"),
                        })
                        .await;
                    if !sleep_or_shutdown(backoff_ms, &mut shutdown_rx).await {
                        let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
                        return;
                    }
                    backoff_ms = (backoff_ms * 2).min(MAX_RECONNECT_BACKOFF_MS);
                    continue;
                }
            }
        };

        let (mut sink, mut stream) = ws_stream.split();
        let mut heartbeat_interval_ms: Option<u64> = None;
        let heartbeat_sleep = tokio::time::sleep(Duration::from_secs(3600));
        tokio::pin!(heartbeat_sleep);

        let mut should_resume = true;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        let _ = sink.send(Message::Close(None)).await;
                        let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
                        return;
                    }
                }
                () = &mut heartbeat_sleep, if heartbeat_interval_ms.is_some() => {
                    match state.on_heartbeat_tick() {
                        GatewayAction::SendPayload(payload) => {
                            if sink.send(Message::Text(payload.to_string().into())).await.is_err() {
                                break;
                            }
                            if let Some(ms) = heartbeat_interval_ms {
                                heartbeat_sleep.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(ms));
                            }
                        }
                        GatewayAction::Reconnect { resume } => {
                            should_resume = resume;
                            let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                reason: "heartbeat ack timeout".into(),
                            }).await;
                            break;
                        }
                        _ => {}
                    }
                }
                incoming = stream.next() => {
                    match incoming {
                        Some(Ok(Message::Text(text))) => {
                            let Ok(frame) = parse_gateway_frame(&text) else {
                                continue;
                            };
                            let jitter: f64 = rand::rng().random();
                            match state.on_frame(frame, &token, intents, jitter) {
                                GatewayAction::SendAndScheduleHeartbeat {
                                    payload,
                                    first_heartbeat_ms,
                                    interval_ms,
                                } => {
                                    if sink.send(Message::Text(payload.to_string().into())).await.is_err() {
                                        break;
                                    }
                                    heartbeat_interval_ms = Some(interval_ms);
                                    heartbeat_sleep.as_mut().reset(
                                        tokio::time::Instant::now() + Duration::from_millis(first_heartbeat_ms),
                                    );
                                }
                                GatewayAction::SendPayload(payload) => {
                                    if sink.send(Message::Text(payload.to_string().into())).await.is_err() {
                                        break;
                                    }
                                }
                                GatewayAction::Ready { session_id, bot_user_id, .. } => {
                                    let _ = events_tx
                                        .send(GatewayLoopEvent::Ready { session_id, bot_user_id })
                                        .await;
                                }
                                GatewayAction::BotMention(mention) => {
                                    let _ = events_tx.send(GatewayLoopEvent::BotMention(mention)).await;
                                }
                                GatewayAction::InboundMessage(msg) => {
                                    let _ = events_tx.send(GatewayLoopEvent::InboundMessage(msg)).await;
                                }
                                GatewayAction::InboundInteraction(inter) => {
                                    let _ = events_tx
                                        .send(GatewayLoopEvent::InboundInteraction(inter))
                                        .await;
                                }
                                GatewayAction::Reconnect { resume } => {
                                    should_resume = resume;
                                    let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                        reason: if resume { "gateway requested resume".into() } else { "invalid session".into() },
                                    }).await;
                                    break;
                                }
                                GatewayAction::None | GatewayAction::DroppedSelfEcho => {}
                            }
                        }
                        Some(Ok(Message::Ping(bytes))) => {
                            let _ = sink.send(Message::Pong(bytes)).await;
                        }
                        Some(Ok(Message::Close(frame))) => {
                            let code = frame.as_ref().map(|f| u16::from(f.code));
                            if let Some(c) = code && is_fatal_gateway_close_code(c) {
                                let _ = events_tx.send(GatewayLoopEvent::FatalError {
                                    code: Some(c),
                                    reason: format!("discord gateway fatal close code {c}"),
                                }).await;
                                return;
                            }
                            let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                reason: format!("gateway closed ({code:?})"),
                            }).await;
                            break;
                        }
                        Some(Err(err)) => {
                            let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                reason: format!("gateway read error: {err}"),
                            }).await;
                            break;
                        }
                        None => {
                            let _ = events_tx.send(GatewayLoopEvent::Reconnecting {
                                reason: "gateway stream ended".into(),
                            }).await;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        if !should_resume {
            state.clear_resume_state();
        }
        if !sleep_or_shutdown(backoff_ms, &mut shutdown_rx).await {
            let _ = events_tx.send(GatewayLoopEvent::Disconnected).await;
            return;
        }
        backoff_ms = (backoff_ms * 2).min(MAX_RECONNECT_BACKOFF_MS);
    }
}

async fn sleep_or_shutdown(delay_ms: u64, shutdown_rx: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        _ = shutdown_rx.changed() => !*shutdown_rx.borrow(),
        () = tokio::time::sleep(Duration::from_millis(delay_ms)) => !*shutdown_rx.borrow(),
    }
}
