//! Runtime transport adapter and inbound `goat:stop:` callback handler connecting
//! [`TelegramTurnTracker`] to BYOB (`TelegramBotApiClient`) and Managed (`BridgeHttpClient`)
//! Telegram connections.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{ChannelConnectionMode, ChannelPlatform, ThreadId};
use serde_json::json;

use crate::telegram::bot_api::{
    EditMessageTextRequest, InlineKeyboardMarkup, SendMessageOutcome, SendMessageRequest,
    TelegramApiError,
};
use crate::telegram::format::{normalize_message_thread_id, parse_chat_id};
use crate::telegram::turn_control::{
    StopCallbackRequest, StopPrecheckOutcome, TelegramTurnTransport, TypingSendResult,
};
use crate::telegram::{
    InboundOrigin, TelegramAuthDenyReason, TelegramDedupKeys, TelegramInboundEvent,
};

use super::{RuntimeDeps, UnifiedChannelInboundSink, now_ms, resolve_runtime_creds};

pub(super) struct RuntimeTelegramTurnTransport {
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
}

impl RuntimeTelegramTurnTransport {
    pub(super) fn shared(
        deps: RuntimeDeps,
        sink: Arc<dyn UnifiedChannelInboundSink>,
    ) -> Arc<dyn TelegramTurnTransport> {
        Arc::new(Self { deps, sink })
    }

    fn connection_mode(&self, cid: &str) -> Option<ChannelConnectionMode> {
        self.deps
            .telegram
            .get_connection(cid)
            .ok()
            .flatten()
            .map(|(c, _)| c.mode)
    }
}

#[async_trait]
impl TelegramTurnTransport for RuntimeTelegramTurnTransport {
    async fn send_typing(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_thread_id: Option<i64>,
    ) -> TypingSendResult {
        match self.connection_mode(connection_id) {
            Some(ChannelConnectionMode::Byob) => {
                let (Some(tok), Ok(chat_i64)) = (
                    self.deps
                        .telegram
                        .load_bot_token(connection_id)
                        .ok()
                        .flatten(),
                    parse_chat_id(chat_id),
                ) else {
                    return TypingSendResult::PermanentError;
                };
                match self
                    .deps
                    .telegram
                    .api()
                    .send_chat_action(&tok, chat_i64, message_thread_id, "typing")
                    .await
                {
                    Ok(()) => TypingSendResult::Sent,
                    Err(TelegramApiError::Api {
                        status_code: 400 | 401 | 403 | 404,
                        ..
                    }) => TypingSendResult::PermanentError,
                    Err(_) => TypingSendResult::RetryableError,
                }
            }
            Some(ChannelConnectionMode::OAuthManaged) => {
                let Some((jwt, nid)) = resolve_runtime_creds(&self.deps, self.sink.as_ref()) else {
                    return TypingSendResult::RetryableError;
                };
                let mut payload = json!({
                    "chat_id": chat_id,
                    "action": "typing",
                });
                if let Some(tid) = normalize_message_thread_id(message_thread_id) {
                    payload["message_thread_id"] = json!(tid);
                }
                match self
                    .deps
                    .bridge_http
                    .send_managed_outbound(
                        &jwt,
                        &nid,
                        ChannelPlatform::Telegram,
                        json!({
                            "chatId": chat_id,
                            "method": "sendChatAction",
                            "payload": payload,
                        }),
                    )
                    .await
                {
                    Ok(_) => TypingSendResult::Sent,
                    Err(crate::bridge_client::BridgeError::HttpStatus {
                        status: 400 | 401 | 403 | 404,
                        ..
                    }) => TypingSendResult::PermanentError,
                    Err(_) => TypingSendResult::RetryableError,
                }
            }
            None => TypingSendResult::PermanentError,
        }
    }

    async fn send_stop_status_message(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_thread_id: Option<i64>,
        text: &str,
        reply_markup: InlineKeyboardMarkup,
    ) -> Option<i64> {
        match self.connection_mode(connection_id) {
            Some(ChannelConnectionMode::Byob) => {
                let tok = self
                    .deps
                    .telegram
                    .load_bot_token(connection_id)
                    .ok()
                    .flatten()?;
                let chat_i64 = parse_chat_id(chat_id).ok()?;
                let req = SendMessageRequest {
                    chat_id: chat_i64,
                    text: text.to_owned(),
                    parse_mode: None,
                    plain_text_fallback: None,
                    message_thread_id: normalize_message_thread_id(message_thread_id),
                    reply_to_message_id: None,
                    reply_markup: Some(reply_markup),
                };
                match self.deps.telegram.api().send_message(&tok, &req).await {
                    SendMessageOutcome::Delivered { message_id, .. } => Some(message_id),
                    _ => None,
                }
            }
            Some(ChannelConnectionMode::OAuthManaged) => {
                let (jwt, nid) = resolve_runtime_creds(&self.deps, self.sink.as_ref())?;
                let mut payload = json!({
                    "chat_id": chat_id,
                    "text": text,
                    "reply_markup": reply_markup,
                });
                if let Some(tid) = normalize_message_thread_id(message_thread_id) {
                    payload["message_thread_id"] = json!(tid);
                }
                let res = self
                    .deps
                    .bridge_http
                    .send_managed_outbound(
                        &jwt,
                        &nid,
                        ChannelPlatform::Telegram,
                        json!({
                            "chatId": chat_id,
                            "method": "sendMessage",
                            "payload": payload,
                        }),
                    )
                    .await
                    .ok()?;
                res.get("messageId")
                    .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok()))
            }
            None => None,
        }
    }

    async fn edit_status_message(
        &self,
        connection_id: &str,
        chat_id: &str,
        message_id: i64,
        text: &str,
        reply_markup: InlineKeyboardMarkup,
    ) {
        match self.connection_mode(connection_id) {
            Some(ChannelConnectionMode::Byob) => {
                if let (Some(tok), Ok(chat_i64)) = (
                    self.deps
                        .telegram
                        .load_bot_token(connection_id)
                        .ok()
                        .flatten(),
                    parse_chat_id(chat_id),
                ) {
                    let req = EditMessageTextRequest {
                        chat_id: chat_i64,
                        message_id,
                        text: text.to_owned(),
                        parse_mode: None,
                        plain_text_fallback: None,
                        reply_markup: Some(reply_markup),
                    };
                    let _ = self.deps.telegram.api().edit_message_text(&tok, &req).await;
                }
            }
            Some(ChannelConnectionMode::OAuthManaged) => {
                if let Some((jwt, nid)) = resolve_runtime_creds(&self.deps, self.sink.as_ref()) {
                    let _ = self
                        .deps
                        .bridge_http
                        .send_managed_outbound(
                            &jwt,
                            &nid,
                            ChannelPlatform::Telegram,
                            json!({
                                "chatId": chat_id,
                                "method": "editMessageText",
                                "payload": {
                                    "chat_id": chat_id,
                                    "message_id": message_id,
                                    "text": text,
                                    "reply_markup": reply_markup,
                                },
                            }),
                        )
                        .await;
                }
            }
            None => {}
        }
    }

    async fn delete_status_message(&self, connection_id: &str, chat_id: &str, message_id: i64) {
        match self.connection_mode(connection_id) {
            Some(ChannelConnectionMode::Byob) => {
                if let (Some(tok), Ok(chat_i64)) = (
                    self.deps
                        .telegram
                        .load_bot_token(connection_id)
                        .ok()
                        .flatten(),
                    parse_chat_id(chat_id),
                ) {
                    let _ = self
                        .deps
                        .telegram
                        .api()
                        .delete_message(&tok, chat_i64, message_id)
                        .await;
                }
            }
            Some(ChannelConnectionMode::OAuthManaged) => {
                if let Some((jwt, nid)) = resolve_runtime_creds(&self.deps, self.sink.as_ref()) {
                    let _ = self
                        .deps
                        .bridge_http
                        .send_managed_outbound(
                            &jwt,
                            &nid,
                            ChannelPlatform::Telegram,
                            json!({
                                "chatId": chat_id,
                                "method": "deleteMessage",
                                "payload": {
                                    "chat_id": chat_id,
                                    "message_id": message_id,
                                },
                            }),
                        )
                        .await;
                }
            }
            None => {}
        }
    }

    async fn answer_callback_query(
        &self,
        connection_id: &str,
        chat_id: &str,
        callback_query_id: &str,
        text: Option<&str>,
        show_alert: bool,
    ) {
        match self.connection_mode(connection_id) {
            Some(ChannelConnectionMode::Byob) => {
                if let Some(tok) = self
                    .deps
                    .telegram
                    .load_bot_token(connection_id)
                    .ok()
                    .flatten()
                {
                    let _ = self
                        .deps
                        .telegram
                        .api()
                        .answer_callback_query(&tok, callback_query_id, text, show_alert)
                        .await;
                }
            }
            Some(ChannelConnectionMode::OAuthManaged) => {
                if let Some((jwt, nid)) = resolve_runtime_creds(&self.deps, self.sink.as_ref()) {
                    let mut payload = json!({ "callback_query_id": callback_query_id });
                    if let Some(t) = text {
                        payload["text"] = json!(t);
                    }
                    if show_alert {
                        payload["show_alert"] = json!(true);
                    }
                    let _ = self
                        .deps
                        .bridge_http
                        .send_managed_outbound(
                            &jwt,
                            &nid,
                            ChannelPlatform::Telegram,
                            json!({
                                "chatId": chat_id,
                                "method": "answerCallbackQuery",
                                "payload": payload,
                            }),
                        )
                        .await;
                }
            }
            None => {}
        }
    }
}

/// Handles a `goat:stop:` Telegram callback query end-to-end without ever forwarding it as an
/// agent prompt. Returns `Ok(())` when handled (whether stopped, expired, or denied), or `Err`
/// on stale lease / storage errors.
pub(super) async fn handle_telegram_stop_callback(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    event: &TelegramInboundEvent,
    origin: InboundOrigin,
    callback_query_id: &str,
) -> Result<(), String> {
    let now = now_ms();
    let precheck = deps
        .telegram
        .precheck_stop_callback(event, Some(origin), now)
        .map_err(|e| e.to_string())?;
    let transport = RuntimeTelegramTurnTransport::shared(deps.clone(), sink.clone());
    match precheck {
        StopPrecheckOutcome::Allowed { stop_ceiling } => {
            let req = StopCallbackRequest {
                connection_id: event.connection_id.clone(),
                chat_id: event.chat_id.trim().to_owned(),
                normalized_message_thread_id: normalize_message_thread_id(event.message_thread_id),
                user_id: event.user_id.trim().to_owned(),
                callback_query_id: callback_query_id.to_owned(),
                callback_data: event.text.clone(),
                callback_message_id: event.message_id.trim().parse::<i64>().ok(),
                stop_ceiling,
            };
            let sink_for_interrupt = sink.clone();
            let _ = deps
                .telegram_turns
                .handle_stop_callback(req, &transport, move |tid, ceiling, reason| async move {
                    sink_for_interrupt
                        .interrupt_thread(&tid, ceiling, reason)
                        .await
                })
                .await;
            deps.telegram
                .commit_admitted(
                    &TelegramDedupKeys {
                        connection_id: event.connection_id.clone(),
                        update_id: event.update_id,
                        callback_query_id: Some(callback_query_id.to_owned()),
                    },
                    now_ms(),
                )
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        StopPrecheckOutcome::Denied {
            reason: TelegramAuthDenyReason::AccountNotLinked,
        } => {
            transport
                .answer_callback_query(
                    &event.connection_id,
                    event.chat_id.trim(),
                    callback_query_id,
                    Some("Link your Telegram account to GOAT first."),
                    true,
                )
                .await;
            let _ = deps.telegram.commit_admitted(
                &TelegramDedupKeys {
                    connection_id: event.connection_id.clone(),
                    update_id: event.update_id,
                    callback_query_id: Some(callback_query_id.to_owned()),
                },
                now,
            );
            Ok(())
        }
        StopPrecheckOutcome::RejectedStaleLease { error } => Err(error.to_string()),
        StopPrecheckOutcome::Duplicate
        | StopPrecheckOutcome::OwnMessage
        | StopPrecheckOutcome::Denied { .. } => Ok(()),
    }
}

pub(super) async fn finish_telegram_turn_if_idle(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    tid: &ThreadId,
) {
    if !sink.is_thread_running(tid).await {
        let transport = RuntimeTelegramTurnTransport::shared(deps.clone(), sink.clone());
        deps.telegram_turns
            .finish_thread(tid.as_str(), &transport)
            .await;
    }
}
