//! Whether a `FullAccess` run may use an app without the per-app approval card (owner 2026-12-26:
//! per-app computer use is always allowed in full access).
//!
//! The mode is the boundary here. A full-access run already has a shell that never asks, so it does
//! not matter whether a person, a schedule, a report or another machine started it. Everything else
//! full access lifts (foreground control, secret fill in the foreground, the control gates) keeps
//! the stricter person provenance of [super::is_full_access_cua_run_with_views].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    Actor, DeliveryOutcome, InputId, InputSource, LaunchLineageKind, LogEvent, LogLine, RequestId,
    RequestKind, RequestOrigin, RequestOutcome, RunId, RuntimeMode, ThreadCard, ThreadId,
    ThreadKind,
};

use super::{
    CuaProvenanceHost, DeskEvents, DispatchedInputRef, approval_app,
    is_full_access_cua_run_with_views, log_reads::parse_child_wake_run_id, person_facing_thread,
    provenance::resolve_durable_creation_sender_run, revoked_app,
};
use crate::cua::approvals::is_ephemeral_pid_key;
use crate::cua::manifest::app_key;
use crate::gate_log::LogViews;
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

/// Finished runs that no outsider is behind, from walks that passed. A finished run takes no more
/// input, so the next walk stops there instead of reading a long chain of reports again.
#[derive(Default)]
pub struct CleanRuns(Mutex<HashSet<(ThreadId, RunId)>>);

impl CleanRuns {
    fn has(&self, run: &(ThreadId, RunId)) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(run)
    }

    fn add(&self, runs: Vec<(ThreadId, RunId)>) {
        let mut known = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if known.len() + runs.len() > MAX_CLEAN_RUNS {
            known.clear();
        }
        known.extend(runs);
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

/// Whether the shape of `card` is one GOAT makes: a thread a person talks to, a worker with its
/// parent, or a launch. A launch from another machine (`thread.launch` or `task.create`) counts when
/// that machine vouched for the run behind it: only it can see whether an outsider was. Both
/// machines held the launch to its launcher's mode when it started.
fn has_known_origin<H: CuaProvenanceHost>(host: &H, id: &ThreadId, card: &ThreadCard) -> bool {
    match (&card.parent, &card.launched_by) {
        (None, None) => person_facing_thread(card),
        (Some(_), None) => card.kind == ThreadKind::Worker,
        (_, Some(launch)) => {
            matches!(card.kind, ThreadKind::User | ThreadKind::Worker)
                && launch.kind == LaunchLineageKind::Launch
                && !launch.thread_id.as_str().is_empty()
                && !is_channel_thread(launch.thread_id.as_str())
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
    let above = local_links(host, &card)
        .iter()
        .all(|link| whole_lineage(host, link, path, passed, allowed));
    path.pop();
    if above {
        passed.insert(thread.clone());
    }
    above
}

/// `thread` and every ancestor on this machine are full-access now, not in Plan mode and not of
/// outside origin, so a child never gets more than its parents have.
pub fn is_full_access_app_thread<H: CuaProvenanceHost>(host: &H, thread: &ThreadId) -> bool {
    whole_lineage(
        host,
        thread,
        &mut Vec::new(),
        &mut HashSet::new(),
        &|id, card| {
            card.engine.runtime_mode == RuntimeMode::FullAccess
                && !host.card_in_plan_mode(card)
                && !is_outside_card(host, id, card)
                && has_known_origin(host, id, card)
        },
    )
}

/// No outsider's thread is in the lineage of `thread`, whatever its mode: a lower thread's message or
/// report is data in a full-access run.
fn is_inside_thread<H: CuaProvenanceHost>(host: &H, thread: &ThreadId) -> bool {
    whole_lineage(
        host,
        thread,
        &mut Vec::new(),
        &mut HashSet::new(),
        &|id, card| !is_outside_card(host, id, card) && has_known_origin(host, id, card),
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

/// Refused when the log does not show `run` starting with an input, or not every input it holds.
/// `Err(true)`: these events are a view, and the whole log may still tell.
fn run_senders<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    whole: bool,
) -> Result<RunSenders, bool> {
    let mut known_runs = HashSet::new();
    let mut accepted = Vec::new();
    let mut started = false;
    let mut in_run: HashSet<InputId> = HashSet::new();
    for event in events {
        match event {
            LogEvent::InputAccepted(input) => accepted.push(input),
            LogEvent::RunStarted(s) => {
                known_runs.insert(&s.run_id);
                if s.run_id == *run {
                    started = !s.input_ids.is_empty();
                    in_run.extend(s.input_ids.iter().cloned());
                }
            }
            LogEvent::InputSteering(s) if s.run_id == *run => {
                in_run.insert(s.input_id.clone());
            }
            LogEvent::InputDelivered(d) if d.run_id == *run => {
                if matches!(
                    d.outcome,
                    DeliveryOutcome::Declined | DeliveryOutcome::Refused
                ) {
                    in_run.remove(&d.input_id);
                } else {
                    in_run.insert(d.input_id.clone());
                }
            }
            _ => {}
        }
    }
    if !started {
        return Err(false);
    }
    let by_id: HashMap<&str, &goat2_contracts::InputAccepted> = accepted
        .into_iter()
        .map(|input| (input.input_id.as_str(), input))
        .collect();
    let mut senders = RunSenders::default();
    for id in &in_run {
        let mut input = *by_id.get(id.as_str()).ok_or(false)?;
        let mut repeats = 0;
        while is_late_input(input) {
            if let Some(earlier) = continued_run(&input.client_request_id) {
                if known_runs.contains(&earlier) {
                    senders.continued.push(earlier);
                } else {
                    return Err(!whole);
                }
            }
            let Some(first) = retried_input(&input.client_request_id) else {
                break;
            };
            input = by_id.get(first).copied().ok_or(!whole)?;
            repeats += 1;
            if repeats > MAX_LINEAGE_THREADS {
                return Err(false);
            }
        }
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
    Ok(senders)
}

type ThreadRun = (ThreadId, RunId);

/// The runs on this machine behind `senders` of `thread`, and the inputs whose sending run is not recorded.
/// `None` when an outsider is among them. A report from a thread this machine does not hold comes from a
/// launch on another machine and is data, unless it names a channel conversation.
fn sending_runs<H: CuaProvenanceHost>(
    host: &H,
    thread: &ThreadId,
    senders: RunSenders,
) -> Option<(Vec<ThreadRun>, Vec<DispatchedInputRef>)> {
    if senders.from_channel
        || !senders
            .unsent
            .iter()
            .all(|key| host.vouched_remote_input(thread, key))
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
        } else if is_channel_thread(reporter.as_str()) {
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
            _ => return None,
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
/// particular: foreground control, and the vouch of a launch on another machine. It decides nothing
/// else: a Decline, excluded apps, Plan mode, pause and every other guard are checked by the callers.
pub async fn is_full_access_app_run_with_views<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread: &ThreadId,
    run: &RunId,
    app: Option<&str>,
) -> bool {
    // The stricter check knows a person's own run. That one may also use an app the person revoked
    // here, carry a channel conversation's report, or belong to a launch nobody vouched for.
    admits_unattended_run(host, views, thread, run, app).await
        || is_full_access_cua_run_with_views(host, views, thread, run).await
}

/// The same without a person behind the run: no outsider may be behind it, through any number of
/// sends, launches and reports on this machine. The walk only looks for an outsider, so a run it met
/// already (a child reporting into the run that launched it) adds nothing.
async fn admits_unattended_run<H: CuaProvenanceHost>(
    host: &H,
    views: Option<&Arc<LogViews<DeskEvents>>>,
    thread: &ThreadId,
    run: &RunId,
    app: Option<&str>,
) -> bool {
    if !is_full_access_app_thread(host, thread) {
        return false;
    }
    let (store, root) = (host.store(), (thread.clone(), run.clone()));
    let (cached, wanted) = (views.cloned(), root.clone());
    let app = app.map(str::to_owned);
    // The thread that asks: through the desk's view, with the person's revoke of the app.
    let read = tokio::task::spawn_blocking(move || {
        let (thread, run) = &wanted;
        let judge = |events: &[&LogEvent], whole| {
            if app
                .as_deref()
                .is_some_and(|app| app_is_revoked(events.iter().copied(), thread, app))
            {
                return Err(false);
            }
            run_senders(events.iter().copied(), run, whole)
        };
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
            let Some((runs, unrecorded)) = sending_runs(host, &thread, senders) else {
                return false;
            };
            next.extend(runs);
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
        if met.len() > MAX_SENDING_RUNS || !is_inside_thread(host, &sender.0) {
            return false;
        }
        if host.clean_runs().has(&sender) {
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
        let Ok(senders) = run_senders(lines.iter().map(|l| &l.event), run, true) else {
            return false;
        };
        let over = |l: &LogLine| matches!(&l.event, LogEvent::RunFinished(f) if f.run_id == *run);
        if lines.iter().any(over) {
            finished.push(sender.clone());
        }
        current = Some((sender.0, senders));
    }
    host.clean_runs().add(finished);
    // The mode again, after the logs were read: a downgrade meanwhile brings the card back.
    is_full_access_app_thread(host, thread)
}
