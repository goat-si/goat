//! BYOB Discord Gateway worker for the unified channel runtime: the gateway, inbound and outbox tasks,
//! direct interaction notices, and inbound Discord message handling.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{AppEventProvider, ChannelConnectionStatus, ChannelPlatform};
use tokio::sync::{mpsc, watch};

use crate::app_event_sink::AppEventEnvelope;
use crate::attachments::ChannelAttachmentRef;
use crate::discord::config_store::{DiscordConversation, DiscordOutboxEnqueueRequest};
use crate::discord::gateway::{
    BotMention, DISCORD_DEFAULT_INTENTS, GatewayLoopEvent, run_gateway_loop,
};
use crate::discord::rest::DiscordRestError;
use crate::discord::{DiscordAuthDenyReason, DiscordInboundEvent, DiscordIngestOutcome};
use zeroize::Zeroizing;

use super::unified_discord_interactions::{DISCORD_INTERACTION_TTL_MS, PendingDiscordInteraction};

use super::{
    AcceptedInbound, FlushCadence, RuntimeDeps, SupervisedTask, UnifiedChannelInboundSink,
    UnifiedInboundMessage, now_ms, redact_err, resolve_runtime_creds, run_periodic_flusher,
    short_id, unified_discord_outbox, unified_discord_turns, wait_backoff,
};

// -----------------------------------------------------------------------------
// BYOB Discord Gateway + Outbox Worker
// -----------------------------------------------------------------------------

pub(super) fn ensure_discord_lease(deps: &RuntimeDeps, cid: &str) -> Option<u64> {
    let now = now_ms();
    if let Ok(Some(cur)) = deps.discord.leases().current_state(cid, now)
        && cur.active
        && cur.holder_machine_id.as_deref() == Some(deps.holder_id.as_str())
    {
        deps.leases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .discord
            .insert(cid.to_owned(), cur.lease_seq);
        return Some(cur.lease_seq);
    }
    let lease = deps
        .discord
        .leases()
        .acquire(cid, &deps.holder_id, now)
        .ok()?;
    let _ = deps
        .discord
        .store()
        .mark_stale_in_flight_ambiguous(cid, lease.lease_seq, now);
    deps.leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .discord
        .insert(cid.to_owned(), lease.lease_seq);
    Some(lease.lease_seq)
}

pub(super) fn spawn_discord_byob_worker(
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    cid: String,
) -> Option<SupervisedTask> {
    let (lease_seq, token) = (
        ensure_discord_lease(&deps, &cid)?,
        deps.discord.load_bot_token(&cid).ok()??,
    );
    let initial_bot = deps
        .discord
        .store()
        .get_connection(&cid)
        .ok()
        .flatten()
        .and_then(|c| c.bot_user_id);
    unified_discord_turns::sweep_discord(&deps, &sink, &cid);
    let ((shutdown_tx, shutdown_rx), (events_tx, mut events_rx)) =
        (watch::channel(false), mpsc::channel::<GatewayLoopEvent>(64));
    let (d_gw, c_gw, rx_gw) = (deps.clone(), cid.clone(), shutdown_rx.clone());
    let h_gw = tokio::spawn(async move {
        let mut backoff = Duration::from_millis(250);
        let url = loop {
            if *rx_gw.borrow() {
                return;
            }
            match d_gw.discord.api().get_gateway_bot(&token).await {
                Ok(info) => break info.url,
                Err(err) => {
                    let redacted = redact_err(&err.to_string(), &[token.expose()]);
                    tracing::warn!(connection_id = %c_gw, error = %redacted, "discord get_gateway_bot failed");
                    if matches!(
                        err,
                        DiscordRestError::Unauthorized { .. } | DiscordRestError::InvalidToken
                    ) {
                        let _ = d_gw.discord.record_runtime_status(
                            &c_gw,
                            ChannelConnectionStatus::Error,
                            Some("invalid_token".into()),
                        );
                        return;
                    }
                    if !wait_backoff(&mut backoff, &rx_gw).await {
                        return;
                    }
                }
            }
        };
        run_gateway_loop(
            url,
            token,
            DISCORD_DEFAULT_INTENTS,
            initial_bot,
            events_tx,
            rx_gw,
        )
        .await;
    });
    let (d_in, c_in, mut rx_in) = (deps.clone(), cid.clone(), shutdown_rx.clone());
    let out_sink = sink.clone();
    let h_in = tokio::spawn(async move {
        loop {
            let ev = tokio::select! { biased; _ = rx_in.changed() => if *rx_in.borrow() { break; } else { continue; }, m = events_rx.recv() => match m { Some(e) => e, None => break } };
            match ev {
                GatewayLoopEvent::InboundMessage(_) | GatewayLoopEvent::BotMention(_) => {
                    let (msg, origin) = match ev {
                        GatewayLoopEvent::InboundMessage(msg) => (msg, DiscordOrigin::Gateway),
                        GatewayLoopEvent::BotMention(mention) => {
                            (mention.message().clone(), DiscordOrigin::Bot(mention))
                        }
                        _ => unreachable!(),
                    };
                    let atts: Vec<ChannelAttachmentRef> = msg
                        .attachments
                        .into_iter()
                        .filter(|a| !a.url.trim().is_empty())
                        .map(|a| ChannelAttachmentRef {
                            channel_kind: "discord".into(),
                            external_id: a.id,
                            download_url: a.url,
                            filename: Some(a.filename),
                            declared_mime_type: a.content_type,
                            declared_size_bytes: (a.size > 0).then_some(a.size),
                        })
                        .collect();
                    let conv_key = crate::discord::manager::build_conversation_key(
                        msg.guild_id.as_deref(),
                        &msg.channel_id,
                        msg.thread_id.as_deref(),
                        msg.guild_id.is_none(),
                    );
                    if !msg.author_is_bot
                        && let Ok(Some(conv)) = d_in
                            .discord
                            .store()
                            .get_conversation_by_key(&c_in, &conv_key)
                    {
                        d_in.discord_interactions
                            .evict_edited_for_thread(&conv.thread_id);
                    }
                    let has_attachments = !atts.is_empty();
                    let text = msg.quoted_reference.as_ref().map_or_else(
                        || msg.content.clone(),
                        |quote| {
                            let quote_text = quote
                                .content
                                .chars()
                                .take(goat2_contracts::QUOTE_EXCERPT_MAX_CHARS)
                                .collect::<String>();
                            let quoted = quote_text
                                .lines()
                                .map(|line| format!("> {line}"))
                                .collect::<Vec<_>>()
                                .join("\n");
                            if msg.content.is_empty() {
                                quoted
                            } else {
                                format!("{quoted}\n\n{}", msg.content)
                            }
                        },
                    );
                    let inbound = DiscordInboundEvent {
                        connection_id: c_in.clone(),
                        holder_machine_id: d_in.holder_id.clone(),
                        lease_seq,
                        message_id: Some(msg.message_id),
                        interaction_id: None,
                        is_direct_message: msg.guild_id.is_none(),
                        guild_id: msg.guild_id,
                        guild_name: msg.guild_name,
                        channel_id: msg.channel_id,
                        channel_name: msg.channel_name,
                        discord_thread_id: msg.thread_id,
                        user_id: msg.author_id,
                        username: Some(msg.author_username),
                        author_is_bot: msg.author_is_bot,
                        text,
                        has_attachments,
                        requested_runtime_mode: None,
                    };
                    let result = if inbound.author_is_bot {
                        // A connection refresh can cancel this worker after the actor took the
                        // input. Keep its reservation and receipt together until the host settles it.
                        let (deps, sink) = (d_in.clone(), sink.clone());
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        if !d_in.live.spawn(async move {
                            let outcome = process_discord_inbound(
                                &deps, &sink, lease_seq, inbound, atts, None, origin,
                            )
                            .await;
                            let _ = tx.send(outcome);
                        }) {
                            break;
                        }
                        rx.await
                            .unwrap_or_else(|_| Err("Discord delivery stopped".into()))
                    } else {
                        process_discord_inbound(
                            &d_in, &sink, lease_seq, inbound, atts, None, origin,
                        )
                        .await
                    };
                    if result.is_err() {
                        tracing::warn!("Discord gateway message delivery was not confirmed");
                    }
                }
                GatewayLoopEvent::InboundInteraction(i) => {
                    if i.kind == 4 {
                        continue;
                    }
                    let is_link = i
                        .command_name
                        .as_deref()
                        .is_some_and(|c| c.eq_ignore_ascii_case("link"));
                    let is_stop = i.kind == 3
                        && i.custom_id
                            .as_deref()
                            .is_some_and(crate::telegram::is_stop_callback_data);
                    if is_stop {
                        let _acknowledged = d_in
                            .discord
                            .api()
                            .ack_component(&i.interaction_id, &i.interaction_token)
                            .await;
                    } else if matches!(i.kind, 2 | 3 | 5) && !i.interaction_token.trim().is_empty()
                    {
                        let _ = d_in
                            .discord
                            .api()
                            .ack_interaction_deferred(
                                &i.interaction_id,
                                &i.interaction_token,
                                is_link,
                            )
                            .await;
                    }
                    let text = i
                        .text
                        .or_else(|| i.command_name.map(|c| format!("/{c}")))
                        .or(i.custom_id)
                        .unwrap_or_default();
                    let atts: Vec<ChannelAttachmentRef> = i
                        .attachments
                        .into_iter()
                        .filter(|a| !a.url.trim().is_empty())
                        .map(|a| ChannelAttachmentRef {
                            channel_kind: "discord".into(),
                            external_id: a.id,
                            download_url: a.url,
                            filename: Some(a.filename),
                            declared_mime_type: a.content_type,
                            declared_size_bytes: (a.size > 0).then_some(a.size),
                        })
                        .collect();
                    let is_dm = i.guild_id.is_none();
                    let pending_inter = (!i.interaction_token.trim().is_empty()).then(|| {
                        PendingDiscordInteraction {
                            application_id: i.application_id.clone(),
                            interaction_token: Zeroizing::new(i.interaction_token.clone()),
                            external_scope_id: i
                                .guild_id
                                .clone()
                                .unwrap_or_else(|| format!("user:{}", i.user_id)),
                            is_direct_message: is_dm,
                            ephemeral: is_link,
                            original: Arc::default(),
                            expires_at_ms: now_ms().saturating_add(DISCORD_INTERACTION_TTL_MS),
                        }
                    });
                    let has_attachments = !atts.is_empty();
                    let inbound = DiscordInboundEvent {
                        connection_id: c_in.clone(),
                        holder_machine_id: d_in.holder_id.clone(),
                        lease_seq,
                        message_id: None,
                        interaction_id: Some(i.interaction_id),
                        is_direct_message: is_dm,
                        guild_id: i.guild_id,
                        guild_name: i.guild_name,
                        channel_id: i.channel_id.unwrap_or_default(),
                        channel_name: i.channel_name,
                        discord_thread_id: None,
                        user_id: i.user_id,
                        username: Some(i.username),
                        author_is_bot: i.user_is_bot,
                        text,
                        has_attachments,
                        requested_runtime_mode: None,
                    };
                    let _ = process_discord_inbound(
                        &d_in,
                        &sink,
                        lease_seq,
                        inbound,
                        atts,
                        pending_inter,
                        DiscordOrigin::Gateway,
                    )
                    .await;
                }
                GatewayLoopEvent::FatalError { code, reason } => {
                    let msg = match code {
                        Some(4014) => "Discord Gateway rejected intents (4014): enable Message Content Intent in Discord Developer Portal > Bot > Privileged Gateway Intents.".to_owned(),
                        Some(4004) => "invalid_token".to_owned(),
                        _ => reason,
                    };
                    let _ = d_in.discord.record_runtime_status(
                        &c_in,
                        ChannelConnectionStatus::Error,
                        Some(msg),
                    );
                    break;
                }
                GatewayLoopEvent::Disconnected => break,
                GatewayLoopEvent::Ready { .. } => {
                    let _ = d_in.discord.record_runtime_status(
                        &c_in,
                        ChannelConnectionStatus::Connected,
                        None,
                    );
                }
                GatewayLoopEvent::Reconnecting { .. } => {
                    let _ = d_in.discord.record_runtime_status(
                        &c_in,
                        ChannelConnectionStatus::Reconnecting,
                        None,
                    );
                }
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
                .discord
                .leases()
                .renew(&c1, &d1.holder_id, lease_seq, now_ms());
        },
        move || {
            let (d, s, c) = (d2.clone(), out_sink.clone(), c2.clone());
            async move {
                unified_discord_outbox::flush_byob_discord(&d, &s, &c, lease_seq).await;
                if d.discord.store().has_active_outbox(Some(&c)) {
                    FlushCadence::ActiveOrPending
                } else {
                    FlushCadence::Idle
                }
            }
        },
    ));
    Some(SupervisedTask {
        shutdown_tx,
        handles: vec![h_gw, h_in, h_out],
    })
}

pub(super) async fn send_direct_discord_interaction_notice(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    pending: &PendingDiscordInteraction,
    managed: bool,
    message: &str,
) {
    if managed {
        let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref()) else {
            return;
        };
        let mut payload = serde_json::json!({
            "action": "edit_interaction_original",
            "externalScopeId": pending.external_scope_id,
            "interactionToken": pending.interaction_token.as_str(),
            "content": message,
        });
        if !pending.application_id.is_empty() {
            payload["applicationId"] = serde_json::json!(pending.application_id);
        }
        let _ = deps
            .bridge_http
            .send_managed_outbound(&jwt, &nid, ChannelPlatform::Discord, payload)
            .await;
    } else {
        let _ = deps
            .discord
            .api()
            .edit_interaction_original(
                &pending.application_id,
                pending.interaction_token.as_str(),
                message,
            )
            .await;
    }
}

pub(super) enum DiscordOrigin {
    Managed,
    Gateway,
    Bot(Box<BotMention>),
}

pub(super) async fn process_discord_inbound(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    lease_seq: u64,
    event: DiscordInboundEvent,
    attachments: Vec<ChannelAttachmentRef>,
    pending_interaction: Option<PendingDiscordInteraction>,
    origin: DiscordOrigin,
) -> Result<(), String> {
    let managed = matches!(origin, DiscordOrigin::Managed);
    let mention = match &origin {
        DiscordOrigin::Bot(proof) => Some(proof.as_ref()),
        _ => None,
    };
    let automation = mention.is_some();
    if !automation && unified_discord_turns::is_stop_press(&event) {
        let press = pending_interaction.as_ref();
        return unified_discord_turns::handle_discord_stop(deps, sink, event, press).await;
    }
    let now = now_ms();
    let is_interaction = event.interaction_id.is_some();
    let is_direct_message = event.is_direct_message;
    let (cid, channel_id, guild_id, d_tid, sender_id) = (
        event.connection_id.clone(),
        event.channel_id.clone(),
        event.guild_id.clone(),
        event.discord_thread_id.clone(),
        event.user_id.clone(),
    );
    let msg_key = event
        .message_id
        .clone()
        .or_else(|| event.interaction_id.clone())
        .unwrap_or_else(short_id);
    let request_id = format!("discord:{cid}:{msg_key}");
    let earlier = deps.unconfirmed.thread(&request_id);
    let (outcome, turn) = deps
        .discord
        .admit_delivery(event, now, mention, earlier.as_ref().map(|id| id.as_str()))
        .map_err(|e| e.to_string())?;
    match outcome {
        DiscordIngestOutcome::Accepted(acc) => {
            let turn = Mutex::new(turn);
            let existing_thread_id = earlier
                .as_ref()
                .map(ToString::to_string)
                .or_else(|| acc.existing_thread_id.clone());
            let target_tid = existing_thread_id
                .clone()
                .unwrap_or_else(|| acc.suggested_thread_id.clone());
            let token_for_rekey = pending_interaction
                .as_ref()
                .map(|p| p.interaction_token.as_str().to_owned());
            if let Some(ref pi) = pending_interaction
                && earlier.is_none()
            {
                deps.discord_interactions
                    .push_thread_interaction(&target_tid, pi.clone(), now);
            }
            let prev_conv = if acc.start_new_conversation {
                deps.discord
                    .store()
                    .get_conversation_by_key(&cid, &acc.conversation_key)
                    .ok()
                    .flatten()
            } else {
                None
            };
            let pre_conv = DiscordConversation {
                connection_id: cid.clone(),
                conversation_key: acc.conversation_key.clone(),
                thread_id: target_tid.clone(),
                pinned_bot_id: acc.target_bot_id.clone(),
                guild_id: guild_id.clone(),
                channel_id: channel_id.clone(),
                discord_thread_id: d_tid.clone(),
                notified_seq: 0,
                created_at_ms: now,
            };
            let redelivered = prev_conv
                .as_ref()
                .is_some_and(|c| c.thread_id == target_tid);
            let pre_inserted = if automation {
                let (pin, inserted) = deps
                    .discord
                    .store()
                    .reserve_conversation(&pre_conv)
                    .map_err(|e| e.to_string())?;
                if !pin
                    .thread_id
                    .starts_with(crate::discord::AUTOMATION_THREAD_PREFIX)
                    || pin.thread_id != target_tid
                    || pin.guild_id != guild_id
                    || pin.channel_id != channel_id
                    || pin.discord_thread_id.is_some()
                    || pin.pinned_bot_id != acc.target_bot_id
                {
                    return Err("Discord automation origin changed".into());
                }
                inserted
            } else if earlier.is_some() || redelivered {
                false
            } else if acc.start_new_conversation {
                deps.discord.store().upsert_conversation(&pre_conv).is_ok()
            } else if acc.existing_thread_id.is_none() {
                deps.discord
                    .store()
                    .insert_or_get_conversation(&pre_conv)
                    .is_ok()
            } else {
                false
            };

            let msg = UnifiedInboundMessage {
                platform: ChannelPlatform::Discord,
                connection_id: acc.connection_id.clone(),
                conversation_key: acc.conversation_key.clone(),
                existing_thread_id,
                suggested_thread_id: target_tid.clone(),
                input_source: acc.input_source.clone(),
                sender_id: sender_id.clone(),
                linked: acc.linked,
                text: acc.text.clone(),
                effective_runtime_mode: acc.effective_runtime_mode.clone(),
                target_bot_id: acc.target_bot_id.clone(),
                client_request_id: request_id.clone(),
                attachments,
                auth_header_value: None,
            };
            let accepted_here = AtomicBool::new(false);
            let on_accepted = |accepted: AcceptedInbound<'_>| {
                // Only a fresh local receipt can consume a turn or rearm the channel.
                if let Some(turn) = turn.lock().unwrap_or_else(|e| e.into_inner()).take()
                    && !accepted.repeated
                    && earlier.is_none()
                {
                    turn.commit();
                }
                accepted_here.store(true, Ordering::SeqCst);
                deps.unconfirmed.accepted(&request_id, accepted.thread);
                if earlier.is_none()
                    && accepted.repeated
                    && !accepted.running
                    && let Some(ref tok) = token_for_rekey
                {
                    // Answered before a restart: the command's reply must not take the next answer.
                    deps.discord_interactions
                        .remove_thread_token(&target_tid, tok);
                }
                if !deps.live.wanted(accepted) {
                    return;
                }
                unified_discord_turns::follow_discord_turn(
                    deps,
                    sink,
                    unified_discord_turns::DiscordTurn {
                        connection: &cid,
                        channel: d_tid.as_deref().unwrap_or(&channel_id).trim(),
                        direct: is_direct_message,
                        sender: sender_id.trim(),
                        thread: accepted.thread,
                        text: &acc.text,
                        linked: acc.linked,
                        since_ms: now,
                        command: pending_interaction.as_ref(),
                    },
                );
            };
            let delivered = match deps.route(&msg).await {
                Ok(Some(_)) if automation => {
                    Err("Discord automation requires the local bot".into())
                }
                Ok(Some(tid)) => Ok(tid),
                Ok(None) => sink.deliver_inbound(msg, &on_accepted).await,
                Err(err) => Err(err),
            };
            let tid = match delivered {
                Ok(tid) => tid,
                // The bot has the message and answers it: nothing to undo or to announce.
                Err(err) if earlier.is_some() || accepted_here.load(Ordering::SeqCst) => {
                    return Err(err);
                }
                Err(err) => {
                    if let Some(ref tok) = token_for_rekey {
                        deps.discord_interactions
                            .remove_thread_token(&target_tid, tok);
                    }
                    if pre_inserted {
                        deps.discord
                            .store()
                            .delete_conversation_by_thread(&target_tid)
                            .map_err(|e| e.to_string())?;
                        if let Some(prev) = prev_conv {
                            let _ = deps.discord.store().upsert_conversation(&prev);
                        }
                    }
                    if let Some(ref pi) = pending_interaction {
                        send_direct_discord_interaction_notice(
                            deps,
                            sink,
                            pi,
                            managed,
                            "GOAT couldn't process that request right now. Please try again.",
                        )
                        .await;
                    } else if !managed
                        && !is_interaction
                        && let Some(message_id) = acc.dedup_keys.message_id
                    {
                        // Gateway resume already passed this message. A lost Hub reply can
                        // also mean admission succeeded, so avoid promising it was dropped.
                        let notice = DiscordOutboxEnqueueRequest {
                            connection_id: cid,
                            idempotency_key: format!("delivery-unconfirmed:{message_id}"),
                            lease_seq,
                            channel_id,
                            discord_thread_id: d_tid,
                            reply_to_message_id: Some(message_id),
                            target_external_user_id: Some(sender_id),
                            text: "GOAT couldn't confirm delivery. If you don't get a reply, please try again.".into(),
                            max_attempts: None,
                        };
                        if deps
                            .discord
                            .enqueue_outbox_reply(notice, &deps.holder_id, now_ms())
                            .is_ok()
                        {
                            deps.outbox_notify.notify_waiters();
                        } else {
                            tracing::warn!("Could not queue Discord delivery failure notice");
                        }
                    }
                    return Err(err);
                }
            };
            if automation {
                if tid.as_str() != target_tid {
                    return Err("Discord automation thread changed".into());
                }
                deps.unconfirmed.accepted(&request_id, &tid);
                deps.discord
                    .commit_admitted(&acc.dedup_keys, now_ms())
                    .map_err(|e| e.to_string())?;
                deps.unconfirmed.confirmed(&request_id);
                return Ok(());
            }
            deps.unconfirmed.confirmed(&request_id);
            let app_event = AppEventEnvelope {
                provider: AppEventProvider::Discord,
                connection_id: cid.clone(),
                account_id: acc.goat_account_id.clone(),
                event_type: if is_direct_message {
                    "message.direct"
                } else {
                    "message"
                }
                .into(),
                channel_id: Some(channel_id.clone()),
                conversation_key: Some(acc.conversation_key.clone()),
                sender_id: Some(sender_id.clone()),
                dedup_key: format!("discord:{cid}:{msg_key}"),
                text: acc.text.clone(),
                payload: serde_json::json!({
                    "guildId": guild_id.clone(),
                    "channelId": channel_id.clone(),
                    "threadId": d_tid.clone(),
                    "messageId": msg_key,
                    "senderId": sender_id.clone(),
                    "text": acc.text.clone(),
                    "isDirect": is_direct_message,
                }),
                ingress_signature_verified: true,
                received_at_ms: i64::try_from(now).unwrap_or(i64::MAX),
            };
            if deps.app_event_sink.offer(app_event).is_err() {
                tracing::warn!(kind = "retryable", "Discord app event admission failed");
            }
            if tid.as_str() != target_tid {
                if let Some(ref tok) = token_for_rekey {
                    deps.discord_interactions.rekey_thread_interaction(
                        &target_tid,
                        tid.as_str(),
                        tok,
                        now,
                    );
                }
                if pre_inserted {
                    let _ = deps
                        .discord
                        .store()
                        .delete_conversation_by_thread(&target_tid);
                }
                let conv = DiscordConversation {
                    connection_id: cid,
                    conversation_key: acc.conversation_key,
                    thread_id: tid.as_str().to_owned(),
                    pinned_bot_id: acc.target_bot_id,
                    guild_id,
                    channel_id,
                    discord_thread_id: d_tid,
                    notified_seq: 0,
                    created_at_ms: now,
                };
                if acc.start_new_conversation {
                    let _ = deps.discord.store().upsert_conversation(&conv);
                } else {
                    let _ = deps.discord.store().insert_or_get_conversation(&conv);
                }
            }
            let _ = deps.discord.commit_admitted(&acc.dedup_keys, now_ms());
        }
        DiscordIngestOutcome::AccountLinked { .. }
        | DiscordIngestOutcome::BotNotice { .. }
        | DiscordIngestOutcome::LinkCodeRejected { .. }
        | DiscordIngestOutcome::LinkCodeLockedOut { .. }
        | DiscordIngestOutcome::Denied {
            reason:
                DiscordAuthDenyReason::AccountNotLinked
                | DiscordAuthDenyReason::ChannelNotAllowed { .. }
                | DiscordAuthDenyReason::GuildMismatch { .. }
                | DiscordAuthDenyReason::ConnectionDisabled
                | DiscordAuthDenyReason::EmptyChannelId,
        } => {
            let notice: Option<(&str, String, bool)> = match outcome {
                DiscordIngestOutcome::AccountLinked { .. } => Some((
                    "linked",
                    "Your Discord account is now linked to GOAT.".into(),
                    false,
                )),
                DiscordIngestOutcome::BotNotice { message, .. } => Some(("notice", message, false)),
                DiscordIngestOutcome::LinkCodeRejected { remaining_attempts } => Some((
                    "link-rejected",
                    format!(
                        "Invalid or expired link code. Remaining attempts: {remaining_attempts}."
                    ),
                    false,
                )),
                DiscordIngestOutcome::LinkCodeLockedOut { .. } => Some((
                    "link-locked",
                    "Too many failed link attempts. Wait 15 minutes and generate a new link code in GOAT Settings > Channels > Discord.".into(),
                    false,
                )),
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::AccountNotLinked,
                } if is_direct_message || is_interaction => {
                    let text = if managed {
                        "Your Discord account is not linked to GOAT yet. Generate a one-time code in GOAT Settings > Channels > Discord and run /link <code>."
                    } else {
                        "Your Discord account is not linked to GOAT yet. Generate a one-time code in GOAT Settings > Channels > Discord and send /link <code> or DM link <code>."
                    };
                    Some(("unlinked", text.into(), false))
                }
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::ChannelNotAllowed { .. },
                } if is_direct_message || is_interaction => Some((
                    "channel-denied",
                    "This Discord channel is not enabled for GOAT. Update Channel Scope in GOAT Settings > Channels > Discord.".into(),
                    false,
                )),
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::GuildMismatch { .. },
                } if is_interaction => Some((
                    "guild-denied",
                    "This Discord server does not match the connected GOAT Discord integration."
                        .into(),
                    true,
                )),
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::ConnectionDisabled,
                } if is_interaction => Some((
                    "disabled",
                    "This Discord connection is currently disabled in GOAT Settings > Channels > Discord.".into(),
                    true,
                )),
                DiscordIngestOutcome::Denied {
                    reason: DiscordAuthDenyReason::EmptyChannelId,
                } if is_interaction => Some((
                    "invalid-channel",
                    "Discord did not include a channel for this interaction. Try again from a server channel or DM.".into(),
                    true,
                )),
                _ => None,
            };
            let Some((prefix, text, direct_only)) = notice else {
                return Ok(());
            };
            if direct_only || channel_id.trim().is_empty() {
                if let Some(ref pi) = pending_interaction {
                    send_direct_discord_interaction_notice(deps, sink, pi, managed, &text).await;
                }
                return Ok(());
            }
            let idem_key = format!("{prefix}:{msg_key}");
            if let Some(pi) = pending_interaction {
                deps.discord_interactions
                    .insert_notice(&cid, &idem_key, pi, now);
            }
            let req = DiscordOutboxEnqueueRequest {
                connection_id: cid.clone(),
                idempotency_key: idem_key.clone(),
                lease_seq,
                channel_id,
                discord_thread_id: d_tid,
                reply_to_message_id: None,
                target_external_user_id: Some(sender_id),
                text,
                max_attempts: None,
            };
            if deps
                .discord
                .enqueue_outbox_reply(req, &deps.holder_id, now)
                .is_err()
            {
                deps.discord_interactions.remove_notice(&cid, &idem_key);
                return Ok(());
            }
            deps.outbox_notify.notify_waiters();
            deps.managed_outbox_notify.notify_one();
        }
        DiscordIngestOutcome::RejectedStaleLease { .. } => return Err("stale discord lease".into()),
        _ => {}
    }
    Ok(())
}
