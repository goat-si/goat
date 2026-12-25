//! Where the work of a run comes from.
//!
//! A run may hand work to another bot when the host knows what caused it: a person, a routine, or work that already
//! stands in an exchange. Each input an agent or a worker sends takes the place of the run behind it, and that place is
//! stored when the thread accepts the input, before any run can take it. An input with no known cause gives the run no
//! place. That run works and answers, and hands nothing on, so a route nobody thought of ends instead of starting a new
//! count.

use std::collections::HashSet;

use goat2_contracts::{
    Actor, DeliveryOutcome, InputAccepted, InputId, InputSource, LogEvent, RequestId, RunId,
    ThreadId,
};
use goat2_host_ports::core::queue_policy::is_person_authored;
use goat2_host_ports::core::usage_limit::RETRY_INPUT_PREFIX;
use goat2_host_ports::scheduled_tasks::is_scheduled_firing_id;

use super::{Cursor, ROUTINE, is_answered, owning_bot, run_cursor, with_flows};
use crate::core::Host;

/// What caused `run` of `thread`: its place in an exchange, at the hop of the highest answer it already has. None: the
/// host does not know.
pub(super) fn of_run(host: &Host, thread: &ThreadId, run: &RunId) -> Option<Cursor> {
    let at = run_cursor(host, run)
        .or_else(|| with_flows(host, |f| (false, f.ledger.stood(run))).0)
        .or_else(|| person_in_log(host, thread, run))
        .or_else(|| ordinary_work(host, thread))?;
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

/// The exchange of the newest message of a person, or routine firing, among the inputs of `run`, read from the thread's
/// log. A log that cannot be read says none.
fn person_in_log(host: &Host, thread: &ThreadId, run: &RunId) -> Option<Cursor> {
    let lines = host.store().read_after(thread, 0).ok()?;
    let mut taken: HashSet<&InputId> = HashSet::new();
    let mut accepted: Vec<&InputAccepted> = Vec::new();
    for line in &lines {
        match &line.event {
            LogEvent::InputAccepted(i) => accepted.push(i),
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
    // A routine a bot set up inside an exchange goes on with it.
    let goes_on = |i: &InputAccepted| {
        is_scheduled_firing_id(&i.client_request_id)
            && with_flows(host, |f| {
                (false, f.ledger.inputs.iter().any(|p| p.id == i.input_id))
            })
            .0
    };
    (accepted.into_iter().rev())
        .find(|i| taken.contains(&i.input_id) && starts_afresh(i) && !goes_on(i))
        .map(|i| Cursor::root(&first_sent(&i.input_id)))
}

/// The person's own work that `run` of `thread` carries, if any.
pub(super) fn persons_work(host: &Host, thread: &ThreadId, run: &RunId) -> Option<Cursor> {
    person_in_log(host, thread, run)
}

/// Where a run of a thread that is no bot's stands when its cause is not known. All such runs since a person last wrote
/// there share one exchange, so they may ask bots and still have an end.
fn ordinary_work(host: &Host, thread: &ThreadId) -> Option<Cursor> {
    if host.store().card(thread).is_none() || owning_bot(host, thread).is_some() {
        return None;
    }
    let lines = host.store().read_after(thread, 0).ok()?;
    let written = lines.iter().rev().find_map(|line| match &line.event {
        LogEvent::InputAccepted(i) if starts_afresh(i) => Some(i.input_id.as_str()),
        _ => None,
    });
    // A bot on another machine launched it, and no person has written here since: it goes on with that bot's exchange.
    if written.is_none()
        && let Some(binding) = host.remote_dispatch().origin_binding(thread)
        && let Some(at) = with_flows(host, |f| {
            (
                false,
                f.ledger.work_at(&arrived_as(&binding.correlation_id)),
            )
        })
        .0
    {
        return Some(at);
    }
    let since = format!("{thread}:{}", written.unwrap_or_default());
    Some(Cursor::root(&InputId::new(since)))
}

/// The id `input` had before a usage limit made the host send it again. It is the same message, not a new one.
fn first_sent(input: &InputId) -> InputId {
    let mut id = input.as_str();
    while let Some((_, original)) =
        (id.strip_prefix(RETRY_INPUT_PREFIX)).and_then(|rest| rest.split_once(':'))
    {
        id = original;
    }
    InputId::new(id)
}

/// Whether `run` carries a message of a person, or a routine.
pub(super) fn has_persons_message(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    person_in_log(host, thread, run).is_some()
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
        let at = asked_by(host, thread, &RequestId::new(request)).and_then(|run| {
            let stood = with_flows(host, |f| (false, f.ledger.stood(&run))).0;
            stood.or_else(|| of_run(host, thread, &run))
        });
        return place(host, thread, &input.input_id, at);
    }
    // A routine set up inside an exchange fires. Any other firing is the start of one.
    if is_scheduled_firing_id(key) {
        let at = with_flows(host, |f| {
            let at = (f.ledger.work.iter().find(|p| p.id == key)).map(|p| p.at.clone());
            (f.ledger.end_work(key), at)
        })
        .0;
        return place(host, thread, &input.input_id, at);
    }
    // The engine goes on by itself with what the last run began.
    if input.from == InputSource::System && key.starts_with(CONTINUATION) {
        let at = last_run(host, thread).and_then(|run| of_run(host, thread, &run));
        return place(host, thread, &input.input_id, at);
    }
    // A thread this one launched reports or has ended: it goes on where the launch stood.
    if let InputSource::Child { thread_id } = &input.from
        && let Some(at) = launched_from(host, thread, thread_id)
    {
        return place(host, thread, &input.input_id, Some(at));
    }
    if input.from == InputSource::System {
        // The host asks for the reply a person's message is still owed. The key names that message.
        let owed = (key.strip_prefix(&format!("reply-owed:{thread}:")))
            .and_then(|rest| rest.rsplit_once(':'))
            .map(|(message, _)| Cursor::root(&first_sent(&InputId::new(message))));
        let at = owed.or_else(|| work_behind(host, thread, key));
        if at.is_some() {
            return place(host, thread, &input.input_id, at);
        }
    }
    let sender = match (&input.created_by, &input.sender_thread_id) {
        (Some(Actor::Agent), Some(sender)) => sender,
        _ => return,
    };
    // Checked hand-offs and results are on record under their key.
    if with_flows(host, |f| (false, f.ledger.has_delivery(thread, key))).0 {
        return;
    }
    let Some(run) = host.runtime_of(sender).and_then(|rt| rt.active_run) else {
        return;
    };
    let at = match owning_bot(host, thread).is_none() && owning_bot(host, sender).is_none() {
        // Between two threads without a bot only work of an exchange is followed.
        true => run_cursor(host, &run).filter(|at| !at.is_root() || at.hop > 0),
        false => of_run(host, sender, &run),
    };
    place(host, thread, &input.input_id, at);
}

/// `input` stands at `at`. None: its cause is not known, and it gets no place.
pub(super) fn place(host: &Host, thread: &ThreadId, input: &InputId, at: Option<Cursor>) {
    let Some(at) = at else { return };
    let ordinary = owning_bot(host, thread).is_none();
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        (f.ledger.place(input, at, (thread, ordinary), now_ms), ())
    });
}

/// `run` of `thread` set up `work` that wakes the thread later: a wait (`wait_...`), a wait on a board (its waiter id), a background process (`proc_...`) or a
/// pull request watch (`pr-watch_...`). Its wakes go on from where the run stands now, also after a restart. Without a run
/// a person set it up, and it is the start of an exchange of its own.
pub fn work_started(host: &Host, thread: &ThreadId, run: Option<&RunId>, work: &str) {
    if !crate::bot::runtime::installed(host) {
        return;
    }
    let at = match run {
        Some(run) => of_run(host, thread, run),
        None => Some(Cursor::root(&InputId::new(work))),
    };
    let Some(at) = at else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let person = run
        .and_then(|run| person_in_log(host, thread, run))
        .filter(|_| !at.is_root());
    with_flows(host, |f| {
        (f.ledger.start_work(work, at, thread, person, now_ms), ())
    });
}

/// How the key of an input begins with which the engine goes on by itself.
const CONTINUATION: &str = "continuation:";

/// The run of `thread` that works now, else the one that ended last.
fn last_run(host: &Host, thread: &ThreadId) -> Option<RunId> {
    if let Some(run) = host
        .store()
        .fold(thread)
        .and_then(|fold| fold.active_run_id)
    {
        return Some(run);
    }
    let lines = host.store().read_after(thread, 0).ok()?;
    lines.into_iter().rev().find_map(|line| match line.event {
        LogEvent::RunStarted(started) => Some(started.run_id),
        _ => None,
    })
}

fn routine(task: &str) -> String {
    format!("{ROUTINE}:{task}")
}

fn routine_now(task: &str) -> String {
    format!("{ROUTINE}-now:{task}")
}

/// Where a routine goes on that `run` set up or starts now. None: at the start, because a person asked for it.
fn routine_place(host: &Host, thread: &ThreadId, run: &RunId) -> Option<Cursor> {
    let bot = owning_bot(host, thread).is_some();
    match of_run(host, thread, run) {
        Some(at) if at.is_root() && at.hop == 0 => None,
        Some(at) => Some(at),
        None => bot.then(nowhere),
    }
}

/// A place in no exchange: work there is done and hands nothing on.
fn nowhere() -> Cursor {
    Cursor {
        flow: "root_gone".to_owned(),
        hop: 1,
        parent: Some("gone".to_owned()),
    }
}

/// `run` of `thread` made or changed the routine `task`. Its firings go on from here, or a bot could go on for ever
/// through routines it sets up.
pub fn routine_set_up(host: &Host, thread: &ThreadId, run: &RunId, task: &str) {
    if !crate::bot::runtime::installed(host) {
        return;
    }
    let at = routine_place(host, thread, run);
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        let changed = match at {
            Some(at) => f.ledger.raise_work(&routine(task), at, thread, now_ms),
            None => f.ledger.end_work(&routine(task)),
        };
        (changed, ())
    });
}

/// `run` of `thread` starts the routine `task` now: this one firing goes on from here.
pub fn routine_runs_now(host: &Host, thread: &ThreadId, run: &RunId, task: &str) {
    if !crate::bot::runtime::installed(host) {
        return;
    }
    let Some(at) = routine_place(host, thread, run) else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        (
            f.ledger.raise_work(&routine_now(task), at, thread, now_ms),
            (),
        )
    });
}

/// The start of [routine_runs_now] was refused.
pub fn routine_did_not_run(host: &Host, task: &str) {
    work_ended(host, &routine_now(task));
}

/// The routine `task` is about to fire as the input `firing`.
pub(crate) fn routine_fires(host: &Host, task: &str, firing: &str) {
    if !crate::bot::runtime::installed(host) {
        return;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        let (now, lasting) = (routine_now(task), routine(task));
        let known = |id: &str| f.ledger.work.iter().find(|p| p.id == id).cloned();
        let Some(place) = known(&now).or_else(|| known(&lasting)) else {
            return (false, ());
        };
        // Its place is kept for as long as it goes on firing.
        if let Some(lasting) = f.ledger.work.iter_mut().find(|p| p.id == lasting) {
            lasting.at_ms = now_ms;
        }
        f.ledger.end_work(&now);
        let gone = !place.at.is_root() && !f.ledger.flows.iter().any(|f| f.id == place.at.flow);
        let at = match gone || f.ledger.is_stopped(&place.at.flow) {
            true => nowhere(),
            false => place.at,
        };
        let thread = place.thread.unwrap_or_else(|| ThreadId::new(""));
        f.ledger.start_work(firing, at, &thread, None, now_ms);
        (true, ())
    });
}

fn arrived_as(correlation: &str) -> String {
    format!("launched-here:{correlation}")
}

/// A bot on the machine `node` is about to launch a thread here: what the thread hands on goes on with that bot's
/// exchange. Err: a person stopped the exchange.
pub(crate) fn launch_arrives(
    host: &Host,
    node: &str,
    caller: &ThreadId,
    correlation: &str,
    place: &goat2_host_peer::rpc::PeerExchange,
) -> Result<(), super::Refusal> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| match arrives(f, node, caller, place, now_ms) {
        Ok(at) if f.ledger.is_stopped(&at.flow) => (false, Err(super::Refusal::Stopped)),
        Ok(at) => {
            (f.ledger).start_work(&arrived_as(correlation), at, caller, None, now_ms);
            (true, Ok(()))
        }
        Err(refusal) => (false, Err(refusal)),
    })
    .0
}

/// A bot on the machine `node` set up the routine `task` here, or starts it `now`.
pub(crate) fn routine_arrives(
    host: &Host,
    node: &str,
    caller: &ThreadId,
    task: &str,
    now: bool,
    place: &goat2_host_peer::rpc::PeerExchange,
) {
    let work = match now {
        true => routine_now(task),
        false => routine(task),
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        // No room for a further exchange: the routine runs and hands nothing on.
        let at = arrives(f, node, caller, place, now_ms).unwrap_or_else(|_| nowhere());
        (f.ledger.raise_work(&work, at, caller, now_ms), ())
    });
}

/// The place here of what a bot on the machine `node` starts on this one.
fn arrives(
    f: &mut super::Flows,
    node: &str,
    caller: &ThreadId,
    place: &goat2_host_peer::rpc::PeerExchange,
    now_ms: i64,
) -> Result<Cursor, super::Refusal> {
    let peer = super::PeerFlow {
        node: node.to_owned(),
        exchange: place.exchange_id.clone(),
    };
    let visibility = match place.internal {
        true => super::Visibility::Internal,
        false => super::Visibility::Conversation,
    };
    let origin = super::remote::peer_id(node, caller);
    let flow = (f.ledger).open_peer(&peer, &origin, visibility, now_ms)?;
    if place.external
        && let Some(flow) = f.ledger.flows.iter_mut().find(|f| f.id == flow)
    {
        flow.external = true;
    }
    Ok(Cursor {
        flow,
        hop: place.hop,
        parent: None,
    })
}

/// The run of `thread` launched `launched`, on this machine or another. What comes back from it goes on from here.
pub fn thread_launched(host: &Host, thread: &ThreadId, run: &RunId, launched: &ThreadId) {
    work_started(host, thread, Some(run), &launch_of(launched));
}

fn launch_of(launched: &ThreadId) -> String {
    format!("launch_{launched}")
}

/// Where `thread` goes on when something comes back from `launched`, at the highest hop the launched thread reached here.
pub(super) fn launched_from(host: &Host, thread: &ThreadId, launched: &ThreadId) -> Option<Cursor> {
    let work = launch_of(launched);
    with_flows(host, |f| {
        let ours =
            (f.ledger.work.iter()).any(|p| p.id == work && p.thread.as_ref() == Some(thread));
        let at = f.ledger.work_at(&work).filter(|_| ours);
        let reached = |at: &Cursor| {
            (f.ledger.inputs.iter())
                .filter(|p| p.thread.as_ref() == Some(launched) && p.at.flow == at.flow)
                .map(|p| p.at.hop)
                .max()
        };
        let at = at.map(|at| Cursor {
            hop: at.hop.max(reached(&at).unwrap_or(0)),
            ..at
        });
        (false, at)
    })
    .0
}

/// `work` wakes nobody any more.
pub fn work_ended(host: &Host, work: &str) {
    if !crate::bot::runtime::installed(host) {
        return;
    }
    let thread = with_flows(host, |f| {
        let thread = (f.ledger.work.iter().find(|p| p.id == work)).and_then(|p| p.thread.clone());
        (f.ledger.end_work(work), thread)
    })
    .0;
    // It may have been the last thing a request was waiting for.
    if let Some(thread) = thread {
        super::recheck(host, &thread);
    }
}

/// The place saved for the work whose wake has the key `key`. A wait and a finished process wake once, so theirs goes.
fn work_behind(host: &Host, thread: &ThreadId, key: &str) -> Option<Cursor> {
    if key.starts_with("pr-watch:") {
        return watches_behind(host, thread, key);
    }
    let (work, last) = if let Some(rest) = key.strip_prefix("bot-wait:") {
        (rest.split(':').next()?, true)
    } else if let Some(rest) = key.strip_prefix("bgproc:") {
        (rest.split(':').next()?, rest.ends_with(":done"))
    } else if let Some(wait) = key.strip_prefix("background-wait:") {
        (wait, true)
    } else if key.starts_with(goat2_board::wake::BOARD_WAKE_REQUEST_PREFIX)
        || key.starts_with(super::actions::CONTINUE_KEY)
    {
        // Saved for this very wake when it was admitted.
        (key, true)
    } else {
        return None;
    };
    with_flows(host, |f| {
        let at = f.ledger.work_at(work);
        (last && f.ledger.end_work(work), at)
    })
    .0
}

/// The run that opened `request` on `thread`.
fn asked_by(host: &Host, thread: &ThreadId, request: &RequestId) -> Option<RunId> {
    let lines = host.store().read_after(thread, 0).ok()?;
    lines.into_iter().rev().find_map(|line| match line.event {
        LogEvent::RequestOpened(r) if &r.request_id == request => r.run_id,
        _ => None,
    })
}

/// The place of the watches whose updates the wake `key` brings, at the highest hop of them all. One a person may see goes
/// first, so an update for them is never hidden.
fn watches_behind(host: &Host, thread: &ThreadId, key: &str) -> Option<Cursor> {
    let watches = crate::core::pr_watch::carried_by(host, thread, key);
    with_flows(host, |f| {
        let places: Vec<Cursor> = (watches.iter())
            .filter_map(|w| f.ledger.work_at(w))
            .collect();
        let hop = places.iter().map(|at| at.hop).max();
        let first = (places.into_iter()).max_by_key(|at| (!f.ledger.is_internal(&at.flow), at.hop));
        (false, first.zip(hop).map(|(at, hop)| Cursor { hop, ..at }))
    })
    .0
}
