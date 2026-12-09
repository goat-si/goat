//! Request cards: posting a card for each open request, settling it, and resolving a click (the
//! card text and buttons come from [cards]).

// discipline-allow: suppression-reason split out of agent.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;
use crate::core::actor::Resolution;

/// [cards::question_of] with the host's running copy of the request's item.
pub(super) fn question_of(
    host: &Host,
    thread_id: &ThreadId,
    request: &RequestOpened,
    filed: Option<&TurnItem>,
) -> Option<UserInputQuestion> {
    cards::question_of(request, filed, |id| host.running_item(thread_id, id))
}

/// The card for an open request ([cards::card_of], with the host's running copy of its item).
pub(crate) fn card_of(
    host: &Host,
    thread_id: &ThreadId,
    request: &RequestOpened,
    filed: Option<&TurnItem>,
) -> Option<(String, Vec<Value>, Option<UserInputQuestion>)> {
    cards::card_of(request, filed, |id| host.running_item(thread_id, id))
}

/// The host's resolution for a click (field for field).
fn host_resolution(click: ClickResolution) -> Resolution {
    Resolution {
        request_id: click.request_id,
        outcome: click.outcome,
        option_id: click.option_id,
        text: click.text,
        answers: click.answers,
        answered_by: click.answered_by,
    }
}

/// A request's waiting item in the thread's log (a click on a card posted before a restart),
/// read backwards a page at a time like get_turn_item, at most [ITEM_SEARCH_PAGES] pages.
pub(super) fn stored_item(
    store: &Arc<dyn crate::store::ThreadStore>,
    thread_id: &ThreadId,
    item_id: &goat2_contracts::ItemId,
) -> Option<TurnItem> {
    let mut before = store.last_seq(thread_id)?.saturating_add(1);
    for _ in 0..ITEM_SEARCH_PAGES {
        let (lines, more, first) = store.read_page_cursor(thread_id, before, 200).ok()?;
        if let Some(item) = lines.into_iter().rev().find_map(|line| match line.event {
            goat2_contracts::LogEvent::ItemCompleted(done) if &done.item.id == item_id => {
                Some(done.item)
            }
            _ => None,
        }) {
            return Some(item);
        }
        if !more {
            return None;
        }
        before = first.filter(|seq| *seq < before)?;
    }
    None
}

/// How far back a click looks for its question's item (pages of 200 lines).
pub(super) const ITEM_SEARCH_PAGES: usize = 50;

/// Posts a card for each open request of the conversation that has none yet: one opened now, one
/// whose earlier post surely never reached Slack, or one still open after a restart (the bridge
/// start scans every conversation). `filed` holds the waiting items the scan read.
pub(crate) fn reconcile_cards(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    conversation: &SlackConversation,
    lease_seq: u64,
    open: &[RequestOpened],
    filed: &HashMap<goat2_contracts::ItemId, TurnItem>,
) {
    rt.agent.lock().carded.retain(|request_id, thread| {
        thread != &conversation.thread_id
            || open.iter().any(|r| r.request_id.as_str() == request_id)
    });
    {
        let mut inner = rt.agent.lock();
        inner.card_attempts.retain(|request_id, (thread, _)| {
            thread != &conversation.thread_id
                || open.iter().any(|r| r.request_id.as_str() == request_id)
        });
    }
    for request in open {
        if matches!(
            request.kind,
            RequestKind::Approval
                | RequestKind::Question
                | RequestKind::Decision
                | RequestKind::Secret
                | RequestKind::Handoff
                | RequestKind::Signin
                | RequestKind::Resend
        ) {
            let item = request
                .item_id
                .as_ref()
                .and_then(|id| filed.get(id))
                .cloned();
            request_opened(host, rt, conversation, lease_seq, request.clone(), item);
        }
    }
}

/// One open request's card goes to the conversation, at most once at a time.
pub(super) fn request_opened(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    conversation: &SlackConversation,
    lease_seq: u64,
    request: RequestOpened,
    filed: Option<TurnItem>,
) {
    let request_id = request.request_id.as_str().to_owned();
    {
        let mut inner = rt.agent.lock();
        if inner.carded.contains_key(&request_id) {
            return;
        }
        inner
            .carded
            .insert(request_id.clone(), conversation.thread_id.clone());
    }
    let (bot_name, target) = {
        let inner = rt.agent.lock();
        let state = inner.threads.get(&conversation.thread_id);
        (
            state.and_then(|s| s.bot_name.clone()),
            state.and_then(|s| s.target.clone()),
        )
    };
    let mut address = conversation.reply_address.clone();
    // In a DM the card goes to the thread the person wrote in (an agent or Assistant thread).
    if let Some(ts) = target
        .as_ref()
        .filter(|t| t.is_dm)
        .and_then(|t| t.inbound_thread_ts.clone())
    {
        address.thread_ts = Some(ts);
    }
    let host = host.clone();
    let owner = rt.clone();
    let connection_id = conversation.connection_id.clone();
    let thread_id = ThreadId::new(conversation.thread_id.clone());
    rt.spawn_owned(async move {
        let posted = post_card(
            &host,
            &owner,
            &connection_id,
            &thread_id,
            lease_seq,
            &request,
            filed,
            &address,
            bot_name,
        )
        .await;
        match posted {
            CardPost::Posted(card) => {
                {
                    let mut inner = owner.agent.lock();
                    inner.cards.insert(request_id.clone(), card.clone());
                    inner.card_attempts.remove(&request_id);
                }
                // Closed while the post was on its way (and no click is resolving it): the card
                // loses its buttons now, since the scan that read the close found no card.
                if !request_open(&host, &owner, &thread_id, &request_id).await {
                    request_resolved(&owner, &connection_id, lease_seq, &request_id);
                }
            }
            // Surely not in Slack: a scan of the conversation posts it again (any card change,
            // or this backoff, as Slack's retry-after asks), while the request is open.
            CardPost::NotSent { retry_after_ms } => {
                let attempt = {
                    let mut inner = owner.agent.lock();
                    inner.carded.remove(&request_id);
                    let entry = inner
                        .card_attempts
                        .entry(request_id.clone())
                        .or_insert_with(|| (thread_id.as_str().to_owned(), 0));
                    entry.1 += 1;
                    entry.1
                };
                let backoff = CARD_RETRY_BASE
                    .saturating_mul(1 << (attempt - 1).min(6))
                    .min(CARD_RETRY_MAX);
                let delay = retry_after_ms
                    .map(Duration::from_millis)
                    .map_or(backoff, |after| after.min(RETRY_AFTER_MAX));
                let rescan_host = host.clone();
                let rescan_rt = owner.clone();
                let id = thread_id.as_str().to_owned();
                owner.spawn_owned(async move {
                    tokio::time::sleep(delay).await;
                    super::flow::scan_thread(&rescan_host, &rescan_rt, &id).await;
                });
            }
            // Slack refused it for good, the outcome is unknown (never posted twice), or the
            // request needs GOAT to answer it.
            CardPost::Settled => {}
        }
    });
}

/// A card that surely never reached Slack is tried again on its own while its request is open
/// (and the bridge runs): 1 s doubling to at most a minute apart, or when Slack's retry-after says.
pub(super) const CARD_RETRY_BASE: Duration = Duration::from_secs(1);
pub(super) const CARD_RETRY_MAX: Duration = Duration::from_secs(60);
/// A safety bound on Slack's retry-after only.
pub(super) const RETRY_AFTER_MAX: Duration = Duration::from_secs(60 * 60);

/// The request is still open in the thread (a fresh read of its fold).
pub(super) async fn request_open(
    host: &Host,
    rt: &SlackRuntime,
    thread_id: &ThreadId,
    request_id: &str,
) -> bool {
    let reading = rt.reading_store(host.inner.store.clone());
    let tid = thread_id.clone();
    tokio::task::spawn_blocking(move || reading.store().fold(&tid))
        .await
        .ok()
        .flatten()
        .is_some_and(|fold| {
            fold.open_requests
                .iter()
                .any(|r| r.request_id.as_str() == request_id)
        })
}

pub(crate) enum CardPost {
    Posted(Card),
    NotSent { retry_after_ms: Option<u64> },
    Settled,
}

#[allow(clippy::too_many_arguments)] // reason: one call's fields, as its callers hold them (moved unchanged)
pub(crate) async fn post_card(
    host: &Host,
    rt: &SlackRuntime,
    connection_id: &str,
    thread_id: &ThreadId,
    lease_seq: u64,
    request: &RequestOpened,
    filed: Option<TurnItem>,
    address: &goat2_contracts::ReplyAddress,
    bot_name: Option<String>,
) -> CardPost {
    let mut filed = filed;
    if filed.is_none()
        && request.item.is_none()
        && (request.kind == RequestKind::Question
            || (request.kind == RequestKind::Approval && request.code_cell_approval.is_none()))
        && let Some(item_id) = request.item_id.clone()
    {
        let reading = rt.reading_store(host.inner.store.clone());
        let tid = thread_id.clone();
        let lookup_id = item_id.clone();
        filed = tokio::task::spawn_blocking(move || stored_item(reading.store(), &tid, &lookup_id))
            .await
            .ok()
            .flatten()
            .or_else(|| {
                host.running_item(thread_id, &item_id)
                    .map(|item| (*item).clone())
            });
    }
    let Some((text, buttons, question)) = card_of(host, thread_id, request, filed.as_ref()) else {
        return CardPost::Settled;
    };
    let blocks = if buttons.is_empty() {
        json!([section(&text)])
    } else {
        json!([
            section(&text),
            { "type": "actions", "block_id": "goat_request", "elements": buttons },
        ])
    };
    let lead = if request.kind == RequestKind::Approval {
        "Approval needed:"
    } else if is_goat_only_fallback_kind(&request.kind)
        || (request.kind == RequestKind::Question && buttons.is_empty())
    {
        "Needs you in GOAT:"
    } else {
        "Question:"
    };
    let fallback = if request.kind == RequestKind::Secret {
        clamp(
            "Needs you in GOAT: Open GOAT to enter the requested secret securely.",
            SECTION_TEXT_LIMIT,
        )
    } else {
        clamp(
            &format!("{lead} {}", request.summary.trim()),
            SECTION_TEXT_LIMIT,
        )
    };
    let params = |text: String, username: Option<&str>| {
        let mut params = json!({
            "connectionId": connection_id,
            "leaseSeq": lease_seq,
            "replyAddress": {
                "channelId": address.channel_id,
                "threadTs": address.thread_ts,
                "teamId": address.team_id,
                "replyBroadcast": false,
            },
            "text": text,
            "blocks": blocks,
        });
        if let Some(name) = username {
            params["username"] = json!(name);
            params["iconUrl"] = json!(GOAT_ICON);
        }
        params
    };
    let customized = bot_name.is_some() && rt.agent.customize_ok(connection_id);
    let mut answer = call(
        rt,
        "slack/post",
        params(fallback.clone(), bot_name.as_deref().filter(|_| customized)),
    )
    .await;
    let refused_scope = |answer: &Result<Value, SlackTransportError>| {
        answer.as_ref().is_ok_and(|a| {
            a.get("outcome").and_then(Value::as_str) == Some("permanent")
                && a.get("code").and_then(Value::as_str) == Some("missing_scope")
        })
    };
    if customized
        && refused_scope(&answer)
        && let Some(name) = &bot_name
    {
        // No chat:write.customize: the name goes before the text (Slack posted nothing).
        rt.agent.mark_no_customize(connection_id);
        answer = call(
            rt,
            "slack/post",
            params(format!("{name}: {fallback}"), None),
        )
        .await;
    }
    match answer {
        Ok(answer) => match answer.get("outcome").and_then(Value::as_str) {
            Some("delivered") => match answer.get("ts").and_then(Value::as_str) {
                Some(ts) => CardPost::Posted(Card {
                    channel_id: address.channel_id.clone(),
                    ts: ts.to_owned(),
                    text,
                    question,
                }),
                None => CardPost::Settled,
            },
            Some("retryable") => CardPost::NotSent {
                retry_after_ms: answer.get("retryAfterMs").and_then(Value::as_u64),
            },
            outcome => {
                tracing::debug!(connection = %connection_id, ?outcome, "Slack request card not posted");
                CardPost::Settled
            }
        },
        Err(
            SlackTransportError::NotSent(_)
            | SlackTransportError::Unavailable(_)
            | SlackTransportError::Refused(_),
        ) => CardPost::NotSent {
            retry_after_ms: None,
        },
        Err(err) => {
            debug_failure("request card", rt, connection_id, &err);
            CardPost::Settled
        }
    }
}

/// A request a card was posted for closed without a click here (answered in GOAT, expired,
/// withdrawn): the card loses its buttons. A request a click is resolving is left to the click,
/// which shows its own outcome.
pub(crate) fn request_resolved(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    lease_seq: u64,
    request_id: &str,
) {
    let card = {
        let mut inner = rt.agent.lock();
        if inner.resolving.contains(request_id) {
            return;
        }
        inner.cards.remove(request_id)
    };
    let Some(card) = card else {
        return;
    };
    let owner = rt.clone();
    let connection_id = connection_id.to_owned();
    rt.spawn_owned(async move {
        settle_card(
            &owner,
            &connection_id,
            lease_seq,
            &card.channel_id,
            &card.ts,
            Some(&card.text),
            "This request was settled in GOAT.",
        )
        .await;
    });
}

pub(super) async fn settle_card(
    rt: &SlackRuntime,
    connection_id: &str,
    lease_seq: u64,
    channel_id: &str,
    ts: &str,
    card_text: Option<&str>,
    outcome: &str,
) {
    let body = match card_text {
        Some(text) => format!("{text}\n\n{outcome}"),
        None => outcome.to_owned(),
    };
    let params = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "channelId": channel_id,
        "ts": ts,
        "text": clamp(outcome, SECTION_TEXT_LIMIT),
        "blocks": [section(&body)],
    });
    if let Err(err) = call(rt, "slack/update_message", params).await {
        debug_failure("card update", rt, connection_id, &err);
    }
}

/// A Block Kit button was clicked on a request card. The click acts only when the person may act
/// in that conversation (auth guard and `linked` policy; approving needs a linked account), the
/// card's channel and thread are the conversation that owns the request, the request is still
/// open, and the conversation runs with no more access than the person's ceiling. It resolves the
/// request once, and the card then shows the outcome instead of its buttons.
pub(crate) async fn interaction(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    event: &Value,
) {
    let Some(lease_seq) = current_lease(rt, connection_id, event) else {
        return;
    };
    let (Some(team), Some(channel), Some(user), Some(message_ts), Some(action_id), Some(raw)) = (
        text_of(event, "teamId"),
        text_of(event, "channelId"),
        text_of(event, "userId"),
        text_of(event, "messageTs"),
        text_of(event, "actionId"),
        text_of(event, "value"),
    ) else {
        return;
    };
    if action_id != ACTION_APPROVE
        && action_id != ACTION_APPROVE_SESSION
        && action_id != ACTION_DENY
        && !is_option_action(action_id)
    {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(request_id) = value.get("r").and_then(Value::as_str).map(str::to_owned) else {
        return;
    };
    let Some(key) = event_conversation_key(team, channel, text_of(event, "threadTs")) else {
        return;
    };
    let Some(conversation) = conversation_by_key(rt, connection_id, key).await else {
        return;
    };
    let Some(actor) = authorize(rt, connection_id, team, channel, user).await else {
        return;
    };
    if !rt.agent.lock().resolving.insert(request_id.clone()) {
        return;
    }
    let click = Click {
        request_id: &request_id,
        action_id,
        value: &value,
        user,
    };
    let outcome = resolve_click(host, rt, &conversation, &actor, &click).await;
    let refused = matches!(outcome, Clicked::Refused);
    let (card, text) = {
        let mut inner = rt.agent.lock();
        inner.resolving.remove(&request_id);
        match outcome {
            Clicked::Resolved(text) => (inner.cards.remove(&request_id), text),
            // Settled elsewhere while a card of this host still showed buttons: the card says so.
            // A card this host already settled keeps its outcome.
            Clicked::Stale if inner.cards.contains_key(&request_id) => (
                inner.cards.remove(&request_id),
                "This request is no longer open.".to_owned(),
            ),
            Clicked::Stale | Clicked::Refused => (None, String::new()),
        }
    };
    if text.is_empty() {
        // A scan that read the request closed while this click was resolving left the card to
        // the click; a refused click hands it back.
        let thread_id = ThreadId::new(conversation.thread_id.clone());
        if refused && !request_open(host, rt, &thread_id, &request_id).await {
            request_resolved(rt, connection_id, lease_seq, &request_id);
        }
        return;
    }
    settle_card(
        rt,
        connection_id,
        lease_seq,
        channel,
        message_ts,
        card.as_ref().map(|c| c.text.as_str()),
        &text,
    )
    .await;
}

pub(super) struct Click<'a> {
    request_id: &'a str,
    action_id: &'a str,
    value: &'a Value,
    user: &'a str,
}

pub(super) enum Clicked {
    Resolved(String),
    Stale,
    Refused,
}

pub(super) async fn resolve_click(
    host: &Host,
    rt: &SlackRuntime,
    conversation: &SlackConversation,
    actor: &Actor,
    click: &Click<'_>,
) -> Clicked {
    let thread_id = ThreadId::new(conversation.thread_id.clone());
    let reading = rt.reading_store(host.inner.store.clone());
    let tid = thread_id.clone();
    let read = tokio::task::spawn_blocking(move || {
        let store = reading.store();
        (store.card(&tid), store.fold(&tid))
    })
    .await;
    let Ok((Some(card), Some(fold))) = read else {
        return Clicked::Refused;
    };
    // The same rule as a message: no answer into a conversation that runs with more access than
    // this person's ceiling.
    let mode = card.engine.runtime_mode.clone();
    if cap_runtime_mode(&mode, &actor.ceiling) != mode {
        tracing::debug!(thread = %thread_id, "Slack click refused: the conversation runs above the person's ceiling");
        return Clicked::Refused;
    }
    let Some(request) = fold
        .open_requests
        .iter()
        .find(|r| r.request_id.as_str() == click.request_id)
    else {
        return Clicked::Stale;
    };
    if matches!(click.action_id, ACTION_APPROVE | ACTION_APPROVE_SESSION) && !actor.linked {
        tracing::debug!(thread = %thread_id, "Slack approve refused: only a linked account approves");
        return Clicked::Refused;
    }
    if click.action_id == ACTION_APPROVE_SESSION {
        if request.kind != RequestKind::Approval || request.code_cell_approval.is_some() {
            tracing::debug!(
                thread = %thread_id,
                "Slack session approve refused: request does not allow AcceptForSession"
            );
            return Clicked::Refused;
        }
        let filed = if request.item.is_none() {
            if let Some(item_id) = request.item_id.clone() {
                let reading = rt.reading_store(host.inner.store.clone());
                let tid = thread_id.clone();
                let lookup_id = item_id.clone();
                tokio::task::spawn_blocking(move || stored_item(reading.store(), &tid, &lookup_id))
                    .await
                    .ok()
                    .flatten()
                    .or_else(|| {
                        host.running_item(&thread_id, &item_id)
                            .map(|item| (*item).clone())
                    })
            } else {
                None
            }
        } else {
            None
        };
        if !approval_allows_session(request, filed.as_ref()) {
            tracing::debug!(
                thread = %thread_id,
                "Slack session approve refused: request options omit AcceptForSession"
            );
            return Clicked::Refused;
        }
    }
    let question = if request.kind == RequestKind::Question {
        question_for_click(host, rt, &thread_id, request, click.request_id).await
    } else {
        None
    };
    let Some((resolution, text)) = resolution_of(
        request,
        question.as_ref(),
        click.action_id,
        click.value,
        click.user,
    ) else {
        return Clicked::Refused;
    };
    match ask(host, &thread_id, |tx| {
        Msg::Resolve(host_resolution(resolution), tx)
    })
    .await
    {
        Ok(()) => Clicked::Resolved(text),
        Err(refusal)
            if refusal.code == Reason::RequestNotFound || refusal.code == Reason::NotAllowed =>
        {
            Clicked::Stale
        }
        Err(refusal) => {
            tracing::debug!(thread = %thread_id, message = %refusal.message, "Slack click not resolved");
            Clicked::Refused
        }
    }
}

/// The question a click answers: the one its card was posted with, else (a card from before a
/// restart) the request's own copy or its waiting item in the log.
pub(super) async fn question_for_click(
    host: &Host,
    rt: &SlackRuntime,
    thread_id: &ThreadId,
    request: &RequestOpened,
    request_id: &str,
) -> Option<UserInputQuestion> {
    let posted = rt
        .agent
        .lock()
        .cards
        .get(request_id)
        .and_then(|c| c.question.clone());
    if posted.is_some() {
        return posted;
    }
    if let Some(question) = question_of(host, thread_id, request, None) {
        return Some(question);
    }
    let item_id = request.item_id.clone()?;
    let reading = rt.reading_store(host.inner.store.clone());
    let tid = thread_id.clone();
    let filed = tokio::task::spawn_blocking(move || stored_item(reading.store(), &tid, &item_id))
        .await
        .ok()
        .flatten()?;
    single_choice(questions_in(&filed)?)
}
