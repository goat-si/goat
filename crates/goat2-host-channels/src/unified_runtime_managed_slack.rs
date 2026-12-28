//! Managed Slack frames for the unified channel runtime: `/new` commands, accepted and rejected
//! Slack events, and the Slack connection lease.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{ChannelPlatform, InputSource, ReplyAddress, ThreadId};
use serde_json::Value;

use crate::attachments::ChannelAttachmentRef;
use crate::slack::{SlackInboundEvent, SlackIngestOutcome};
use crate::slack_agent::live::SlackMessage;
use crate::slack_attachments_extract::{append_failure_notices, extract_slack_attachments};
use crate::slack_bridge::short_hash;
use crate::slack_native::routing::{contains_bot_mention, strip_bot_mention};
use crate::slack_oauth::{
    build_slack_thread_spec, clear_inbound_auth_notice_cooldown, inbound_auth_notice,
    slack_agent_target, slack_conversation_key_and_address,
};

use super::unified_conversations::ManagedSlackConv;

use super::{
    AcceptedInbound, RuntimeDeps, UnifiedChannelInboundSink, UnifiedInboundMessage, jstr,
    managed_slack, now_ms, resolve_managed_slack_cid, unified_slack_live,
};

pub(super) fn parse_new_conversation_command(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("/new") {
        return Some("");
    }
    if trimmed
        .as_bytes()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"/new"))
    {
        let rest = &trimmed[4..];
        if rest.starts_with(char::is_whitespace) {
            return Some(rest.trim());
        }
    }
    None
}

/// Two bridge spellings of the same identity may be present, but must agree.
pub(super) fn slack_frame_id(v: &Value, first: &str, second: &str) -> Option<String> {
    match (v.get(first), v.get(second)) {
        (Some(_), Some(_)) => {
            let id = jstr(v, first)?;
            (id == jstr(v, second)?).then_some(id)
        }
        (Some(_), None) => jstr(v, first),
        (None, Some(_)) => jstr(v, second),
        (None, None) => None,
    }
}

pub(super) async fn process_managed_slack_frame(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    v: &Value,
) -> Result<(), String> {
    let kind = v.get("kind").and_then(Value::as_str);
    // A malformed hint must never turn into an unscoped lookup, including on revocation.
    let Some(team_id) = slack_frame_id(v, "externalScopeId", "teamId") else {
        return Ok(());
    };
    let hint = jstr(v, "connectionId");
    if v.get("connectionId").is_some() && hint.is_none() {
        return Ok(());
    }
    let revoked = matches!(kind, Some("app_uninstalled" | "tokens_revoked"));
    let Some(cid) = resolve_managed_slack_cid(deps, hint, &team_id, revoked) else {
        tracing::warn!("managed slack frame ignored: no matching enabled slack connection");
        return Ok(());
    };
    if revoked {
        return deps
            .slack
            .revoke_oauth_grant(&deps.slack_oauth, &cid, &team_id)
            .map_err(|_| "Could not persist Slack revocation".to_owned());
    }
    if matches!(kind, Some("interaction" | "agent_session_stopped")) {
        if ensure_slack_lease(deps, &cid).is_none() {
            return Err("failed to acquire slack lease".into());
        }
        return unified_slack_live::stop_frame(deps, sink, &cid, &team_id, v).await;
    }
    if !matches!(
        kind,
        None | Some("message" | "app_mention" | "slash_command")
    ) {
        tracing::info!(connection_id = %cid, team_id = %team_id, kind = ?kind, "managed slack frame ignored: unsupported kind");
        return Ok(());
    }
    let is_slash_command = kind == Some("slash_command");
    let event_type = jstr(v, "eventType");
    if !is_slash_command
        && let Some(et) = event_type.as_deref()
        && !matches!(et, "message" | "app_mention")
    {
        tracing::info!(connection_id = %cid, team_id = %team_id, event_type = %et, "managed slack frame ignored: unsupported eventType");
        return Ok(());
    }
    let Some(channel_id) = jstr(v, "channelId") else {
        return Ok(());
    };
    let Some(user_id) = slack_frame_id(v, "senderId", "userId") else {
        return Ok(());
    };
    let is_direct_message = channel_id.starts_with('D');
    if v.get("isDirectMessage")
        .is_some_and(|dm| dm.as_bool() != Some(is_direct_message))
        || match jstr(v, "channelType").as_deref() {
            Some("im") => !is_direct_message,
            Some("channel" | "group" | "mpim") => is_direct_message,
            _ => false,
        }
    {
        return Ok(());
    }
    let Some(lease_seq) = ensure_slack_lease(deps, &cid) else {
        return Err("failed to acquire slack lease".into());
    };
    let message_ts = jstr(v, "messageId")
        .or_else(|| jstr(v, "messageTs"))
        .or_else(|| jstr(v, "ts"))
        .or_else(|| jstr(v, "interactionId"))
        .or_else(|| jstr(v, "dedupKey"))
        .unwrap_or_else(|| format!("{}.000001", now_ms() / 1000));
    let thread_ts = if is_slash_command {
        None
    } else {
        jstr(v, "threadId").or_else(|| jstr(v, "threadTs"))
    };
    let bot_user_id = deps
        .slack
        .get_connection(&cid, now_ms())
        .ok()
        .flatten()
        .and_then(|c| c.bot_user_id)
        .or_else(|| {
            deps.slack_oauth
                .load(&cid)
                .ok()
                .flatten()
                .and_then(|b| b.bot_user_id)
        })
        .or_else(|| jstr(v, "botUserId").or_else(|| jstr(v, "bot_user_id")));
    if bot_user_id
        .as_deref()
        .is_some_and(|b| !b.is_empty() && b == user_id.trim())
    {
        tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, user_id = %user_id, "managed slack inbound ignored: own bot message");
        return Ok(());
    }
    let raw_text = jstr(v, "text").unwrap_or_default();
    if !is_slash_command && !is_direct_message && event_type.as_deref() == Some("message") {
        if bot_user_id
            .as_deref()
            .is_some_and(|b| !b.is_empty() && contains_bot_mention(&raw_text, b))
        {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, "managed slack inbound ignored: handled by app_mention");
            return Ok(());
        }
        let tracked = thread_ts
            .as_deref()
            .is_some_and(|ts| deps.managed_slack_convs.tracks(&cid, &channel_id, ts));
        if !tracked {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, "managed slack inbound ignored: untracked channel message");
            return Ok(());
        }
    }
    let stripped_text = match bot_user_id.as_deref() {
        Some(bot_uid) if !bot_uid.is_empty() => strip_bot_mention(&raw_text, bot_uid),
        _ => raw_text,
    };
    let ev = SlackInboundEvent {
        connection_id: cid.clone(),
        holder_machine_id: deps.holder_id.clone(),
        lease_seq,
        event_id: jstr(v, "eventId").or_else(|| jstr(v, "dedupKey")),
        client_msg_id: jstr(v, "clientMsgId").or_else(|| jstr(v, "client_msg_id")),
        team_id: team_id.clone(),
        team_name: jstr(v, "teamName")
            .or_else(|| jstr(v, "team_name"))
            .or_else(|| {
                deps.slack_oauth
                    .load(&cid)
                    .ok()
                    .flatten()
                    .filter(|b| b.team_id == team_id && b.connection_id == cid)
                    .and_then(|b| b.team_name)
            }),
        is_direct_message,
        channel_id: channel_id.clone(),
        channel_name: jstr(v, "channelName").or_else(|| jstr(v, "channel_name")),
        user_id: user_id.clone(),
        user_name: jstr(v, "userName")
            .or_else(|| jstr(v, "senderName"))
            .or_else(|| jstr(v, "username")),
        bot_id: jstr(v, "botId").or_else(|| jstr(v, "bot_id")),
        app_id: jstr(v, "appId").or_else(|| jstr(v, "app_id")),
        thread_ts,
        message_ts: message_ts.clone(),
        reply_broadcast: false,
        text: stripped_text,
        requested_runtime_mode: None,
    };
    let outcome = deps
        .slack
        .admit_event(ev.clone(), now_ms())
        .map_err(|e| e.to_string())?;
    let SlackIngestOutcome::Accepted(acc) = outcome else {
        return handle_managed_slack_non_accepted(
            deps,
            &cid,
            &team_id,
            &channel_id,
            &user_id,
            lease_seq,
            is_slash_command,
            &ev,
            outcome,
        );
    };
    let mut inb = extract_slack_attachments(v);
    if inb.refs.is_empty()
        && let Some(arr) = v.get("attachments").and_then(Value::as_array)
    {
        for (idx, item) in arr.iter().enumerate() {
            let Some(url) = jstr(item, "directUrl")
                .or_else(|| jstr(item, "url_private_download"))
                .or_else(|| jstr(item, "url_private"))
            else {
                continue;
            };
            inb.refs.push(ChannelAttachmentRef {
                channel_kind: "slack".into(),
                external_id: jstr(item, "id").unwrap_or_else(|| format!("att-{idx}")),
                download_url: url,
                filename: jstr(item, "fileName")
                    .or_else(|| jstr(item, "filename"))
                    .or_else(|| jstr(item, "title")),
                declared_mime_type: jstr(item, "mimeType").or_else(|| jstr(item, "mimetype")),
                declared_size_bytes: item
                    .get("sizeBytes")
                    .or_else(|| item.get("size"))
                    .and_then(Value::as_u64),
            });
        }
    }
    let (base_conv_key, mut addr) = slack_conversation_key_and_address(&ev, acc.linked);
    if is_slash_command {
        addr.thread_ts = None;
    }
    let dm_scope_key = (
        cid.clone(),
        channel_id.clone(),
        if acc.linked {
            "linked".to_owned()
        } else {
            format!("unlinked:{user_id}")
        },
    );
    let (conv_key, body_text, update_dm_epoch) = if let Some(prompt) =
        parse_new_conversation_command(&acc.text)
    {
        let token = short_hash(&[ev.event_id.as_deref().unwrap_or(&ev.message_ts)]);
        let fresh_key = format!("{base_conv_key}:new:{token}");
        if prompt.is_empty() && inb.refs.is_empty() && inb.pre_rejected.is_empty() {
            let ack_text = if ev.is_direct_message {
                "Started a new conversation. Send your next message to continue."
            } else {
                "Started a new conversation. Mention me or run `/new <prompt>` to start a thread."
            };
            let notice_key = format!("new:{}:{}:{}", ev.team_id, ev.channel_id, ev.message_ts);
            deps.slack
                .enqueue_reply(
                    &cid,
                    &deps.holder_id,
                    lease_seq,
                    notice_key,
                    addr,
                    ack_text.to_owned(),
                    now_ms(),
                )
                .map_err(|e| e.to_string())?;
            if ev.is_direct_message {
                deps.managed_slack_dm_epochs
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(dm_scope_key, fresh_key);
            }
            deps.managed_outbox_notify.notify_one();
            let _ = deps.slack.commit_admitted(&acc.dedup_keys, now_ms());
            return Ok(());
        }
        (fresh_key, prompt.to_owned(), ev.is_direct_message)
    } else {
        if acc.text.trim().is_empty() && inb.refs.is_empty() && inb.pre_rejected.is_empty() {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, "managed slack inbound ignored: empty message");
            return Ok(());
        }
        let active_key = if ev.is_direct_message {
            deps.managed_slack_dm_epochs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&dm_scope_key)
                .cloned()
                .unwrap_or(base_conv_key)
        } else {
            base_conv_key
        };
        (active_key, acc.text.clone(), false)
    };
    let text = append_failure_notices(body_text, &inb.pre_rejected, BLOB_THRESHOLD_BYTES);
    let auth_header_value = if inb.refs.is_empty() {
        None
    } else {
        let Some((_, bundle)) =
            managed_slack::workspace(deps, &cid).filter(|(_, bundle)| bundle.team_id == team_id)
        else {
            return Err("managed Slack workspace changed during intake".into());
        };
        Some(bundle.bot_token)
    };
    let mut input_source = acc.input_source.clone();
    if is_slash_command
        && let InputSource::Slack {
            reply_address,
            message_ts,
            ..
        } = &mut input_source
    {
        // A command has a trigger ID, not a message to read, react to or thread under.
        reply_address.thread_ts = None;
        *message_ts = format!("command:{message_ts}");
    }
    let (suggested_tid, _, _) = build_slack_thread_spec(&cid, &conv_key, acc.linked, &text);
    let request_id = format!("slack:{cid}:{team_id}:{channel_id}:{message_ts}");
    let earlier = deps.unconfirmed.thread(&request_id);
    let suggested_tid_str = earlier.as_ref().unwrap_or(&suggested_tid).to_string();
    let msg = UnifiedInboundMessage {
        platform: ChannelPlatform::Slack,
        connection_id: cid.clone(),
        conversation_key: conv_key.clone(),
        existing_thread_id: None,
        suggested_thread_id: suggested_tid_str.clone(),
        input_source,
        sender_id: user_id,
        linked: acc.linked,
        text,
        effective_runtime_mode: acc.effective_runtime_mode.clone(),
        target_bot_id: acc.bound_bot_id.clone(),
        client_request_id: request_id.clone(),
        attachments: inb.refs,
        auth_header_value,
    };
    let mut target = slack_agent_target(&cid, &ev, &addr);
    if is_slash_command {
        // A command has no message to react to.
        target.message_ts.clear();
    }
    // Pre-register before deliver_inbound so an immediate CardUpdate::Changed cannot miss the map.
    let new_conv = |connection_id: String, reply_address: ReplyAddress| ManagedSlackConv {
        connection_id,
        reply_address,
        notified_seq: 0,
    };
    let convs = &deps.managed_slack_convs;
    let pre_inserted = earlier.is_none()
        && convs.insert_new(&suggested_tid_str, new_conv(cid.clone(), addr.clone()));
    let (asked, since_ms) = (acc.text.clone(), now_ms());
    let keep_conversation = |tid: &ThreadId| {
        if update_dm_epoch {
            deps.managed_slack_dm_epochs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(dm_scope_key.clone(), conv_key.clone());
        }
        if tid.as_str() != suggested_tid_str {
            if pre_inserted {
                convs.remove(&suggested_tid_str);
            }
            convs.insert_new(tid.as_str(), new_conv(cid.clone(), addr.clone()));
        }
    };
    let accepted_here = AtomicBool::new(false);
    let on_accepted = |accepted: AcceptedInbound<'_>| {
        accepted_here.store(true, Ordering::SeqCst);
        deps.unconfirmed.accepted(&request_id, accepted.thread);
        if !accepted.repeated {
            keep_conversation(accepted.thread);
        }
        let message = SlackMessage {
            thread: accepted.thread,
            target: target.clone(),
            text: &asked,
            linked: acc.linked,
            since_ms,
            created: pre_inserted && !is_slash_command,
        };
        unified_slack_live::slack_live(deps, sink).follow_accepted(accepted, message);
    };
    let delivered = match deps.route(&msg).await {
        // A run on another machine has no live events here.
        Ok(Some(tid)) => {
            keep_conversation(&tid);
            Ok(())
        }
        Ok(None) => sink.deliver_inbound(msg, &on_accepted).await.map(|_| ()),
        Err(err) => Err(err),
    };
    if let Err(err) = delivered {
        // An accepted input is answered in this conversation whether or not the Hub confirmed it.
        if pre_inserted && !accepted_here.load(Ordering::SeqCst) {
            convs.remove(&suggested_tid_str);
        }
        return Err(err);
    }
    deps.unconfirmed.confirmed(&request_id);
    let _ = deps.slack.commit_admitted(&acc.dedup_keys, now_ms());
    Ok(())
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason explicit structured context for managed Slack non-accepted outcomes
pub(super) fn handle_managed_slack_non_accepted(
    deps: &RuntimeDeps,
    cid: &str,
    team_id: &str,
    channel_id: &str,
    user_id: &str,
    lease_seq: u64,
    is_slash_command: bool,
    ev: &SlackInboundEvent,
    outcome: SlackIngestOutcome,
) -> Result<(), String> {
    match &outcome {
        SlackIngestOutcome::RejectedStaleLease { error } => {
            tracing::warn!(connection_id = %cid, team_id = %team_id, %error, "managed slack inbound rejected: stale lease");
            return Err("stale slack lease".into());
        }
        SlackIngestOutcome::AccountLinked {
            goat_account_id,
            slack_user_id,
            ..
        } => {
            tracing::info!(connection_id = %cid, team_id = %team_id, slack_user_id = %slack_user_id, goat_account_id = %goat_account_id, "managed slack account linked via DM code");
        }
        SlackIngestOutcome::LinkCodeRejected { .. } => {
            tracing::warn!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, user_id = %user_id, "managed slack link code rejected");
        }
        SlackIngestOutcome::Denied { reason } => {
            tracing::warn!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, user_id = %user_id, ?reason, "managed slack inbound denied");
        }
        SlackIngestOutcome::Duplicate { matched_by } => {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, ?matched_by, "managed slack inbound ignored: duplicate");
            return Ok(());
        }
        SlackIngestOutcome::OwnMessage => {
            tracing::info!(connection_id = %cid, team_id = %team_id, channel_id = %channel_id, user_id = %user_id, "managed slack inbound ignored: own or bot message");
            return Ok(());
        }
        SlackIngestOutcome::Accepted(_) => return Ok(()),
    }
    if let Some((mut addr, txt)) = inbound_auth_notice(&outcome, ev, &deps.slack_agent, cid) {
        if is_slash_command {
            addr.thread_ts = None;
        }
        let notice_key = format!("notice:{}:{}:{}", ev.team_id, ev.channel_id, ev.message_ts);
        if let Err(err) = deps.slack.enqueue_reply(
            cid,
            &deps.holder_id,
            lease_seq,
            notice_key,
            addr,
            txt.to_owned(),
            now_ms(),
        ) {
            clear_inbound_auth_notice_cooldown(&outcome, ev, &deps.slack_agent, cid);
            tracing::warn!(connection_id = %cid, team_id = %team_id, error = %err, "failed to enqueue managed slack auth notice");
            return Err(err.to_string());
        }
        deps.managed_outbox_notify.notify_one();
    }
    Ok(())
}

pub(super) fn ensure_slack_lease(deps: &RuntimeDeps, cid: &str) -> Option<u64> {
    let now = now_ms();
    if let Ok(Some(cur)) = deps.slack.leases().state(cid, now)
        && cur.active
        && cur.holder_machine_id.as_deref() == Some(deps.holder_id.as_str())
    {
        deps.leases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .slack
            .insert(cid.to_owned(), cur.lease_seq);
        return Some(cur.lease_seq);
    }
    let lease = deps
        .slack
        .leases()
        .acquire(cid, &deps.holder_id, now)
        .ok()?;
    let _ = deps
        .slack
        .outbox()
        .mark_stale_in_flight_ambiguous(cid, lease.lease_seq, now);
    deps.leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .slack
        .insert(cid.to_owned(), lease.lease_seq);
    Some(lease.lease_seq)
}
