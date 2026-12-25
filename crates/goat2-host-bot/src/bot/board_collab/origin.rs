//! Where the work of a run comes from.
//!
//! A run may hand work to another bot when the host knows what caused it: a person, a routine, or work that already
//! stands in an exchange. Each input an agent or a worker sends takes the place of the run behind it, and that place is
//! stored when the thread accepts the input, before any run can take it. An input with no known cause gives the run no
//! place. That run works and answers, and hands nothing on, so a route nobody thought of ends instead of starting a new
//! count.

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    Actor, DeliveryOutcome, InputAccepted, InputId, InputSource, LogEvent, RequestId, RunId,
    ThreadId,
};
use goat2_host_ports::core::queue_policy::is_person_authored;
use goat2_host_ports::core::usage_limit::RETRY_INPUT_PREFIX;
use goat2_host_ports::scheduled_tasks::is_scheduled_firing_id;

use super::{Cursor, is_answered, owning_bot, run_cursor, with_flows};
use crate::core::Host;

/// What a run was caused by.
pub(super) enum Origin {
    /// A person or a routine, with nothing of an exchange in between.
    Person,
    /// Work that stands in an exchange.
    Work(Cursor),
    Unknown,
}

/// Where `run` stands, at the hop of the highest answer it already has.
pub(super) fn reached(host: &Host, run: &RunId) -> Option<Cursor> {
    let at = run_cursor(host, run)?;
    let answered = with_flows(host, |f| {
        let highest = f.ledger.reached_by(run, |hop| is_answered(host, hop));
        (false, highest)
    })
    .0;
    Some(Cursor {
        hop: at.hop.max(answered),
        ..at
    })
}

/// What caused `run` of `thread`.
pub(super) fn of_run(host: &Host, thread: &ThreadId, run: &RunId) -> Origin {
    if let Some(at) = reached(host, run) {
        return Origin::Work(at);
    }
    if with_flows(host, |f| (false, f.from_person.contains(run))).0
        || person_in_log(host, thread, run)
    {
        return Origin::Person;
    }
    Origin::Unknown
}

/// Whether a person's message or a routine is among the inputs of `run`, read from the thread's log. A log that cannot be
/// read says no.
fn person_in_log(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    let Ok(lines) = host.store().read_after(thread, 0) else {
        return false;
    };
    let mut taken: HashSet<&InputId> = HashSet::new();
    let mut accepted: HashMap<&InputId, &InputAccepted> = HashMap::new();
    for line in &lines {
        match &line.event {
            LogEvent::InputAccepted(i) => {
                accepted.insert(&i.input_id, i);
            }
            LogEvent::RunStarted(s) if &s.run_id == run => taken.extend(&s.input_ids),
            LogEvent::InputDelivered(d) if &d.run_id == run => match d.outcome {
                DeliveryOutcome::Accepted => {
                    taken.insert(&d.input_id);
                }
                _ => {
                    taken.remove(&d.input_id);
                }
            },
            _ => {}
        }
    }
    (taken.into_iter()).any(|id| accepted.get(id).is_some_and(|i| starts_afresh(i)))
}

/// Whether this input alone leads back to a person: their own message, or a routine firing.
fn starts_afresh(i: &InputAccepted) -> bool {
    is_scheduled_firing_id(&i.client_request_id)
        || is_person_authored(
            &i.from,
            i.created_by.as_ref(),
            i.sender_thread_id.as_ref(),
            i.creation_source.as_ref(),
        )
}

/// Hook (`thread` accepted `input`): store the place of the work behind it. A person's own message needs none, and an
/// input whose cause is not known gets none.
pub(super) fn accepted(host: &Host, thread: &ThreadId, input: &InputAccepted) {
    if let Some(rest) = input.input_id.as_str().strip_prefix(RETRY_INPUT_PREFIX) {
        // The same input once more: it goes on for the request it had.
        if let Some((_, original)) = rest.split_once(':') {
            let original = InputId::new(original);
            with_flows(host, |f| (f.ledger.renew(&original, &input.input_id), ()));
        }
        return;
    }
    let key = input.client_request_id.as_str();
    // The person answered a question. The work it belongs to goes on where it stood.
    if let Some(request) = key.strip_prefix("answer:") {
        let at = asked_by(host, thread, &RequestId::new(request))
            .and_then(|run| with_flows(host, |f| (false, f.ledger.stood(&run))).0);
        return place(host, &input.input_id, at);
    }
    // The host asks for the reply a person's message is still owed.
    if input.from == InputSource::System && key.starts_with("reply-owed:") {
        return place(host, &input.input_id, None);
    }
    let sender = match (&input.created_by, &input.sender_thread_id) {
        (Some(Actor::Agent), Some(sender)) => sender,
        _ => return,
    };
    // Checked hand-offs and results are on record under their key. Threads without any bot are not counted.
    if with_flows(host, |f| (false, f.ledger.has_delivery(thread, key))).0
        || (owning_bot(host, thread).is_none() && owning_bot(host, sender).is_none())
    {
        return;
    }
    let Some(run) = host.runtime_of(sender).and_then(|rt| rt.active_run) else {
        return;
    };
    match of_run(host, sender, &run) {
        Origin::Person => place(host, &input.input_id, None),
        Origin::Work(at) => place(host, &input.input_id, Some(at)),
        Origin::Unknown => {}
    }
}

/// `input` stands at `at`, or leads back to a person (None).
pub(super) fn place(host: &Host, input: &InputId, at: Option<Cursor>) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| (f.ledger.place(input, at, now_ms), ()));
}

/// The run that opened `request` on `thread`.
fn asked_by(host: &Host, thread: &ThreadId, request: &RequestId) -> Option<RunId> {
    let lines = host.store().read_after(thread, 0).ok()?;
    lines.into_iter().rev().find_map(|line| match line.event {
        LogEvent::RequestOpened(r) if &r.request_id == request => r.run_id,
        _ => None,
    })
}
