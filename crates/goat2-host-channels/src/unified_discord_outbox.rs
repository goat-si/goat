//! Discord-specific outbox flushing for OAuth Managed (bridge interaction relay + channel send)
//! and BYOB Gateway (direct Discord REST interaction webhook + channel send) connections.

use goat2_contracts::{ChannelConnectionMode, ChannelPlatform};
use serde_json::json;

use crate::discord::rest::{DiscordSendMessageRequest, SendOutcome};

use super::unified_discord_interactions::{
    is_byob_discord_interaction_expired, is_managed_discord_interaction_expired,
};
use super::unified_outbox::{BridgeOutcome, classify_bridge_result, retry_backoff_ms};
use super::{OUTBOX_BATCH_LIMIT, RuntimeDeps, ensure_discord_lease, now_ms};

pub(super) async fn flush_managed_discord(deps: &RuntimeDeps, jwt: &str, nid: &str) {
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
        for _ in 0..OUTBOX_BATCH_LIMIT {
            let claim_now = now_ms();
            if deps
                .discord
                .leases()
                .verify_fence(&c.connection_id, &deps.holder_id, lease_seq, claim_now)
                .is_err()
            {
                break;
            }
            let Some(entry) = deps
                .discord
                .store()
                .claim_due_outbox(&c.connection_id, lease_seq, claim_now, 1)
                .ok()
                .and_then(|mut v| v.pop())
            else {
                break;
            };
            let ch = entry
                .discord_thread_id
                .as_deref()
                .unwrap_or(&entry.channel_id);
            let pending_inter = deps.discord_interactions.peek_for_outbox(
                &c.connection_id,
                &entry.idempotency_key,
                claim_now,
            );
            let mut used_interaction = false;
            let mut edited_original_attempt = false;
            let mut inter_token_str: Option<String> = None;

            let res = if let Some(ref pi) = pending_inter {
                used_interaction = true;
                edited_original_attempt = !pi.original_edited;
                inter_token_str = Some(pi.interaction_token.as_str().to_owned());
                let action = if pi.original_edited {
                    "send_interaction_followup"
                } else {
                    "edit_interaction_original"
                };
                let mut payload = json!({
                    "action": action,
                    "externalScopeId": pi.external_scope_id,
                    "interactionToken": pi.interaction_token.as_str(),
                    "content": entry.text,
                });
                if !pi.application_id.is_empty() {
                    payload["applicationId"] = json!(pi.application_id);
                }
                if pi.original_edited && pi.ephemeral {
                    payload["ephemeral"] = json!(true);
                }
                let first = deps
                    .bridge_http
                    .send_managed_outbound(jwt, nid, ChannelPlatform::Discord, payload)
                    .await;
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
                    if used_interaction
                        && edited_original_attempt
                        && let Some(ref tok) = inter_token_str
                    {
                        deps.discord_interactions.mark_original_edited(
                            &c.connection_id,
                            &entry.idempotency_key,
                            tok,
                        );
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
                    if used_interaction
                        && edited_original_attempt
                        && let Some(ref tok) = inter_token_str
                    {
                        // Never let a later chunk overwrite @original after an ambiguous outcome.
                        deps.discord_interactions.mark_original_edited(
                            &c.connection_id,
                            &entry.idempotency_key,
                            tok,
                        );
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

pub(super) async fn flush_byob_discord(deps: &RuntimeDeps, cid: &str, lease_seq: u64) {
    let Ok(Some(token)) = deps.discord.load_bot_token(cid) else {
        return;
    };
    for _ in 0..OUTBOX_BATCH_LIMIT {
        let claim_now = now_ms();
        if deps
            .discord
            .leases()
            .verify_fence(cid, &deps.holder_id, lease_seq, claim_now)
            .is_err()
        {
            break;
        }
        let Some(entry) = deps
            .discord
            .store()
            .claim_due_outbox(cid, lease_seq, claim_now, 1)
            .ok()
            .and_then(|mut v| v.pop())
        else {
            break;
        };
        let target_channel = entry
            .discord_thread_id
            .as_deref()
            .unwrap_or(&entry.channel_id)
            .to_owned();
        let pending_inter =
            deps.discord_interactions
                .peek_for_outbox(cid, &entry.idempotency_key, claim_now);
        let mut used_interaction = false;
        let mut edited_original_attempt = false;
        let mut inter_token_str: Option<String> = None;

        let outcome = if let Some(ref pi) = pending_inter {
            used_interaction = true;
            edited_original_attempt = !pi.original_edited;
            inter_token_str = Some(pi.interaction_token.as_str().to_owned());
            let first = if pi.original_edited {
                deps.discord
                    .api()
                    .send_interaction_followup(
                        &pi.application_id,
                        pi.interaction_token.as_str(),
                        &entry.text,
                        pi.ephemeral,
                    )
                    .await
            } else {
                deps.discord
                    .api()
                    .edit_interaction_original(
                        &pi.application_id,
                        pi.interaction_token.as_str(),
                        &entry.text,
                    )
                    .await
            };
            if is_byob_discord_interaction_expired(&first)
                && !pi.is_direct_message
                && !target_channel.trim().is_empty()
            {
                deps.discord_interactions.remove_for_outbox(
                    cid,
                    &entry.idempotency_key,
                    pi.interaction_token.as_str(),
                );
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
                if used_interaction
                    && edited_original_attempt
                    && let Some(ref tok) = inter_token_str
                {
                    deps.discord_interactions.mark_original_edited(
                        cid,
                        &entry.idempotency_key,
                        tok,
                    );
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
                if used_interaction
                    && edited_original_attempt
                    && let Some(ref tok) = inter_token_str
                {
                    deps.discord_interactions.mark_original_edited(
                        cid,
                        &entry.idempotency_key,
                        tok,
                    );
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
