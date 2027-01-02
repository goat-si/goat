//! Request cards: posting a card for each open request, settling it, and resolving a click (the
//! card text and buttons come from [cards]).

// discipline-allow: suppression-reason split out of agent.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;
use crate::core::actor::Resolution;
use goat2_host_channels::slack_agent::live::{ACTION_STOP, SlackClick, slack_ts_ms};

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
/// whose earlier post surely never reached Slack; one still open after a restart has its durable
/// record and is not posted again, and one that closed while the host was down loses its buttons.
/// `filed` holds the waiting items the scan read.
pub(crate) fn reconcile_cards(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    conversation: &SlackConversation,
    lease_seq: u64,
    open: &[RequestOpened],
    filed: &HashMap<goat2_contracts::ItemId, TurnItem>,
) {
    let ids: Vec<String> = open.iter().map(|r| r.request_id.to_string()).collect();
    let thread = &conversation.thread_id;
    for id in rt.agent.retain_open_cards(&rt.conversations, thread, &ids) {
        request_resolved(rt, &conversation.connection_id, lease_seq, &id);
    }
    for request in open {
        // Outbound egress secret holds (`ehld_*`) are confirmed strictly in GOAT, never routed back
        // out to Slack.
        if request
            .request_id
            .as_str()
            .starts_with(crate::slack_runtime::egress_review::EGRESS_HOLD_REQUEST_PREFIX)
        {
            continue;
        }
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
    if !rt.agent.claim_card(&request_id, &conversation.thread_id) {
        return;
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
        let (agent, store, tid) = (
            owner.agent.clone(),
            owner.conversations.clone(),
            thread_id.to_string(),
        );
        if !agent
            .clone()
            .claim_card_durably(store.clone(), tid.clone(), request_id.clone(), now_ms())
            .await
        {
            return;
        }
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
                agent
                    .card_posted(store, tid, request_id.clone(), *card)
                    .await;
                // Closed while the post was on its way (and no click is resolving it): the card
                // loses its buttons now, since the scan that read the close found no card.
                if !request_open(&host, &owner, &thread_id, &request_id).await {
                    request_resolved(&owner, &connection_id, lease_seq, &request_id);
                }
            }
            // Surely not in Slack: a scan of the conversation posts it again (any card change,
            // or this backoff, as Slack's retry-after asks), while the request is open.
            CardPost::NotSent { retry_after_ms } => {
                let attempt = agent.card_not_sent(store, tid, request_id.clone()).await;
                let delay = card_retry_delay(attempt, retry_after_ms);
                let rescan_host = host.clone();
                let rescan_rt = owner.clone();
                let id = thread_id.as_str().to_owned();
                owner.spawn_owned(async move {
                    tokio::time::sleep(delay).await;
                    super::flow::scan_thread(&rescan_host, &rescan_rt, &id).await;
                });
            }
            // Nothing reached Slack and nothing is retried now: a restart may try again.
            CardPost::Refused => agent.card_refused(store, tid, request_id).await,
            // The outcome is unknown: never posted twice, after a restart either.
            CardPost::Settled => {}
        }
    });
}

/// The request is still open in the thread (a fresh read of its fold).
pub(super) async fn request_open(
    host: &Host,
    rt: &SlackRuntime,
    thread_id: &ThreadId,
    request_id: &str,
) -> bool {
    let reading = rt.reading_store(host.store().clone());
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

pub(crate) use slack_ops::CardPost;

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
        let reading = rt.reading_store(host.store().clone());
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
        return CardPost::Refused;
    };
    // The settled card shows this text again.
    let text = card_text(request, &text);
    if cards::requires_approver_dm(request, &address.channel_id) {
        return post_shared_channel_approval_to_dm(
            host,
            rt,
            connection_id,
            thread_id,
            lease_seq,
            request,
            address,
            bot_name.as_deref(),
            text,
            buttons,
        )
        .await;
    }
    let (blocks, fallback) = card_message(request, &text, &buttons);
    slack_ops::post_request_card(
        &rt.slot,
        &rt.manager,
        &rt.agent,
        connection_id,
        lease_seq,
        address,
        bot_name.as_deref(),
        blocks,
        fallback,
        text,
        question,
        REQUEST_TIMEOUT,
    )
    .await
}

/// Routes a shared-channel execution/tool approval strictly to the authorized approver's DM
/// (`conversations.open`) and posts only a minimal non-sensitive status notice in the originating
/// shared channel with zero raw command arguments, paths, or secrets.
#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason mirrors post_card fields for DM approval routing
async fn post_shared_channel_approval_to_dm(
    host: &Host,
    rt: &SlackRuntime,
    connection_id: &str,
    thread_id: &ThreadId,
    lease_seq: u64,
    request: &RequestOpened,
    origin_address: &goat2_contracts::ReplyAddress,
    bot_name: Option<&str>,
    text: String,
    buttons: Vec<Value>,
) -> CardPost {
    let thread_mode = {
        let reading = rt.reading_store(host.store().clone());
        let tid = thread_id.clone();
        tokio::task::spawn_blocking(move || reading.store().card(&tid))
            .await
            .ok()
            .flatten()
            .map(|c| c.engine.runtime_mode)
            .unwrap_or(goat2_contracts::RuntimeMode::FullAccess)
    };
    let triggering_user = rt
        .agent
        .target(thread_id.as_str())
        .map(|t| t.user_id)
        .filter(|u| !u.trim().is_empty());
    let Some(approver_user_id) = slack_ops::resolve_approver_user_id(
        &rt.manager,
        connection_id,
        origin_address.team_id.as_deref(),
        &origin_address.channel_id,
        triggering_user.as_deref(),
        thread_mode,
        now_ms(),
    )
    .await
    else {
        // Fail closed: never post command details or approval buttons to the shared channel.
        let (notice_blocks, notice_text) = cards::shared_channel_approval_goat_notice();
        let _ = slack_ops::post_shared_channel_notice(
            &rt.slot,
            &rt.manager,
            &rt.agent,
            connection_id,
            lease_seq,
            origin_address,
            bot_name,
            notice_blocks,
            notice_text,
            REQUEST_TIMEOUT,
        )
        .await;
        return CardPost::Refused;
    };
    let dm_channel_id = match slack_ops::open_approver_dm(
        &rt.slot,
        &rt.manager,
        connection_id,
        lease_seq,
        &approver_user_id,
        REQUEST_TIMEOUT,
    )
    .await
    {
        Ok(channel_id) => channel_id,
        Err(SlackTransportError::RateLimited { retry_after_ms, .. }) => {
            return CardPost::NotSent { retry_after_ms };
        }
        Err(
            SlackTransportError::NotSent(_)
            | SlackTransportError::Unavailable(_)
            | SlackTransportError::Refused(_)
            | SlackTransportError::Timeout(_),
        ) => {
            return CardPost::NotSent {
                retry_after_ms: None,
            };
        }
        Err(SlackTransportError::Slack { slack_error, .. })
            if matches!(
                slack_error.as_str(),
                "ratelimited"
                    | "internal_error"
                    | "service_unavailable"
                    | "request_timeout"
                    | "fatal_error"
            ) =>
        {
            return CardPost::NotSent {
                retry_after_ms: None,
            };
        }
        Err(_) => {
            let (notice_blocks, notice_text) = cards::shared_channel_approval_goat_notice();
            let _ = slack_ops::post_shared_channel_notice(
                &rt.slot,
                &rt.manager,
                &rt.agent,
                connection_id,
                lease_seq,
                origin_address,
                bot_name,
                notice_blocks,
                notice_text,
                REQUEST_TIMEOUT,
            )
            .await;
            return CardPost::Refused;
        }
    };
    let dm_address = goat2_contracts::ReplyAddress {
        channel_id: dm_channel_id,
        thread_ts: None,
        team_id: origin_address.team_id.clone(),
        reply_broadcast: false,
    };
    let dm_text = cards::with_origin_channel_header(&text, &origin_address.channel_id);
    let (dm_blocks, dm_fallback) = card_message(request, &dm_text, &buttons);
    let posted = slack_ops::post_request_card(
        &rt.slot,
        &rt.manager,
        &rt.agent,
        connection_id,
        lease_seq,
        &dm_address,
        bot_name,
        dm_blocks,
        dm_fallback,
        dm_text,
        None,
        REQUEST_TIMEOUT,
    )
    .await;
    match posted {
        CardPost::Posted(mut card) => {
            card.approver_user_id = Some(approver_user_id);
            // Persist the DM card BEFORE posting the shared-channel notice so early clicks in the
            // DM are never lost and a crash in this window never leaves dead buttons.
            rt.agent
                .clone()
                .card_posted(
                    rt.conversations.clone(),
                    thread_id.to_string(),
                    request.request_id.as_str().to_owned(),
                    (*card).clone(),
                )
                .await;
            let (notice_blocks, notice_text) = cards::shared_channel_approval_notice();
            if let Some((notice_channel_id, notice_ts)) = slack_ops::post_shared_channel_notice(
                &rt.slot,
                &rt.manager,
                &rt.agent,
                connection_id,
                lease_seq,
                origin_address,
                bot_name,
                notice_blocks,
                notice_text,
                REQUEST_TIMEOUT,
            )
            .await
            {
                card.notice_channel_id = Some(notice_channel_id);
                card.notice_ts = Some(notice_ts);
            }
            CardPost::Posted(card)
        }
        CardPost::Refused => {
            let (notice_blocks, notice_text) = cards::shared_channel_approval_goat_notice();
            let _ = slack_ops::post_shared_channel_notice(
                &rt.slot,
                &rt.manager,
                &rt.agent,
                connection_id,
                lease_seq,
                origin_address,
                bot_name,
                notice_blocks,
                notice_text,
                REQUEST_TIMEOUT,
            )
            .await;
            CardPost::Refused
        }
        other => other,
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
        if let (Some(notice_channel), Some(notice_ts)) =
            (card.notice_channel_id.as_deref(), card.notice_ts.as_deref())
        {
            settle_card(
                &owner,
                &connection_id,
                lease_seq,
                notice_channel,
                notice_ts,
                None,
                "This request was settled in GOAT.",
            )
            .await;
        }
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
    slack_ops::settle_request_card(
        &rt.slot,
        &rt.manager,
        connection_id,
        lease_seq,
        channel_id,
        ts,
        card_text,
        outcome,
        REQUEST_TIMEOUT,
    )
    .await;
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
    if action_id == ACTION_STOP {
        // A button that names no turn of this process stops nothing.
        let click = SlackClick {
            connection_id: connection_id.to_owned(),
            team_id: team.to_owned(),
            channel_id: channel.to_owned(),
            user_id: user.to_owned(),
            message_ts: Some(message_ts.to_owned()),
            value: Some(raw.to_owned()),
            at_ms: text_of(event, "actionTs")
                .and_then(slack_ts_ms)
                .unwrap_or_else(now_ms),
        };
        live(host, rt).clicked(click).await;
        return;
    }
    let is_approval_action = matches!(
        action_id,
        ACTION_APPROVE | ACTION_APPROVE_SESSION | ACTION_DENY
    );
    if !is_approval_action && !is_option_action(action_id) {
        return;
    }
    if is_approval_action && cards::is_shared_channel(channel) {
        // Fail closed: execution/tool approval clicks are never accepted from shared channels.
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(request_id) = value.get("r").and_then(Value::as_str).map(str::to_owned) else {
        return;
    };
    // Shared-channel approvals are delivered strictly to the authorized approver's DM (`D...`).
    // Verify DM-routed cards only accept clicks from their exact DM channel, message ts, and
    // authorized approver (blocking spoofed clicks from other channels, threads, or users).
    let recorded_card = {
        let store = rt.conversations.clone();
        let req_id = request_id.clone();
        tokio::task::spawn_blocking(move || store.card_by_request_id(&req_id))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
    };
    let conversation = if let Some((thread_id, posted_card)) = recorded_card
        && posted_card.approver_user_id.is_some()
    {
        if !channel.starts_with('D')
            || posted_card.channel_id != channel
            || posted_card.ts != message_ts
            || posted_card.approver_user_id.as_deref() != Some(user)
        {
            return;
        }
        let store = rt.conversations.clone();
        let Some(conv) = tokio::task::spawn_blocking(move || store.by_thread(&thread_id))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .filter(|conv| {
                conv.connection_id == connection_id
                    && conv
                        .reply_address
                        .team_id
                        .as_deref()
                        .is_none_or(|t| t == team)
            })
        else {
            return;
        };
        conv
    } else {
        let Some(key) = event_conversation_key(team, channel, text_of(event, "threadTs")) else {
            return;
        };
        let Some(conv) = conversation_by_key(rt, connection_id, key).await else {
            return;
        };
        conv
    };
    let auth_channel = conversation.reply_address.channel_id.as_str();
    let Some(actor) = authorize(rt, connection_id, team, auth_channel, user).await else {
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
    if let Some(card) = card.as_ref()
        && let (Some(notice_channel), Some(notice_ts)) =
            (card.notice_channel_id.as_deref(), card.notice_ts.as_deref())
    {
        settle_card(
            rt,
            connection_id,
            lease_seq,
            notice_channel,
            notice_ts,
            None,
            &text,
        )
        .await;
    }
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
    let reading = rt.reading_store(host.store().clone());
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
                let reading = rt.reading_store(host.store().clone());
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
    let reading = rt.reading_store(host.store().clone());
    let tid = thread_id.clone();
    let filed = tokio::task::spawn_blocking(move || stored_item(reading.store(), &tid, &item_id))
        .await
        .ok()
        .flatten()?;
    single_choice(questions_in(&filed)?)
}
