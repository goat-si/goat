//! Discord-specific outbox flushing for OAuth Managed (bridge interaction relay + channel send)
//! and BYOB Gateway (direct Discord REST interaction webhook + channel send) connections.

use std::sync::Arc;

use goat2_contracts::{ChannelConnectionMode, ChannelPlatform};
use serde_json::json;

use crate::discord::DiscordOutboxEntry;
use crate::discord::rest::{DiscordSendMessageRequest, SendOutcome};
use crate::live_progress::discord::{AnswerClaim, AnswerIn};

use super::unified_discord_interactions::{
    PendingDiscordInteraction, is_byob_discord_interaction_expired, is_byob_original_gone,
    is_managed_discord_interaction_expired, is_managed_original_gone,
};
use super::unified_outbox::{BridgeOutcome, classify_bridge_result, retry_backoff_ms};
use super::{
    OUTBOX_BATCH_LIMIT, RuntimeDeps, UnifiedChannelInboundSink, check_channel_egress,
    ensure_discord_lease, now_ms,
};

/// Claims the next due answer. When it belongs to an interaction, that interaction's reply is held first, so progress is
/// out of the way and a cancelled wait leaves the row pending.
async fn claim_next(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    cid: &str,
    lease_seq: u64,
) -> Option<(
    DiscordOutboxEntry,
    Option<(PendingDiscordInteraction, AnswerClaim)>,
)> {
    let store = deps.discord.store();
    let due = store.next_due_outbox(cid, now_ms()).ok().flatten()?;
    let found = deps
        .discord_interactions
        .peek_for_outbox(cid, &due.idempotency_key, now_ms());
    let held = match found {
        Some(pi) => {
            let claim = pi.original.clone().hold(deps.live.clone()).await;
            if claim.needs_clearing() {
                super::unified_discord_turns::clear_discord_reply(deps, sink, cid, &pi).await;
            }
            Some((pi, claim))
        }
        None => None,
    };
    let now = now_ms();
    deps.discord
        .leases()
        .verify_fence(cid, &deps.holder_id, lease_seq, now)
        .ok()?;
    let entry = store.claim_outbox(&due, lease_seq, now).ok().flatten()?;
    Some((entry, held))
}

pub(super) async fn flush_managed_discord(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    jwt: &str,
    nid: &str,
) {
    let conns = deps.discord.list_connections().unwrap_or_default();
    for c in conns
        .into_iter()
        .filter(|c| c.enabled && c.mode == ChannelConnectionMode::OAuthManaged)
    {
        let Some(guild_id) = c
            .external_scope_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let Some(lease_seq) = ensure_discord_lease(deps, &c.connection_id) else {
            continue;
        };
        super::unified_discord_turns::sweep_discord(deps, sink, &c.connection_id);
        for _ in 0..OUTBOX_BATCH_LIMIT {
            let Some((entry, mut held)) = claim_next(deps, sink, &c.connection_id, lease_seq).await
            else {
                break;
            };
            if let Err(hold) = check_channel_egress(
                "discord",
                &c.connection_id,
                &entry.idempotency_key,
                &entry.text,
            ) {
                if let Some((pi, mut claim)) = held.take() {
                    claim.refused();
                    deps.discord_interactions.remove_for_outbox(
                        &c.connection_id,
                        &entry.idempotency_key,
                        pi.interaction_token.as_str(),
                    );
                }
                sink.on_egress_secret_held(&hold);
                let _ = deps.discord.store().mark_outbox_permanent_failed(
                    &entry.outbox_id,
                    lease_seq,
                    &hold.confirmation_prompt,
                    &[jwt],
                    now_ms(),
                );
                continue;
            }
            let ch = entry
                .discord_thread_id
                .as_deref()
                .unwrap_or(&entry.channel_id);
            let place = held.as_mut().map(|(_, claim)| claim.begin());
            let pending_inter = held.as_ref().map(|(pi, _)| pi.clone());
            let mut used_interaction = false;
            let mut edited_original_attempt = false;
            let mut inter_token_str: Option<String> = None;

            let res = if let Some(ref pi) = pending_inter {
                used_interaction = true;
                edited_original_attempt = place == Some(AnswerIn::Reply);
                inter_token_str = Some(pi.interaction_token.as_str().to_owned());
                let send = |edit: bool| {
                    let mut payload = json!({
                        "action": if edit { "edit_interaction_original" } else { "send_interaction_followup" },
                        "externalScopeId": pi.external_scope_id,
                        "interactionToken": pi.interaction_token.as_str(),
                        "content": entry.text,
                    });
                    if !pi.application_id.is_empty() {
                        payload["applicationId"] = json!(pi.application_id);
                    }
                    if edit {
                        // Discord keeps the Stop button of a progress message otherwise.
                        payload["components"] = json!([]);
                    } else if pi.ephemeral {
                        payload["ephemeral"] = json!(true);
                    }
                    deps.bridge_http.send_managed_outbound(
                        jwt,
                        nid,
                        ChannelPlatform::Discord,
                        payload,
                    )
                };
                let mut first = send(edited_original_attempt).await;
                if edited_original_attempt
                    && is_managed_original_gone(&first)
                    && let Some((_, claim)) = &mut held
                {
                    claim.gone();
                    edited_original_attempt = false;
                    first = send(false).await;
                }
                match first {
                    Err(ref err)
                        if is_managed_discord_interaction_expired(err)
                            && !pi.is_direct_message
                            && !ch.trim().is_empty() =>
                    {
                        deps.discord_interactions.remove_for_outbox(
                            &c.connection_id,
                            &entry.idempotency_key,
                            pi.interaction_token.as_str(),
                        );
                        if let Some((_, claim)) = &mut held {
                            claim.refused();
                        }
                        used_interaction = false;
                        edited_original_attempt = false;
                        let fallback_body =
                            json!({ "guildId": guild_id, "channelId": ch, "content": entry.text });
                        deps.bridge_http
                            .send_managed_outbound(
                                jwt,
                                nid,
                                ChannelPlatform::Discord,
                                fallback_body,
                            )
                            .await
                    }
                    other => other,
                }
            } else {
                let body = json!({ "guildId": guild_id, "channelId": ch, "content": entry.text });
                deps.bridge_http
                    .send_managed_outbound(jwt, nid, ChannelPlatform::Discord, body)
                    .await
            };
            let done_now = now_ms();
            let mut secrets: Vec<&str> = vec![jwt];
            if let Some(ref tok) = inter_token_str {
                secrets.push(tok.as_str());
            }
            match classify_bridge_result(res, &secrets) {
                BridgeOutcome::Delivered { message_id } => {
                    if edited_original_attempt {
                        deps.discord_interactions
                            .remove_notice(&c.connection_id, &entry.idempotency_key);
                    }
                    let _ = deps.discord.store().mark_outbox_delivered(
                        &entry.outbox_id,
                        lease_seq,
                        &message_id,
                        done_now,
                    );
                }
                BridgeOutcome::Retryable {
                    message,
                    retry_after_ms,
                } => {
                    super::rearm_approved_egress(
                        "discord",
                        &c.connection_id,
                        &entry.idempotency_key,
                        &[&entry.text],
                    );
                    if let Some((_, claim)) = &mut held {
                        claim.refused();
                    }
                    let delay = retry_after_ms.unwrap_or_else(|| {
                        retry_backoff_ms(deps.outbox_flush_interval, entry.attempts)
                    });
                    let _ = deps.discord.store().mark_outbox_retryable(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        Some(delay),
                        &secrets,
                        done_now,
                    );
                    tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, error = %message, "managed discord outbound retryable");
                    break;
                }
                BridgeOutcome::Ambiguous { message } => {
                    if edited_original_attempt {
                        deps.discord_interactions
                            .remove_notice(&c.connection_id, &entry.idempotency_key);
                    }
                    let _ = deps.discord.store().mark_outbox_ambiguous(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &secrets,
                        done_now,
                    );
                    tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, error = %message, "managed discord outbound ambiguous");
                }
                BridgeOutcome::Permanent { message } => {
                    if let Some((_, claim)) = &mut held {
                        claim.refused();
                    }
                    if used_interaction && let Some(ref tok) = inter_token_str {
                        deps.discord_interactions.remove_for_outbox(
                            &c.connection_id,
                            &entry.idempotency_key,
                            tok,
                        );
                    }
                    let _ = deps.discord.store().mark_outbox_permanent_failed(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &secrets,
                        done_now,
                    );
                    tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, error = %message, "managed discord outbound permanent failure");
                }
            }
        }
    }
}

pub(super) async fn flush_byob_discord(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    cid: &str,
    lease_seq: u64,
) {
    let Ok(Some(token)) = deps.discord.load_bot_token(cid) else {
        return;
    };
    for _ in 0..OUTBOX_BATCH_LIMIT {
        let Some((entry, mut held)) = claim_next(deps, sink, cid, lease_seq).await else {
            break;
        };
        if let Err(hold) = check_channel_egress("discord", cid, &entry.idempotency_key, &entry.text)
        {
            if let Some((pi, mut claim)) = held.take() {
                claim.refused();
                deps.discord_interactions.remove_for_outbox(
                    cid,
                    &entry.idempotency_key,
                    pi.interaction_token.as_str(),
                );
            }
            sink.on_egress_secret_held(&hold);
            let _ = deps.discord.store().mark_outbox_permanent_failed(
                &entry.outbox_id,
                lease_seq,
                &hold.confirmation_prompt,
                &[token.expose()],
                now_ms(),
            );
            continue;
        }
        let target_channel = entry
            .discord_thread_id
            .as_deref()
            .unwrap_or(&entry.channel_id)
            .to_owned();
        let place = held.as_mut().map(|(_, claim)| claim.begin());
        let pending_inter = held.as_ref().map(|(pi, _)| pi.clone());
        let mut used_interaction = false;
        let mut edited_original_attempt = false;
        let mut inter_token_str: Option<String> = None;

        let outcome = if let Some(ref pi) = pending_inter {
            used_interaction = true;
            edited_original_attempt = place == Some(AnswerIn::Reply);
            inter_token_str = Some(pi.interaction_token.as_str().to_owned());
            let (api, slot) = (deps.discord.api(), pi.interaction_token.as_str());
            let mut first = if edited_original_attempt {
                api.edit_interaction_original(&pi.application_id, slot, &entry.text)
                    .await
            } else {
                api.send_interaction_followup(&pi.application_id, slot, &entry.text, pi.ephemeral)
                    .await
            };
            if edited_original_attempt
                && is_byob_original_gone(&first)
                && let Some((_, claim)) = &mut held
            {
                claim.gone();
                edited_original_attempt = false;
                first = api
                    .send_interaction_followup(&pi.application_id, slot, &entry.text, pi.ephemeral)
                    .await;
            }
            if is_byob_discord_interaction_expired(&first)
                && !pi.is_direct_message
                && !target_channel.trim().is_empty()
            {
                deps.discord_interactions.remove_for_outbox(
                    cid,
                    &entry.idempotency_key,
                    pi.interaction_token.as_str(),
                );
                if let Some((_, claim)) = &mut held {
                    claim.refused();
                }
                used_interaction = false;
                edited_original_attempt = false;
                deps.discord
                    .api()
                    .send_message(
                        &token,
                        &DiscordSendMessageRequest {
                            channel_id: target_channel,
                            content: entry.text.clone(),
                            reply_to_message_id: entry.reply_to_message_id.clone(),
                            components: None,
                        },
                    )
                    .await
            } else {
                first
            }
        } else {
            deps.discord
                .api()
                .send_message(
                    &token,
                    &DiscordSendMessageRequest {
                        channel_id: target_channel,
                        content: entry.text.clone(),
                        reply_to_message_id: entry.reply_to_message_id.clone(),
                        components: None,
                    },
                )
                .await
        };

        let done_now = now_ms();
        let mut secrets: Vec<&str> = vec![token.expose()];
        if let Some(ref tok) = inter_token_str {
            secrets.push(tok.as_str());
        }
        match outcome {
            SendOutcome::Delivered { message_id } => {
                if edited_original_attempt {
                    deps.discord_interactions
                        .remove_notice(cid, &entry.idempotency_key);
                }
                let _ = deps.discord.store().mark_outbox_delivered(
                    &entry.outbox_id,
                    lease_seq,
                    &message_id,
                    done_now,
                );
            }
            SendOutcome::Retryable {
                message,
                retry_after_ms,
            } => {
                super::rearm_approved_egress(
                    "discord",
                    cid,
                    &entry.idempotency_key,
                    &[&entry.text],
                );
                if let Some((_, claim)) = &mut held {
                    claim.refused();
                }
                let _ = deps.discord.store().mark_outbox_retryable(
                    &entry.outbox_id,
                    lease_seq,
                    &message,
                    Some(retry_after_ms),
                    &secrets,
                    done_now,
                );
                break;
            }
            SendOutcome::Ambiguous { message } => {
                if edited_original_attempt {
                    deps.discord_interactions
                        .remove_notice(cid, &entry.idempotency_key);
                }
                let _ = deps.discord.store().mark_outbox_ambiguous(
                    &entry.outbox_id,
                    lease_seq,
                    &message,
                    &secrets,
                    done_now,
                );
            }
            SendOutcome::Permanent { message, .. } => {
                if let Some((_, claim)) = &mut held {
                    claim.refused();
                }
                if used_interaction && let Some(ref tok) = inter_token_str {
                    deps.discord_interactions
                        .remove_for_outbox(cid, &entry.idempotency_key, tok);
                }
                let _ = deps.discord.store().mark_outbox_permanent_failed(
                    &entry.outbox_id,
                    lease_seq,
                    &message,
                    &secrets,
                    done_now,
                );
            }
        }
    }
}
