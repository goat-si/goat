//! Inbound Slack messages into bot threads, helper events, and bot notifications back out
//! (the flow half of [super]).

#[allow(clippy::wildcard_imports)]
use super::*;

// ---------------------------------------------------------------------------------------------
// Helper events

pub(super) async fn event_loop(
    host: Host,
    rt: Arc<SlackRuntime>,
    mut events: mpsc::UnboundedReceiver<SlackBridgeEvent>,
) {
    while let Some(event) = events.recv().await {
        match event {
            SlackBridgeEvent::Inbound {
                connection_id,
                handoff_id,
                envelope,
            } => {
                let host = host.clone();
                let owner = rt.clone();
                rt.spawn_owned(async move {
                    let rt = owner;
                    let answer = handle_inbound(&host, &rt, &connection_id, &envelope).await;
                    let (ok, reason) = match answer {
                        Ok(()) => (true, None),
                        Err(reason) => (false, Some(reason)),
                    };
                    let _ = rt
                        .slot
                        .request(
                            "slack/inbound_result",
                            json!({ "handoffId": handoff_id, "ok": ok, "reason": reason }),
                            REQUEST_TIMEOUT,
                        )
                        .await;
                });
            }
            // Off the loop, so a slow stop never holds back the next inbound handoff.
            SlackBridgeEvent::Sidecar {
                connection_id,
                event,
            } => {
                let host = host.clone();
                let owner = rt.clone();
                rt.spawn_owned(async move {
                    sidecar_event(&host, &owner, &connection_id, &event).await;
                });
            }
            SlackBridgeEvent::Exited { reason } => helper_exited(&host, &rt, &reason).await,
        }
    }
}

/// The helper ended: its bridges are gone. Each is marked reconnecting and started again.
async fn helper_exited(host: &Host, rt: &Arc<SlackRuntime>, reason: &str) {
    rt.slot.forget().await;
    let _ops = rt.bridge_ops.lock().await;
    for connection_id in rt.running() {
        let removed = rt
            .bridges
            .lock()
            .expect("slack bridges")
            .remove(&connection_id);
        rt.retire(removed.into_iter().flat_map(|b| b.tasks));
        let manager = rt.manager.clone();
        let id = connection_id.clone();
        let why = reason.to_owned();
        let _ = blocking(move || {
            manager.record_error_status(&id, SlackConnectionStatus::Reconnecting, &why)
        })
        .await;
        super::schedule_restart(host, rt, &connection_id);
    }
}

async fn sidecar_event(host: &Host, rt: &Arc<SlackRuntime>, connection_id: &str, event: &Value) {
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // Slack's agent surface (the bridge runs with `agentEvents`): each is checked there.
    match kind {
        "agent_session_stopped" => {
            return super::agent::agent_session_stopped(host, rt, connection_id, event).await;
        }
        "surface_opened" => return super::agent::surface_opened(rt, connection_id, event).await,
        "interaction" => return super::agent::interaction(host, rt, connection_id, event).await,
        _ => {}
    }
    // The helper's own lease watchdog fired (renewals did not arrive in time): start again under
    // a new lease, like a lease the host lost.
    if kind == "lease_lost" {
        let lost = event.get("leaseSeq").and_then(Value::as_u64);
        super::lease_lost(host, rt, connection_id, lost, "lease_conflict").await;
        return;
    }
    let error = match kind {
        // Slack revoked the token or the app was removed: stop, and say which (the settings
        // page words these codes). Only new tokens bring it back.
        "revocation" => Some(
            event
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("token_revoked")
                .to_owned(),
        ),
        "error" if event.get("retryable").and_then(Value::as_bool) == Some(false) => Some(
            event
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Slack connection error")
                .to_owned(),
        ),
        _ => None,
    };
    let Some(error) = error else {
        return;
    };
    stop_bridge(rt, connection_id, &error).await;
    let manager = rt.manager.clone();
    let holder = rt.holder.clone();
    let id = connection_id.to_owned();
    let _ = blocking(move || {
        manager.stop_connection(&id, &holder, now_ms())?;
        manager.record_error_status(&id, SlackConnectionStatus::Error, &error)
    })
    .await;
}

// ---------------------------------------------------------------------------------------------
// Inbound

fn inbound_event(
    rt: &SlackRuntime,
    connection_id: &str,
    envelope: &Value,
) -> Result<SlackInboundEvent, String> {
    let dedup = envelope.get("dedup").cloned().unwrap_or(Value::Null);
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let required = |v: &Value, key: &str| {
        text(v, key)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("the Slack envelope has no {key}"))
    };
    Ok(SlackInboundEvent {
        connection_id: connection_id.to_owned(),
        holder_machine_id: rt.holder.clone(),
        lease_seq: envelope
            .get("leaseSeq")
            .and_then(Value::as_u64)
            .ok_or("the Slack envelope has no leaseSeq")?,
        event_id: text(&dedup, "eventId"),
        client_msg_id: text(&dedup, "clientMsgId"),
        team_id: required(&dedup, "teamId")?,
        channel_id: required(&dedup, "channelId")?,
        is_direct_message: envelope
            .get("isDirectMessage")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        user_id: required(&dedup, "userId")?,
        bot_id: text(envelope, "botId"),
        app_id: text(envelope, "appId"),
        thread_ts: text(&dedup, "threadTs"),
        message_ts: required(&dedup, "messageTs")?,
        reply_broadcast: false,
        text: text(envelope, "text").unwrap_or_default(),
        requested_runtime_mode: None,
    })
}

/// `teamId:channelId:rootTs` in a channel; a direct message (threaded or not) is one conversation
/// per DM channel, answered in the DM itself.
pub(crate) fn conversation_of(event: &SlackInboundEvent) -> (String, ReplyAddress) {
    let team = &event.team_id;
    let channel = &event.channel_id;
    let (key, thread_ts) = if event.is_direct_message {
        (format!("{team}:{channel}:dm"), None)
    } else {
        let root = event.thread_ts.as_ref().unwrap_or(&event.message_ts);
        (format!("{team}:{channel}:{root}"), Some(root.clone()))
    };
    let address = ReplyAddress {
        channel_id: channel.clone(),
        thread_ts,
        team_id: Some(team.clone()),
        reply_broadcast: false,
    };
    (key, address)
}

fn short_hash(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0u8]);
    }
    hasher
        .finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Commits one inbound Slack message; Ok = the helper may ACK it to Slack.
pub(crate) async fn handle_inbound(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    envelope: &Value,
) -> Result<(), String> {
    let event = inbound_event(rt, connection_id, envelope)?;
    let message_key = format!(
        "{}:{}:{}",
        event.team_id, event.channel_id, event.message_ts
    );
    let manager = rt.manager.clone();
    let admitted = event.clone();
    let outcome = blocking(move || manager.admit_event(admitted, now_ms()))
        .await
        .map_err(|err| rt.manager.redact_error(connection_id, &err.to_string()))?;
    let reply = |text: &'static str, address: ReplyAddress| {
        notice(rt, connection_id, &event, &message_key, address, text)
    };
    match outcome {
        SlackIngestOutcome::Accepted(accepted) => {
            deliver(host, rt, connection_id, &event, *accepted, &message_key).await
        }
        SlackIngestOutcome::AccountLinked { reply_address, .. } => {
            rt.agent
                .clear_auth_notice_cooldown(connection_id, &event.user_id);
            reply(
                "Your Slack account is linked to GOAT. Mention me or send me a DM to start.",
                reply_address,
            )
            .await
        }
        SlackIngestOutcome::LinkCodeRejected { reply_address } => {
            if !rt.agent.allow_auth_notice(connection_id, &event.user_id) {
                return Ok(());
            }
            reply(
                "That link code is invalid or expired. Create a new one in GOAT under Settings > Channels > Slack.",
                reply_address,
            )
            .await
        }
        SlackIngestOutcome::Denied {
            reason: SlackAuthDenyReason::AccountNotLinked,
        } => {
            if !rt.agent.allow_auth_notice(connection_id, &event.user_id) {
                return Ok(());
            }
            reply(
                "Link your Slack account to GOAT first: in GOAT open Settings > Channels > Slack, create a link code, and send me `link <code>` in a DM.",
                conversation_of(&event).1,
            )
            .await
        }
        // The other holder's message: no ACK from this host.
        SlackIngestOutcome::RejectedStaleLease { .. } => Err("stale Slack lease".into()),
        // Handled without a reply: the bot never talks in a channel it was not allowed in.
        SlackIngestOutcome::Denied { .. }
        | SlackIngestOutcome::Duplicate { .. }
        | SlackIngestOutcome::OwnMessage => Ok(()),
    }
}

/// A short reply that does not come from a bot thread (link results, how to link). Idempotent per
/// Slack message, so a redelivery never posts it twice.
async fn notice(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    event: &SlackInboundEvent,
    message_key: &str,
    address: ReplyAddress,
    text: &str,
) -> Result<(), String> {
    let manager = rt.manager.clone();
    let holder = rt.holder.clone();
    let id = connection_id.to_owned();
    let key = format!("notice:{message_key}");
    let text = text.to_owned();
    let lease_seq = event.lease_seq;
    blocking(move || manager.enqueue_reply(&id, &holder, lease_seq, key, address, text, now_ms()))
        .await
        .map_err(|err| rt.manager.redact_error(connection_id, &err.to_string()))?;
    rt.flush.notify_one();
    Ok(())
}

async fn deliver(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    event: &SlackInboundEvent,
    accepted: AcceptedSlackInput,
    message_key: &str,
) -> Result<(), String> {
    let address = conversation_of(event).1;
    let Some((thread_id, created)) =
        conversation_thread(host, rt, connection_id, event, &accepted).await?
    else {
        notice(
            rt,
            connection_id,
            event,
            message_key,
            address,
            "The GOAT bot for this channel is not available.",
        )
        .await?;
        return commit(rt, connection_id, &accepted).await;
    };
    let input = NewInput {
        caller_run: None,
        from: accepted.input_source.clone(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: crate::bot::untrusted::frame_channel_inbound(
            "slack",
            &event.user_id,
            accepted.linked,
            &accepted.text,
        ),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: None,
        // The same Slack message is the same input across redeliveries and restarts.
        client_request_id: format!("slack:{connection_id}:{message_key}"),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
    };
    let ceiling = accepted.effective_runtime_mode.clone();
    // Where the live status and the stream of the run this message starts go. Noted before the
    // input lands, so the outbox scan that sees the run start already knows it.
    let target = super::agent::Target {
        connection_id: connection_id.to_owned(),
        team_id: event.team_id.clone(),
        channel_id: event.channel_id.clone(),
        user_id: event.user_id.clone(),
        message_ts: event.message_ts.clone(),
        inbound_thread_ts: event.thread_ts.clone(),
        is_dm: event.is_direct_message,
        conversation_thread_ts: address.thread_ts.clone(),
    };
    rt.agent.note_inbound(thread_id.as_str(), target.clone());
    match ask(host, &thread_id, |tx| {
        Msg::InputWithCeiling(input, ceiling, tx)
    })
    .await
    {
        Ok(_) => {
            if created {
                super::agent::rename_session(rt, &target, event.lease_seq, &event.text);
            }
            super::agent::respin_status(rt, thread_id.as_str());
            commit(rt, connection_id, &accepted).await
        }
        Err(refusal) if refusal.code == Reason::NotAllowed => {
            notice(
                rt,
                connection_id,
                event,
                message_key,
                address,
                "This conversation runs with more access than your Slack account allows, so I did not pass your message on.",
            )
            .await?;
            commit(rt, connection_id, &accepted).await
        }
        Err(refusal) => Err(refusal.message),
    }
}

async fn commit(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    accepted: &AcceptedSlackInput,
) -> Result<(), String> {
    let manager = rt.manager.clone();
    let keys = accepted.dedup_keys.clone();
    blocking(move || manager.commit_admitted(&keys, now_ms()))
        .await
        .map_err(|err| rt.manager.redact_error(connection_id, &err.to_string()))
}

/// The conversation's bot thread, created on its first message as a child of the bound bot's
/// session (a `kind: bot` thread, which the Threads list does not show), with true when this
/// message created it. [None] = no usable bot.
async fn conversation_thread(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    event: &SlackInboundEvent,
    accepted: &AcceptedSlackInput,
) -> Result<Option<(ThreadId, bool)>, String> {
    let (mut key, address) = conversation_of(event);
    // An unlinked sender must never resume a conversation that held a linked person's context.
    if !accepted.linked {
        key.push_str(":unlinked:");
        key.push_str(&event.user_id);
    }
    let store = rt.conversations.clone();
    let lookup = (connection_id.to_owned(), key.clone());
    let existing = tokio::task::spawn_blocking(move || store.by_key(&lookup.0, &lookup.1))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;
    let bot_id = accepted
        .bound_bot_id
        .clone()
        .unwrap_or_else(|| BotId::new(MAIN_BOT));
    let Some(bot) = host.bot(&bot_id).filter(|b| b.archived_at.is_none()) else {
        return Ok(None);
    };
    if let Some(conversation) = existing {
        let thread_id = ThreadId::new(conversation.thread_id);
        let reading = rt.reading_store(host.inner.store.clone());
        let tid = thread_id.clone();
        let card = tokio::task::spawn_blocking(move || reading.store().card(&tid))
            .await
            .map_err(|err| err.to_string())?;
        if let Some(thread_bot_id) = card.and_then(|c| c.bot_id)
            && host
                .bot(&thread_bot_id)
                .is_none_or(|b| b.archived_at.is_some())
        {
            return Ok(None);
        }
        return Ok(Some((thread_id, false)));
    }
    let hash = short_hash(&[connection_id, &key]);
    let thread_id = ThreadId::new(if accepted.linked {
        format!("thr_slack_{hash}")
    } else {
        format!("thr_slack_unlinked_{hash}")
    });
    let first = event
        .text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("message");
    let capability_fence = host.inner.secrets.memory().send_fence_read().await;
    let created = create_thread(
        host,
        Some(thread_id.clone()),
        NewThread {
            kind: ThreadKind::Bot,
            bot_work_kind: None,
            title: goat2_contracts::text::clamp_chars(&format!("Slack: {}", first.trim()), 80),
            bot_id: Some(bot.bot_id.clone()),
            parent: Some(ParentRef {
                thread_id: bot.session_thread_id.clone(),
                by_item_id: ItemId::new(format!("slack-{hash}")),
            }),
            launched_by: None,
            side_chat_of: None,
            engine: engine_config(
                &bot.default_model_selection,
                accepted.effective_runtime_mode.clone(),
                host.options().default_cwd.clone(),
            ),
            project_id: None,
        },
    );
    drop(capability_fence);
    match created {
        Ok(_) | Err(StoreError::ThreadExists(_)) => {}
        Err(err) => return Err(err.to_string()),
    }
    let store = rt.conversations.clone();
    let record = SlackConversation {
        connection_id: connection_id.to_owned(),
        conversation_key: key.clone(),
        thread_id: thread_id.as_str().to_owned(),
        reply_address: address,
        notified_seq: 0,
        created_at_ms: now_ms(),
    };
    let stored = tokio::task::spawn_blocking(move || store.insert_or_get(&record))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;
    // Replies in a channel thread reach the host without a mention once the key is tracked.
    let _ = rt
        .slot
        .request(
            "slack/track",
            json!({ "connectionId": connection_id, "conversationKeys": [key] }),
            REQUEST_TIMEOUT,
        )
        .await;
    let created = stored.thread_id == thread_id.as_str();
    Ok(Some((ThreadId::new(stored.thread_id), created)))
}

// ---------------------------------------------------------------------------------------------
// Outbound

pub(super) async fn outbound_loop(host: Host, rt: Arc<SlackRuntime>) {
    let mut cards = host.inner.cards_tx.subscribe();
    loop {
        match cards.recv().await {
            Ok(CardUpdate::Changed(card)) if card.kind == ThreadKind::Bot => {
                scan_thread(&host, &rt, card.id.as_str()).await;
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                scan_all(&host, &rt).await;
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        }
    }
}

pub(super) async fn scan_all(host: &Host, rt: &Arc<SlackRuntime>) {
    for connection_id in rt.running() {
        let store = rt.conversations.clone();
        let threads = tokio::task::spawn_blocking(move || store.list(&connection_id))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        for conversation in threads {
            scan_thread(host, rt, &conversation.thread_id).await;
        }
    }
}

/// Turns new `user.notified` lines of a conversation thread into outbox rows (none that a Slack
/// stream of the same run already showed; none at all while a stream is being written, so the
/// watcher scans again when it ends), follows the thread's runs (live status), and keeps a card
/// in Slack for each open request.
pub(crate) async fn scan_thread(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str) {
    let _one_at_a_time = rt.outbound.lock().await;
    let store = rt.conversations.clone();
    let id = thread_id.to_owned();
    let Ok(Ok(Some(conversation))) =
        tokio::task::spawn_blocking(move || store.by_thread(&id)).await
    else {
        return;
    };
    let Some(lease_seq) = rt.running_lease(&conversation.connection_id) else {
        return;
    };
    let tid = ThreadId::new(conversation.thread_id.clone());
    let after = conversation.notified_seq;
    let reading = rt.reading_store(host.inner.store.clone());
    let read_tid = tid.clone();
    let read = tokio::task::spawn_blocking(move || {
        let store = reading.store();
        (store.read_after(&read_tid, after), store.fold(&read_tid))
    });
    let Ok((Ok(lines), fold)) = read.await else {
        return;
    };
    let open = fold.map(|f| f.open_requests).unwrap_or_default();
    let mut replies: Vec<(u64, super::agent::ReplyLine)> = Vec::new();
    let mut run_started: Option<bool> = None;
    let mut resolved = Vec::new();
    // Waiting question/approval items, filed just before their request (actor RequestOpened).
    let mut filed: HashMap<goat2_contracts::ItemId, goat2_contracts::TurnItem> = HashMap::new();
    for line in &lines {
        match &line.event {
            LogEvent::UserNotified(n) if !n.text.trim().is_empty() => replies.push((
                line.seq,
                super::agent::ReplyLine {
                    text: n.text.clone(),
                    is_result: n.kind == goat2_contracts::NotifyKind::Result,
                    run_id: n.run_id.as_ref().map(|r| r.as_str().to_owned()),
                },
            )),
            LogEvent::RunStarted(_) => run_started = Some(true),
            LogEvent::RunFinished(_) => run_started = Some(false),
            LogEvent::RequestResolved(r) => resolved.push(r.request_id.clone()),
            LogEvent::ItemCompleted(done)
                if matches!(
                    done.item.body,
                    goat2_contracts::TurnItemBody::UserInputRequest { .. }
                        | goat2_contracts::TurnItemBody::ApprovalRequest { .. }
                ) =>
            {
                filed.insert(done.item.id.clone(), done.item.clone());
            }
            _ => {}
        }
    }
    let card = host.inner.store.card(&tid);
    let bot_name = card
        .as_ref()
        .and_then(|c| c.bot_id.clone())
        .filter(|id| id.as_str() != MAIN_BOT)
        .and_then(|id| host.bot(&id))
        .map(|bot| bot.name);
    rt.agent.set_bot_name(&conversation.thread_id, bot_name);
    if let Some(last) = lines.last().map(|l| l.seq) {
        if !replies.is_empty() && rt.agent.stream_open(&conversation.thread_id) {
            super::agent::reconcile_cards(host, rt, &conversation, lease_seq, &open, &filed);
            return;
        }
        let manager = rt.manager.clone();
        let holder = rt.holder.clone();
        let conversations = rt.conversations.clone();
        let scanned = conversation.clone();
        let queued = blocking(move || {
            let cursor = |_| SlackManagerError::SecretStore("slack conversation cursor");
            let streamed = conversations.streamed(&scanned.thread_id).map_err(cursor)?;
            let owned: Vec<super::agent::ReplyLine> =
                replies.iter().map(|(_, l)| l.clone()).collect();
            let shown = super::agent::plan(&streamed, &owned);
            let mut consumed = Vec::new();
            for ((seq, line), shown) in replies.iter().zip(shown) {
                let text = match shown {
                    Some((record, super::agent::Covered::All)) => {
                        consumed.push(record);
                        continue;
                    }
                    Some((record, super::agent::Covered::Rest(rest))) => {
                        consumed.push(record);
                        rest
                    }
                    None => line.text.clone(),
                };
                manager.enqueue_reply(
                    &scanned.connection_id,
                    &holder,
                    lease_seq,
                    format!("notify:{}:{seq}", scanned.thread_id),
                    scanned.reply_address.clone(),
                    text,
                    now_ms(),
                )?;
            }
            // The cursor and the streams its lines used up move together.
            conversations
                .advance_notified_seq_consuming(&scanned.thread_id, last, &consumed)
                .map_err(cursor)?;
            Ok(())
        })
        .await;
        if let Err(err) = queued {
            tracing::debug!(thread = %thread_id, %err, "Slack replies not queued yet");
            rt.flush.notify_one();
            return;
        }
        if let Some(started) = run_started {
            // A run that finished with another already running (or started) keeps the bot busy.
            let busy = started || card.as_ref().is_some_and(|c| c.active_run_id.is_some());
            super::agent::run_changed(host, rt, &conversation.thread_id, busy);
        }
        for request_id in &resolved {
            super::agent::request_resolved(
                rt,
                &conversation.connection_id,
                lease_seq,
                request_id.as_str(),
            );
        }
    }
    super::agent::reconcile_cards(host, rt, &conversation, lease_seq, &open, &filed);
    rt.flush.notify_one();
}
