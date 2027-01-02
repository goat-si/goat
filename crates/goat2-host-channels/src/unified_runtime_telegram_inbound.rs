//! Inbound Telegram message handling for the unified channel runtime and its notice outbox entries.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use goat2_contracts::{AppEventProvider, ChannelPlatform, RuntimeMode};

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

struct MsgKey<'a> {
    update_id: Option<i64>,
    album_update_ids: &'a [i64],
    callback_query_id: Option<&'a str>,
    fallback_message_id: &'a str,
}

impl<'a> MsgKey<'a> {
    fn to_cow(&self) -> Cow<'a, str> {
        if self.update_id.is_some() {
            Cow::Owned(self.to_string())
        } else if let Some(cb_id) = self.callback_query_id {
            Cow::Borrowed(cb_id)
        } else {
            Cow::Borrowed(self.fallback_message_id)
        }
    }
}

// An album is named by exactly the parts it has: the host takes a repeated name for the same message.
impl fmt::Display for MsgKey<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(first) = self.update_id {
            write!(f, "{first}")?;
            for part in self.album_update_ids {
                write!(f, "+{}", part - first)?;
            }
            Ok(())
        } else if let Some(cb_id) = self.callback_query_id {
            f.write_str(cb_id)
        } else {
            f.write_str(self.fallback_message_id)
        }
    }
}

fn commit_and_take_cid(
    deps: &RuntimeDeps,
    cid: String,
    update_id: Option<i64>,
    album_update_ids: Vec<i64>,
    callback_query_id: Option<String>,
    now: u64,
) -> String {
    let keys = TelegramDedupKeys {
        connection_id: cid,
        update_id,
        album_update_ids,
        callback_query_id,
    };
    let _ = deps.telegram.commit_admitted(&keys, now);
    keys.connection_id
}

pub(super) async fn process_telegram_inbound(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    lease_seq: u64,
    event: TelegramInboundEvent,
    origin: crate::telegram::InboundOrigin,
) -> Result<(), String> {
    if let Some(cb_id) = event.callback_query_id.as_deref()
        && crate::telegram::is_stop_callback_data(&event.text)
    {
        return unified_telegram_turns::handle_telegram_stop_callback(
            deps, sink, &event, origin, cb_id,
        )
        .await;
    }
    let now = now_ms();
    let update_id = event.update_id;
    let normalized_thread_id = normalize_message_thread_id(event.message_thread_id);
    let is_direct_message = event.is_direct_message;
    let cid = event.connection_id.clone();
    let chat_id = event.chat_id.clone();
    let sender_id = event.user_id.clone();
    let album_update_ids = event.album_update_ids.clone();
    let callback_query_id = event.callback_query_id.clone();
    let fallback_message_id =
        (update_id.is_none() && callback_query_id.is_none()).then(|| event.message_id.clone());
    let chat_title = event.chat_title.clone();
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
    let msg_key = MsgKey {
        update_id,
        album_update_ids: &album_update_ids,
        callback_query_id: callback_query_id.as_deref(),
        fallback_message_id: fallback_message_id.as_deref().unwrap_or_default(),
    };
    match outcome {
        TelegramIngestOutcome::Accepted(acc) => {
            let mut acc = *acc;
            // The Hub snapshots the conversation during delivery. Reserve the
            // route first, so even a lost seal reply retries on the same thread.
            let candidate = format!(
                "{}{}",
                acc.suggested_thread_id_prefix,
                uuid::Uuid::new_v4().simple()
            );
            let conv = TelegramConversation {
                connection_id: cid,
                conversation_key: acc.conversation_key.clone(),
                thread_id: candidate,
                pinned_bot_id: acc.bound_bot_id.take(),
                chat_id,
                message_thread_id: acc.normalized_message_thread_id,
                notified_seq: 0,
                created_at_ms: now,
            };
            let mapped = deps
                .telegram
                .store()
                .insert_or_get_conversation(&conv)
                .map_err(|e| e.to_string())?;
            let TelegramConversation {
                connection_id: cid,
                conversation_key,
                thread_id: candidate,
                pinned_bot_id: target_bot_id,
                chat_id,
                ..
            } = conv;
            let existing_thread_id =
                (mapped.thread_id != candidate).then(|| mapped.thread_id.clone());
            let suggested_thread_id = mapped.thread_id.clone();
            let (attachments, text) = resolve_telegram_attachments(deps, &cid, &acc).await;
            // Telegram download URLs contain the bot token. Route the caption with a
            // stable notice so Hub retries never depend on the outcome of getFile.
            let (hub_text, local_text) = if acc.byob_attachments.is_empty() {
                (text, None)
            } else {
                (
                    format!(
                        "{}\n\n[Attachment unavailable: Telegram files cannot be forwarded to the Hub.]",
                        acc.text
                    ),
                    Some(text),
                )
            };
            let client_request_id = format!("telegram:{cid}:{msg_key}");
            // record_tool_input only reads routing, text, dedup_keys, and tool_session_id.
            let effective_runtime_mode = std::mem::replace(
                &mut acc.effective_runtime_mode,
                RuntimeMode::ApprovalRequired,
            );
            let mut msg = UnifiedInboundMessage {
                platform: ChannelPlatform::Telegram,
                connection_id: cid,
                conversation_key,
                existing_thread_id,
                suggested_thread_id,
                input_source: acc.input_source.clone(),
                sender_id: sender_id.clone(),
                linked: acc.linked,
                text: hub_text,
                effective_runtime_mode,
                target_bot_id,
                client_request_id,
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
                        connection: &acc.connection_id,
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
                    if let Some(local_text) = local_text {
                        msg.text = local_text;
                    }
                    sink.deliver_inbound(msg, &on_accepted).await?
                }
            };
            if tid.as_str() != mapped.thread_id {
                return Err("Telegram conversation changed during delivery".into());
            }
            if callback_query_id.is_none() {
                let dedup_key = format!("telegram:{}:{msg_key}", acc.connection_id);
                let payload = serde_json::json!({
                    "chatId": &chat_id,
                    "chatTitle": chat_title,
                    "messageThreadId": acc.normalized_message_thread_id,
                    "senderId": &sender_id,
                    "text": &acc.text,
                    "isDirect": is_direct_message,
                });
                let app_event = AppEventEnvelope {
                    provider: AppEventProvider::Telegram,
                    connection_id: acc.connection_id.clone(),
                    account_id: acc.goat_account_id.take(),
                    event_type: if is_direct_message {
                        "message.direct"
                    } else {
                        "message"
                    }
                    .into(),
                    channel_id: Some(chat_id),
                    conversation_key: Some(acc.conversation_key.clone()),
                    sender_id: Some(sender_id),
                    dedup_key,
                    text: acc.text.clone(),
                    payload,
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
            let key = msg_key.to_cow();
            send_telegram_managed_bot_prompt(
                deps,
                sink,
                &cid,
                lease_seq,
                &reply_chat_id,
                &sender_id,
                &key,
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
            let idempotency_key = format!("link-rejected:{msg_key}");
            let cid = commit_and_take_cid(
                deps,
                cid,
                update_id,
                album_update_ids,
                callback_query_id,
                now,
            );
            enqueue_telegram_notice(
                deps,
                cid,
                idempotency_key,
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
            let idempotency_key = format!("link-locked:{msg_key}");
            let cid = commit_and_take_cid(
                deps,
                cid,
                update_id,
                album_update_ids,
                callback_query_id,
                now,
            );
            let mins = retry_after_ms.div_ceil(60_000).max(1);
            enqueue_telegram_notice(
                deps,
                cid,
                idempotency_key,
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
            let idempotency_key = format!("unlinked:{msg_key}");
            let cid = commit_and_take_cid(
                deps,
                cid,
                update_id,
                album_update_ids,
                callback_query_id,
                now,
            );
            if is_direct_message && allow_telegram_notice_cooldown(deps, &cid, &sender_id) {
                enqueue_telegram_notice(
                    deps,
                    cid,
                    idempotency_key,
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
