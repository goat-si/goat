//! FullAccess permits apps and foreground control, matching shell access (owner 2026-12-26). Neither a
//! person's steer nor anything that comes in from outside takes that away (owner 2027-01-01): the
//! thread's mode, its bot and the person's revokes decide, and who sent an input does not. The control
//! gates still require [super::is_full_access_cua_run_with_views] provenance, and what this machine vouches
//! for to another one still requires [is_inside_full_access_run_with_views].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    Actor, DeliveryOutcome, InputId, InputSource, LaunchLineageKind, LogEvent, LogLine, RequestId,
    RequestKind, RequestOrigin, RequestOutcome, RunId, RuntimeMode, ThreadCard, ThreadId,
    ThreadKind,
};

use super::{
    CuaProvenanceHost, DeskEvents, DispatchedInputRef, approval_app,
    is_full_access_cua_run_with_views, is_person_authored_input,
    log_reads::parse_child_wake_run_id, person_facing_thread,
    provenance::resolve_durable_creation_sender_run, revoked_app,
};
use crate::cua::approvals::is_ephemeral_pid_key;
use crate::cua::manifest::app_key;
use crate::gate_log::{LogViews, slim_opened, slim_resolved};
use crate::store::ThreadStore;

const MAX_LINEAGE_THREADS: usize = 32;
const MAX_SENDING_RUNS: usize = 512;
const RETRY_PREFIX: &str = "retry:";
/// The host goes on with a run it stopped to change its account: `account-move:<run>`.
const ACCOUNT_MOVE_PREFIX: &str = "account-move:";
/// A message a person approved later (`core/commands/execute_4_5.rs`).
const APPROVED_PREFIX: &str = "approved-escalation:";

/// Whether the walk needs the key of `input`: it says that the line was written after the sending run.
pub(super) fn is_late_input(input: &goat2_contracts::InputAccepted) -> bool {
    [RETRY_PREFIX, ACCOUNT_MOVE_PREFIX, APPROVED_PREFIX]
        .iter()
        .any(|prefix| input.client_request_id.starts_with(prefix))
}
const MAX_CLEAN_RUNS: usize = 8192;

/// The answer to what an agent asked: `answer:<request>`.
const ANSWER_PREFIX: &str = "answer:";

/// The name of an answer among the words that the host remembers as the owner's, and the key of the message that brings it.
pub fn answer_words(request: &RequestId) -> String {
    format!("{ANSWER_PREFIX}{request}")
}

/// The name of an edit of a queued message among those words.
pub fn edit_words(input: &InputId) -> String {
    format!("edit:{input}")
}

/// Keys of the messages in which the host goes on with what an earlier run of the same thread arranged or left open. An
/// answer counts only as the owner's words ([answer_words]). Not of those that may carry somebody else's words, such as
/// `held-results:`: the log does not say whose.
const OWN_WAKES: [&str; 8] = [
    ANSWER_PREFIX,
    "background-wait:",
    "bgproc:",
    "bot-wait:",
    "continuation:",
    "guard:fake-async-promise:",
    "pr-watch:",
    "reply-owed:",
];
/// The host goes on with a run whose log it could not write. It is logged as if the person had said it.
const RESUMED_PREFIX: &str = "persistence-resume:";
/// The webhook of an app. The hub has checked who sent it, and the owner chose whom it wakes.
const APP_WEBHOOK_PREFIX: &str = "app-webhook:";

pub(super) fn is_own_wake(input: &goat2_contracts::InputAccepted) -> bool {
    let key = &input.client_request_id;
    let is_wake = || OWN_WAKES.iter().any(|prefix| key.starts_with(prefix));
    let is_plain = input.from == InputSource::System && input.kind.is_none();
    key.starts_with(RESUMED_PREFIX) || is_plain && is_wake()
}

pub(super) fn is_app_webhook(input: &goat2_contracts::InputAccepted) -> bool {
    input.from == InputSource::System && input.client_request_id.starts_with(APP_WEBHOOK_PREFIX)
}

/// What an agent opened a side chat with. The log keeps it as the person's own words, but under the key of an agent.
pub(super) fn is_side_chat_prompt(input: &goat2_contracts::InputAccepted) -> bool {
    let key = &input.client_request_id;
    input.from == InputSource::User && key.starts_with("mcp_") && key.ends_with(":initial")
}

/// Whether the answer to a request puts somebody's words into the run that waits for it.
fn takes_words(opened: &goat2_contracts::RequestOpened) -> bool {
    matches!(opened.kind, RequestKind::Question | RequestKind::Decision)
}

/// The lines that say that somebody answered a question or edited a message, without the words.
pub(super) fn slim_words(event: &LogEvent) -> Option<LogEvent> {
    match event {
        LogEvent::InputChanged(edit) if edit.text.is_some() => {
            let mut edit = edit.clone();
            edit.text = Some(String::new());
            Some(LogEvent::InputChanged(edit))
        }
        LogEvent::RequestOpened(opened) if takes_words(opened) => {
            Some(LogEvent::RequestOpened(slim_opened(opened)))
        }
        LogEvent::RequestResolved(answer) => Some(LogEvent::RequestResolved(slim_resolved(answer))),
        _ => None,
    }
}

/// Whether the log says who an input is from. It does not for a scheduled task, a routine, a notice of the board or an
/// event of a connector, and anybody may have written those.
fn names_sender(input: &goat2_contracts::InputAccepted) -> bool {
    if input.sender_thread_id.is_some() || is_unsent_agent_input(input) {
        return true;
    }
    match input.from {
        InputSource::User => is_person_authored_input(input),
        InputSource::System => false,
        _ => true,
    }
}

/// What the walk is for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Asks {
    /// What this machine vouches for to another one. A wake is the host's own, and a run without an input is refused.
    Vouch,
    /// What only the owner's threads may do, in any mode. The thread of an outside client stays outside. An input that
    /// does not say who it is from is refused, and so are a report from another machine and words that nobody remembers as
    /// the owner's. A run with a wake in it, or one that began with no input like a goal that goes on, passes only when
    /// everything its thread heard before does: the log does not say which run arranged it.
    Owner,
}

/// Finished runs that no outsider is behind, from walks that passed. A finished run takes no more
/// input, so the next walk stops there instead of reading a long chain of reports again.
#[derive(Default)]
pub struct CleanRuns(Mutex<HashSet<(Asks, ThreadRun)>>);

impl CleanRuns {
    fn has(&self, asks: Asks, run: &ThreadRun) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&(asks, run.clone()))
    }

    fn add(&self, asks: Asks, runs: Vec<ThreadRun>) {
        let mut known = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if known.len() + runs.len() > MAX_CLEAN_RUNS {
            known.clear();
        }
        known.extend(runs.into_iter().map(|run| (asks, run)));
    }
}

/// An agent's input without a sender thread on this machine: a launch or a message from another
/// machine (its key names who sent it) or from an outside MCP client.
pub(super) fn is_unsent_agent_input(input: &goat2_contracts::InputAccepted) -> bool {
    input.created_by == Some(Actor::Agent) && input.sender_thread_id.is_none()
}

fn is_channel_thread(id: &str) -> bool {
    goat2_contracts::is_external_channel_thread_id(id)
        || goat2_contracts::is_unlinked_external_channel_thread_id(id)
}

/// An outside channel's conversation, a fork of one (also through other forks), or an untrusted
/// bot's thread.
fn is_outside_card<H: CuaProvenanceHost>(host: &H, id: &ThreadId, card: &ThreadCard) -> bool {
    if is_channel_thread(id.as_str()) || !host.bot_lineage_is_local_owner(id, card) {
        return true;
    }
    let mut source = card.forked_from.as_ref().map(|fork| fork.thread_id.clone());
    for _ in 0..MAX_LINEAGE_THREADS {
        let Some(fork) = source else {
            return false;
        };
        if is_channel_thread(fork.as_str()) {
            return true;
        }
        source = host
            .store()
            .card(&fork)
            .and_then(|card| card.forked_from.map(|fork| fork.thread_id));
    }
    true
}

/// The threads `card` answers to on this machine: its parent, the thread it is a side chat of and
/// its launcher. A launcher this machine does not hold is left out.
fn local_links<H: CuaProvenanceHost>(host: &H, card: &ThreadCard) -> Vec<ThreadId> {
    let mut links: Vec<ThreadId> = card.parent.iter().map(|p| p.thread_id.clone()).collect();
    links.extend(card.side_chat_of.clone());
    if let Some(launch) = &card.launched_by {
        let launcher = ThreadId::new(launch.thread_id.as_str());
        if launch.environment_id.is_none() || host.store().card(&launcher).is_some() {
            links.push(launcher);
        }
    }
    links
}

/// The known shapes: a person's or bot's own thread, a worker, a bot's channel conversation and a
/// launch. Both machines enforce the launcher's mode at a launch from another one.
fn has_known_shape(card: &ThreadCard) -> bool {
    match (&card.parent, &card.launched_by) {
        (None, None) => person_facing_thread(card),
        (Some(_), None) => matches!(card.kind, ThreadKind::Worker | ThreadKind::Bot),
        (_, Some(launch)) => {
            matches!(card.kind, ThreadKind::User | ThreadKind::Worker)
                && launch.kind == LaunchLineageKind::Launch
                && !launch.thread_id.as_str().is_empty()
        }
    }
}

/// A known shape that no channel conversation is behind. Only the launching machine can vouch for a
/// remote launch's origin.
fn has_known_origin<H: CuaProvenanceHost>(host: &H, id: &ThreadId, card: &ThreadCard) -> bool {
    has_known_shape(card)
        && match &card.launched_by {
            None => card.parent.is_none() || card.kind == ThreadKind::Worker,
            Some(launch) => {
                !is_channel_thread(launch.thread_id.as_str())
                    && (launch.environment_id.is_none()
                        || host
                            .vouched_remote_launcher(id)
                            .is_some_and(|by| by.as_str() == launch.thread_id.as_str()))
            }
        }
}

/// Walks `thread` and everything above it on this machine. False as soon as one thread fails
/// `allowed`, is missing, or the walk loops or grows too large.
fn whole_lineage<H: CuaProvenanceHost>(
    host: &H,
    thread: &ThreadId,
    path: &mut Vec<ThreadId>,
    passed: &mut HashSet<ThreadId>,
    asks: Asks,
    allowed: &dyn Fn(&ThreadId, &ThreadCard) -> bool,
) -> bool {
    if passed.contains(thread) {
        return true;
    }
    if path.contains(thread) || path.len() + passed.len() >= MAX_LINEAGE_THREADS {
        return false;
    }
    let Some(card) = host.store().card(thread) else {
        return false;
    };
    if !allowed(thread, &card) {
        return false;
    }
    path.push(thread.clone());
    let mut links = local_links(host, &card);
    if asks == Asks::Owner {
        links.extend(card.forked_from.map(|fork| fork.thread_id));
    }
    let above = (links.iter()).all(|link| whole_lineage(host, link, path, passed, asks, allowed));
    path.pop();
    if above {
        passed.insert(thread.clone());
    }
    above
}

/// `thread` and every ancestor on this machine are full-access now, not in Plan mode and not of a bot
/// that is somebody else's, so a child never gets more than its parents have. Where the
/// thread came from does not matter: a channel conversation or a launch from another machine is
/// full-access only when the owner's settings there allow it.
pub fn is_full_access_app_thread<H: CuaProvenanceHost>(host: &H, thread: &ThreadId) -> bool {
    whole_lineage(
        host,
        thread,
        &mut Vec::new(),
        &mut HashSet::new(),
        Asks::Vouch,
        &|id, card| {
            card.engine.runtime_mode == RuntimeMode::FullAccess
                && !host.card_in_plan_mode(card)
                && host.bot_lineage_is_local_owner(id, card)
                && has_known_shape(card)
        },
    )
}

/// [is_full_access_app_thread], and no outsider's thread is in the lineage.
pub fn is_inside_full_access_thread<H: CuaProvenanceHost>(host: &H, thread: &ThreadId) -> bool {
    is_full_access_app_thread(host, thread) && is_inside_thread(host, thread, Asks::Vouch)
}

/// Neither a client from outside GOAT nor another machine started the thread. What that machine vouches for is the use of
/// this screen. For apps the lineage has to be as good as that of an agent who asks itself (`apps::caller_of`).
fn is_started_here(card: &ThreadCard) -> bool {
    let launch = card.launched_by.as_ref();
    card.origin_client.is_none() && launch.is_none_or(|by| by.environment_id.is_none())
}

/// No outsider's thread is in the lineage of `thread`, whatever its mode: a lower thread's message or
/// report is data in a full-access run.
fn is_inside_thread<H: CuaProvenanceHost>(host: &H, thread: &ThreadId, asks: Asks) -> bool {
    whole_lineage(
        host,
        thread,
        &mut Vec::new(),
        &mut HashSet::new(),
        asks,
        &|id, card| {
            !is_outside_card(host, id, card)
                && has_known_origin(host, id, card)
                && (asks == Asks::Vouch || is_started_here(card))
        },
    )
}

/// Who put the inputs into a run, as far as they are not the person or the host itself.
#[derive(Debug, Default, PartialEq, Eq)]
struct RunSenders {
    /// A message straight from an outside channel (Slack, Discord, Telegram, a sidecar).
    from_channel: bool,
    /// Inputs a thread sent (`thread.send`, a launch).
    agents: Vec<DispatchedInputRef>,
    /// Reports: the input, the reporting thread and its run when the key names it.
    reports: Vec<(InputId, ThreadId, Option<RunId>)>,
    /// Keys of agent inputs that no thread on this machine sent ([is_unsent_agent_input]).
    unsent: Vec<String>,
    /// Words of which the log does not say whose they are ([CuaProvenanceHost::are_owner_words]).
    words: Vec<String>,
    /// Earlier runs of the same thread that this one goes on with.
    continued: Vec<RunId>,
}

/// The input a retry sends again: `retry:<run>:<input>`. The new line is written long after the first one
/// and drops a report's sender, so a retry is judged as the input it repeats.
fn retried_input(key: &str) -> Option<&str> {
    key.strip_prefix(RETRY_PREFIX)?
        .split_once(':')
        .map(|(_, input)| input)
}

/// The run of the same thread that an input goes on with. It repeats only what started that run, not
/// what was steered into it.
fn continued_run(key: &str) -> Option<RunId> {
    let run = match key.strip_prefix(RETRY_PREFIX) {
        Some(rest) => rest.split_once(':')?.0,
        None => key.strip_prefix(ACCOUNT_MOVE_PREFIX)?,
    };
    Some(RunId::new(run))
}

/// Refused when the log does not show `run` starting with an input ([Asks]), or not every input it holds.
/// `Err(true)`: these events are a view, and the whole log may still tell.
fn run_senders<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    asks: Asks,
    whole: bool,
) -> Result<RunSenders, bool> {
    let mut known_runs = HashSet::new();
    let mut accepted = Vec::new();
    let mut started = None;
    let (mut in_run, mut before) = (HashSet::new(), HashSet::new());
    let (mut edited, mut asked, mut at_work) = (HashSet::new(), HashSet::new(), None);
    let (mut answers, mut answers_before) = (Vec::new(), Vec::new());
    for event in events {
        let (of, inputs, is_in) = match event {
            LogEvent::InputAccepted(input) => {
                accepted.push(input);
                continue;
            }
            LogEvent::InputChanged(edit) => {
                if edit.text.is_some() {
                    edited.insert(&edit.input_id);
                }
                continue;
            }
            LogEvent::RequestOpened(opened) => {
                if takes_words(opened) {
                    asked.insert(&opened.request_id);
                }
                continue;
            }
            LogEvent::RequestResolved(answer) => {
                // Nobody answered. No agent can cancel a question of another one.
                let is_closed = matches!(
                    answer.outcome,
                    RequestOutcome::Cancel | RequestOutcome::Expired | RequestOutcome::Withdrawn
                );
                if is_closed || !asked.contains(&answer.request_id) {
                    continue;
                }
                if at_work == Some(run) {
                    answers.push(answer_words(&answer.request_id));
                } else if started.is_none() {
                    answers_before.push(answer_words(&answer.request_id));
                }
                continue;
            }
            LogEvent::RunFinished(finished) => {
                at_work = at_work.filter(|at_work| *at_work != &finished.run_id);
                continue;
            }
            LogEvent::RunStarted(s) => {
                at_work = Some(&s.run_id);
                known_runs.insert(&s.run_id);
                if s.run_id == *run {
                    started = Some(!s.input_ids.is_empty());
                }
                (&s.run_id, s.input_ids.as_slice(), true)
            }
            LogEvent::InputSteering(s) => (&s.run_id, std::slice::from_ref(&s.input_id), true),
            LogEvent::InputDelivered(d) => {
                let refused = matches!(
                    d.outcome,
                    DeliveryOutcome::Declined | DeliveryOutcome::Refused
                );
                (&d.run_id, std::slice::from_ref(&d.input_id), !refused)
            }
            _ => continue,
        };
        let held = if of == run {
            &mut in_run
        } else if asks == Asks::Owner && started.is_none() {
            &mut before
        } else {
            continue;
        };
        for input in inputs {
            if is_in {
                held.insert(input);
            } else {
                held.remove(input);
            }
        }
    }
    let began_empty = !started.ok_or(false)?;
    if began_empty && asks == Asks::Vouch {
        return Err(false);
    }
    let by_id: HashMap<&str, &goat2_contracts::InputAccepted> = accepted
        .into_iter()
        .map(|input| (input.input_id.as_str(), input))
        .collect();
    let is_wake = |id: &&InputId| {
        let input = by_id.get(id.as_str());
        input.is_some_and(|input| is_own_wake(input))
    };
    // What the owner says into a goal that goes on does not tell who set it.
    let begins_later = began_empty || in_run.is_empty() || in_run.iter().any(is_wake);
    let goes_on = asks == Asks::Owner && begins_later;
    if goes_on {
        // A view may have dropped runs, and the first run of a thread has nothing to go on with.
        let only_goes_on = began_empty || in_run.iter().all(is_wake);
        if !whole || (before.is_empty() && only_goes_on) {
            return Err(!whole);
        }
        in_run.extend(before);
        answers.append(&mut answers_before);
    }
    let mut senders = RunSenders::default();
    let mut words = answers;
    for id in in_run {
        let mut input = *by_id.get(id.as_str()).ok_or(false)?;
        words.extend(edited.contains(id).then(|| edit_words(id)));
        let mut repeats = 0;
        while is_late_input(input) {
            if let Some(earlier) = continued_run(&input.client_request_id) {
                if !known_runs.contains(&earlier) {
                    return Err(!whole);
                }
                // With the runs before, its inputs are in here already.
                if !goes_on {
                    senders.continued.push(earlier);
                }
            }
            let Some(first) = retried_input(&input.client_request_id) else {
                break;
            };
            input = by_id.get(first).copied().ok_or(!whole)?;
            let id = &input.input_id;
            words.extend(edited.contains(id).then(|| edit_words(id)));
            repeats += 1;
            if repeats > MAX_LINEAGE_THREADS {
                return Err(false);
            }
        }
        let is_known = is_own_wake(input) || is_app_webhook(input) || is_late_input(input);
        if asks == Asks::Owner && !is_known && !names_sender(input) {
            return Err(false);
        }
        let key = &input.client_request_id;
        let is_answer = is_own_wake(input) && key.starts_with(ANSWER_PREFIX);
        words.extend((is_answer || is_side_chat_prompt(input)).then(|| key.clone()));
        if let Some(sender) = &input.sender_thread_id {
            senders.agents.push(DispatchedInputRef {
                input_id: input.input_id.clone(),
                sender_thread_id: sender.clone(),
                from_user: input.from == InputSource::User,
            });
        }
        if is_unsent_agent_input(input) {
            senders.unsent.push(input.client_request_id.clone());
        }
        match &input.from {
            InputSource::User | InputSource::System => {}
            InputSource::Child { thread_id } => {
                let run = parse_child_wake_run_id(&input.client_request_id, thread_id);
                senders
                    .reports
                    .push((input.input_id.clone(), thread_id.clone(), run));
            }
            _ => senders.from_channel = true,
        }
    }
    // A vouch asks who started a run and not what it heard.
    if asks == Asks::Owner {
        senders.words = words;
    }
    Ok(senders)
}

type ThreadRun = (ThreadId, RunId);

/// The runs on this machine behind `senders` of `thread`, and the inputs whose sending run is not recorded.
/// `None` when an outsider is among them. A report from a thread this machine does not hold comes from a
/// launch on another machine and is data for a vouch, unless it names a channel conversation. For
/// what only the owner may do it counts as an outsider's: nobody here knows who stands behind it.
fn sending_runs<H: CuaProvenanceHost>(
    host: &H,
    thread: &ThreadId,
    senders: RunSenders,
    asks: Asks,
) -> Option<(Vec<ThreadRun>, Vec<DispatchedInputRef>)> {
    if senders.from_channel
        || !senders
            .unsent
            .iter()
            .all(|key| host.vouched_remote_input(thread, key))
        || !(senders.words.iter()).all(|what| host.are_owner_words(thread, what))
    {
        return None;
    }
    let earlier = senders.continued.into_iter();
    let mut runs: Vec<_> = earlier.map(|run| (thread.clone(), run)).collect();
    let mut unrecorded = Vec::new();
    let sent = senders.agents.into_iter().map(|dep| (dep, None));
    let mut inputs: Vec<(DispatchedInputRef, Option<RunId>)> = sent.collect();
    for (input_id, reporter, named) in senders.reports {
        if host.store().card(&reporter).is_some() {
            let dep = DispatchedInputRef {
                input_id,
                sender_thread_id: reporter,
                from_user: false,
            };
            inputs.push((dep, named));
        } else if asks == Asks::Owner || is_channel_thread(reporter.as_str()) {
            return None;
        }
    }
    for (dep, named) in inputs {
        let recorded = host
            .lookup_dispatched_input(thread, &dep.input_id)
            .filter(|found| found.thread_id == dep.sender_thread_id)
            .map(|found| found.run_id);
        match recorded.or(named) {
            Some(run) => runs.push((dep.sender_thread_id, run)),
            None => unrecorded.push(dep),
        }
    }
    Some((runs, unrecorded))
}

/// What the walk reads of a thread's log: its inputs without their text, and its runs.
fn walk_lines(store: &dyn ThreadStore, thread: &ThreadId) -> Option<Vec<LogLine>> {
    let lines = store.read_after(thread, 0).ok()?;
    let kept = lines.into_iter().filter_map(|mut line| {
        match &line.event {
            LogEvent::InputAccepted(input) => {
                line.event = LogEvent::InputAccepted(super::slim_desk_input(input));
            }
            LogEvent::RunStarted(_)
            | LogEvent::RunFinished(_)
            | LogEvent::InputSteering(_)
            | LogEvent::InputDelivered(_) => {}
            event => line.event = slim_words(event)?,
        }
        Some(line)
    });
    Some(kept.collect())
}

/// The runs of a sender that may have sent an input accepted at `at`: the last two it had started by
/// then, and the next one in case the clock went back in between. A sender waits until its input is
/// accepted, so it is one of them. None when the clock went back between two runs.
fn runs_at(sender: &[LogLine], at: &str) -> Vec<RunId> {
    // The number of fraction digits varies, so the text compares without the final Z.
    let time = |at: &str| at.trim_end_matches('Z').to_owned();
    let mut started = Vec::new();
    for line in sender {
        if let LogEvent::RunStarted(run) = &line.event {
            started.push((time(&line.at), run.run_id.clone()));
        }
    }
    if !started.is_sorted_by(|a, b| a.0 <= b.0) {
        return Vec::new();
    }
    let by_then = started.partition_point(|(t, _)| *t <= time(at));
    if by_then == 0 {
        return Vec::new();
    }
    let near = started.into_iter().skip(by_then.saturating_sub(2));
    near.take(by_then.min(2) + 1).map(|(_, run)| run).collect()
}

/// Names the sending runs that no record holds any more (after a restart): from the launch or start
/// that made `thread`, else by time. `None` when a sender had no
/// run by then, or the input was accepted long after it was sent.
fn unrecorded_runs(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    inputs: &[DispatchedInputRef],
) -> Option<Vec<(ThreadId, RunId)>> {
    let lines = walk_lines(store, thread)?;
    let mut runs = Vec::new();
    for dep in inputs {
        if let Some(by) = resolve_durable_creation_sender_run(store, thread, dep) {
            runs.push((by.thread_id, by.run_id));
            continue;
        }
        let at = lines.iter().find_map(|line| match &line.event {
            LogEvent::InputAccepted(i) if i.input_id == dep.input_id => {
                Some((!is_late_input(i)).then_some(line.at.as_str()))
            }
            _ => None,
        })??;
        let sender = &dep.sender_thread_id;
        let found = runs_at(&walk_lines(store, sender)?, at);
        if found.is_empty() {
            return None;
        }
        runs.extend(found.into_iter().map(|run| (sender.clone(), run)));
    }
    Some(runs)
}

/// Whether the latest standing decision about `app` in this thread is a person's revoke: no Always
/// allow came after it.
pub fn app_is_revoked<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    app: &str,
) -> bool {
    let key = app_key(app);
    // Open requests about this app, and whether each one is a revoke.
    let mut open: HashMap<&RequestId, bool> = HashMap::new();
    let mut revoked = false;
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                // As in the view's compaction: a code cell's answer and one for a process id never
                // stand for the whole conversation.
                if o.code_cell_approval.is_none()
                    && !is_ephemeral_pid_key(&key)
                    && approval_app(o, thread).is_some_and(|a| app_key(&a) == key)
                {
                    open.insert(&o.request_id, false);
                } else if revoked_app(o, thread).is_some_and(|a| app_key(&a) == key) {
                    open.insert(&o.request_id, true);
                }
            }
            LogEvent::RequestResolved(r) => match (open.remove(&r.request_id), &r.outcome) {
                (Some(true), RequestOutcome::Withdrawn) => revoked = true,
                (Some(false), RequestOutcome::AcceptForSession) => revoked = false,
                _ => {}
            },
            _ => {}
        }
    }
    revoked
}

/// Whether `run` of `thread` may use `app` without the per-app card. `None` asks for no app in
/// particular: foreground control. It decides nothing else: a Decline, excluded apps, Plan mode, pause
/// and every other guard are checked by the callers.
pub async fn is_full_access_app_run_with_views<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread: &ThreadId,
    run: &RunId,
    app: Option<&str>,
) -> bool {
    // A person's own run may also use an app the person revoked here.
    !is_under_archived_bot(host, thread)
        && (admits_any_run(host, views, thread, run, app).await
            || is_full_access_cua_run_with_views(host, views, thread, run).await)
}

/// Whether `thread` or a thread above it is one of an archived bot. Only the thread that asks counts: what a
/// bot sent before it was archived does not change the run it sent it to.
fn is_under_archived_bot<H: CuaProvenanceHost>(host: &H, thread: &ThreadId) -> bool {
    let (mut next, mut seen) = (vec![thread.clone()], HashSet::new());
    while let Some(id) = next.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(card) = host.store().card(&id) else {
            continue;
        };
        if host.is_archived_bot(&id, &card) {
            return true;
        }
        next.extend(local_links(host, &card));
    }
    false
}

/// The same whoever started `run` and whatever was steered into it. The log has to show the run, and
/// an app the person revoked asks again.
async fn admits_any_run<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread: &ThreadId,
    run: &RunId,
    app: Option<&str>,
) -> bool {
    if !is_full_access_app_thread(host, thread) {
        return false;
    }
    let (store, cached) = (host.store(), views.cloned());
    let (id, run, app) = (thread.clone(), run.clone(), app.map(str::to_owned));
    let read = tokio::task::spawn_blocking(move || {
        // None when these events do not show the run.
        let judge = |events: &[&LogEvent]| {
            let is_shown = (events.iter())
                .any(|event| matches!(event, LogEvent::RunStarted(s) if s.run_id == run));
            let is_revoked = (app.as_deref())
                .is_some_and(|app| app_is_revoked(events.iter().copied(), &id, app));
            is_shown.then_some(!is_revoked)
        };
        if let Some(views) = cached {
            let seen = views.with_events(store.as_ref(), &id, |events| judge(events));
            if let Some(admits) = seen.ok()? {
                return Some(admits);
            }
        }
        // The view may have dropped the run.
        let lines = store.read_after(&id, 0).ok()?;
        judge(&lines.iter().map(|l| &l.event).collect::<Vec<_>>())
    });
    matches!(read.await, Ok(Some(true)))
        // The mode again, after the log was read: a downgrade meanwhile brings the card back.
        && is_full_access_app_thread(host, thread)
}

/// Whether this machine vouches to another one for what `run` of `thread` launches or sends there: a
/// full-access run that no outsider is behind, or a person's own. The other machine relies on it for more
/// than computer use, so what comes in from outside still counts here.
pub async fn is_inside_full_access_run_with_views<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread: &ThreadId,
    run: &RunId,
) -> bool {
    is_inside_full_access_thread(host, thread)
        && no_outsider_behind(host, views, thread, run, Asks::Vouch).await
        // The mode again, after the logs were read.
        && is_inside_full_access_thread(host, thread)
        || is_full_access_cua_run_with_views(host, views, thread, run).await
}

/// Whether `run` of `thread` is the owner's: nobody from outside stands behind it, whatever the modes
/// of the threads are. A run the log does not show, or not completely, is not.
pub async fn is_inside_run_with_views<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread: &ThreadId,
    run: &RunId,
) -> bool {
    is_inside_thread(host, thread, Asks::Owner)
        && !host.agent_answered(thread, run)
        && no_outsider_behind(host, views, thread, run, Asks::Owner).await
}

/// Follows `run` back through any number of sends, launches and reports on this machine. The caller has
/// judged the lineage of `thread`. The walk only looks for an outsider, so a run it met already (a child
/// reporting into the run that launched it) adds nothing.
async fn no_outsider_behind<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread: &ThreadId,
    run: &RunId,
    asks: Asks,
) -> bool {
    let (store, root) = (host.store(), (thread.clone(), run.clone()));
    let (cached, wanted) = (views.cloned(), root.clone());
    // The thread that asks: through the desk's view.
    let read = tokio::task::spawn_blocking(move || {
        let (thread, run) = &wanted;
        let judge =
            |events: &[&LogEvent], whole| run_senders(events.iter().copied(), run, asks, whole);
        if let Some(views) = cached {
            let seen = views.with_events(store.as_ref(), thread, |events| judge(events, false));
            match seen.ok()? {
                Ok(senders) => return Some(senders),
                Err(false) => return None,
                // The view may have dropped what a retry repeats: the whole log decides.
                Err(true) => {}
            }
        }
        let lines = store.read_after(thread, 0).ok()?;
        judge(&lines.iter().map(|l| &l.event).collect::<Vec<_>>(), true).ok()
    })
    .await;
    let Ok(Some(senders)) = read else {
        return false;
    };
    let mut met = HashSet::from([root.clone()]);
    let mut finished = Vec::new();
    let mut logs: HashMap<ThreadId, Arc<Vec<LogLine>>> = HashMap::new();
    let mut next = Vec::new();
    let mut current = Some((root.0, senders));
    loop {
        if let Some((thread, senders)) = current.take() {
            let Some((runs, unrecorded)) = sending_runs(host, &thread, senders, asks) else {
                return false;
            };
            next.extend(runs);
            // Each of them takes a look into two logs, and a run with a wake brings those of its whole thread.
            if asks == Asks::Owner && unrecorded.len() > MAX_LINEAGE_THREADS {
                return false;
            }
            if !unrecorded.is_empty() {
                let store = host.store();
                let found = tokio::task::spawn_blocking(move || {
                    unrecorded_runs(store.as_ref(), &thread, &unrecorded)
                });
                let Ok(Some(found)) = found.await else {
                    return false;
                };
                next.extend(found);
            }
        }
        let Some(sender) = next.pop() else {
            break;
        };
        if !met.insert(sender.clone()) {
            continue;
        }
        // The lineage is judged now also for a run known from before: trust may have changed.
        if met.len() > MAX_SENDING_RUNS || !is_inside_thread(host, &sender.0, asks) {
            return false;
        }
        if asks == Asks::Owner && host.agent_answered(&sender.0, &sender.1) {
            return false;
        }
        if host.clean_runs().has(asks, &sender) {
            continue;
        }
        let (thread, run) = &sender;
        let lines = match logs.get(thread) {
            Some(lines) => lines.clone(),
            None => {
                let (store, id) = (host.store(), thread.clone());
                let read = tokio::task::spawn_blocking(move || walk_lines(store.as_ref(), &id));
                let Ok(Some(lines)) = read.await else {
                    return false;
                };
                let lines = Arc::new(lines);
                logs.insert(thread.clone(), lines.clone());
                lines
            }
        };
        let events = lines.iter().map(|l| &l.event);
        let Ok(senders) = run_senders(events, run, asks, true) else {
            return false;
        };
        let over = |l: &LogLine| matches!(&l.event, LogEvent::RunFinished(f) if f.run_id == *run);
        if lines.iter().any(over) {
            finished.push(sender.clone());
        }
        current = Some((sender.0, senders));
    }
    host.clean_runs().add(asks, finished);
    true
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A goal goes on without a message. When the owner asks in the middle of it how it goes, it is still the goal of
    /// whoever set it.
    #[test]
    fn a_question_in_a_run_does_not_hide_who_set_its_goal() {
        for (from, by, unsent) in [("user", "user", vec![]), ("system", "agent", vec!["set"])] {
            let events = json!([
                {
                    "type": "input.accepted", "inputId": "set", "clientRequestId": "set",
                    "from": {"kind": from}, "createdBy": by, "mode": "followup", "text": "/goal"
                },
                {"type": "run.started", "runId": "first", "inputIds": ["set"], "generation": 1},
                {"type": "run.started", "runId": "goal", "inputIds": [], "generation": 1},
                {
                    "type": "input.accepted", "inputId": "ask", "clientRequestId": "ask",
                    "from": {"kind": "user"}, "mode": "steer", "text": "how far?"
                },
                {"type": "input.steering", "inputId": "ask", "runId": "goal"}
            ]);
            let events: Vec<LogEvent> = serde_json::from_value(events).unwrap();
            let senders = run_senders(&events, &RunId::new("goal"), Asks::Owner, true);
            assert_eq!(senders.unwrap().unsent, unsent, "{by}");
        }
    }
}
