//! Durable per-chunk outbound enqueue and periodic managed outbox flushing for
//! OAuth Managed Discord, Telegram, and Slack connections (plus BYOB enqueue handoff).
//!
//! Guarantees:
//! - Every reply is chunked and durably persisted to its platform SQLite outbox ledger
//!   before advancing `notified_seq`.
//! - A periodic flusher retries HTTP 429 / pre-connect failures automatically with zero
//!   extra thread-update notifications.
//! - HTTP 5xx, timeouts, and unknown post-write errors transition to terminal `Ambiguous`
//!   so earlier delivered chunks are never replayed and ambiguous chunks are never auto-retried.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_contracts::{ChannelConnectionMode, ChannelPlatform, ThreadId};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::app_links::app_links_to_titles;
use crate::bridge_client::{BridgeError, never_sent};
use crate::discord::config_store::DiscordOutboxEnqueueRequest;
use crate::discord::format::{DISCORD_MAX_MESSAGE_CHARS, format_and_chunk_discord_message};
use crate::slack_native::error::SlackError;
use crate::slack_native::messages::{OutboundMessage, OutboundResult, deliver_outbound};
use crate::slack_native::routing::ReplyAddress;
use crate::slack_native::token::SecretToken as SlackSecretToken;
use crate::slack_native::validate::js_trim;
use crate::slack_native::web_api::{ApiCtx, Customize, SlackHttp};
use crate::telegram::config_store::TelegramOutboxEnqueueRequest;
use crate::telegram::format::{
    chunk_telegram_html_safe, markdown_to_telegram_html, normalize_message_thread_id,
};

use super::unified_discord_outbox::flush_managed_discord;
use super::{
    FlushCadence, OUTBOX_BATCH_LIMIT, RuntimeDeps, UnifiedChannelInboundSink, check_channel_egress,
    ensure_discord_lease, ensure_slack_lease, ensure_telegram_lease, now_ms, redact_err,
    resolve_runtime_creds, run_periodic_flusher,
};

const MAX_RETRY_BACKOFF_MS: u64 = 60_000;

pub(super) enum BridgeOutcome {
    Delivered {
        message_id: String,
    },
    Retryable {
        message: String,
        retry_after_ms: Option<u64>,
    },
    Ambiguous {
        message: String,
    },
    Permanent {
        message: String,
    },
}

pub(super) async fn run_outbound_loop(
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    mut updates_rx: mpsc::UnboundedReceiver<ThreadId>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        let tid = tokio::select! {
            biased;
            _ = shutdown_rx.changed() => if *shutdown_rx.borrow() { break; } else { continue; },
            m = updates_rx.recv() => match m { Some(t) => t, None => break },
        };
        dispatch_outbound_for_thread(&deps, Replies::Local(&sink), &tid).await;
    }
}

pub(super) async fn run_managed_outbox_loop(
    deps: RuntimeDeps,
    sink: Arc<dyn UnifiedChannelInboundSink>,
    shutdown_rx: watch::Receiver<bool>,
) {
    let d_renew = deps.clone();
    let d_flush = deps.clone();
    let notify = deps.managed_outbox_notify.clone();
    run_periodic_flusher(
        deps.outbox_flush_interval,
        notify,
        shutdown_rx,
        move || renew_managed_leases(&d_renew),
        move || {
            let (d, s) = (d_flush.clone(), sink.clone());
            async move {
                drain_pending_oauth_acks(&d, &s).await;
                flush_all_managed_outboxes(&d, &s).await;
                d.managed_flush_ticks
                    .send_modify(|n| *n = n.saturating_add(1));
                let has_pending = !d.pending_oauth.pending_acks().is_empty()
                    || d.discord.store().has_active_outbox(None)
                    || d.telegram.store().has_active_outbox(None)
                    || d.slack.outbox().has_active_outbox();
                if has_pending {
                    FlushCadence::ActiveOrPending
                } else if d.has_managed_connections() {
                    FlushCadence::Idle
                } else {
                    FlushCadence::Unused
                }
            }
        },
    )
    .await;
}

async fn drain_pending_oauth_acks(deps: &RuntimeDeps, sink: &Arc<dyn UnifiedChannelInboundSink>) {
    let acks = deps.pending_oauth.pending_acks();
    if acks.is_empty() {
        return;
    }
    let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref()) else {
        return;
    };
    for (state, plat, ack) in acks {
        if deps
            .bridge_http
            .ack_oauth(&jwt, &nid, plat, &ack.handoff_code, &ack.ack_state)
            .await
            .is_ok()
        {
            let _ = deps.pending_oauth.remove_by_state(&state);
        }
    }
}

pub(super) enum Replies<'a> {
    Local(&'a Arc<dyn UnifiedChannelInboundSink>),
    Hub(&'a super::ChannelRoute, u64, &'a str),
}

impl Replies<'_> {
    pub(super) async fn read(
        &self,
        tid: &ThreadId,
        conn: &str,
        key: &str,
        address: Option<&goat2_contracts::ReplyAddress>,
        after: u64,
    ) -> Result<(Vec<(u64, String)>, u64), String> {
        match self {
            Self::Local(sink) => sink.read_thread_replies(tid, after).await,
            Self::Hub(route, seq, text)
                if route.connection == conn
                    && route.conversation == key
                    && route.slack_address.as_ref() == address
                    && route.notified_seq == after
                    && *seq > after =>
            {
                Ok((vec![(*seq, (*text).into())], *seq))
            }
            Self::Hub(..) => Err("Channel binding changed".into()),
        }
    }
}

pub(super) async fn dispatch_outbound_for_thread(
    deps: &RuntimeDeps,
    source: Replies<'_>,
    tid: &ThreadId,
) {
    let tid_str = tid.as_str();
    if let Ok(Some(conv)) = deps.discord.store().get_conversation_by_thread(tid_str) {
        let Ok((replies, last)) = source
            .read(
                tid,
                &conv.connection_id,
                &conv.conversation_key,
                None,
                conv.notified_seq,
            )
            .await
        else {
            return;
        };
        if replies.is_empty() {
            deps.live.outbox_read(tid, last);
            return;
        }
        let conn_cfg = deps
            .discord
            .get_connection(&conv.connection_id)
            .ok()
            .flatten()
            .map(|(c, _)| c);
        if conn_cfg
            .as_ref()
            .is_some_and(|c| c.mode == ChannelConnectionMode::OAuthManaged)
        {
            let has_guild = conv
                .guild_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                || conn_cfg
                    .as_ref()
                    .and_then(|c| c.external_scope_id.as_deref())
                    .is_some_and(|s| !s.trim().is_empty());
            if !has_guild {
                tracing::warn!(connection_id = %conv.connection_id, thread_id = %tid_str, "discord managed outbound missing guildId");
                return;
            }
            let Some(lease_seq) = ensure_discord_lease(deps, &conv.connection_id) else {
                return;
            };
            let chunks: Vec<(u64, usize, String)> = replies
                .into_iter()
                .flat_map(|(seq, text)| {
                    format_and_chunk_discord_message(&text, DISCORD_MAX_MESSAGE_CHARS)
                        .into_iter()
                        .enumerate()
                        .map(move |(idx, chunk)| (seq, idx, chunk))
                })
                .collect();
            let (now, total, mut all_ok) = (now_ms(), chunks.len(), true);
            for (i, (seq, idx, chunk)) in chunks.into_iter().enumerate() {
                let ts = now.saturating_sub((total - 1 - i) as u64);
                let req = DiscordOutboxEnqueueRequest {
                    connection_id: conv.connection_id.clone(),
                    idempotency_key: format!("reply:{tid_str}:{seq}#{idx}"),
                    lease_seq,
                    channel_id: conv.channel_id.clone(),
                    discord_thread_id: conv.discord_thread_id.clone(),
                    reply_to_message_id: None,
                    target_external_user_id: None,
                    text: chunk,
                    max_attempts: None,
                };
                if deps
                    .discord
                    .enqueue_outbox_reply(req, &deps.holder_id, ts)
                    .is_err()
                {
                    all_ok = false;
                    break;
                }
            }
            if all_ok {
                let _ = deps.discord.store().advance_notified_seq(tid_str, last);
                deps.live.outbox_read(tid, last);
            }
            deps.managed_outbox_notify.notify_one();
        } else if let Some(lease_seq) = ensure_discord_lease(deps, &conv.connection_id) {
            let chunks: Vec<(u64, usize, String)> = replies
                .into_iter()
                .flat_map(|(seq, text)| {
                    format_and_chunk_discord_message(&text, DISCORD_MAX_MESSAGE_CHARS)
                        .into_iter()
                        .enumerate()
                        .map(move |(idx, chunk)| (seq, idx, chunk))
                })
                .collect();
            let (now, total, mut all_ok) = (now_ms(), chunks.len(), true);
            for (i, (seq, idx, chunk)) in chunks.into_iter().enumerate() {
                let ts = now.saturating_sub((total - 1 - i) as u64);
                let req = DiscordOutboxEnqueueRequest {
                    connection_id: conv.connection_id.clone(),
                    idempotency_key: format!("reply:{tid_str}:{seq}#{idx}"),
                    lease_seq,
                    channel_id: conv.channel_id.clone(),
                    discord_thread_id: conv.discord_thread_id.clone(),
                    reply_to_message_id: None,
                    target_external_user_id: None,
                    text: chunk,
                    max_attempts: None,
                };
                if deps
                    .discord
                    .enqueue_outbox_reply(req, &deps.holder_id, ts)
                    .is_err()
                {
                    all_ok = false;
                    break;
                }
            }
            if all_ok {
                let _ = deps.discord.store().advance_notified_seq(tid_str, last);
                deps.live.outbox_read(tid, last);
            }
            deps.outbox_notify.notify_waiters();
        }
        return;
    }

    if let Ok(Some(conv)) = deps.telegram.store().get_conversation_by_thread(tid_str) {
        let Ok((replies, last)) = source
            .read(
                tid,
                &conv.connection_id,
                &conv.conversation_key,
                None,
                conv.notified_seq,
            )
            .await
        else {
            return;
        };
        if replies.is_empty() {
            deps.live.outbox_read(tid, last);
            return;
        }
        let managed = deps
            .telegram
            .get_connection(&conv.connection_id)
            .ok()
            .flatten()
            .is_some_and(|(c, _)| c.mode == ChannelConnectionMode::OAuthManaged);
        if managed {
            let Some(lease_seq) = ensure_telegram_lease(deps, &conv.connection_id) else {
                return;
            };
            let chunks: Vec<(u64, usize, String)> = replies
                .into_iter()
                .flat_map(|(seq, text)| {
                    chunk_telegram_html_safe(&text)
                        .into_iter()
                        .enumerate()
                        .map(move |(idx, chunk)| (seq, idx, chunk))
                })
                .collect();
            let (now, total, mut all_ok) = (now_ms(), chunks.len(), true);
            for (i, (seq, idx, chunk)) in chunks.into_iter().enumerate() {
                let ts = now.saturating_sub((total - 1 - i) as u64);
                let req = TelegramOutboxEnqueueRequest {
                    connection_id: conv.connection_id.clone(),
                    idempotency_key: format!("reply:{tid_str}:{seq}#{idx}"),
                    lease_seq,
                    chat_id: conv.chat_id.clone(),
                    message_thread_id: conv.message_thread_id,
                    reply_to_message_id: None,
                    target_external_user_id: None,
                    text: chunk,
                    parse_mode: Some("HTML".into()),
                    max_attempts: None,
                };
                if deps.telegram.store().enqueue_outbox(req, ts).is_err() {
                    all_ok = false;
                    break;
                }
            }
            if all_ok {
                let _ = deps
                    .telegram
                    .store()
                    .advance_conversation_notified_seq(tid_str, last);
                deps.live.outbox_read(tid, last);
            }
            deps.managed_outbox_notify.notify_one();
        } else if let Some(lease_seq) = ensure_telegram_lease(deps, &conv.connection_id) {
            let chunks: Vec<(u64, usize, String)> = replies
                .into_iter()
                .flat_map(|(seq, text)| {
                    chunk_telegram_html_safe(&text)
                        .into_iter()
                        .enumerate()
                        .map(move |(idx, chunk)| (seq, idx, chunk))
                })
                .collect();
            let (now, total, mut all_ok) = (now_ms(), chunks.len(), true);
            for (i, (seq, idx, chunk)) in chunks.into_iter().enumerate() {
                let ts = now.saturating_sub((total - 1 - i) as u64);
                let req = TelegramOutboxEnqueueRequest {
                    connection_id: conv.connection_id.clone(),
                    idempotency_key: format!("reply:{tid_str}:{seq}#{idx}"),
                    lease_seq,
                    chat_id: conv.chat_id.clone(),
                    message_thread_id: conv.message_thread_id,
                    reply_to_message_id: None,
                    target_external_user_id: None,
                    text: chunk,
                    parse_mode: Some("HTML".into()),
                    max_attempts: None,
                };
                if deps.telegram.enqueue_reply(req, ts).is_err() {
                    all_ok = false;
                    break;
                }
            }
            if all_ok {
                let _ = deps
                    .telegram
                    .store()
                    .advance_conversation_notified_seq(tid_str, last);
                deps.live.outbox_read(tid, last);
            }
            deps.outbox_notify.notify_waiters();
        }
        return;
    }

    super::unified_slack_live::dispatch(deps, source, tid).await;
}

fn renew_managed_leases(deps: &RuntimeDeps) {
    let now = now_ms();
    let (d_leases, t_leases, s_leases) = {
        let l = deps.leases.lock().unwrap_or_else(|p| p.into_inner());
        (l.discord.clone(), l.telegram.clone(), l.slack.clone())
    };
    for (cid, seq) in d_leases {
        if deps
            .discord
            .get_connection(&cid)
            .ok()
            .flatten()
            .is_some_and(|(c, _)| c.enabled && c.mode == ChannelConnectionMode::OAuthManaged)
        {
            let _ = deps.discord.leases().renew(&cid, &deps.holder_id, seq, now);
        }
    }
    for (cid, seq) in t_leases {
        if deps
            .telegram
            .get_connection(&cid)
            .ok()
            .flatten()
            .is_some_and(|(c, _)| c.enabled && c.mode == ChannelConnectionMode::OAuthManaged)
        {
            let _ = deps
                .telegram
                .leases()
                .renew(&cid, &deps.holder_id, seq, now);
        }
    }
    for (cid, seq) in s_leases {
        if deps
            .slack
            .get_connection(&cid, now)
            .ok()
            .flatten()
            .is_some_and(|c| c.enabled && !c.has_app_token)
        {
            let _ = deps.slack.leases().renew(&cid, &deps.holder_id, seq, now);
        }
    }
}

async fn flush_all_managed_outboxes(deps: &RuntimeDeps, sink: &Arc<dyn UnifiedChannelInboundSink>) {
    if let Some((jwt, nid)) = resolve_runtime_creds(deps, sink.as_ref()) {
        flush_managed_discord(deps, sink, &jwt, &nid).await;
        flush_managed_telegram(deps, sink, &jwt, &nid).await;
    }
    flush_managed_slack(deps, sink).await;
}

async fn flush_managed_telegram(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    jwt: &str,
    nid: &str,
) {
    let conns = deps.telegram.list_connections().unwrap_or_default();
    for c in conns
        .into_iter()
        .filter(|c| c.enabled && c.mode == ChannelConnectionMode::OAuthManaged)
    {
        let Some(lease_seq) = ensure_telegram_lease(deps, &c.connection_id) else {
            continue;
        };
        super::unified_telegram_turns::sweep_telegram(deps, sink, &c.connection_id);
        for _ in 0..OUTBOX_BATCH_LIMIT {
            let claim_now = now_ms();
            if deps
                .telegram
                .leases()
                .verify_fence(&c.connection_id, &deps.holder_id, lease_seq, claim_now)
                .is_err()
            {
                break;
            }
            let Some(entry) = deps
                .telegram
                .store()
                .claim_due_outbox(&c.connection_id, lease_seq, claim_now, 1)
                .ok()
                .and_then(|mut v| v.pop())
            else {
                break;
            };
            let limiter = deps.telegram.rate_limiter();
            let chat = crate::telegram::parse_chat_id(&entry.chat_id).ok();
            if let Some(until) = chat.and_then(|id| limiter.blocked_until_ms(id, claim_now)) {
                let _ = deps.telegram.store().defer_outbox(
                    &entry.outbox_id,
                    lease_seq,
                    until,
                    claim_now,
                );
                continue;
            }
            let is_html = entry
                .parse_mode
                .as_deref()
                .is_some_and(|pm| pm.eq_ignore_ascii_case("HTML"));
            let text = if is_html {
                markdown_to_telegram_html(&entry.text)
            } else {
                entry.text.clone()
            };
            if let Err(hold) =
                check_channel_egress("telegram", &c.connection_id, &entry.outbox_id, &entry.text)
                    .and_then(|()| {
                        check_channel_egress("telegram", &c.connection_id, &entry.outbox_id, &text)
                    })
            {
                sink.on_egress_secret_held(&hold);
                let _ = deps.telegram.store().mark_outbox_permanent_failure(
                    &entry.outbox_id,
                    lease_seq,
                    &hold.confirmation_prompt,
                    &[jwt],
                    now_ms(),
                );
                continue;
            }
            let mut payload = json!({ "chat_id": entry.chat_id, "text": text });
            if is_html {
                payload["parse_mode"] = json!("HTML");
            }
            if let Some(mt) = normalize_message_thread_id(entry.message_thread_id) {
                payload["message_thread_id"] = json!(mt);
            }
            let body =
                json!({ "chatId": entry.chat_id, "method": "sendMessage", "payload": payload });
            let mut res = deps
                .bridge_http
                .send_managed_outbound(jwt, nid, ChannelPlatform::Telegram, body)
                .await;
            if is_html
                && let Err(BridgeError::HttpStatus {
                    status: 400,
                    ref message,
                    ..
                }) = res
                && message
                    .to_ascii_lowercase()
                    .contains("can't parse entities")
            {
                let mut fallback_payload = json!({
                    "chat_id": entry.chat_id,
                    "text": app_links_to_titles(&entry.text),
                });
                if let Some(mt) = normalize_message_thread_id(entry.message_thread_id) {
                    fallback_payload["message_thread_id"] = json!(mt);
                }
                let fallback_body = json!({
                    "chatId": entry.chat_id,
                    "method": "sendMessage",
                    "payload": fallback_payload,
                });
                res = deps
                    .bridge_http
                    .send_managed_outbound(jwt, nid, ChannelPlatform::Telegram, fallback_body)
                    .await;
            }
            let done_now = now_ms();
            match classify_bridge_result(res, &[jwt]) {
                BridgeOutcome::Delivered { message_id } => {
                    let msg_i64 = message_id.parse::<i64>().unwrap_or(0);
                    let _ = deps.telegram.store().mark_outbox_delivered(
                        &entry.outbox_id,
                        lease_seq,
                        msg_i64,
                        done_now,
                    );
                }
                BridgeOutcome::Retryable {
                    message,
                    retry_after_ms,
                } => {
                    if let (Some(id), Some(ms)) = (chat, retry_after_ms) {
                        limiter.record_retry_after(Some(id), ms.div_ceil(1000), done_now);
                    }
                    let delay = retry_after_ms.unwrap_or_else(|| {
                        retry_backoff_ms(deps.outbox_flush_interval, entry.attempts)
                    });
                    let _ = deps.telegram.store().mark_outbox_retryable_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        Some(delay),
                        &[jwt],
                        done_now,
                    );
                    tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, error = %message, "managed telegram outbound retryable");
                    break;
                }
                BridgeOutcome::Ambiguous { message } => {
                    let _ = deps.telegram.store().mark_outbox_ambiguous(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &[jwt],
                        done_now,
                    );
                    tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, error = %message, "managed telegram outbound ambiguous");
                }
                BridgeOutcome::Permanent { message } => {
                    let _ = deps.telegram.store().mark_outbox_permanent_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &[jwt],
                        done_now,
                    );
                    tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, error = %message, "managed telegram outbound permanent failure");
                }
            }
        }
    }
}

pub(super) async fn flush_managed_slack(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
) {
    let conns = deps.slack.list_connections(now_ms()).unwrap_or_default();
    for c in conns.into_iter().filter(|c| c.enabled && !c.has_app_token) {
        let Some((_, bundle)) = super::managed_slack::workspace(deps, &c.connection_id) else {
            continue;
        };
        let Some(lease_seq) = ensure_slack_lease(deps, &c.connection_id) else {
            continue;
        };
        super::unified_slack_live::slack_live(deps, sink).sweep(&c.connection_id);
        let Ok(http) = SlackHttp::new(&deps.slack_api_base) else {
            continue;
        };
        let tok_for_redact = bundle.bot_token.clone();
        let post_started = Arc::new(AtomicBool::new(false));
        let mut ctx = ApiCtx::new(
            Arc::new(http),
            Arc::new(SlackSecretToken::new(bundle.bot_token)),
        );
        ctx.post_started = Some(post_started.clone());
        let current = deps.clone();
        let id = c.connection_id.clone();
        let token = ctx.token.clone();
        let team = bundle.team_id;
        ctx.fence = Some(Arc::new(move || {
            if current
                .slack
                .leases()
                .verify_fence(&id, &current.holder_id, lease_seq, now_ms())
                .is_ok()
                && super::managed_slack::workspace(&current, &id).is_some_and(|(_, grant)| {
                    grant.team_id == team && grant.bot_token == token.expose()
                })
            {
                Ok(())
            } else {
                Err(SlackError::fence("Slack workspace changed before delivery"))
            }
        }));

        for _ in 0..OUTBOX_BATCH_LIMIT {
            let claim_now = now_ms();
            if deps
                .slack
                .leases()
                .verify_fence(&c.connection_id, &deps.holder_id, lease_seq, claim_now)
                .is_err()
            {
                break;
            }
            let Some(entry) = deps
                .slack
                .outbox()
                .claim_due(&c.connection_id, lease_seq, claim_now, 1)
                .ok()
                .and_then(|mut v| v.pop())
            else {
                break;
            };
            if entry
                .reply_address
                .team_id
                .as_ref()
                .is_some_and(|team| Some(team) != c.team_id.as_ref())
            {
                let _ = deps.slack.outbox().mark_permanent_failure(
                    &entry.outbox_id,
                    lease_seq,
                    "Slack workspace mismatch",
                    &[],
                    claim_now,
                );
                continue;
            }
            if js_trim(&entry.text).is_empty() {
                let _ = deps.slack.outbox().mark_permanent_failure(
                    &entry.outbox_id,
                    lease_seq,
                    "text must be non-empty",
                    &[],
                    claim_now,
                );
                continue;
            }
            if let Err(hold) =
                check_channel_egress("slack", &c.connection_id, &entry.outbox_id, &entry.text)
            {
                sink.on_egress_secret_held(&hold);
                let _ = deps.slack.outbox().mark_permanent_failure(
                    &entry.outbox_id,
                    lease_seq,
                    &hold.confirmation_prompt,
                    &[&tok_for_redact],
                    now_ms(),
                );
                continue;
            }
            post_started.store(false, Ordering::SeqCst);
            let address = &entry.reply_address;
            let reply = OutboundMessage {
                reply_address: ReplyAddress {
                    channel_id: address.channel_id.clone(),
                    thread_ts: address.thread_ts.clone(),
                    team_id: address.team_id.clone(),
                    reply_broadcast: address.reply_broadcast.then_some(true),
                },
                text: entry.text.clone(),
                blocks: None,
                use_markdown_block: true,
                customize: Customize::default(),
            };
            let res = deliver_outbound(&ctx, &reply).await;
            let done_now = now_ms();
            match res {
                Ok(OutboundResult::Delivered { timestamps, .. }) => {
                    let ts = timestamps
                        .first()
                        .filter(|ts| !ts.is_empty())
                        .map_or("managed-ok", String::as_str);
                    let _ = deps.slack.outbox().mark_delivered(
                        &entry.outbox_id,
                        lease_seq,
                        ts,
                        done_now,
                    );
                }
                // A part of the reply is in Slack: sending the row again would repeat it.
                Ok(OutboundResult::Partial { chunks_sent, error }) => {
                    let message =
                        format!("only {chunks_sent} of the message chunks reached Slack: {error}");
                    let _ = deps.slack.outbox().mark_ambiguous(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &[&tok_for_redact],
                        done_now,
                    );
                    tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, error = %redact_err(&message, &[&tok_for_redact]), "managed slack outbound partly delivered");
                }
                Err(err) => {
                    let started = post_started.load(Ordering::SeqCst);
                    let raw_msg = redact_err(&err.to_string(), &[&tok_for_redact]);
                    match &err {
                        SlackError::RateLimited {
                            retry_after_header,
                            retry_after_ms,
                            ..
                        } => {
                            let hdr_ms = retry_after_header
                                .as_deref()
                                .and_then(|h| h.trim().parse::<u64>().ok())
                                .map(|s| s.saturating_mul(1_000));
                            let delay = retry_after_ms.or(hdr_ms).unwrap_or_else(|| {
                                retry_backoff_ms(deps.outbox_flush_interval, entry.attempts)
                            });
                            let _ = deps.slack.outbox().mark_retryable_failure(
                                &entry.outbox_id,
                                lease_seq,
                                &raw_msg,
                                Some(delay),
                                &[&tok_for_redact],
                                done_now,
                            );
                            tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, error = %raw_msg, "managed slack outbound rate limited");
                            break;
                        }
                        SlackError::RetriesExhausted { retry_after_ms, .. } => {
                            let _ = deps.slack.outbox().mark_retryable_failure(
                                &entry.outbox_id,
                                lease_seq,
                                &raw_msg,
                                Some(*retry_after_ms),
                                &[&tok_for_redact],
                                done_now,
                            );
                            break;
                        }
                        SlackError::Api {
                            slack_error,
                            http_status,
                            message,
                            ..
                        } if http_status.is_some_and(|s| s >= 500 || s == 408) => {
                            let _ = deps.slack.outbox().mark_ambiguous(
                                &entry.outbox_id,
                                lease_seq,
                                &redact_err(message, &[&tok_for_redact]),
                                &[&tok_for_redact],
                                done_now,
                            );
                            tracing::warn!(connection_id = %c.connection_id, outbox_id = %entry.outbox_id, slack_error = %slack_error, "managed slack outbound ambiguous HTTP 5xx/408");
                        }
                        SlackError::Api {
                            slack_error,
                            message,
                            ..
                        } if slack_error == "network_error" => {
                            if never_sent(message) || !started {
                                let delay =
                                    retry_backoff_ms(deps.outbox_flush_interval, entry.attempts);
                                let _ = deps.slack.outbox().mark_retryable_failure(
                                    &entry.outbox_id,
                                    lease_seq,
                                    &raw_msg,
                                    Some(delay),
                                    &[&tok_for_redact],
                                    done_now,
                                );
                                break;
                            }
                            let _ = deps.slack.outbox().mark_ambiguous(
                                &entry.outbox_id,
                                lease_seq,
                                &raw_msg,
                                &[&tok_for_redact],
                                done_now,
                            );
                        }
                        _ if err.is_rejection() => {
                            let _ = deps.slack.outbox().mark_permanent_failure(
                                &entry.outbox_id,
                                lease_seq,
                                &raw_msg,
                                &[&tok_for_redact],
                                done_now,
                            );
                        }
                        _ if !started => {
                            let delay =
                                retry_backoff_ms(deps.outbox_flush_interval, entry.attempts);
                            let _ = deps.slack.outbox().mark_retryable_failure(
                                &entry.outbox_id,
                                lease_seq,
                                &raw_msg,
                                Some(delay),
                                &[&tok_for_redact],
                                done_now,
                            );
                            break;
                        }
                        _ => {
                            let _ = deps.slack.outbox().mark_ambiguous(
                                &entry.outbox_id,
                                lease_seq,
                                &raw_msg,
                                &[&tok_for_redact],
                                done_now,
                            );
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn classify_bridge_result(
    res: Result<Value, BridgeError>,
    secrets: &[&str],
) -> BridgeOutcome {
    match res {
        Ok(val) => {
            let message_id = val
                .get("messageId")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .unwrap_or_else(|| "managed-ok".to_owned());
            BridgeOutcome::Delivered { message_id }
        }
        Err(err) => {
            let redacted = redact_err(&err.to_string(), secrets);
            match err {
                // The Discord bridge preserves the upstream numeric refusal code.
                // Neither a transport failure nor free-form error text proves a safe retry.
                BridgeError::HttpStatus {
                    status: 400 | 403,
                    ref code,
                    retry_after_secs,
                    ..
                } if code == "discord_upstream_40003" => BridgeOutcome::Retryable {
                    message: redacted,
                    retry_after_ms: Some(
                        retry_after_secs
                            .filter(|s| *s > 0)
                            .map(|s| s.saturating_mul(1_000))
                            .unwrap_or(MAX_RETRY_BACKOFF_MS)
                            .min(crate::discord::rate_limit::DISCORD_MAX_RETRY_AFTER_MS),
                    ),
                },
                BridgeError::HttpStatus {
                    status: 429,
                    retry_after_secs,
                    ..
                } => BridgeOutcome::Retryable {
                    message: redacted,
                    retry_after_ms: retry_after_secs.map(|s| s.saturating_mul(1_000)),
                },
                BridgeError::HttpStatus { status, .. } if status >= 500 || status == 408 => {
                    BridgeOutcome::Ambiguous { message: redacted }
                }
                BridgeError::HttpStatus { status, .. } if (400..500).contains(&status) => {
                    BridgeOutcome::Permanent { message: redacted }
                }
                BridgeError::Transport(ref raw) if never_sent(raw) => BridgeOutcome::Retryable {
                    message: redacted,
                    retry_after_ms: None,
                },
                BridgeError::InvalidRequest(_) | BridgeError::InvalidConfig(_) => {
                    BridgeOutcome::Permanent { message: redacted }
                }
                _ => BridgeOutcome::Ambiguous { message: redacted },
            }
        }
    }
}

pub(super) fn retry_backoff_ms(flush_interval: Duration, attempts: u32) -> u64 {
    let base = (flush_interval.as_millis() as u64).max(10);
    let shift = attempts.saturating_sub(1).min(10);
    base.saturating_mul(1u64 << shift).min(MAX_RETRY_BACKOFF_MS)
}

#[cfg(test)]
mod managed_discord {
    use super::{BridgeError, BridgeOutcome, ChannelPlatform, classify_bridge_result};
    use crate::bridge_client::{BridgeClientConfig, BridgeHttpClient};

    /// Nothing listens there, so nothing was sent: the answer may be sent again.
    #[tokio::test]
    async fn an_unreachable_bridge_leaves_the_answer_to_a_retry() {
        let config = BridgeClientConfig::from_base_url("http://127.0.0.1:1").unwrap();
        let sent = BridgeHttpClient::new(config)
            .unwrap()
            .send_managed_outbound("jwt", "node", ChannelPlatform::Discord, Default::default())
            .await;
        assert!(matches!(
            classify_bridge_result(sent, &[]),
            BridgeOutcome::Retryable { .. }
        ));
    }

    #[test]
    fn dm_limit_40003_retries_only_explicit_bridge_refusals() {
        let classify = |status, code: &str, retry_after_secs| {
            classify_bridge_result(
                Err(BridgeError::HttpStatus {
                    status,
                    code: code.into(),
                    message: "upstream refusal".into(),
                    retry_after_secs,
                }),
                &[],
            )
        };
        let limit = "discord_upstream_40003";
        for (delay, expected) in [(None, 60_000), (Some(8), 8_000), (Some(u64::MAX), 300_000)] {
            assert!(
                matches!(classify(400, limit, delay), BridgeOutcome::Retryable {
                retry_after_ms: Some(ms), ..
            } if ms == expected)
            );
        }
        assert!(matches!(
            classify(502, limit, None),
            BridgeOutcome::Ambiguous { .. }
        ));
        assert!(matches!(
            classify(403, "discord_upstream_50013", None),
            BridgeOutcome::Permanent { .. }
        ));
    }
}
