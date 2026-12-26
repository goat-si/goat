//! The card of a bot-to-bot exchange: one summary, worked out in one place from the stored requests and the state of the
//! threads they went to, and written to the log of the conversation where the exchange started whenever it changes.

use std::time::Duration;

use goat2_contracts::{
    BOT_EXCHANGE_INPUTS_MAX, BOT_EXCHANGE_PARTICIPANTS_MAX, BOT_EXCHANGE_PREVIEW_MAX_CHARS,
    BOT_EXCHANGE_SUBJECT_MAX_CHARS, BotExchangeAction, BotExchangeChanged, BotExchangeLeg,
    BotExchangeLegState, BotExchangeParty, BotExchangeReason, BotExchangeReasonKnown,
    BotExchangeState, BotExchangeSummary, BotId, BotMessagePurpose, BotMessagePurposeKnown,
    InputId, LogEvent, QuoteAuthorKindKnown, QuotedMessage, RunId, ThreadId,
};

use super::*;

/// Changes that come together are written as one line.
const GATHER: Duration = Duration::from_millis(50);

/// How often the cards are worked out without a change on this machine.
const LOOK_AGAIN: Duration = Duration::from_secs(20);

/// What a message to another bot is about. Secrets are hidden before anything is cut.
pub fn about(text: &str, purpose: Option<BotMessagePurposeKnown>, subject: Option<&str>) -> About {
    let text = one_line(text);
    let given = subject.map(one_line).filter(|s| !s.is_empty());
    let preview = (given.is_some() || text.chars().count() > BOT_EXCHANGE_SUBJECT_MAX_CHARS)
        .then(|| cut(&text, BOT_EXCHANGE_PREVIEW_MAX_CHARS));
    About {
        purpose,
        subject: cut(
            given.as_deref().unwrap_or(&text),
            BOT_EXCHANGE_SUBJECT_MAX_CHARS,
        ),
        preview,
    }
}

/// `text` on one line, without what looks like a secret.
fn one_line(text: &str) -> String {
    let clean = goat2_secret_redaction::redact_text(text);
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(text: &str, max: usize) -> String {
    match text.chars().count() > max {
        true => text.chars().take(max - 1).chain(['…']).collect(),
        false => text.to_owned(),
    }
}

/// The line of the card for an answer.
pub(super) fn result_line(text: &str, message_id: Option<String>) -> Option<QuotedMessage> {
    let excerpt = cut(&one_line(text), BOT_EXCHANGE_PREVIEW_MAX_CHARS);
    (!excerpt.is_empty()).then(|| QuotedMessage {
        excerpt,
        message_id,
        ..Default::default()
    })
}

/// The answer to `hop` with who wrote it and where it is.
fn quote(hop: &Hop, from: &BotExchangeParty, to: &BotExchangeParty) -> Option<QuotedMessage> {
    let result = hop.result.clone()?;
    // One the bot sent back as a message is in the conversation that asked.
    let at = match &result.source_thread_id {
        Some(thread) if thread == &from.thread_id => from,
        _ => to,
    };
    let kind = match to.bot_id {
        Some(_) => QuoteAuthorKindKnown::Bot,
        None => QuoteAuthorKindKnown::Agent,
    };
    Some(QuotedMessage {
        author_label: Some(to.name.clone()).filter(|name| !name.is_empty()),
        author_kind: Some(kind.into()),
        author_bot_id: to.bot_id.as_ref().map(ToString::to_string),
        source_thread_id: Some(at.thread_id.clone()),
        source_machine_id: at.machine.clone(),
        ..result
    })
}

/// The runs that worked on a request and whether anything of it is still going on.
struct Work {
    running: bool,
    asks: bool,
}

fn work_on(host: &Host, flow: &Flow, hop: &Hop) -> Work {
    let runs: Vec<&RunId> = (flow.hops.iter())
        .filter(|h| {
            h.delivery == hop.delivery
                || (h.carried && h.parent.as_deref() == Some(hop.delivery.as_str()))
        })
        .filter_map(|h| h.taken_by.as_ref())
        .collect();
    let fold = host.store().fold(&hop.to_thread);
    let running = (fold.as_ref())
        .and_then(|f| f.active_run_id.as_ref())
        .is_some_and(|run| runs.contains(&run));
    let asks = (fold.iter().flat_map(|f| &f.open_requests))
        .any(|r| r.run_id.as_ref().is_some_and(|run| runs.contains(&run)));
    let limited = !running && fold.as_ref().is_some_and(returns::is_limited);
    Work {
        running,
        asks: asks || limited,
    }
}

fn queued(host: &Host, thread: &ThreadId, input: &InputId) -> bool {
    (host.store().fold(thread))
        .is_some_and(|f| f.queued_inputs.iter().any(|q| &q.input_id == input))
}

fn is_note(hop: &Hop) -> bool {
    hop.about.purpose == Some(BotMessagePurposeKnown::Status)
}

/// A request a person or another bot follows, not the way its result comes back.
fn is_request(hop: &Hop) -> bool {
    !hop.carried && !hop.answers && hop.hop > 0
}

/// Where a request on another machine stands, as far as that machine has said.
fn remote_leg_state(
    flow: &Flow,
    hop: &Hop,
    at: &Remote,
    reachable: bool,
) -> (BotExchangeLegState, Option<BotExchangeReasonKnown>) {
    use BotExchangeReasonKnown::{DeliveryUnknown, MachineOffline, RemoteOutdated};
    if flow.stopped_at_ms.is_some() && (hop.ret == Return::Dropped || at.outdated) {
        return match flow.unconfirmed.contains(&at.node) {
            true if at.outdated => (BotExchangeLegState::Stopping, Some(RemoteOutdated)),
            true => (
                BotExchangeLegState::Stopping,
                (!reachable).then_some(MachineOffline),
            ),
            false => (BotExchangeLegState::Stopped, None),
        };
    }
    match hop.answered {
        Some(true) => return (BotExchangeLegState::Answered, None),
        Some(false) if at.not_started => return (BotExchangeLegState::NotSent, None),
        Some(false) => return (BotExchangeLegState::EndedWithoutAnswer, None),
        None => {}
    }
    if at.unknown {
        return (BotExchangeLegState::DeliveryUnknown, Some(DeliveryUnknown));
    }
    match hop.input {
        None => (BotExchangeLegState::Queued, None),
        Some(_) if at.outdated => (BotExchangeLegState::Sent, Some(RemoteOutdated)),
        Some(_) => (
            BotExchangeLegState::Sent,
            (!reachable && !is_note(hop)).then_some(MachineOffline),
        ),
    }
}

/// Whether the machine that has `thread` can be reached now. One this host has no word of counts as reachable.
fn reachable(host: &Host, at: &Remote, thread: &ThreadId) -> bool {
    let Some(hub) = crate::api::WsHost::remote_cards(host) else {
        return true;
    };
    (hub.thread_machines(thread).iter())
        .find(|(machine, _)| machine.node_id == at.node)
        .is_none_or(|(_, reachable)| *reachable)
}

/// Whether anything on this machine still works for a request of the stopped exchange `flow`.
pub(super) fn still_works(host: &Host, flow: &Flow) -> bool {
    let hops = (flow.hops.iter().filter(|h| h.machine.is_none()))
        .any(|h| leg_state(host, flow, h) == BotExchangeLegState::Stopping);
    hops || {
        let threads = with_flows(host, |f| (false, f.ledger.threads_of(&flow.id))).0;
        threads.iter().any(|thread| {
            let queued = host.store().fold(thread).map(|f| f.queued_inputs.clone());
            queued.is_some_and(|queued| {
                with_flows(host, |f| {
                    (
                        false,
                        queued.iter().any(|q| f.ledger.withdrawn(&q.input_id)),
                    )
                })
                .0
            })
        })
    }
}

fn goes_on_for_others(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    origin::has_persons_message(host, thread, run) || {
        let inputs = origin::inputs_of(host, thread, run);
        with_flows(host, |f| {
            (false, f.ledger.left_after_stop(&inputs).is_some())
        })
        .0
    }
}

fn leg_state(host: &Host, flow: &Flow, hop: &Hop) -> BotExchangeLegState {
    let Some(input) = &hop.input else {
        return BotExchangeLegState::Queued;
    };
    if hop.ret == Return::Dropped {
        // A run that also works for a person or for another exchange goes on as theirs.
        let theirs = (hop.taken_by.as_ref())
            .is_some_and(|run| goes_on_for_others(host, &hop.to_thread, run));
        let going = queued(host, &hop.to_thread, input) || work_on(host, flow, hop).running;
        return match going && !theirs {
            true => BotExchangeLegState::Stopping,
            false => BotExchangeLegState::Stopped,
        };
    }
    match hop.answered {
        Some(true) => return BotExchangeLegState::Answered,
        Some(false) if hop.taken_by.is_none() => return BotExchangeLegState::NotSent,
        Some(false) => return BotExchangeLegState::EndedWithoutAnswer,
        None => {}
    }
    if hop.taken_by.is_none() || is_note(hop) {
        return BotExchangeLegState::Sent;
    }
    match work_on(host, flow, hop).asks {
        true => BotExchangeLegState::WaitingPerson,
        false => BotExchangeLegState::Working,
    }
}

/// A side of a request on another machine.
fn remote_party(at: &Remote, thread: &ThreadId) -> BotExchangeParty {
    BotExchangeParty {
        bot_id: at.bot.clone(),
        name: at.name.clone().unwrap_or_else(|| at.node.clone()),
        thread_id: thread.clone(),
        machine: Some(at.node.clone()),
    }
}

fn target(host: &Host, id: &BotId, thread: &ThreadId, at: Option<&Remote>) -> BotExchangeParty {
    match at {
        Some(at) => remote_party(at, thread),
        None => party(host, id, thread),
    }
}

/// Who asked. A message that came from another machine names itself.
fn asked_by(host: &Host, hop: &Hop) -> BotExchangeParty {
    match &hop.asker {
        Some(peer) => BotExchangeParty {
            bot_id: None,
            name: peer.name.clone(),
            thread_id: peer.thread.clone(),
            machine: Some(peer.node.clone()),
        },
        None => party(
            host,
            &hop.from,
            hop.from_thread.as_ref().unwrap_or(&hop.to_thread),
        ),
    }
}

fn party(host: &Host, id: &BotId, thread: &ThreadId) -> BotExchangeParty {
    let bot = host.bots_snapshot().into_iter().find(|b| &b.bot_id == id);
    let ordinary = id.as_str().starts_with(ORDINARY);
    let name = match bot {
        Some(bot) => bot.name,
        None => (host.store().card(thread)).map_or_else(|| id.to_string(), |card| card.title),
    };
    BotExchangeParty {
        bot_id: (!ordinary).then(|| id.clone()),
        name: goat2_secret_redaction::redact_text(&name),
        thread_id: thread.clone(),
        machine: None,
    }
}

pub(super) fn leg_id(delivery: &str) -> String {
    crate::util::stable_id(&["bot-exchange-leg", delivery])
}

fn purpose(about: &About) -> BotMessagePurpose {
    (about.purpose.unwrap_or(BotMessagePurposeKnown::Handoff)).into()
}

fn ms(at: i64) -> u64 {
    at.max(0).unsigned_abs()
}

/// Every request of `flow`, the oldest first, refused ones included.
pub(super) fn legs(host: &Host, flow: &Flow) -> Vec<BotExchangeLeg> {
    let open = flow.stopped_at_ms.is_none() && flow.over_at_ms.is_none();
    let sent = flow.hops.iter().filter(|h| is_request(h)).map(|h| {
        let parent = (h.parent.as_ref()).filter(|p| flow.hops.iter().any(|h| &&h.delivery == p));
        let (state, reason) = match &h.machine {
            Some(at) => remote_leg_state(flow, h, at, reachable(host, at, &h.to_thread)),
            None => (leg_state(host, flow, h), None),
        };
        let from = asked_by(host, h);
        let to = target(host, &h.to, &h.to_thread, h.machine.as_ref());
        BotExchangeLeg {
            leg_id: leg_id(&h.delivery),
            parent_leg_id: parent.map(|p| leg_id(p)),
            hop: h.hop,
            purpose: purpose(&h.about),
            subject: h.about.subject.clone(),
            preview: h.about.preview.clone(),
            state,
            reason: reason.map(Into::into),
            result: quote(h, &from, &to),
            from,
            to,
            target_input_id: h.input.clone(),
            can_resend: open
                && h.input.is_none()
                && reason.is_some_and(|why| resend::can_resend(host, &h.delivery, why)),
            created_at_ms: ms(h.sent_at_ms),
            updated_at_ms: ms(h.settled_at_ms.unwrap_or(h.sent_at_ms)),
        }
    });
    let refused = flow.refused.iter().map(|r| BotExchangeLeg {
        leg_id: leg_id(&r.delivery),
        parent_leg_id: r.at.parent.as_deref().map(leg_id),
        hop: r.at.hop + 1,
        from: party(host, &r.from, &r.from_thread),
        to: target(host, &r.to, &r.to_thread, r.machine.as_ref()),
        purpose: purpose(&r.about),
        subject: r.about.subject.clone(),
        preview: r.about.preview.clone(),
        state: BotExchangeLegState::NotSent,
        reason: Some(r.reason.into()),
        result: None,
        target_input_id: None,
        can_resend: open && r.machine.is_some() && resend::can_resend(host, &r.delivery, r.reason),
        created_at_ms: ms(r.at_ms),
        updated_at_ms: ms(r.at_ms),
    });
    let mut legs: Vec<_> = sent.chain(refused).collect();
    legs.sort_by_key(|leg| leg.created_at_ms);
    legs
}

fn is_open(leg: &BotExchangeLeg) -> bool {
    match leg.state {
        BotExchangeLegState::Queued | BotExchangeLegState::Working => true,
        BotExchangeLegState::WaitingPerson => true,
        BotExchangeLegState::Sent => {
            leg.purpose != BotMessagePurpose::Status && leg.reason.is_none()
        }
        _ => false,
    }
}

/// Where the exchange stands. The first rule that fits holds.
fn state(flow: &Flow, legs: &[BotExchangeLeg]) -> (BotExchangeState, Option<BotExchangeReason>) {
    let any = |state: BotExchangeLegState| legs.iter().any(|leg| leg.state == state);
    if flow.stopped_at_ms.is_some() {
        let waits_for = (legs.iter())
            .filter(|leg| leg.state == BotExchangeLegState::Stopping)
            .find_map(|leg| leg.reason.clone());
        return match any(BotExchangeLegState::Stopping) || !flow.unconfirmed.is_empty() {
            true => (BotExchangeState::Stopping, waits_for),
            false => (BotExchangeState::Stopped, None),
        };
    }
    if any(BotExchangeLegState::WaitingPerson) {
        return (BotExchangeState::WaitingPerson, None);
    }
    let owed = flow.hops.iter().any(|h| h.ret == Return::Owed);
    if owed || legs.iter().any(is_open) {
        return (BotExchangeState::Active, None);
    }
    if flow.halted {
        let reason = match flow.is_spent() {
            true => BotExchangeReason::RequestLimit,
            false => BotExchangeReason::HopLimit,
        };
        return (BotExchangeState::LimitReached, Some(reason));
    }
    // The newest request to some bot surely did not reach it, for a reason a person can do something about.
    let lost = legs.iter().enumerate().rev().find(|(at, leg)| {
        let newest = !legs[at + 1..].iter().any(|later| later.to == leg.to);
        let lost = match leg.state {
            BotExchangeLegState::NotSent | BotExchangeLegState::DeliveryUnknown => true,
            BotExchangeLegState::Sent => leg.reason.is_some(),
            _ => false,
        };
        newest
            && lost
            && !matches!(
                leg.reason,
                Some(BotExchangeReason::Ring | BotExchangeReason::Crossed)
            )
    });
    match lost {
        Some((_, leg)) => (BotExchangeState::Attention, leg.reason.clone()),
        None => (BotExchangeState::Completed, None),
    }
}

/// The summary of `flow`, None when it has no card.
pub(super) fn summary(host: &Host, flow: &Flow) -> Option<BotExchangeSummary> {
    let thread = flow.shown_in.as_ref()?;
    let legs = legs(host, flow);
    let latest = legs.last()?.clone();
    let origin = party(host, &flow.origin, thread);
    let mut participants = vec![origin.clone()];
    for side in legs.iter().flat_map(|leg| [&leg.from, &leg.to]) {
        // A bot that works in several conversations is one participant.
        let known = participants
            .iter()
            .any(|p| match (&p.bot_id, &side.bot_id) {
                (Some(a), Some(b)) => a == b && p.machine == side.machine,
                _ => p.thread_id == side.thread_id,
            });
        if !known {
            participants.push(side.clone());
        }
    }
    let count = participants.len();
    participants.truncate(BOT_EXCHANGE_PARTICIPANTS_MAX);
    let (state, reason) = state(flow, &legs);
    let mut actions = match (&state, &reason) {
        (BotExchangeState::Active | BotExchangeState::WaitingPerson, _) => {
            vec![BotExchangeAction::Stop]
        }
        (BotExchangeState::LimitReached, Some(BotExchangeReason::HopLimit)) => {
            vec![BotExchangeAction::Continue]
        }
        _ => Vec::new(),
    };
    if flow.over_at_ms.is_some() {
        actions.clear();
    } else if legs.iter().any(|leg| leg.can_resend) {
        actions.push(BotExchangeAction::Resend);
    }
    Some(BotExchangeSummary {
        exchange_id: flow.id.clone(),
        revision: flow.shown.revision,
        origin,
        origin_input_id: Cursor::root_input(&flow.id),
        participants,
        participant_count: u32::try_from(count).unwrap_or(u32::MAX),
        state,
        reason,
        hop: (flow.hops.iter().map(|h| h.hop).max()).unwrap_or(0),
        max_hops: flow.max_hops(),
        leg_count: u32::try_from(legs.len()).unwrap_or(u32::MAX),
        latest_leg: Some(latest),
        actions,
        updated_at_ms: ms(flow.updated_at_ms),
    })
}

/// Host start: writes the cards that changed, now and whenever something of an exchange changes.
pub(super) fn start(host: &Host) {
    let changed = host.bot_services().exchanges_changed.clone();
    let on = host.clone();
    let task = tokio::spawn(async move {
        let mut look = true;
        loop {
            if look {
                // A stop that a restart or a busy thread cut short is finished.
                actions::finish_stops(&on).await;
                returns::gone(&on);
            }
            let now_ms = chrono::Utc::now().timestamp_millis();
            with_flows(&on, |f| {
                let sizes = |f: &Flows| {
                    let over = f.ledger.flows.iter().filter(|f| f.over_at_ms.is_some());
                    (f.ledger.flows.len(), over.count())
                };
                let before = sizes(f);
                f.ledger.prune(now_ms);
                (sizes(f) != before, ())
            });
            publish(&on);
            resend::sweep(&on);
            // Another machine that goes away or comes back changes nothing here, so cards that wait for one are looked
            // at now and then.
            look = (tokio::time::timeout(LOOK_AGAIN, changed.notified()).await).is_err();
            tokio::time::sleep(GATHER).await;
        }
    });
    host.track(&task);
}

/// Something an exchange depends on may have changed.
pub(super) fn changed(host: &Host) {
    host.bot_services().exchanges_changed.notify_one();
}

/// The messages of the card's own conversation that belong to it.
fn inputs_here(flow: &Flow, thread: &ThreadId) -> Vec<InputId> {
    let here = flow
        .hops
        .iter()
        .filter(|h| &h.to_thread == thread && h.machine.is_none());
    let mut inputs: Vec<InputId> = here.filter_map(|h| h.input.clone()).collect();
    let over = inputs.len().saturating_sub(BOT_EXCHANGE_INPUTS_MAX);
    inputs.drain(..over);
    inputs
}

fn digest(summary: &BotExchangeSummary, inputs: &[InputId]) -> Option<String> {
    let plain = BotExchangeSummary {
        revision: 0,
        updated_at_ms: 0,
        ..summary.clone()
    };
    Some(crate::util::stable_id(&[&serde_json::to_string(&(
        plain, inputs,
    ))
    .ok()?]))
}

fn publish(host: &Host) {
    let shown = |f: &Flows| -> Vec<Flow> {
        (f.ledger.flows.iter())
            .filter(|f| f.shown_in.is_some())
            .cloned()
            .collect()
    };
    for flow in with_flows(host, |f| (false, shown(f))).0 {
        let (Some(mut summary), Some(thread)) = (summary(host, &flow), &flow.shown_in) else {
            continue;
        };
        let input_ids = inputs_here(&flow, thread);
        let Some(digest) = digest(&summary, &input_ids).filter(|d| *d != flow.shown.digest) else {
            continue;
        };
        if host.store().card(thread).is_none() {
            continue;
        }
        summary.revision = flow.shown.revision + 1;
        // Stored first, so no revision is ever used twice.
        let next = Shown {
            revision: summary.revision,
            first_seq: flow.shown.first_seq,
            digest,
        };
        if !store_shown(host, &flow.id, &next) {
            continue;
        }
        let line = LogEvent::BotExchangeChanged(Box::new(BotExchangeChanged {
            exchange: summary,
            first_seq: flow.shown.first_seq,
            input_ids,
        }));
        match host.append(thread, vec![line]) {
            Ok(done) => {
                let seq = done.lines.last().map(|l| l.seq);
                if flow.shown.first_seq.is_none() && seq.is_some() {
                    let first_seq = seq;
                    store_shown(host, &flow.id, &Shown { first_seq, ..next });
                }
            }
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::board_collab", %thread, %err, "the card of a bot-to-bot exchange was not written; tried again with its next change");
                let digest = String::new();
                store_shown(host, &flow.id, &Shown { digest, ..next });
            }
        }
    }
}

fn store_shown(host: &Host, id: &str, shown: &Shown) -> bool {
    with_flows(host, |f| {
        let Some(flow) = f.ledger.flows.iter_mut().find(|f| f.id == id) else {
            return (false, false);
        };
        flow.shown = shown.clone();
        (true, true)
    })
    .0
}
