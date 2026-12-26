// Parity-Pair: packages/goat2-client/src/botExchange.ts
//! Bot-to-bot conversations as a screen shows them: one card per exchange, where it stands in the chat, what it says and
//! which buttons it has. States, counts and actions are the host's. A state or reason of a newer host asks the person to
//! look, and never hides the card.

use std::collections::BTreeMap;

use goat2_contracts::{
    BotExchangeActionKnown, BotExchangeLeg, BotExchangeLegStateKnown, BotExchangeParty,
    BotExchangeReason, BotExchangeReasonKnown, BotExchangeState, BotExchangeStateKnown,
    BotExchangeSummary, BotMessagePurpose, BotMessagePurposeKnown, InputId,
};
use serde::{Deserialize, Serialize};

/// A machine the client knows, to name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeMachine {
    pub node_id: String,
    pub name: String,
}

/// A \x60bot_exchange.changed\x60 line of the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeLine {
    pub seq: u64,
    #[serde(default)]
    pub first_seq: Option<u64>,
    pub exchange: BotExchangeSummary,
    /// Messages of the chat the card stands for.
    #[serde(default)]
    pub input_ids: Vec<InputId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeCardsInput {
    /// The machine of the chat.
    pub machine_id: String,
    #[serde(default)]
    pub lines: Vec<BotExchangeLine>,
    /// The last answer of \x60bot_exchange_list\x60. None: not read yet.
    #[serde(default)]
    pub listed: Option<Vec<BotExchangeSummary>>,
    #[serde(default)]
    pub machines: Vec<BotExchangeMachine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeRowsInput {
    #[serde(default)]
    pub legs: Vec<BotExchangeLeg>,
    pub max_hops: u32,
    #[serde(default)]
    pub machines: Vec<BotExchangeMachine>,
}

/// How a state looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotExchangeTone {
    Running,
    /// The person should look.
    Needs,
    Done,
    Stopped,
}

/// One side of a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeSide {
    /// None: a conversation that is no bot's.
    pub bot_id: Option<String>,
    pub name: String,
    pub thread_id: String,
    /// None: the machine of the chat.
    pub machine_id: Option<String>,
    pub machine_name: Option<String>,
}

/// Why it is where it is: the code of the text and what the text names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeWhy {
    pub code: String,
    pub bot: String,
    pub machine: String,
    pub count: u32,
}

/// The answer in one line, and where the whole of it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeAnswer {
    pub text: String,
    pub message_id: Option<String>,
    pub thread_id: String,
    /// None: the machine of the chat.
    pub machine_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeButton {
    /// \x60stop\x60, \x60continue\x60 or \x60resend\x60.
    pub action: String,
    /// The request \x60resend\x60 sends once more.
    pub leg_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeCard {
    /// \x60<machineId>::<exchangeId>\x60. It never changes, so a card keeps its place and stays open.
    pub key: String,
    pub exchange_id: String,
    pub revision: u64,
    /// The line of the chat the card stands at. None: before everything that is loaded.
    pub seq: Option<u64>,
    /// The newest request.
    pub from: BotExchangeSide,
    pub to: BotExchangeSide,
    /// Bots that take part besides these two.
    pub extra_count: u32,
    pub purpose: String,
    /// What the newest request is about.
    pub line: String,
    /// How it was answered.
    pub answer: Option<BotExchangeAnswer>,
    /// Messages of the chat the card stands for.
    pub input_ids: Vec<String>,
    pub state: String,
    pub tone: BotExchangeTone,
    pub why: Option<BotExchangeWhy>,
    pub hop: u32,
    pub max_hops: u32,
    pub leg_count: u32,
    pub buttons: Vec<BotExchangeButton>,
    /// Bots the person can write to from here.
    pub redirect_to: Vec<BotExchangeSide>,
}

/// One request in the panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotExchangeRow {
    pub leg_id: String,
    pub hop: u32,
    pub from: BotExchangeSide,
    pub to: BotExchangeSide,
    pub purpose: String,
    pub line: String,
    /// The message itself, when \x60line\x60 is only its subject.
    pub preview: Option<String>,
    pub answer: Option<BotExchangeAnswer>,
    pub state: String,
    pub tone: BotExchangeTone,
    pub why: Option<BotExchangeWhy>,
    pub can_resend: bool,
    pub created_at_ms: u64,
}

/// The cards of a chat, in the order they stand in it.
pub fn project_bot_exchange_cards(input: &BotExchangeCardsInput) -> Vec<BotExchangeCard> {
    struct Shown<'a> {
        seq: Option<u64>,
        newest: &'a BotExchangeSummary,
        inputs: &'a [InputId],
        inputs_at: u64,
    }
    let mut shown: BTreeMap<&str, Shown<'_>> = BTreeMap::new();
    for line in &input.lines {
        let at = line.first_seq.unwrap_or(line.seq);
        let known = shown.entry(&line.exchange.exchange_id).or_insert(Shown {
            seq: Some(at),
            newest: &line.exchange,
            inputs: &line.input_ids,
            inputs_at: line.exchange.revision,
        });
        known.seq = Some(known.seq.map_or(at, |seq| seq.min(at)));
        if line.exchange.revision > known.newest.revision {
            known.newest = &line.exchange;
        }
        if line.exchange.revision > known.inputs_at {
            (known.inputs, known.inputs_at) = (&line.input_ids, line.exchange.revision);
        }
    }
    for exchange in input.listed.iter().flatten() {
        let known = shown.entry(&exchange.exchange_id).or_insert(Shown {
            seq: None,
            newest: exchange,
            inputs: &[],
            inputs_at: 0,
        });
        if exchange.revision > known.newest.revision {
            known.newest = exchange;
        }
    }
    let gone = |id: &str| {
        (input.listed.as_ref()).is_some_and(|listed| listed.iter().all(|e| e.exchange_id != id))
    };
    let mut cards: Vec<BotExchangeCard> = (shown.values())
        .filter_map(|s| {
            let gone = gone(&s.newest.exchange_id);
            card(input, s.newest, (s.seq, s.inputs), gone)
        })
        .collect();
    cards.sort_by(|a, b| (a.seq, &a.exchange_id).cmp(&(b.seq, &b.exchange_id)));
    cards
}

fn card(
    input: &BotExchangeCardsInput,
    exchange: &BotExchangeSummary,
    (seq, inputs): (Option<u64>, &[InputId]),
    gone: bool,
) -> Option<BotExchangeCard> {
    let leg = exchange.latest_leg.as_ref()?;
    let (state, tone) = exchange_state(&exchange.state);
    // The host has forgotten it, so nothing works on it any more, whatever the last line says.
    let (state, tone) = match gone && tone == BotExchangeTone::Running {
        true => ("attention", BotExchangeTone::Needs),
        false => (state, tone),
    };
    let side = |party: &BotExchangeParty| side(party, &input.machines);
    let (from, to) = (side(&leg.from), side(&leg.to));
    let buttons = (exchange.actions.iter().filter(|_| !gone))
        .filter_map(
            |action| match Option::<BotExchangeActionKnown>::from(action.clone())? {
                BotExchangeActionKnown::Stop => Some(("stop", None)),
                BotExchangeActionKnown::Continue => Some(("continue", None)),
                BotExchangeActionKnown::Resend => {
                    (leg.can_resend).then(|| ("resend", Some(leg.leg_id.clone())))
                }
            },
        )
        .map(|(action, leg_id)| BotExchangeButton {
            action: action.to_owned(),
            leg_id,
        })
        .collect();
    Some(BotExchangeCard {
        key: format!("{}::{}", input.machine_id, exchange.exchange_id),
        exchange_id: exchange.exchange_id.clone(),
        revision: exchange.revision,
        seq,
        extra_count: exchange.participant_count.saturating_sub(2),
        purpose: purpose(&leg.purpose).to_owned(),
        line: leg.subject.clone(),
        answer: answer(leg),
        input_ids: inputs.iter().map(ToString::to_string).collect(),
        state: state.to_owned(),
        tone,
        why: why(exchange.reason.as_ref(), &to, exchange.max_hops),
        hop: exchange.hop,
        max_hops: exchange.max_hops,
        leg_count: exchange.leg_count,
        buttons,
        redirect_to: (exchange.participants.iter())
            .filter(|p| p.bot_id.is_some() && !same_side(p, &exchange.origin))
            .map(side)
            .collect(),
        from,
        to,
    })
}

/// The requests of an exchange for its panel, the oldest first. Pages that were read again bring newer states of requests
/// already here.
pub fn project_bot_exchange_rows(input: &BotExchangeRowsInput) -> Vec<BotExchangeRow> {
    let mut newest: BTreeMap<&str, &BotExchangeLeg> = BTreeMap::new();
    for leg in &input.legs {
        let known = newest.entry(&leg.leg_id).or_insert(leg);
        if leg.updated_at_ms >= known.updated_at_ms {
            *known = leg;
        }
    }
    let mut legs: Vec<&BotExchangeLeg> = newest.into_values().collect();
    legs.sort_by(|a, b| {
        (a.created_at_ms, a.hop, &a.leg_id).cmp(&(b.created_at_ms, b.hop, &b.leg_id))
    });
    (legs.into_iter())
        .map(|leg| {
            let to = side(&leg.to, &input.machines);
            let (state, tone) = leg_state(leg);
            BotExchangeRow {
                leg_id: leg.leg_id.clone(),
                hop: leg.hop,
                from: side(&leg.from, &input.machines),
                purpose: purpose(&leg.purpose).to_owned(),
                line: leg.subject.clone(),
                preview: leg.preview.clone(),
                answer: answer(leg),
                state: state.to_owned(),
                tone,
                why: why(leg.reason.as_ref(), &to, input.max_hops),
                can_resend: leg.can_resend,
                created_at_ms: leg.created_at_ms,
                to,
            }
        })
        .collect()
}

/// Whether a screen reader says the new state aloud: once for each change, and not when work goes on.
pub fn announces_bot_exchange(shown: Option<&str>, state: &str) -> bool {
    shown.is_some_and(|shown| shown != state) && !matches!(state, "active" | "stopping")
}

fn answer(leg: &BotExchangeLeg) -> Option<BotExchangeAnswer> {
    let result = leg.result.as_ref()?;
    // The bot sent it back as a message, so it is in the conversation that asked.
    let at = match &result.thread_id {
        Some(thread) if thread == &leg.from.thread_id => &leg.from,
        _ => &leg.to,
    };
    Some(BotExchangeAnswer {
        text: result.preview.clone(),
        message_id: result.message_id.clone(),
        thread_id: at.thread_id.to_string(),
        machine_id: at.machine.clone(),
    })
}

fn same_side(a: &BotExchangeParty, b: &BotExchangeParty) -> bool {
    a.thread_id == b.thread_id && a.machine == b.machine
}

fn side(party: &BotExchangeParty, machines: &[BotExchangeMachine]) -> BotExchangeSide {
    let named = |id: &String| {
        let known = machines
            .iter()
            .find(|m| &m.node_id == id && !m.name.is_empty());
        known.map_or_else(|| id.clone(), |m| m.name.clone())
    };
    BotExchangeSide {
        bot_id: party.bot_id.as_ref().map(ToString::to_string),
        name: party.name.clone(),
        thread_id: party.thread_id.to_string(),
        machine_name: party.machine.as_ref().map(named),
        machine_id: party.machine.clone(),
    }
}

fn exchange_state(state: &BotExchangeState) -> (&'static str, BotExchangeTone) {
    use BotExchangeStateKnown as Known;
    use BotExchangeTone::{Done, Needs, Running, Stopped};
    match Option::<Known>::from(state.clone()) {
        Some(Known::Active) => ("active", Running),
        Some(Known::WaitingPerson) => ("waiting_person", Needs),
        Some(Known::Completed) => ("completed", Done),
        Some(Known::LimitReached) => ("limit_reached", Needs),
        Some(Known::Stopping) => ("stopping", Running),
        Some(Known::Stopped) => ("stopped", Stopped),
        Some(Known::Attention) | None => ("attention", Needs),
    }
}

fn leg_state(leg: &BotExchangeLeg) -> (&'static str, BotExchangeTone) {
    use BotExchangeLegStateKnown as Known;
    use BotExchangeTone::{Done, Needs, Running, Stopped};
    match Option::<Known>::from(leg.state.clone()) {
        Some(Known::Queued) => ("queued", Running),
        // The machine cannot say how it goes on.
        Some(Known::Sent) if leg.reason.is_some() => ("sent", Needs),
        // A note asks for nothing.
        Some(Known::Sent) if purpose(&leg.purpose) == "status" => ("sent", Done),
        Some(Known::Sent) => ("sent", Running),
        Some(Known::Working) => ("working", Running),
        Some(Known::WaitingPerson) => ("waiting_person", Needs),
        Some(Known::Answered) => ("answered", Done),
        Some(Known::EndedWithoutAnswer) => ("ended_without_answer", Stopped),
        Some(Known::NotSent) => ("not_sent", Needs),
        Some(Known::DeliveryUnknown) => ("delivery_unknown", Needs),
        Some(Known::Stopping) => ("stopping", Running),
        Some(Known::Stopped) => ("stopped", Stopped),
        None => ("attention", Needs),
    }
}

fn purpose(purpose: &BotMessagePurpose) -> &'static str {
    match Option::<BotMessagePurposeKnown>::from(purpose.clone()) {
        Some(BotMessagePurposeKnown::Question) => "question",
        Some(BotMessagePurposeKnown::Status) => "status",
        Some(BotMessagePurposeKnown::Answer) => "answer",
        Some(BotMessagePurposeKnown::Handoff) | None => "handoff",
    }
}

fn why(
    reason: Option<&BotExchangeReason>,
    to: &BotExchangeSide,
    max_hops: u32,
) -> Option<BotExchangeWhy> {
    use BotExchangeReasonKnown as Known;
    let code = match Option::<Known>::from(reason?.clone())? {
        Known::HopLimit => "hop_limit",
        Known::RequestLimit => "request_limit",
        Known::Ring => "ring",
        Known::Crossed => "crossed",
        Known::ExternalBoundary => "external_boundary",
        Known::Permission => "permission",
        Known::ApprovalNeeded => "approval_needed",
        Known::MachineOffline => "machine_offline",
        Known::RemoteOutdated => "remote_outdated",
        Known::DeliveryUnknown => "delivery_unknown",
        Known::BotUnavailable => "bot_unavailable",
    };
    Some(BotExchangeWhy {
        code: code.to_owned(),
        bot: to.name.clone(),
        machine: to.machine_name.clone().unwrap_or_default(),
        count: max_hops,
    })
}
