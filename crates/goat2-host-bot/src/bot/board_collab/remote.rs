//! Exchanges across machines. The machine where the person wrote keeps the exchange. Each other machine keeps the part that
//! came to it under its own record, counts on from the hop it was told, and reports the end of each request back. What a
//! peer says is taken only for a request that this machine and that peer have on record together, and it never lowers a
//! count.

use std::time::Duration;

use goat2_contracts::{BotId, InputId, RunId, ThreadId};
use goat2_host_core::bot::runtime::{BoardWakeTicket, PeerMessage};
use goat2_host_core::mcp::remote_dispatch::open_and_handshake_peer_rpc;
use goat2_host_peer::client::send_peer_rpc;
use goat2_host_peer::peer::MESH_CAP_BOT_EXCHANGE;
use goat2_host_peer::rpc::{
    PeerExchange, PeerExchangeResult, PeerExchangeResultAck, PeerExchangeStopAck, PeerRpcBody,
};

use super::*;
use crate::api::{ErrorCode, SurfaceResult};

/// How long to wait before a machine that did not answer is told again. The last one repeats.
const AGAIN: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(20),
    Duration::from_secs(60),
];

/// Who a thread of another machine is in an exchange. Machines number their bots on their own, so the thread stands for it.
pub(super) fn peer_id(node: &str, thread: &ThreadId) -> BotId {
    BotId::new(format!("peer:{node}:{thread}"))
}

/// A thread on another machine a message is about to go to.
pub struct RemoteTarget<'a> {
    pub node: &'a str,
    pub machine: &'a str,
    pub thread: &'a ThreadId,
    /// It keeps the count and reports results ([MESH_CAP_BOT_EXCHANGE]).
    pub keeps_count: bool,
}

/// [prepare_about] for a thread on another machine. Ok(None): no bot takes part, send as usual. The place travels with the
/// message to a machine that keeps the count.
pub fn prepare_remote(
    host: &Host,
    from_thread: &ThreadId,
    from_run: &RunId,
    to: &RemoteTarget<'_>,
    delivery: &str,
    about: &About,
) -> Result<Option<(Prepared, Option<PeerExchange>)>, Refusal> {
    if !super::super::runtime::installed(host) || launched_there(host, from_thread, to) {
        return Ok(None);
    }
    let Some(from) = participant(host, from_thread) else {
        return Ok(None);
    };
    let card =
        (crate::api::WsHost::remote_cards(host)).and_then(|hub| hub.card(to.node, to.thread));
    let to_bot = card.as_ref().is_some_and(|c| c.bot_id.is_some());
    let (cursor, internal) = run_standing(host, from_thread, from_run);
    let follows = cursor
        .as_ref()
        .is_some_and(|at| !at.is_root() || at.hop > 0);
    if !from.bot && !to_bot && !follows {
        return Ok(None);
    }
    let hidden = internal || cursor.as_ref().is_some_and(|c| flow_is_internal(host, c));
    let refuse = |refusal: Refusal| match hidden {
        true => refusal,
        false => Refusal::InConversation(Box::new(refusal)),
    };
    let Some(cursor) = cursor else {
        return Err(refuse(Refusal::UnknownOrigin));
    };
    let standing = Standing { cursor, hidden };
    admit_there(
        host,
        from_thread,
        Some(from_run),
        &standing,
        to,
        delivery,
        about,
    )
    .map(Some)
}

/// [prepare_remote] for a message a person sends once more from its card.
pub(super) fn prepare_again(
    host: &Host,
    from: (&ThreadId, Option<&RunId>),
    at: &Cursor,
    to: &RemoteTarget<'_>,
    delivery: &str,
    about: &About,
) -> Result<(Prepared, Option<PeerExchange>), Refusal> {
    let standing = Standing {
        cursor: at.clone(),
        hidden: false,
    };
    admit_there(host, from.0, from.1, &standing, to, delivery, about)
}

/// Where the sender stands, and whether its work is hidden from the person.
struct Standing {
    cursor: Cursor,
    hidden: bool,
}

fn admit_there(
    host: &Host,
    from_thread: &ThreadId,
    from_run: Option<&RunId>,
    standing: &Standing,
    to: &RemoteTarget<'_>,
    delivery: &str,
    about: &About,
) -> Result<(Prepared, Option<PeerExchange>), Refusal> {
    let Standing { cursor, hidden } = standing;
    let refuse = |refusal: Refusal| match hidden {
        true => refusal,
        false => Refusal::InConversation(Box::new(refusal)),
    };
    let Some(from) = participant(host, from_thread) else {
        return Err(refuse(Refusal::UnknownOrigin));
    };
    let card =
        (crate::api::WsHost::remote_cards(host)).and_then(|hub| hub.card(to.node, to.thread));
    let id = peer_id(to.node, to.thread);
    let machine = Remote {
        node: to.node.to_owned(),
        bot: card.as_ref().and_then(|c| c.bot_id.clone()),
        name: card.map(|c| goat2_secret_redaction::redact_text(&c.title)),
        outdated: !to.keeps_count,
        unknown: false,
        not_started: false,
        answer_run: None,
    };
    let shown_in = conversation_behind(host, from_thread);
    let external = crate::bot::capabilities::is_external_boundary(host, from_thread);
    let request = HopRequest {
        cursor: Some(cursor),
        from: &from.id,
        to: &id,
        to_thread: to.thread,
        delivery,
        visibility: match hidden {
            true => Visibility::Internal,
            false => Visibility::Conversation,
        },
        from_run,
        from_thread: Some(from_thread),
        from_external: external,
        // The receiving machine knows what its bot may take, and checks the boundary there.
        to_external: external,
        to_ordinary: true,
        shown_in: shown_in.as_ref(),
        about,
        machine: Some(&machine),
        now_ms: chrono::Utc::now().timestamp_millis(),
    };
    let (admitted, stored) = with_flows(host, |f| {
        let before = f.ledger.clone();
        // A machine that cannot tell the next bot how far the exchange has come gets a first message only.
        let known = (f.ledger.flows.iter().find(|f| f.id == cursor.flow)).is_some_and(|flow| {
            let there = |h: &Hop| h.machine.as_ref().is_some_and(|m| m.node == to.node);
            flow.peer.is_some() || (flow.hops.iter()).any(|h| h.delivery != delivery && there(h))
        });
        let admitted = match !to.keeps_count && (known || cursor.hop > 0) {
            true => {
                let refusal = Refusal::RemoteOutdated {
                    name: to.machine.to_owned(),
                };
                f.ledger.note_refused(&request, &refusal);
                Err(refusal)
            }
            false => f.ledger.admit(&request),
        };
        (f.ledger != before, admitted)
    });
    let admitted = admitted.map_err(refuse)?;
    let prepared = Prepared {
        host: host.clone(),
        flow: admitted.flow.clone(),
        delivery: delivery.to_owned(),
        to_thread: to.thread.clone(),
        hop: admitted.hop,
        sent: false,
        left: false,
    };
    if !stored {
        drop(prepared);
        return Err(refuse(Refusal::Unavailable(
            "the bot-to-bot exchange could not be stored".to_owned(),
        )));
    }
    let place = to
        .keeps_count
        .then(|| place_for(host, &admitted, &from, from_thread, delivery, about));
    Ok((prepared, place))
}

/// Whether `from` launched the thread there: a bot and the threads it started are one, on any machine.
fn launched_there(host: &Host, from: &ThreadId, to: &RemoteTarget<'_>) -> bool {
    (host.remote_dispatch()).launched_thread_on(to.node, to.thread).is_some_and(|origin| {
        &origin == from
            || matches!((owning_bot(host, &origin), owning_bot(host, from)), (Some(a), Some(b)) if a.bot_id == b.bot_id)
    })
}

/// The place that travels with a thread `run` of `from_thread` is about to launch on the machine `node`. None: no bot and no
/// exchange is behind it.
pub fn launch_place(
    host: &Host,
    from_thread: &ThreadId,
    run: &RunId,
    node: &str,
    correlation: &str,
) -> Option<PeerExchange> {
    if !super::super::runtime::installed(host) {
        return None;
    }
    let from = participant(host, from_thread)?;
    let at = origin::of_run(host, from_thread, run);
    if !from.bot && at.as_ref().is_none_or(|at| at.is_root() && at.hop == 0) {
        return None;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let private = host.holds_private_output(from_thread);
    let external = crate::bot::capabilities::is_external_boundary(host, from_thread);
    let asked = origin::is_asked_by_person(host, from_thread, run);
    let place = with_flows(host, |f| {
        let changed =
            (at.as_ref()).is_some_and(|at| f.ledger.launch_on(at, &from.id, node, now_ms));
        let flow = (at.as_ref()).and_then(|at| f.ledger.flows.iter().find(|f| f.id == at.flow));
        let max_hops = flow.map_or(MAX_AUTO_HOPS, Flow::max_hops);
        let place = PeerExchange {
            exchange_id: flow
                .map_or_else(|| format!("launch_{correlation}"), |f| f.name().to_owned()),
            request_id: format!("launch:{correlation}"),
            serves: None,
            // Work whose cause is not known hands nothing on there either.
            hop: match (&at, flow) {
                (Some(at), Some(_)) => at.hop,
                _ => max_hops,
            },
            max_hops,
            purpose: None,
            from_name: String::new(),
            internal: flow.is_some_and(|f| f.visibility.is_internal()),
            external: external || flow.is_some_and(|f| f.external),
            private,
            asked,
        };
        (changed, place)
    });
    Some(place.0)
}

fn place_for(
    host: &Host,
    admitted: &Admitted,
    from: &Participant,
    from_thread: &ThreadId,
    delivery: &str,
    about: &About,
) -> PeerExchange {
    let name = match host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.bot_id == from.id)
    {
        Some(bot) => bot.name,
        None => (host.store().card(from_thread)).map_or_else(String::new, |c| c.title),
    };
    with_flows(host, |f| {
        let flow = f.ledger.flows.iter().find(|f| f.id == admitted.flow);
        let hop = flow.and_then(|f| f.hops.iter().find(|h| h.delivery == delivery));
        // The machine it goes to knows the exchange under the id it gave it, when it came from there.
        let back = flow.and_then(|f| f.peer.as_ref());
        let serves = (hop.and_then(|h| h.parent.as_deref()))
            .and_then(|parent| flow?.hops.iter().find(|h| h.delivery == parent))
            .and_then(|parent| parent.asker.as_ref()?.request.clone());
        let place = PeerExchange {
            exchange_id: back.map_or_else(|| admitted.flow.clone(), |p| p.exchange.clone()),
            request_id: delivery.to_owned(),
            serves,
            hop: admitted.hop,
            max_hops: flow.map_or(MAX_AUTO_HOPS, Flow::max_hops),
            purpose: about.purpose,
            from_name: goat2_secret_redaction::redact_text(&name),
            internal: flow.is_none_or(|f| f.visibility.is_internal()),
            external: flow.is_some_and(|f| f.external),
            private: host.holds_private_output(from_thread),
            asked: false,
        };
        (false, place)
    })
    .0
}

impl Prepared {
    /// It leaves for the other machine now.
    pub fn leaves(&mut self) {
        self.left = true;
    }

    /// The message left and no receipt came: nobody knows whether it arrived. Its hop stays counted.
    pub(super) fn may_have_arrived(&self) {
        with_flows(&self.host, |f| {
            let hop = (f.ledger.flows.iter_mut().flat_map(|f| f.hops.iter_mut()))
                .find(|h| h.delivery == self.delivery && h.input.is_none());
            let machine = hop.and_then(|h| h.machine.as_mut());
            (machine.map(|m| m.unknown = true).is_some(), ())
        });
    }

    /// The other machine did not take it, or could not be reached.
    pub fn refused_there(mut self, error: &crate::api::SurfaceError) {
        let was_unknown = with_flows(&self.host, |f| {
            let hop = f.ledger.request(&self.delivery).map(|(_, h)| h);
            let machine = hop.and_then(|h| h.machine.as_ref());
            (false, machine.is_some_and(|m| m.unknown))
        })
        .0;
        // An earlier attempt may still have arrived.
        if was_unknown {
            self.sent = true;
            return;
        }
        self.left = false;
        if let Some(reason) = resend::unsent_reason(error) {
            self.sent = true;
            let now_ms = chrono::Utc::now().timestamp_millis();
            with_flows(&self.host, |f| {
                (
                    f.ledger
                        .not_taken(&self.flow, &self.delivery, reason, now_ms),
                    (),
                )
            });
        }
    }
}

/// Reports the send of a message from another machine.
pub(super) struct Arrived(pub(super) Prepared);

impl BoardWakeTicket for Arrived {
    fn sent(self: Box<Self>, input: &InputId) {
        self.0.sent(input);
    }
}

/// A message of another machine is about to enter a thread here: it goes on from the hop it was told, or from the hop this
/// machine has on record when that is higher.
#[allow(clippy::result_large_err)] // reason: the caller API returns the shared surface envelope
pub(crate) fn receive(
    host: &Host,
    message: &PeerMessage<'_>,
) -> Result<Option<Box<dyn BoardWakeTicket>>, SurfaceResult> {
    let Some(to) = participant(host, message.to_thread) else {
        return Ok(None);
    };
    if !to.bot && message.exchange.is_none() {
        return Ok(None);
    }
    let place = message.exchange;
    // A machine that cannot keep the count: all messages of one thread there share one exchange.
    let exchange = match place {
        Some(place) => place.exchange_id.clone(),
        None => format!("thread_{}", message.from_thread),
    };
    let internal = place.is_some_and(|p| p.internal);
    let external = place.is_some_and(|p| p.external);
    let refuse = |refusal: Refusal| {
        surface(&match internal {
            true => refusal,
            false => Refusal::InConversation(Box::new(refusal)),
        })
    };
    let to_external = crate::bot::capabilities::is_external_boundary(host, message.to_thread);
    if external && to.bot && !to_external {
        return Err(refuse(Refusal::ExternalBoundary));
    }
    let from = peer_id(message.node, message.from_thread);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let visibility = match internal {
        true => Visibility::Internal,
        false => Visibility::Conversation,
    };
    let (admitted, stored) = with_flows(host, |f| {
        let before = f.ledger.clone();
        let admitted = admit_from_peer(f, message, &exchange, &from, &to, visibility, now_ms);
        if let Ok((flow, _)) = &admitted
            && external
            && let Some(flow) = f.ledger.flows.iter_mut().find(|f| &f.id == flow)
        {
            flow.external = true;
        }
        (f.ledger != before, admitted)
    });
    let (flow, hop) = admitted.map_err(refuse)?;
    let prepared = Prepared {
        host: host.clone(),
        flow,
        delivery: message.key.to_owned(),
        to_thread: message.to_thread.clone(),
        hop,
        sent: false,
        left: false,
    };
    if !stored {
        drop(prepared);
        return Err(refuse(Refusal::Unavailable(
            "the bot-to-bot exchange could not be stored".to_owned(),
        )));
    }
    if internal
        && to.bot
        && let Err(why) = reply_sink::mark_request(
            host,
            message.to_thread,
            message.key,
            ExecutionOrigin::InternalBoard,
        )
    {
        drop(prepared);
        return Err(refuse(Refusal::Unavailable(why)));
    }
    if place.is_some_and(|p| p.private) {
        host.mark_private_output_from_peer(message.to_thread);
    }
    Ok(Some(Box::new(Arrived(prepared))))
}

fn admit_from_peer(
    f: &mut Flows,
    message: &PeerMessage<'_>,
    exchange: &str,
    from: &BotId,
    to: &Participant,
    visibility: Visibility,
    now_ms: i64,
) -> Result<(String, u32), Refusal> {
    let place = message.exchange;
    // An exchange this machine keeps comes back only from a machine it sent work of it to.
    let ours = (f.ledger.flows.iter())
        .find(|flow| {
            flow.id == exchange
                && f.ledger
                    .machines_of(exchange)
                    .iter()
                    .any(|n| n == message.node)
        })
        .map(|flow| flow.id.clone());
    let id = match ours {
        Some(id) => id,
        None => {
            let peer = PeerFlow {
                node: message.node.to_owned(),
                exchange: exchange.to_owned(),
            };
            f.ledger.open_peer(&peer, from, visibility, now_ms)?
        }
    };
    if f.ledger.is_stopped(&id) {
        return Err(Refusal::Stopped);
    }
    let Some(flow) = f.ledger.flows.iter_mut().find(|flow| flow.id == id) else {
        return Err(Refusal::FlowUnknown);
    };
    if let Some(known) = flow.hops.iter().find(|h| h.delivery == message.key) {
        return Ok((id, known.hop));
    }
    // The request of this machine that the message was written for.
    let serves = place.and_then(|p| p.serves.as_ref()).and_then(|serves| {
        flow.hops.iter().find(|h| {
            &h.delivery == serves
                && h.machine.as_ref().is_some_and(|m| m.node == message.node)
                && &h.to_thread == message.from_thread
                && h.from_thread.as_ref() == Some(message.to_thread)
        })
    });
    let hop = (place.map_or(1, |p| p.hop)).max(serves.map_or(1, |h| h.hop + 1));
    // The person let it go on there.
    if let Some(place) = place
        && flow.peer.is_some()
        && place.max_hops > flow.max_hops()
    {
        flow.extra_hops = place.max_hops.min(FLOW_MAX_HOPS_FROM_PEER) - MAX_AUTO_HOPS;
        flow.halted = false;
    }
    let max = flow.max_hops();
    if flow.halted || hop > max {
        flow.halted = true;
        return Err(Refusal::HopLimitExceeded { hop, max });
    }
    if flow.is_spent() {
        flow.halted = true;
        return Err(Refusal::RequestLimit { max: FLOW_HOPS_MAX });
    }
    let purpose = place.and_then(|p| p.purpose);
    let answers =
        serves.is_some() && purpose != Some(goat2_contracts::BotMessagePurposeKnown::Question);
    let parent = serves.map(|h| h.delivery.clone());
    flow.updated_at_ms = now_ms;
    flow.hops.push(Hop {
        delivery: message.key.to_owned(),
        from: from.clone(),
        to: to.id.clone(),
        to_thread: message.to_thread.clone(),
        hop,
        parent,
        input: None,
        taken: false,
        carried: false,
        from_run: None,
        taken_by: None,
        from_thread: None,
        sent_at_ms: now_ms,
        answers,
        ret: Return::Open,
        to_ordinary: !to.bot,
        about: cards::about(message.text, purpose, None),
        answered: None,
        settled_at_ms: None,
        result: None,
        machine: None,
        asker: Some(PeerAsker {
            node: message.node.to_owned(),
            name: place.map_or_else(|| message.name.to_owned(), |p| p.from_name.clone()),
            thread: message.from_thread.clone(),
            request: place.map(|p| p.request_id.clone()),
        }),
    });
    Ok((id, hop))
}

/// The most hops a peer can say a person allowed. The budget of the exchange holds in any case.
const FLOW_MAX_HOPS_FROM_PEER: u32 = 64;

/// A refused hand-off as the answer of a tool or a peer call.
pub fn surface(refusal: &Refusal) -> SurfaceResult {
    let inner = match refusal {
        Refusal::InConversation(inner) => inner.as_ref(),
        other => other,
    };
    let (code, retryable) = match inner {
        Refusal::HopLimitExceeded { .. } | Refusal::RequestLimit { .. } => {
            (ErrorCode::ResourceExhausted, false)
        }
        Refusal::RingDetected { .. } => (ErrorCode::FailedPrecondition, false),
        Refusal::Crossed { .. } => (ErrorCode::Conflict, false),
        Refusal::ExternalBoundary | Refusal::OwnConversation => {
            (ErrorCode::PermissionDenied, false)
        }
        Refusal::FlowUnknown
        | Refusal::UnknownOrigin
        | Refusal::Stopped
        | Refusal::RemoteOutdated { .. }
        | Refusal::InConversation(_) => (ErrorCode::FailedPrecondition, false),
        Refusal::Unavailable(_) => (ErrorCode::Unavailable, true),
    };
    SurfaceResult::err(code, refusal.code(), refusal.message(), retryable)
}

/// One call to a machine that keeps the count. Err: it could not be asked, or did not answer.
async fn ask<T: serde::de::DeserializeOwned>(
    host: &Host,
    node: &str,
    body: PeerRpcBody,
) -> Result<T, String> {
    let client = open_and_handshake_peer_rpc(&host.remote_dispatch(), node)
        .await
        .map_err(|why| format!("{why:?}"))?;
    if !client.supports(MESH_CAP_BOT_EXCHANGE) {
        return Err(format!("{node} does not keep bot-to-bot exchanges"));
    }
    let (answer, ..) = (send_peer_rpc(client, body).await).map_err(|why| format!("{why:?}"))?;
    let value = answer
        .value
        .filter(|_| answer.ok)
        .ok_or_else(|| format!("{:?}", answer.error))?;
    serde_json::from_value(value).map_err(|why| why.to_string())
}

/// Tells the machine that asked how its request ended, until it has taken it. A person's stop ends the attempts.
pub(super) async fn report(host: &Host, delivery: &str, node: &str, result: PeerExchangeResult) {
    for wait in AGAIN
        .into_iter()
        .chain(std::iter::repeat(AGAIN[AGAIN.len() - 1]))
    {
        let body = PeerRpcBody::BotExchangeResult {
            result: Box::new(result.clone()),
        };
        match ask::<PeerExchangeResultAck>(host, node, body).await {
            Ok(ack) if ack.taken => {
                with_flows(host, |f| (f.ledger.set_return(delivery, Return::Done), ()));
                return;
            }
            Ok(_) => {}
            Err(why) => {
                tracing::debug!(target: "goat2_host_core::bot::board_collab", %node, %why, "the result of a bot-to-bot request was not taken yet");
            }
        }
        tokio::time::sleep(wait).await;
        let owed = with_flows(host, |f| {
            let owed = (f.ledger.request(delivery)).is_some_and(|(_, h)| h.ret == Return::Owed);
            (false, owed)
        })
        .0;
        if !owed {
            return;
        }
    }
}

/// A peer says how a request ended that this machine sent it.
pub(crate) async fn take_result(
    host: &Host,
    node: &str,
    result: PeerExchangeResult,
) -> Result<PeerExchangeResultAck, SurfaceResult> {
    let taken = Ok(PeerExchangeResultAck { taken: true });
    let known = with_flows(host, |f| {
        let known = (f.ledger.flows.iter()).find_map(|flow| {
            let hop = flow
                .hops
                .iter()
                .find(|h| h.delivery == result.request_id && !h.carried)?;
            let theirs = hop.machine.as_ref().is_some_and(|m| m.node == node);
            (theirs && hop.to_thread == result.thread_id).then(|| (flow.id.clone(), hop.clone()))
        });
        (false, known)
    })
    .0;
    let Some((flow, request)) = known else {
        return Err(SurfaceResult::err(
            ErrorCode::NotFound,
            "not_found",
            "This machine sent no such request to you.",
            false,
        ));
    };
    match request.ret {
        Return::Open => {}
        // A run has read it and has not ended. Should a restart cut that run off, the answer is needed once more.
        Return::Read { .. } => return Ok(PeerExchangeResultAck { taken: false }),
        _ => return taken,
    }
    if result.private
        && let Some(asker) = &request.from_thread
    {
        host.mark_private_output_from_peer(asker);
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let waited_for = with_flows(host, |f| {
        let line = (result.text.as_deref())
            .filter(|_| !result.private)
            .and_then(|text| cards::result_line(text, result.message_id.clone()));
        let mut changed = (f.ledger).settle(&request.delivery, result.answered, line, now_ms);
        if result.limit_reached
            && let Some(flow) = f.ledger.flows.iter_mut().find(|f| f.id == flow)
        {
            changed |= !flow.halted;
            flow.halted = true;
        }
        if let Some(machine) = (f.ledger.flows.iter_mut().flat_map(|f| f.hops.iter_mut()))
            .find(|h| h.delivery == request.delivery)
            .and_then(|h| h.machine.as_mut())
        {
            machine.not_started = result.not_started;
            machine.answer_run.clone_from(&result.run_id);
            let said = result.from_name.as_deref();
            machine.name =
                (machine.name.take()).or_else(|| said.map(goat2_secret_redaction::redact_text));
            changed = true;
        }
        (
            changed,
            !result.sent_back && f.waiting.contains(&request.delivery),
        )
    })
    .0;
    if waited_for {
        // [returns::Awaited] hands the reply over, and the next report finds it done.
        return Ok(PeerExchangeResultAck { taken: false });
    }
    let handed = returns::hand_back(host, &flow, &request, &result).await;
    returns::look_again(host, &request.delivery);
    match handed {
        true => taken,
        false => Ok(PeerExchangeResultAck { taken: false }),
    }
}

/// Tells every machine in `flow.unconfirmed` to stop, until each has said that it has.
pub(super) fn stop_elsewhere(host: &Host, id: &str) {
    let nodes = with_flows(host, |f| {
        let flow = f.ledger.flows.iter().find(|f| f.id == id);
        (
            false,
            flow.map(|f| (f.unconfirmed.clone(), f.name().to_owned())),
        )
    })
    .0;
    let Some((nodes, names)) = nodes else { return };
    for node in nodes {
        let (on, id, exchange) = (host.clone(), id.to_owned(), names.clone());
        let task = tokio::spawn(async move {
            for wait in AGAIN
                .into_iter()
                .chain(std::iter::repeat(AGAIN[AGAIN.len() - 1]))
            {
                let body = PeerRpcBody::BotExchangeStop {
                    exchange_id: exchange.clone(),
                };
                if matches!(ask::<PeerExchangeStopAck>(&on, &node, body).await, Ok(ack) if ack.stopped)
                {
                    with_flows(&on, |f| {
                        let flow = f.ledger.flows.iter_mut().find(|f| f.id == id);
                        (
                            flow.map(|f| f.unconfirmed.retain(|n| *n != node)).is_some(),
                            (),
                        )
                    });
                    return;
                }
                tokio::time::sleep(wait).await;
                let waits = with_flows(&on, |f| {
                    let flow = f.ledger.flows.iter().find(|f| f.id == id);
                    (false, flow.is_some_and(|f| f.unconfirmed.contains(&node)))
                })
                .0;
                if !waits {
                    return;
                }
            }
        });
        host.track(&task);
    }
}

/// A machine that passed work of an exchange on to this one stops it. This one takes its part back, and passes the stop on
/// to the machines it sent work of it to.
///
/// Work can go round over several machines, so each waiting for the next would never end. The machine that keeps the
/// exchange, or that asked first, hears "stopped" when every part here has. Any other hears it once nothing of its own part
/// works here any more, because the first one waits for the rest.
pub(crate) async fn take_stop(host: &Host, node: &str, exchange: &str) -> PeerExchangeStopAck {
    let peer = PeerFlow {
        node: node.to_owned(),
        exchange: exchange.to_owned(),
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let ((id, new), stored) = with_flows(host, |f| {
        let known = (f
            .ledger
            .flows
            .iter()
            .find(|f| f.peer.as_ref() == Some(&peer)))
        .map(|f| (f.id.clone(), f.stopped_at_ms.is_none()));
        if let Some((id, new)) = known {
            return (false, (Some(id), new));
        }
        // A message of it may still be on its way.
        let marks = &mut f.ledger.stop_marks;
        if marks.iter().any(|m| m.peer == peer) {
            return (false, (None, false));
        }
        marks.push(StopMark {
            peer,
            at_ms: now_ms,
        });
        let from_node = marks.iter().filter(|m| m.peer.node == node).count();
        if from_node > STOP_MARKS_MAX
            && let Some(oldest) = marks.iter().position(|m| m.peer.node == node)
        {
            marks.remove(oldest);
        }
        (true, (None, true))
    });
    let Some(id) = id else {
        return PeerExchangeStopAck { stopped: stored };
    };
    if new && actions::stop(host, &id).await.is_err() {
        return PeerExchangeStopAck { stopped: false };
    }
    let parts: Vec<Flow> = with_flows(host, |f| {
        let parts = f.ledger.parts_of(exchange).into_iter().cloned().collect();
        (false, parts)
    })
    .0;
    let first = (parts.iter().filter(|p| p.stopped_at_ms.is_some()))
        .min_by_key(|p| (p.peer.is_some(), p.stopped_at_ms))
        .is_some_and(|p| p.id == id);
    let ended = |part: &Flow| !cards::still_works(host, part);
    PeerExchangeStopAck {
        stopped: match first {
            true => (parts.iter()).all(|p| ended(p) && p.unconfirmed.is_empty()),
            false => parts.iter().filter(|p| p.id == id).all(ended),
        },
    }
}

/// Host start: machines that have not confirmed a stop are told again.
pub(super) fn start(host: &Host) {
    let pending = with_flows(host, |f| {
        let ids = (f.ledger.flows.iter()).filter(|f| !f.unconfirmed.is_empty());
        (false, ids.map(|f| f.id.clone()).collect::<Vec<_>>())
    })
    .0;
    for id in pending {
        stop_elsewhere(host, &id);
    }
}
