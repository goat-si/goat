//! Inbound Telegram message handling for the unified channel runtime and its notice outbox entries.

use std::sync::Arc;

use goat2_contracts::{AppEventProvider, ChannelPlatform};

use crate::app_event_sink::AppEventEnvelope;
use crate::telegram::config_store::{TelegramConversation, TelegramOutboxEnqueueRequest};
use crate::telegram::format::normalize_message_thread_id;
use crate::telegram::{
    TelegramAuthDenyReason, TelegramDedupKeys, TelegramInboundEvent, TelegramIngestOutcome,
};

use super::{
    AcceptedInbound, RuntimeDeps, UnifiedChannelInboundSink, UnifiedInboundMessage,
    allow_telegram_notice_cooldown, answer_telegram_callback_best_effort, now_ms,
    resolve_telegram_attachments, send_telegram_managed_bot_prompt, unified_telegram_turns,
};

pub(super) async fn process_telegram_inbound(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    lease_seq: u64,
    event: TelegramInboundEvent,
    origin: crate::telegram::InboundOrigin,
) -> Result<(), String> {
    let (
        now,
        cid,
        chat_id,
        sender_id,
        update_id,
        album_update_ids,
        callback_query_id,
        normalized_thread_id,
        is_direct_message,
    ) = (
        now_ms(),
        event.connection_id.clone(),
        event.chat_id.clone(),
        event.user_id.clone(),
        event.update_id,
        event.album_update_ids.clone(),
        event.callback_query_id.clone(),
        normalize_message_thread_id(event.message_thread_id),
        event.is_direct_message,
    );
    // An album is named by exactly the parts it has: the host takes a repeated name for the same message.
    let msg_key = update_id
        .map(|first| {
            let later = album_update_ids.iter();
            later.fold(first.to_string(), |key, part| {
                format!("{key}+{}", part - first)
            })
        })
        .or_else(|| callback_query_id.clone())
        .unwrap_or_else(|| event.message_id.clone());
    let chat_title = event.chat_title.clone();
    if let Some(ref cb_id) = callback_query_id
        && crate::telegram::is_stop_callback_data(&event.text)
    {
        return unified_telegram_turns::handle_telegram_stop_callback(
            deps, sink, &event, origin, cb_id,
        )
        .await;
    }
    let outcome = deps
        .telegram
        .admit_from_transport(event, now, Some(origin))
        .map_err(|e| e.to_string())?;
    if let Some(ref cb_id) = callback_query_id
        && !matches!(
            outcome,
            TelegramIngestOutcome::RejectedStaleLease { .. }
                | TelegramIngestOutcome::OwnMessage
                | TelegramIngestOutcome::Duplicate
                | TelegramIngestOutcome::Denied {
                    reason: TelegramAuthDenyReason::ConnectionDisabled
                        | TelegramAuthDenyReason::EmptyChatId
                        | TelegramAuthDenyReason::EmptyUserId
                        | TelegramAuthDenyReason::ChatNotAllowed { .. }
                }
        )
    {
        answer_telegram_callback_best_effort(deps, sink, &cid, &chat_id, cb_id).await;
    }
    match outcome {
        TelegramIngestOutcome::Accepted(acc) => {
            // The Hub snapshots the conversation during delivery. Reserve the
            // route first, so even a lost seal reply retries on the same thread.
            let candidate = format!(
                "{}{}",
                acc.suggested_thread_id_prefix,
                uuid::Uuid::new_v4().simple()
            );
            let mapped = deps
                .telegram
                .store()
                .insert_or_get_conversation(&TelegramConversation {
                    connection_id: cid.clone(),
                    conversation_key: acc.conversation_key.clone(),
                    thread_id: candidate.clone(),
                    pinned_bot_id: acc.bound_bot_id.clone(),
                    chat_id: chat_id.clone(),
                    message_thread_id: acc.normalized_message_thread_id,
                    notified_seq: 0,
                    created_at_ms: now,
                })
                .map_err(|e| e.to_string())?;
            let existing_thread_id =
                (mapped.thread_id != candidate).then(|| mapped.thread_id.clone());
            let suggested_thread_id = mapped.thread_id.clone();
            let (attachments, text) = resolve_telegram_attachments(deps, &cid, &acc).await;
            let config = deps.telegram.store().get_connection(&cid).ok().flatten();
            let title = chat_title.as_deref().or_else(|| {
                config
                    .as_ref()
                    .filter(|c| c.chat_id.as_ref() == Some(&chat_id))
                    .and_then(|c| c.chat_title.as_deref())
            });
            let identity = serde_json::json!({
                "platform":"telegram","connectionId":cid,"chatId":chat_id,
                "chatTitle":title.map(|s|goat2_contracts::text::clamp_chars(s,128)),
                "messageThreadId":acc.normalized_message_thread_id,
                "botHandle":config.as_ref().and_then(|c|c.bot_username.as_deref()).map(|s|goat2_contracts::text::clamp_chars(s,128)),
            });
            // Telegram download URLs contain the bot token. Route the caption with a
            // stable notice so Hub retries never depend on the outcome of getFile.
            let hub_text = if acc.byob_attachments.is_empty() {
                &text
            } else {
                &format!(
                    "{}\n\n[Attachment unavailable: Telegram files cannot be forwarded to the Hub.]",
                    acc.text
                )
            };
            let mut msg = UnifiedInboundMessage {
                platform: ChannelPlatform::Telegram,
                connection_id: acc.connection_id.clone(),
                conversation_key: acc.conversation_key.clone(),
                existing_thread_id,
                suggested_thread_id,
                input_source: acc.input_source.clone(),
                sender_id: sender_id.clone(),
                linked: acc.linked,
                text: crate::channel_tools::with_identity(hub_text, identity.clone()),
                effective_runtime_mode: acc.effective_runtime_mode.clone(),
                target_bot_id: acc.bound_bot_id.clone(),
                client_request_id: format!("telegram:{cid}:{msg_key}"),
                attachments: Vec::new(),
                auth_header_value: None,
            };
            let on_accepted = |accepted: AcceptedInbound<'_>| {
                if !deps.live.wanted(accepted) {
                    return;
                }
                unified_telegram_turns::follow_telegram_turn(
                    deps,
                    sink,
                    unified_telegram_turns::TelegramTurn {
                        connection: &cid,
                        chat: &chat_id,
                        topic: acc.normalized_message_thread_id,
                        sender: &sender_id,
                        thread: accepted.thread,
                        text: &acc.text,
                        private_and_linked: is_direct_message && acc.linked,
                        since_ms: now,
                    },
                );
            };
            let tid = match deps.route(&msg).await? {
                Some(tid) => tid,
                None => {
                    msg.attachments = attachments;
                    if !acc.byob_attachments.is_empty() {
                        msg.text = crate::channel_tools::with_identity(&text, identity);
                    }
                    sink.deliver_inbound(msg, &on_accepted).await?
                }
            };
            if tid.as_str() != mapped.thread_id {
                return Err("Telegram conversation changed during delivery".into());
            }
            if callback_query_id.is_none() {
                let app_event = AppEventEnvelope {
                    provider: AppEventProvider::Telegram,
                    connection_id: cid.clone(),
                    account_id: acc.goat_account_id.clone(),
                    event_type: if is_direct_message {
                        "message.direct"
                    } else {
                        "message"
                    }
                    .into(),
                    channel_id: Some(chat_id.clone()),
                    conversation_key: Some(acc.conversation_key.clone()),
                    sender_id: Some(sender_id.clone()),
                    dedup_key: format!("telegram:{cid}:{msg_key}"),
                    text: acc.text.clone(),
                    payload: serde_json::json!({
                        "chatId": chat_id.clone(),
                        "chatTitle": chat_title,
                        "messageThreadId": acc.normalized_message_thread_id,
                        "senderId": sender_id,
                        "text": acc.text.clone(),
                        "isDirect": is_direct_message,
                    }),
                    ingress_signature_verified: true,
                    received_at_ms: i64::try_from(now).unwrap_or(i64::MAX),
                };
                deps.app_event_sink
                    .offer(app_event)
                    .map_err(|err| err.to_string())?;
            }
            deps.telegram
                .commit_admitted(&acc.dedup_keys, now_ms())
                .map_err(|e| e.to_string())?;
            deps.telegram.record_tool_input(&acc);
        }
        TelegramIngestOutcome::AccountLinked {
            reply_chat_id,
            reply_message_thread_id,
            ..
        } => {
            enqueue_telegram_notice(
                deps,
                cid,
                format!("linked:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                "Your Telegram account is now linked to GOAT.".into(),
                now,
            );
        }
        TelegramIngestOutcome::ConversationReset {
            reply_chat_id,
            reply_message_thread_id,
        } => {
            enqueue_telegram_notice(
                deps,
                cid,
                format!("new-conv:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                "Started a new GOAT conversation. Send a message to begin.".into(),
                now,
            );
        }
        TelegramIngestOutcome::ManagedBotRequested {
            reply_chat_id,
            suggested_name,
            suggested_username,
        } => {
            send_telegram_managed_bot_prompt(
                deps,
                sink,
                &cid,
                lease_seq,
                &reply_chat_id,
                &sender_id,
                &msg_key,
                suggested_name,
                suggested_username,
                now,
            )
            .await;
        }
        TelegramIngestOutcome::LinkCodeRejected {
            attempts_remaining,
            reply_chat_id,
            reply_message_thread_id,
        } => {
            let _ = deps.telegram.commit_admitted(
                &TelegramDedupKeys {
                    connection_id: cid.clone(),
                    update_id,
                    album_update_ids,
                    callback_query_id,
                },
                now,
            );
            enqueue_telegram_notice(
                deps,
                cid,
                format!("link-rejected:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                format!(
                    "Invalid or expired link code ({attempts_remaining} attempts remaining). Generate a fresh code in GOAT Settings > Channels > Telegram."
                ),
                now,
            );
        }
        TelegramIngestOutcome::LinkCodeLockedOut {
            retry_after_ms,
            reply_chat_id,
            reply_message_thread_id,
        } => {
            let _ = deps.telegram.commit_admitted(
                &TelegramDedupKeys {
                    connection_id: cid.clone(),
                    update_id,
                    album_update_ids,
                    callback_query_id,
                },
                now,
            );
            let mins = retry_after_ms.div_ceil(60_000).max(1);
            enqueue_telegram_notice(
                deps,
                cid,
                format!("link-locked:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                format!(
                    "Too many failed link attempts. Wait {mins} minute(s) and try again with a fresh code from GOAT."
                ),
                now,
            );
        }
        TelegramIngestOutcome::Denied {
            reason: TelegramAuthDenyReason::AccountNotLinked,
        } => {
            let _ = deps.telegram.commit_admitted(
                &TelegramDedupKeys {
                    connection_id: cid.clone(),
                    update_id,
                    album_update_ids,
                    callback_query_id,
                },
                now,
            );
            if is_direct_message && allow_telegram_notice_cooldown(deps, &cid, &sender_id) {
                enqueue_telegram_notice(
                    deps,
                    cid,
                    format!("unlinked:{msg_key}"),
                    lease_seq,
                    chat_id,
                    normalized_thread_id,
                    Some(sender_id),
                    "Link your Telegram account to GOAT first: in GOAT open Settings > Channels > Telegram, generate a link code, and send me link <code> in a DM.".into(),
                    now,
                );
            }
        }
        TelegramIngestOutcome::PinnedBotDeleted {
            notice,
            reply_chat_id,
            reply_message_thread_id,
            ..
        } => {
            enqueue_telegram_notice(
                deps,
                cid,
                format!("notice:{msg_key}"),
                lease_seq,
                reply_chat_id,
                reply_message_thread_id,
                Some(sender_id),
                notice,
                now,
            );
        }
        TelegramIngestOutcome::RejectedStaleLease { error } => return Err(error.to_string()),
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason mirrors TelegramOutboxEnqueueRequest fields
pub(super) fn enqueue_telegram_notice(
    deps: &RuntimeDeps,
    connection_id: String,
    idempotency_key: String,
    lease_seq: u64,
    chat_id: String,
    message_thread_id: Option<i64>,
    target_external_user_id: Option<String>,
    text: String,
    now: u64,
) {
    let _ = deps.telegram.enqueue_reply(
        TelegramOutboxEnqueueRequest {
            connection_id,
            idempotency_key,
            lease_seq,
            chat_id,
            message_thread_id,
            reply_to_message_id: None,
            target_external_user_id,
            text,
            parse_mode: None,
            max_attempts: None,
        },
        now,
    );
    deps.outbox_notify.notify_waiters();
    deps.managed_outbox_notify.notify_one();
}
