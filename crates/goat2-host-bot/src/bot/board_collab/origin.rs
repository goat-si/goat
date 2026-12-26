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
use goat2_host_core::bot::runtime::RoutineChange;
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
    // A routine a bot set up inside an exchange goes on with it.
    let goes_on = |i: &InputAccepted| {
        is_scheduled_firing_id(&i.client_request_id)
            && with_flows(host, |f| {
                (false, f.ledger.inputs.iter().any(|p| p.id == i.input_id))
            })
            .0
    };
    newest_taken(host, thread, run, |i| starts_afresh(i) && !goes_on(i))
}

/// The exchange of the newest message a person wrote themselves among the inputs of `run`. A routine firing is none.
fn person_asked(host: &Host, thread: &ThreadId, run: &RunId) -> Option<Cursor> {
    newest_taken(host, thread, run, written_by_person)
}

fn newest_taken(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    wanted: impl Fn(&InputAccepted) -> bool,
) -> Option<Cursor> {
    let taken = taken_by(host, thread, run)?;
    (taken.iter().rev().find(|i| wanted(i))).map(|i| Cursor::root(&first_sent(&i.input_id)))
}

/// The inputs `run` of `thread` was given.
pub(super) fn inputs_of(host: &Host, thread: &ThreadId, run: &RunId) -> Vec<InputId> {
    let taken = taken_by(host, thread, run).unwrap_or_default();
    taken.into_iter().map(|i| i.input_id).collect()
}

/// What `run` of `thread` was given, the oldest first. None: the log cannot be read.
fn taken_by(host: &Host, thread: &ThreadId, run: &RunId) -> Option<Vec<InputAccepted>> {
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
    let given = accepted.into_iter().filter(|i| taken.contains(&i.input_id));
    Some(given.cloned().collect())
}

/// What `run` of `thread`, which stands at `at`, works for besides: a person's own message, else a request of another
/// exchange. What the run sets up is for that too, so it outlives a stop of the exchange `at` is in.
pub(super) fn beside(host: &Host, thread: &ThreadId, run: &RunId, at: &Cursor) -> Option<Cursor> {
    if at.is_root() {
        return None;
    }
    person_in_log(host, thread, run).or_else(|| {
        let inputs = inputs_of(host, thread, run);
        with_flows(host, |f| (false, f.ledger.other_work(&inputs, &at.flow))).0
    })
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
    is_scheduled_firing_id(&i.client_request_id) || written_by_person(i)
}

fn written_by_person(i: &InputAccepted) -> bool {
    is_person_authored(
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
    if input.from == InputSource::System && key.starts_with(CONTINUATION) {
        return place(host, thread, &input.input_id, engine_goes_on(host, thread));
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
    let person = run.and_then(|run| beside(host, thread, run, &at));
    with_flows(host, |f| {
        (f.ledger.start_work(work, at, thread, person, now_ms), ())
    });
}

/// How the key of an input begins with which the engine goes on by itself.
const CONTINUATION: &str = "continuation:";

/// Where the engine goes on by itself. It does not say which run began the work, so the last one counts. When that one was
/// hidden board work and a run a person can see came before it, either can be behind this: the person sees the answer, and
/// nothing is handed on.
fn engine_goes_on(host: &Host, thread: &ThreadId) -> Option<Cursor> {
    let lines = host.store().read_after(thread, 0).ok()?;
    let since = chrono::Utc::now() - chrono::Duration::milliseconds(super::FLOW_TTL_MS);
    let mut runs = (lines.iter().rev())
        .take_while(|line| {
            chrono::DateTime::parse_from_rfc3339(&line.at).is_ok_and(|at| at >= since)
        })
        .filter_map(|line| match &line.event {
            LogEvent::RunStarted(started) => Some(&started.run_id),
            _ => None,
        });
    let at = of_run(host, thread, runs.next()?)?;
    let doubtful = with_flows(host, |f| {
        let hidden =
            |run: &RunId| (f.ledger.stood(run)).is_some_and(|at| f.ledger.is_internal(&at.flow));
        (
            false,
            f.ledger.is_internal(&at.flow) && runs.any(|run| !hidden(run)),
        )
    })
    .0;
    Some(if doubtful { nowhere() } else { at })
}

fn routine(task: &str) -> String {
    format!("{ROUTINE}:{task}")
}

fn routine_now(task: &str) -> String {
    format!("{ROUTINE}-now:{task}")
}

/// Who sets up, changes or starts a routine.
struct By {
    /// The person's own message in the run that does it.
    asked: Option<Cursor>,
    /// Where that run stands. None: no bot and no exchange is behind it.
    at: Option<Cursor>,
}

impl By {
    fn run(host: &Host, thread: &ThreadId, run: &RunId) -> Self {
        let bot = owning_bot(host, thread).is_some();
        Self {
            asked: person_asked(host, thread, run),
            at: of_run(host, thread, run).or_else(|| bot.then(nowhere)),
        }
    }
}

/// Whether `run` of `thread` carries a message a person wrote themselves.
pub(super) fn is_asked_by_person(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    person_asked(host, thread, run).is_some()
}

/// Stores where the firings of the routine `task` go on.
///
/// A routine a person asked for has no place: each firing is a start of its own. One a bot set up stays where that bot
/// stood, or two bots could go on for ever through routines. When a bot changes or starts a person's routine, only the next
/// firing goes on from there, except with a new schedule, which holds for all of them. A routine speaks to the person, so
/// its answers are visible, also when hidden board work set it up.
fn routine_goes_on(
    f: &mut super::Flows,
    task: &str,
    change: RoutineChange,
    by: By,
    thread: &ThreadId,
    now_ms: i64,
) -> bool {
    let (lasting, next) = (routine(task), routine_now(task));
    let known = f.ledger.work.iter().any(|p| p.id == lasting);
    if change == RoutineChange::RunNow {
        let Some(at) = by.asked.or(by.at) else {
            return false;
        };
        let at = seen(f, at, known);
        // This start is the one that fires. What is left of an earlier one that did not says nothing about it.
        f.ledger.end_work(&next);
        return f.ledger.start_work(&next, at, thread, None, now_ms);
    }
    if by.asked.is_some() {
        return f.ledger.end_work(&lasting) | f.ledger.end_work(&next);
    }
    let Some(at) = by.at else {
        return false;
    };
    let bots_own = change == RoutineChange::Created || known;
    let work = match bots_own || change == RoutineChange::Schedule {
        true => lasting,
        false => next,
    };
    let at = seen(f, at, bots_own);
    f.ledger.raise_work(&work, at, thread, now_ms)
}

/// `at` for work whose answer a person sees: hidden board work goes on in the conversation that pays for it. Without
/// `serves` it is the person's work and no part of the request `at` belongs to.
fn seen(f: &super::Flows, at: Cursor, serves: bool) -> Cursor {
    let at = match f.ledger.is_internal(&at.flow) {
        false => at,
        true => {
            let payer = (f.ledger.flows.iter().find(|flow| flow.id == at.flow))
                .and_then(|flow| flow.continues.clone())
                .filter(|payer| !f.ledger.is_internal(payer));
            let Some(flow) = payer else {
                return nowhere();
            };
            Cursor {
                flow,
                hop: at.hop,
                parent: None,
            }
        }
    };
    match serves || is_nowhere(&at) {
        true => at,
        false => Cursor { parent: None, ..at },
    }
}

const GONE: &str = "gone";

/// A place in no exchange: work there is done and hands nothing on.
fn nowhere() -> Cursor {
    Cursor {
        flow: "root_gone".to_owned(),
        hop: 1,
        parent: Some(GONE.to_owned()),
    }
}

fn is_nowhere(at: &Cursor) -> bool {
    at.parent.as_deref() == Some(GONE)
}

/// `run` of `thread` made, changed or is about to start the routine `task`.
pub fn routine_changed(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    task: &str,
    change: RoutineChange,
) {
    if !crate::bot::runtime::installed(host) {
        return;
    }
    let by = By::run(host, thread, run);
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        (routine_goes_on(f, task, change, by, thread, now_ms), ())
    });
}

/// The person changed the routine `task` themselves: it is theirs.
pub(crate) fn routine_is_persons(host: &Host, task: &str) {
    if crate::bot::runtime::installed(host) {
        with_flows(host, |f| {
            let changed = f.ledger.end_work(&routine(task)) | f.ledger.end_work(&routine_now(task));
            (changed, ())
        });
    }
}

/// The call that started the routine `task` now is over. When it fired nothing new, the place of that firing goes.
pub fn routine_ran(host: &Host, task: &str) {
    if crate::bot::runtime::installed(host) {
        with_flows(host, |f| (f.ledger.end_work(&routine_now(task)), ()));
    }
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
        // A person's exchange opens again when it is needed. Any other is gone for good.
        let gone = |p: &super::Placed<String>| {
            !p.at.is_root() && !f.ledger.flows.iter().any(|f| f.id == p.at.flow)
        };
        // What a bot did to a person's routine a day ago, in an exchange that is over, does not matter any more. A run
        // that may hand nothing on gives the firing the same place, or it would be a way to a new count.
        let over = |p: &super::Placed<String>| {
            gone(p)
                && !is_nowhere(&p.at)
                && !f.ledger.is_stopped(&p.at.flow)
                && now_ms.saturating_sub(p.at_ms) >= super::FLOW_TTL_MS
        };
        let once = known(&now).filter(|p| !over(p));
        let Some(place) = once.or_else(|| known(&lasting)) else {
            return (f.ledger.end_work(&now), ());
        };
        let nowhere = (gone(&place) || f.ledger.is_stopped(&place.at.flow)).then(nowhere);
        // Its place is kept for as long as it goes on firing.
        if let Some(lasting) = f.ledger.work.iter_mut().find(|p| p.id == lasting) {
            lasting.at_ms = now_ms;
        }
        f.ledger.end_work(&now);
        let at = nowhere.unwrap_or(place.at);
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

/// A bot on the machine `node` set up, changed or is about to start the routine `task` here.
pub(crate) fn routine_arrives(
    host: &Host,
    node: &str,
    caller: &ThreadId,
    task: &str,
    change: RoutineChange,
    place: &goat2_host_peer::rpc::PeerExchange,
) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    with_flows(host, |f| {
        // No room for a further exchange: the routine runs and hands nothing on.
        let at = arrives(f, node, caller, place, now_ms).unwrap_or_else(|_| nowhere());
        let by = By {
            asked: place.asked.then(|| at.clone()),
            at: Some(at),
        };
        (routine_goes_on(f, task, change, by, caller, now_ms), ())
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
