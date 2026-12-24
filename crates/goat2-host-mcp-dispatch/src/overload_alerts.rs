//! Tells a coordinator (a thread with a running turn and active children) when its machine, or the machine
//! of one of its children, becomes critically overloaded, so it stops sending work there before the machine
//! stalls. When to tell is goat2_fleet::overload_alert; this is what the host sees and how the alert goes in.
//!
//! An alert only steers into a turn that is running now. It never starts one: an idle thread sends no work,
//! and a new run is the last thing a full machine needs. A thread that cannot take it now (idle, held, waiting
//! on a person, on an engine that does not steer) is asked again on the next pass while the overload lasts.
//! Bots are left out: they take no steer from the host, so an alert would become a turn of its own.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use goat2_contracts::{
    FleetLiveHeadStatus, FleetMachine, HostPressure, HostPressureLevel, HostPressureReasonLevel,
    HostPressureSignal, MachineState, ThreadCard, ThreadId, ThreadKind, ThreadStatus,
};
use goat2_fleet::overload_alert::{Coordinator, DueAlert, OverloadAlerts};
use goat2_host_ports::thread_rules::{BOARD_WAKE_TEXT_PREFIX, is_followup_barrier};

use crate::core::Host;
use crate::core::actor::{Msg, NewInput};

/// Longest pause between passes; a pressure reading of this machine starts one at once.
const TICK: Duration = Duration::from_secs(10);
/// How long one thread may take to accept an alert.
const DELIVERY_WAIT: Duration = Duration::from_secs(10);
/// This machine among the machines of a pass. No device id has this form.
const HERE: &str = "local";
/// A machine name longer than this is shown by its id.
const NAME_MAX_CHARS: usize = 40;

/// A machine that is critically overloaded now.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Overloaded {
    label: String,
    signals: Vec<&'static str>,
}

/// What one pass goes by.
#[derive(Debug, Default)]
struct View {
    overloaded: BTreeMap<String, Overloaded>,
    /// What each other machine runs now, where this machine sees it live.
    running_there: HashMap<String, RunningThere>,
}

#[derive(Debug, Default)]
struct RunningThere {
    threads: HashSet<String>,
    /// False when the machine runs more threads than it names.
    complete: bool,
}

/// Host start: a pass on every pressure reading and every [TICK].
pub fn start(host: &Host) {
    let weak = host.downgrade();
    let mut pressure = host.watch_pressure();
    let task = tokio::spawn(async move {
        let began = Instant::now();
        // Request ids are unique to this start, so an alert is written once and never mistaken for an old one.
        let start_id = uuid::Uuid::new_v4().simple().to_string();
        let mut alerts = OverloadAlerts::default();
        loop {
            tokio::select! {
                _ = tokio::time::sleep(TICK) => {}
                changed = pressure.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
            let Some(host) = weak.upgrade() else { return };
            if host.is_shutting_down() {
                return;
            }
            let now = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
            pass(&host, &mut alerts, &look(&host), &start_id, now).await;
        }
    });
    host.track(&task);
}

/// This machine's own reading, and those of the machines it sees live. An old reading of a machine that went
/// quiet says nothing about it now, so it counts as not overloaded.
fn look(host: &Host) -> View {
    let mut view = View::default();
    if let Some(here) = overloaded(&host.pressure().to_contract().0, "this machine", HERE) {
        view.overloaded.insert(HERE.to_owned(), here);
    }
    let links = host.mesh_state().pen_links_expect();
    for machine in links.map(|l| l.fleet_machines()).unwrap_or_default() {
        see(&mut view, &machine);
    }
    view
}

fn see(view: &mut View, machine: &FleetMachine) {
    if machine.status.state != MachineState::Online || machine.cached == Some(true) {
        return;
    }
    let id = &machine.status.machine.node_id;
    if let Some(sample) = &machine.sample
        && let Some(there) = overloaded(&sample.pressure, &machine.status.machine.name, id)
    {
        view.overloaded.insert(id.clone(), there);
    }
    if let Some(live) = &machine.live_heads {
        let running = (live.heads.iter())
            .filter(|h| h.status == FleetLiveHeadStatus::Running)
            .map(|h| h.thread_id.clone());
        let running = RunningThere {
            threads: running.collect(),
            complete: live.overflow == 0,
        };
        view.running_there.insert(id.clone(), running);
    }
}

fn overloaded(pressure: &HostPressure, name: &str, id: &str) -> Option<Overloaded> {
    (pressure.level == HostPressureLevel::Critical).then(|| {
        // Another machine writes its reasons' text, so only the kinds of signal are named, in fixed words.
        let mut signals: Vec<&'static str> = pressure
            .reasons
            .iter()
            .filter(|r| r.level == HostPressureReasonLevel::Critical)
            .filter_map(|r| match r.signal {
                HostPressureSignal::Load => Some("load"),
                HostPressureSignal::Cpu => Some("cpu"),
                HostPressureSignal::Memory => Some("memory"),
                HostPressureSignal::Disk => Some("disk"),
                HostPressureSignal::Thermal => Some("temperature"),
                HostPressureSignal::EventLoop => Some("slow host"),
                HostPressureSignal::Unknown(_) => None,
            })
            .collect();
        signals.sort_unstable();
        signals.dedup();
        Overloaded {
            label: label(name, id),
            signals,
        }
    })
}

/// How the alert names a machine. A name is chosen on the other machine: one with anything but letters,
/// digits, spaces and `-_.` in it, or a long one, is replaced by the id.
fn label(name: &str, id: &str) -> String {
    if id == HERE {
        return name.to_owned();
    }
    let plain = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.');
    let id: String = id.chars().filter(|c| plain(*c)).take(64).collect();
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_MAX_CHARS || !name.chars().all(plain) {
        format!("machine {id}")
    } else {
        format!("machine \"{name}\" (host {id})")
    }
}

async fn pass(host: &Host, alerts: &mut OverloadAlerts, view: &View, start_id: &str, now: u64) {
    alerts.observe(&view.overloaded.keys().cloned().collect(), now);
    if !alerts.any_held(now) {
        return;
    }
    let due = alerts.due(&coordinators(host, view), now);
    let sent = futures_util::future::join_all(due.iter().map(|alert| async move {
        let thread = ThreadId::new(alert.thread_id.clone());
        // Again right before it goes in: a turn that ended meanwhile must not be followed by a new one.
        host.store()
            .card(&thread)
            .is_some_and(|card| takes_alert(host, &card))
            && deliver(
                host,
                &thread,
                text(alert, view),
                request_id(alert, start_id),
            )
            .await
    }))
    .await;
    for (alert, sent) in due.iter().zip(sent) {
        if sent {
            alerts.delivered(alert, now);
        }
    }
}

/// The threads to tell: a turn runs that takes an alert now, and a child is active here or elsewhere.
fn coordinators(host: &Host, view: &View) -> Vec<Coordinator> {
    let (launched_here, elsewhere) = launches(host);
    let mut running = Vec::new();
    let mut machines: HashMap<ThreadId, BTreeSet<String>> = HashMap::new();
    host.store().any_card(&mut |card| {
        if card.status == ThreadStatus::Running {
            running.push(card.clone());
        }
        if matches!(card.status, ThreadStatus::Running | ThreadStatus::Queued) {
            let parent = card.parent.as_ref().map(|p| &p.thread_id);
            for owner in parent.into_iter().chain(launched_here.get(&card.id)) {
                machines
                    .entry(owner.clone())
                    .or_default()
                    .insert(HERE.to_owned());
            }
        }
        false
    });
    for child in elsewhere {
        // What the machine shows live decides; without that, whether the result is still owed.
        let active = match (view.running_there.get(&child.machine), &child.thread) {
            (Some(running), Some(thread)) => {
                running.threads.contains(thread.as_str()) || (!running.complete && child.owed)
            }
            _ => child.owed,
        };
        if active {
            let of = machines.entry(child.owner).or_default();
            of.extend([HERE.to_owned(), child.machine]);
        }
    }
    running
        .into_iter()
        .filter_map(|card| {
            let machines = machines.remove(&card.id)?;
            takes_alert(host, &card).then(|| Coordinator {
                thread_id: card.id.to_string(),
                machines,
            })
        })
        .collect()
}

/// A thread launched on another machine.
struct Elsewhere {
    owner: ThreadId,
    machine: String,
    thread: Option<ThreadId>,
    /// Its result has not reached `owner` yet.
    owed: bool,
}

/// The launches of this machine's threads: here (child to launcher) and elsewhere. Copied out, so the
/// dispatch lock is never held together with the store's.
fn launches(host: &Host) -> (HashMap<ThreadId, ThreadId>, Vec<Elsewhere>) {
    let now = goat2_engine_api::time::now_ms();
    let service = host.remote_dispatch();
    let state = service.state.lock().unwrap_or_else(|p| p.into_inner());
    let here = state
        .persisted
        .local_launches
        .values()
        .map(|l| (l.thread_id.clone(), l.launcher_thread_id.clone()))
        .collect();
    let elsewhere = state
        .persisted
        .dispatched
        .iter()
        .filter_map(|(correlation, d)| {
            Some(Elsewhere {
                owner: d.origin_thread_id.clone(),
                machine: d.remote_device_id.clone()?,
                thread: d.remote_thread_id.clone(),
                owed: state
                    .persisted
                    .awaited_results
                    .get(correlation)
                    .is_some_and(|a| a.settled_seq.is_none() && a.counts(now)),
            })
        })
        .collect();
    (here, elsewhere)
}

/// Whether an alert would be steered into the thread's running turn now, the conditions of the actor's own
/// board wakes: anything else would queue it, and a queued input starts a run.
fn takes_alert(host: &Host, card: &ThreadCard) -> bool {
    card.kind != ThreadKind::Bot
        && card.bot_id.is_none()
        && host.runtime_of(&card.id).is_some_and(|rt| {
            rt.active_run.is_some()
                && rt.session_alive
                && !rt.stopping
                && rt.screen_turn_id.as_ref().is_some_and(|id| !id.is_empty())
        })
        && crate::bot::engine_steers(host, card)
        && !host.is_queue_held(&card.id)
        && host.store().fold(&card.id).is_some_and(|fold| {
            fold.open_requests.is_empty() && !fold.queued_inputs.iter().any(is_followup_barrier)
        })
}

/// The board wake prefix marks it as written by the host: should the turn end in the instant between the
/// check and the actor, the alert waits as an automatic wake and holds up no message queued after it.
fn text(alert: &DueAlert, view: &View) -> String {
    let machines: Vec<String> = alert
        .machines
        .iter()
        .filter_map(|(id, _)| view.overloaded.get(id))
        .map(|m| match m.signals.as_slice() {
            [] => m.label.clone(),
            signals => format!("{} [{}]", m.label, signals.join(", ")),
        })
        .collect();
    format!(
        "{}Host overload: critical on {}. Start no more builds, tests or threads there until it recovers. host.status with compact:true shows which hosts are free. Sent once per overload; no reply needed.",
        BOARD_WAKE_TEXT_PREFIX,
        machines.join("; "),
    )
}

/// The same alert keeps its id when its delivery is tried again, so it is written at most once.
fn request_id(alert: &DueAlert, start_id: &str) -> String {
    let machines: Vec<String> = alert
        .machines
        .iter()
        .map(|(machine, stretch)| format!("{machine}@{stretch}"))
        .collect();
    format!("host-overload:{start_id}:{}", machines.join(","))
}

async fn deliver(host: &Host, thread: &ThreadId, text: String, request_id: String) -> bool {
    let input = NewInput {
        creation_source: Some(goat2_contracts::CreationSource::Server),
        ..NewInput::system(text, request_id)
    };
    let asked =
        crate::core::commands::ask(host, thread, |reply| Msg::BoardWake(input, true, reply));
    match tokio::time::timeout(DELIVERY_WAIT, asked).await {
        Ok(Ok(_)) => true,
        Ok(Err(refused)) => {
            tracing::debug!(%thread, reason = %refused.message, "overload alert refused");
            false
        }
        Err(_) => {
            tracing::debug!(%thread, "overload alert not taken in time");
            false
        }
    }
}

#[cfg(test)]
#[path = "overload_alerts_tests.rs"]
mod tests;
