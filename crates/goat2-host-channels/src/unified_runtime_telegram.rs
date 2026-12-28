//! BYOB Telegram polling and outbox worker for the unified channel runtime: `getUpdates` events,
//! attachments, callback answers and managed-bot prompts.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{ChannelConnectionMode, ChannelPlatform, RuntimeMode};
use tokio::sync::watch;

use crate::attachments::{
    ChannelAttachmentFailure, ChannelAttachmentRef, sanitize_attachment_filename,
};
use crate::slack_attachments_extract::append_failure_notices;
use crate::telegram::bot_api::{
    KeyboardButtonRequestManagedBot, SendMessageOutcome, TelegramApiError, TelegramUpdate,
};
use crate::telegram::format::parse_chat_id;
use crate::telegram::{
    AcceptedTelegramInput, TelegramInboundAttachmentMeta, TelegramInboundEvent,
    redact_telegram_error,
};

use super::{
    FlushCadence, OUTBOX_BATCH_LIMIT, RuntimeDeps, SupervisedTask, UnifiedChannelInboundSink,
    enqueue_telegram_notice, now_ms, process_telegram_inbound, redact_err, resolve_runtime_creds,
    run_periodic_flusher, unified_telegram_turns, wait_backoff,
};

// -----------------------------------------------------------------------------
// BYOB Telegram Polling + Outbox Worker
// -----------------------------------------------------------------------------

pub(super) fn ensure_telegram_lease(deps: &RuntimeDeps, cid: &str) -> Option<u64> {
    let now = now_ms();
    if let Some(seq) = deps
        .leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .telegram
        .get(cid)
        .copied()
        && deps
            .telegram
            .leases()
            .verify_fence(cid, &deps.holder_id, seq, now)
            .is_ok()
    {
        return Some(seq);
    }
    let lease = deps
        .telegram
        .leases()
        .acquire(cid, &deps.holder_id, now)
        .ok()?;
    let _ = deps
        .telegram
        .store()
        .mark_stale_in_flight_ambiguous(cid, lease.lease_seq, now);
    deps.leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .telegram
        .insert(cid.to_owned(), lease.lease_seq);
    Some(lease.lease_seq)
}

pub(super) fn spawn_telegram_byob_worker(
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    cid: String,
) -> Option<SupervisedTask> {
    let origin = deps.telegram.poll_origin(&cid)?;
    let (lease_seq, token) = (
        ensure_telegram_lease(&deps, &cid)?,
        deps.telegram.load_bot_token(&cid).ok()??,
    );
    let initial_offset = deps
        .telegram
        .store()
        .get_connection(&cid)
        .ok()
        .flatten()
        .map_or(0, |c| c.polling_offset);
    unified_telegram_turns::sweep_telegram(&deps, &sink, &cid);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (d_p, c_p, rx_p) = (deps.clone(), cid.clone(), shutdown_rx.clone());
    let h_poll = tokio::spawn(async move {
        let (mut offset, mut backoff) = (initial_offset, Duration::from_millis(250));
        loop {
            if *rx_p.borrow() || d_p.telegram.poll_origin(&c_p) != Some(origin) {
                return;
            }
            let api = d_p.telegram.api().clone();
            let reconnect_notify = d_p.outbox_notify.clone();
            let res = api
                .run_polling_loop_with_reconnect(
                    &token,
                    offset,
                    d_p.telegram_poll_timeout_secs,
                    rx_p.clone(),
                    |upd| {
                        let (d, s, c, tok) =
                            (d_p.clone(), sink.clone(), c_p.clone(), token.clone());
                        async move {
                            if d.telegram.poll_origin(&c) != Some(origin) {
                                return Ok(());
                            }
                            let managed_bot_info = upd
                                .managed_bot
                                .as_ref()
                                .map(|m| (m.bot.id, m.user.id.to_string(), m.user.id.to_string()))
                                .or_else(|| {
                                    let msg = upd.message.as_ref()?;
                                    let created = msg.managed_bot_created.as_ref()?;
                                    if msg.chat.chat_type != "private" {
                                        return None;
                                    }
                                    let from = msg.from.as_ref()?;
                                    if from.is_bot {
                                        return None;
                                    }
                                    Some((
                                        created.bot.id,
                                        from.id.to_string(),
                                        msg.chat.id.to_string(),
                                    ))
                                });
                            if let Some((bot_id, owner_uid, reply_chat)) = managed_bot_info {
                                let parent_enabled = d
                                    .telegram
                                    .get_connection(&c)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|(cfg, _)| cfg.enabled);
                                let verified_link = if parent_enabled {
                                    d.telegram
                                        .store()
                                        .lookup_linked_user(&c, &owner_uid)
                                        .ok()
                                        .flatten()
                                        .filter(|l| {
                                            l.runtime_mode_ceiling == RuntimeMode::FullAccess
                                        })
                                } else {
                                    None
                                };
                                let new_cid = format!("telegram-managed-bot-{bot_id}");
                                let already_provisioned = d
                                    .telegram
                                    .get_connection(&new_cid)
                                    .ok()
                                    .flatten()
                                    .is_some();
                                if let Some(link) = verified_link
                                    && !already_provisioned
                                    && let Ok(cfg) = d
                                        .telegram
                                        .provision_managed_bot_for_owner(
                                            &tok,
                                            bot_id,
                                            Some(new_cid),
                                            Some((
                                                &owner_uid,
                                                &link.account_id,
                                                link.runtime_mode_ceiling,
                                            )),
                                            now_ms(),
                                        )
                                        .await
                                {
                                    activate_telegram_byob_worker(&d, &s, &cfg.connection_id);
                                    let handle = cfg
                                        .bot_handle
                                        .as_deref()
                                        .map(|h| format!("@{}", h.trim_start_matches('@')))
                                        .unwrap_or_else(|| cfg.connection_id.clone());
                                    enqueue_telegram_notice(
                                        &d,
                                        c.clone(),
                                        format!("managed-bot-ready:{bot_id}"),
                                        lease_seq,
                                        reply_chat,
                                        None,
                                        Some(owner_uid),
                                        format!(
                                            "Your dedicated GOAT bot {handle} is ready! Open it in Telegram to start chatting."
                                        ),
                                        now_ms(),
                                    );
                                }
                                return Ok::<(), String>(());
                            }
                            let delivered = |id| {
                                let seen = d.telegram.store();
                                seen.is_duplicate_event(&c, Some(id), None, now_ms())
                                    .is_ok_and(|seen| seen)
                            };
                            if let Some(ev) = telegram_album_to_event(
                                &c,
                                &d.holder_id,
                                lease_seq,
                                upd,
                                delivered,
                            ) {
                                process_telegram_inbound(&d, &s, lease_seq, ev, origin).await?;
                            }
                            Ok::<(), String>(())
                        }
                    },
                    |next| {
                        if d_p.telegram.poll_origin(&c_p) != Some(origin) {
                            return Err("Telegram poller replaced".to_owned());
                        }
                        d_p.telegram
                            .store()
                            .commit_polling_offset(&c_p, next)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    },
                    move || reconnect_notify.notify_waiters(),
                )
                .await;
            match res {
                Ok(n) => {
                    offset = n;
                    if *rx_p.borrow() {
                        return;
                    }
                }
                Err(TelegramApiError::PollingConflict { description }) => {
                    let _ = d_p.telegram.record_runtime_error(
                        &c_p,
                        &format!(
                            "Telegram polling conflict (409): another poller or webhook is active ({description})"
                        ),
                        &[&token],
                    );
                    return;
                }
                Err(_) if !wait_backoff(&mut backoff, &rx_p).await => return,
                Err(_) => {}
            }
        }
    });
    let ((d1, c1), (d2, c2)) = ((deps.clone(), cid.clone()), (deps.clone(), cid));
    let h_out = tokio::spawn(run_periodic_flusher(
        deps.outbox_flush_interval,
        deps.outbox_notify.clone(),
        shutdown_rx,
        move || {
            let _ = d1
                .telegram
                .leases()
                .renew(&c1, &d1.holder_id, lease_seq, now_ms());
        },
        move || {
            let (d, c) = (d2.clone(), c2.clone());
            async move {
                let _ = d
                    .telegram
                    .flush_outbox(&c, &d.holder_id, lease_seq, now_ms(), OUTBOX_BATCH_LIMIT)
                    .await;
                if d.telegram.store().has_active_outbox(Some(&c)) {
                    FlushCadence::ActiveOrPending
                } else {
                    FlushCadence::Idle
                }
            }
        },
    ));
    Some(SupervisedTask {
        shutdown_tx,
        handles: vec![h_poll, h_out],
    })
}

/// One event for an album: the files of every part, the texts under them, and the first part's place. A part an earlier
/// delivery already recorded (the host stopped before it confirmed the album) is left out.
pub(super) fn telegram_album_to_event(
    cid: &str,
    holder: &str,
    lease_seq: u64,
    mut first: TelegramUpdate,
    delivered: impl Fn(i64) -> bool,
) -> Option<TelegramInboundEvent> {
    let later = std::mem::take(&mut first.album);
    if later.is_empty() {
        return telegram_update_to_event(cid, holder, lease_seq, first);
    }
    let mut parts = std::iter::once(first)
        .chain(later)
        .filter(|part| !delivered(part.update_id))
        .filter_map(|part| telegram_update_to_event(cid, holder, lease_seq, part));
    let mut event = parts.next()?;
    for part in parts {
        event.album_update_ids.extend(part.update_id);
        event.attachments.extend(part.attachments);
        if !part.text.is_empty() {
            if !event.text.is_empty() {
                event.text.push('\n');
            }
            event.text.push_str(&part.text);
        }
    }
    Some(event)
}

fn telegram_update_to_event(
    cid: &str,
    holder: &str,
    lease_seq: u64,
    upd: TelegramUpdate,
) -> Option<TelegramInboundEvent> {
    if let Some(m) = upd.message {
        let mut attachments = Vec::new();
        if let Some(doc) = m.document {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: doc.file_id,
                file_name: doc.file_name,
                mime_type: doc.mime_type,
                file_size: doc.file_size,
            });
        }
        if let Some(p) = m.photo.into_iter().last() {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: p.file_id,
                file_name: Some("photo.jpg".into()),
                mime_type: Some("image/jpeg".into()),
                file_size: p.file_size,
            });
        }
        if let Some(audio) = m.audio {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: audio.file_id,
                file_name: audio.file_name.or_else(|| Some("audio.mp3".into())),
                mime_type: audio.mime_type.or_else(|| Some("audio/mpeg".into())),
                file_size: audio.file_size,
            });
        }
        if let Some(video) = m.video {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: video.file_id,
                file_name: video.file_name.or_else(|| Some("video.mp4".into())),
                mime_type: video.mime_type.or_else(|| Some("video/mp4".into())),
                file_size: video.file_size,
            });
        }
        if let Some(voice) = m.voice {
            attachments.push(TelegramInboundAttachmentMeta {
                file_id: voice.file_id,
                file_name: Some("voice.ogg".into()),
                mime_type: voice.mime_type.or_else(|| Some("audio/ogg".into())),
                file_size: voice.file_size,
            });
        }
        let user_id = m
            .from
            .as_ref()
            .map(|u| u.id.to_string())
            .unwrap_or_default();
        let user_display_name = m.from.as_ref().and_then(|u| {
            u.username
                .clone()
                .or_else(|| (!u.first_name.is_empty()).then(|| u.first_name.clone()))
        });
        return Some(TelegramInboundEvent {
            connection_id: cid.to_owned(),
            holder_machine_id: holder.to_owned(),
            lease_seq,
            update_id: Some(upd.update_id),
            album_update_ids: Vec::new(),
            callback_query_id: None,
            chat_id: m.chat.id.to_string(),
            chat_title: m.chat.title,
            message_thread_id: m.message_thread_id,
            is_direct_message: m.chat.chat_type == "private",
            user_id,
            user_display_name,
            is_bot: m.from.as_ref().is_some_and(|u| u.is_bot),
            message_id: m.message_id.to_string(),
            text: m.text.or(m.caption).unwrap_or_default(),
            requested_runtime_mode: None,
            attachments,
            active_bot_ids: None,
        });
    }
    let cb = upd.callback_query?;
    let chat = cb.message.as_ref().map(|m| &m.chat);
    Some(TelegramInboundEvent {
        connection_id: cid.to_owned(),
        holder_machine_id: holder.to_owned(),
        lease_seq,
        update_id: Some(upd.update_id),
        album_update_ids: Vec::new(),
        callback_query_id: Some(cb.id.clone()),
        chat_id: chat.map(|c| c.id.to_string()).unwrap_or_default(),
        chat_title: chat.and_then(|c| c.title.clone()),
        message_thread_id: cb.message.as_ref().and_then(|m| m.message_thread_id),
        is_direct_message: chat.is_some_and(|c| c.chat_type == "private"),
        user_id: cb.from.id.to_string(),
        user_display_name: cb.from.username.or(Some(cb.from.first_name)),
        is_bot: cb.from.is_bot,
        message_id: cb
            .message
            .as_ref()
            .map(|m| m.message_id.to_string())
            .unwrap_or(cb.id),
        text: cb.data.unwrap_or_default(),
        requested_runtime_mode: None,
        attachments: Vec::new(),
        active_bot_ids: None,
    })
}

pub(super) async fn resolve_telegram_attachments(
    deps: &RuntimeDeps,
    cid: &str,
    acc: &AcceptedTelegramInput,
) -> (Vec<ChannelAttachmentRef>, String) {
    let (mut refs, mut failures) = (Vec::new(), Vec::new());
    let fail = |id: &str, name: Option<&str>, reason: String| ChannelAttachmentFailure {
        external_id: id.to_owned(),
        filename: sanitize_attachment_filename(name, Some(id)),
        reason,
    };
    if !acc.byob_attachments.is_empty() {
        match deps.telegram.load_bot_token(cid).ok().flatten() {
            Some(tok) => {
                for m in &acc.byob_attachments {
                    match deps
                        .telegram
                        .api()
                        .get_file(ChannelConnectionMode::Byob, &tok, &m.file_id)
                        .await
                    {
                        Ok(f) => refs.push(ChannelAttachmentRef {
                            channel_kind: "telegram".into(),
                            external_id: m.file_id.clone(),
                            download_url: f.download_url,
                            filename: m.file_name.clone(),
                            declared_mime_type: m.mime_type.clone(),
                            declared_size_bytes: f.file_size.or(m.file_size),
                        }),
                        Err(e) => failures.push(fail(
                            &m.file_id,
                            m.file_name.as_deref(),
                            redact_telegram_error(&e.to_string(), &[&tok]),
                        )),
                    }
                }
            }
            None => {
                for m in &acc.byob_attachments {
                    failures.push(fail(
                        &m.file_id,
                        m.file_name.as_deref(),
                        "Telegram BYOB token unavailable".into(),
                    ));
                }
            }
        }
    }
    for n in &acc.managed_attachment_notices {
        failures.push(fail(&n.file_id, n.file_name.as_deref(), n.notice.clone()));
    }
    (
        refs,
        append_failure_notices(acc.text.clone(), &failures, BLOB_THRESHOLD_BYTES),
    )
}

pub(super) fn activate_telegram_byob_worker(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    cid: &str,
) {
    let Some(state_arc) = deps.supervisor_state.upgrade() else {
        return;
    };
    let mut st = state_arc.lock().unwrap_or_else(|p| p.into_inner());
    if !st.started {
        return;
    }
    if let Some(prev) = st.telegram_workers.remove(cid) {
        prev.signal_and_abort();
    }
    if deps
        .telegram
        .get_connection(cid)
        .ok()
        .flatten()
        .is_some_and(|(c, _)| c.enabled && c.mode == ChannelConnectionMode::Byob)
        && let Some(task) = spawn_telegram_byob_worker(deps.clone(), sink.clone(), cid.to_owned())
    {
        st.telegram_workers.insert(cid.to_owned(), task);
    }
}

pub(super) async fn answer_telegram_callback_best_effort(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    cid: &str,
    chat_id: &str,
    callback_query_id: &str,
) {
    let mode = deps
        .telegram
        .get_connection(cid)
        .ok()
        .flatten()
        .map(|(c, _)| c.mode);
    match mode {
        Some(ChannelConnectionMode::Byob) => {
            if let Some(tok) = deps.telegram.load_bot_token(cid).ok().flatten() {
                let _ = deps
                    .telegram
                    .api()
                    .answer_callback_query(&tok, callback_query_id, None, false)
                    .await;
            }
        }
        Some(ChannelConnectionMode::OAuthManaged) => {
            if let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref()) {
                let _ = deps
                    .bridge_http
                    .send_managed_outbound(
                        &jwt,
                        &nid,
                        ChannelPlatform::Telegram,
                        serde_json::json!({
                            "chatId": chat_id,
                            "method": "answerCallbackQuery",
                            "payload": { "callback_query_id": callback_query_id },
                        }),
                    )
                    .await;
            }
        }
        None => {}
    }
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit request parameters for Bot API 9.6 managed bot prompt
pub(super) async fn send_telegram_managed_bot_prompt(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    cid: &str,
    lease_seq: u64,
    chat_id: &str,
    sender_id: &str,
    msg_key: &str,
    suggested_name: Option<String>,
    suggested_username: Option<String>,
    now: u64,
) {
    let request_id = ((now % 2_000_000_000) as i32).max(1);
    let prompt_text = "Tap the button below to create your dedicated GOAT bot in Telegram:";
    let button_text = "Create GOAT Bot";
    let mode = deps
        .telegram
        .get_connection(cid)
        .ok()
        .flatten()
        .map(|(c, _)| c.mode);
    let err_msg = match mode {
        Some(ChannelConnectionMode::Byob) => {
            match (
                deps.telegram.load_bot_token(cid).ok().flatten(),
                parse_chat_id(chat_id).ok(),
            ) {
                (Some(tok), Some(chat_i64)) => {
                    let req = KeyboardButtonRequestManagedBot {
                        request_id,
                        suggested_name,
                        suggested_username,
                    };
                    match deps
                        .telegram
                        .api()
                        .send_managed_bot_request(&tok, chat_i64, prompt_text, button_text, &req)
                        .await
                    {
                        SendMessageOutcome::Delivered { .. } => None,
                        SendMessageOutcome::PermanentError { message, .. }
                        | SendMessageOutcome::RateLimited { message, .. }
                        | SendMessageOutcome::Ambiguous { message } => Some(message),
                    }
                }
                _ => Some("Telegram bot token or chat_id unavailable".into()),
            }
        }
        Some(ChannelConnectionMode::OAuthManaged) => {
            if let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref()) {
                let mut mb_req = serde_json::json!({
                    "request_id": request_id,
                    "button_text": button_text,
                });
                if let Some(name) = suggested_name {
                    mb_req["suggested_name"] = serde_json::json!(name);
                }
                if let Some(username) = suggested_username {
                    mb_req["suggested_username"] = serde_json::json!(username);
                }
                deps.bridge_http
                    .send_managed_outbound(
                        &jwt,
                        &nid,
                        ChannelPlatform::Telegram,
                        serde_json::json!({
                            "chatId": chat_id,
                            "method": "sendMessage",
                            "payload": {
                                "text": prompt_text,
                                "managed_bot_request": mb_req,
                            },
                        }),
                    )
                    .await
                    .err()
                    .map(|e| redact_err(&e.to_string(), &[&jwt]))
            } else {
                Some("GOAT host entitlement unavailable".into())
            }
        }
        None => Some("Telegram connection unavailable".into()),
    };
    if err_msg.is_some() {
        enqueue_telegram_notice(
            deps,
            cid.to_owned(),
            format!("createbot-err:{msg_key}"),
            lease_seq,
            chat_id.to_owned(),
            None,
            Some(sender_id.to_owned()),
            "Could not open Telegram managed-bot creation. Make sure Bot Management Mode is enabled in @BotFather and try again.".into(),
            now,
        );
    }
}

pub(super) fn allow_telegram_notice_cooldown(
    deps: &RuntimeDeps,
    cid: &str,
    sender_id: &str,
) -> bool {
    const COOLDOWN: Duration = Duration::from_secs(60);
    const MAX_ENTRIES: usize = 2_048;
    let now = Instant::now();
    let mut map = deps
        .tg_notice_cooldown
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let key = (cid.to_owned(), sender_id.to_owned());
    if let Some(last) = map.get(&key)
        && now.saturating_duration_since(*last) < COOLDOWN
    {
        return false;
    }
    if map.len() >= MAX_ENTRIES {
        map.retain(|_, ts| now.saturating_duration_since(*ts) < COOLDOWN);
        if map.len() >= MAX_ENTRIES {
            map.clear();
        }
    }
    map.insert(key, now);
    true
}
