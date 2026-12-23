//! Carry out a person's device replacement (#7089): once this computer has joined the Hub, ask for
//! the same confirmed move a person starts in the Hub settings. That move copies the bots on demand,
//! also with standby copies off, and pins the Hub here. Peers need nothing new, so a computer on an
//! older version can be replaced too.
//!
//! Every step is read from the control record. The saved request only says what the person wants.
use super::*;
use crate::control_plane::{SetHubRequest, hub_ops};
use goat2_host_mesh::device_replacement::{self as intent, DeviceReplacementIntent, Phase};

const OTHER_HUB: &str =
    "The Hub runs on a different computer than the one being replaced, so it stays there.";
const OTHER_MOVE: &str = "Another Hub move is in progress.";
const AWAY: &str = "Waiting for the current Hub computer to come back online.";
const CALLED_OFF: &str =
    "The Hub's copy did not finish. Check the free disk space on both computers. GOAT tries again.";
const NOT_MOVED: &str = "This computer already runs the Hub, so no bots were moved. Keep the replaced computer until you no longer need its bots.";
const LEFT_BEHIND: &str = "GOAT can't confirm that the replaced computer's bots are in the Hub. Check them before you remove that computer.";
const CHANNELS: &str = "Chat channels still connect through the replaced computer and stop when it is removed. Reconnect them on this computer, then start the replacement again.";
/// How the Hub's leader refuses a move over the wire. It accepted nothing.
const DECLINED: &str = "Fleet Hub request declined";

/// Asking again. A refused move is usually only busy. One that was called off kept the bots waiting
/// for a copy that failed, so they get a longer rest.
#[derive(Debug, Default)]
pub(super) struct Attempts(std::sync::Mutex<Option<Attempt>>);

#[derive(Debug)]
struct Attempt {
    operation: String,
    asked: u32,
    again: tokio::time::Instant,
    /// The record showed this move.
    accepted: bool,
}

const CALLED_OFF_ATTEMPTS: u32 = 5;

#[derive(Debug, PartialEq, Eq)]
enum Turn {
    Ask,
    Rest,
    CalledOff,
}

impl Attempts {
    fn with<T>(&self, operation: &str, act: impl FnOnce(&mut Attempt) -> T) -> T {
        let mut slot = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if slot.as_ref().is_none_or(|a| a.operation != operation) {
            *slot = None;
        }
        act(slot.get_or_insert_with(|| Attempt {
            operation: operation.to_owned(),
            asked: 0,
            again: tokio::time::Instant::now(),
            accepted: false,
        }))
    }

    fn accepted(&self, operation: &str) {
        self.with(operation, |a| a.accepted = true);
    }

    /// The Hub could move now, and no move is on record.
    fn turn(&self, operation: &str) -> Turn {
        self.with(operation, |a| {
            let now = tokio::time::Instant::now();
            let called_off = std::mem::take(&mut a.accepted);
            if called_off {
                a.asked = a.asked.max(CALLED_OFF_ATTEMPTS);
            } else if now < a.again {
                return Turn::Rest;
            } else {
                a.asked = a.asked.saturating_add(1);
            }
            // 4 s doubling to 5 min, from 64 s after a move that was called off.
            a.again = now + Duration::from_secs((2 << a.asked.min(8)).min(300));
            if called_off {
                Turn::CalledOff
            } else {
                Turn::Ask
            }
        })
    }
}

fn saved(host: &Host) -> Result<Option<DeviceReplacementIntent>> {
    intent::load(&host.options().data_dir).map_err(|e| e.to_string())
}

/// The history this computer brings into the choice of the first shared Hub. A computer that takes
/// another one's place brings none: a first message typed on it must not make its empty Hub win and
/// leave the bots it should receive behind.
pub(super) async fn offered_rank(
    host: &Host,
    roster: BTreeMap<String, String>,
) -> Result<rank::Rank> {
    let me = host.this_machine().map(|m| m.node_id);
    let yields = saved(host).ok().flatten().is_some_and(|r| {
        r.is_active(intent::now_ms())
            && Some(&r.target_node_id) == me.as_ref()
            && (r.prefer_make_hub || r.replacing_node_id.is_some())
    });
    // One that already sealed its bots to hand them over must finish that with the rank it sealed.
    // Bots are only ever sealed behind the freeze of their writes.
    let sealed = async || {
        host.bot_runtime().bot_writes_frozen(host)
            && !formation::unsealed(host).await.unwrap_or(false)
    };
    if yields && !sealed().await {
        return Ok(rank::Rank::default());
    }
    rank::activity(host, roster).await
}

/// What this computer sees of the record and the fleet.
struct Seen<'a> {
    me: &'a str,
    /// The computers that hold this record. A reserved place is not one yet.
    members: BTreeSet<String>,
    /// The record has a leader and the Hub's computer answers.
    reachable: bool,
    /// The Hub may move here now.
    switchable: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Report(Phase, Option<&'static str>),
    Switch,
}

fn next(request: &DeviceReplacementIntent, hub: &HubState, seen: &Seen) -> Step {
    use Step::Report;
    let enrolled = seen.members.contains(seen.me) && hub.reservations.contains_key(seen.me);
    let done = || {
        let left = request.replacing_node_id.as_ref().is_some_and(|old| {
            hub.owner != *old && !hub.roster.contains_key(&intent::main_bot_key(old))
        });
        Report(Phase::Completed, left.then_some(LEFT_BEHIND))
    };
    if !request.prefer_make_hub {
        return if enrolled && hub.assignment.is_some() && hub.ready() && hub.grant.is_none() {
            done()
        } else {
            Report(Phase::EnrollingHub, None)
        };
    }
    if hub.owner == seen.me {
        if hub.pinned {
            return if hub.ready() {
                done()
            } else {
                Report(Phase::SwitchingHub, None)
            };
        }
        // A new computer first owns a record of its own. If it owns the shared one without a move,
        // nothing is left to ask for: no command moves a Hub to where it is, or pins it there. Until
        // the other computer has joined, its bots can still take the Hub and be moved from there.
        let previous = request
            .expected_previous_hub_node_id
            .as_ref()
            .or(request.replacing_node_id.as_ref());
        let joined = previous.map_or(seen.members.len() > 1, |id| seen.members.contains(id));
        return if hub.assignment.is_some() && joined && hub.grant.is_none() && hub.ready() {
            Report(Phase::Failed, Some(NOT_MOVED))
        } else {
            Report(Phase::EnrollingHub, None)
        };
    }
    let paused = (!seen.reachable).then_some(AWAY);
    if let Some(transfer) = &hub.transfer {
        return if transfer.target != seen.me {
            Report(Phase::EnrollingHub, Some(OTHER_MOVE))
        } else if hub.dirty.is_some() {
            Report(Phase::ReplicatingCopy, paused)
        } else {
            Report(Phase::SwitchingHub, paused)
        };
    }
    if !request.may_take_hub_from(&hub.owner) {
        Report(Phase::EnrollingHub, Some(OTHER_HUB))
    } else if enrolled && seen.switchable {
        Step::Switch
    } else {
        Report(Phase::EnrollingHub, paused)
    }
}

/// Whether a bot this Hub runs still talks to a chat channel through that computer. Unknown counts.
fn channels_through(host: &Host, hub: &HubState, machine: &str) -> bool {
    hub.roster.values().any(|bot| {
        archive::channels::references(host, &goat2_contracts::BotId::new(bot.clone()))
            .map_or(true, |routes| routes.values().any(|b| b.machine == machine))
    })
}

/// One pass. The caller must not hold the coordinator's transition lock, because a move that this
/// computer coordinates itself takes it.
pub(super) async fn drive(host: &Host) -> Result<()> {
    let Some(request) = saved(host)? else {
        return Ok(());
    };
    let Some(me) = host.this_machine().map(|m| m.node_id) else {
        return Ok(());
    };
    // A data folder copied to another computer does not carry the request over.
    if request.phase.is_terminal() || request.target_node_id != me {
        return Ok(());
    }
    let operation = &request.operation_id;
    let report = |phase, error: Option<&str>| {
        intent::advance(&host.options().data_dir, operation, phase, error)
            .map_err(|e| e.to_string())
    };
    let expired = request.is_expired(intent::now_ms());
    let Ok(hub) = state(host).await else {
        if expired {
            report(Phase::Failed, Some(intent::EXPIRED))?;
        }
        return Ok(());
    };
    let n = node(host)?;
    let view = n.metrics_view();
    let snapshot = voters::fleet_snapshot(host).ok();
    let seen = Seen {
        me: &me,
        reachable: view.leader.is_some()
            && snapshot
                .as_ref()
                .is_some_and(|s| hub_ops::is_machine_online(s, &hub.owner)),
        switchable: snapshot
            .as_ref()
            .is_some_and(|s| hub_ops::switch_targets(&n, s).contains(&me)),
        members: view.voters.into_iter().chain(view.learners).collect(),
    };
    let attempts = &host.bot_services().auto_hub.replacement;
    match next(&request, &hub, &seen) {
        Step::Report(Phase::Completed, None)
            if hub.owner == me
                && request
                    .replacing_node_id
                    .as_ref()
                    .is_some_and(|old| channels_through(host, &hub, old)) =>
        {
            report(Phase::Completed, Some(CHANNELS))?;
        }
        // The record finishes or calls off a move it accepted, also after the request ran out.
        Step::Report(phase, error) if !expired || phase.is_moving() || phase.is_terminal() => {
            if phase.is_moving() {
                attempts.accepted(operation);
            }
            report(phase, error)?;
        }
        _ if expired => {
            report(Phase::Failed, Some(intent::EXPIRED))?;
        }
        Step::Report(..) => {}
        Step::Switch => match attempts.turn(operation) {
            Turn::Rest => {}
            Turn::CalledOff => {
                report(Phase::EnrollingHub, Some(CALLED_OFF))?;
            }
            Turn::Ask => ask(host, &me, &request, hub, view.leading).await?,
        },
    }
    Ok(())
}

async fn ask(
    host: &Host,
    me: &str,
    request: &DeviceReplacementIntent,
    hub: HubState,
    leading: bool,
) -> Result<()> {
    let report = |phase, error: Option<&str>| {
        let dir = &host.options().data_dir;
        intent::advance(dir, &request.operation_id, phase, error).map_err(|e| e.to_string())
    };
    // Announced before it is asked for: a cancellation either comes first and prevents the move, or
    // sees that one may be under way.
    if !report(Phase::ReplicatingCopy, request.last_error.as_deref())? {
        return Ok(());
    }
    let asked = SetHubRequest {
        node_id: me.to_owned(),
        confirm_switch: true,
        confirm_takeover: false,
    };
    // Bound to the owner checked before. A Hub that moved meanwhile refuses the request.
    if let Err(reason) = switch_hub_from(host, asked, Some(hub)).await {
        // Without a clear refusal the leader may have accepted the move and only the answer is lost.
        let refused = leading || reason == DECLINED;
        let phase = if refused {
            Phase::EnrollingHub
        } else {
            Phase::ReplicatingCopy
        };
        report(phase, Some(&reason))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "replacement_tests.rs"]
pub(crate) mod tests;
