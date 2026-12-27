//! Whether this owner copies its bots to standby machines in the background (a person's opt-in,
//! `hubStandbyReplication`, off by default). Off, the owner writes under its live lease alone: no
//! verified copy exists, so no other machine can take the Hub over until a person moves it.
use super::*;
use crate::api::WsHost as _;

/// How long a move a person asked for may keep failing and hold bot writes before it is called off.
const MOVE_PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);
/// The same for a leader that does not own the bots: it cannot see the owner's copy fail.
const MOVE_LIMIT: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// The same for a joining machine whose bots the Hub is to take over. Calling that off gives up its
/// history for the fleet, so a machine that only restarts or sleeps for a moment gets longer.
const ADOPTION_PATIENCE: std::time::Duration = MOVE_LIMIT;

/// A move that is not committed yet: its operation, when it was first seen, and since when it has
/// been failing.
type Moving = (String, tokio::time::Instant, Option<tokio::time::Instant>);

/// What the coordinator remembers between its passes.
#[derive(Debug, Default)]
pub(in crate::bot::auto_hub) struct Standby {
    moving: Mutex<Option<Moving>>,
    /// Copies are on, but no machine the person chose answered at the last pass.
    silent: std::sync::atomic::AtomicBool,
}

impl Standby {
    /// This owner keeps no copy now, so an acknowledgment has none to wait for.
    pub(in crate::bot::auto_hub) fn none_kept(&self, host: &Host) -> bool {
        !enabled(host) || self.silent.load(std::sync::atomic::Ordering::Relaxed)
    }
}

fn memory(host: &Host) -> &Standby {
    &host.bot_services().auto_hub.standby
}

fn enabled(host: &Host) -> bool {
    host.watch_settings().borrow().hub_standby_replication
}

/// The chosen machines other than the owner. None while GOAT chooses.
pub(super) fn chosen(host: &Host, v: &View) -> Option<Vec<String>> {
    if !enabled(host) {
        return None;
    }
    let mut ids = host.watch_settings().borrow().hub_standby_machines.clone();
    if ids.is_empty() {
        return None;
    }
    ids.retain(|id| id != &v.hub.owner);
    Some(ids)
}

/// The person chose who may hold a copy and none of them is reachable. A leader hears its peers. A
/// machine that is only taking the last entries still counts, so a write does not drop its copy.
fn nobody_chosen(host: &Host, v: &View) -> bool {
    if v.me == v.leader {
        return chosen(host, v).is_some_and(|ids| !ids.iter().any(|id| v.heard.contains(id)));
    }
    memory(host)
        .silent
        .load(std::sync::atomic::Ordering::Relaxed)
}

/// The chosen machines that answer, asked by an owner that does not lead and so hears no peers.
pub(super) async fn answering(host: &Host, v: &View) -> BTreeSet<String> {
    let budget = std::time::Duration::from_millis(v.node.raft().config().election_timeout_max);
    let ids = chosen(host, v).unwrap_or_default().into_iter();
    let asked = ids.map(|id| async move {
        let reply = tokio::time::timeout(budget, call(host, v, &id, Request::Probe {})).await;
        reply.is_ok_and(|reply| reply.is_ok()).then_some(id)
    });
    let answers = futures_util::future::join_all(asked).await;
    answers.into_iter().flatten().collect()
}

/// Note at each pass whether any chosen machine answers. An owner that does not lead asks them.
pub(super) async fn look(host: &Host, v: &View) {
    if v.me != v.hub.owner {
        return;
    }
    let silent = match chosen(host, v) {
        None => false,
        Some(_) if v.me == v.leader => nobody_chosen(host, v),
        Some(_) => answering(host, v).await.is_empty(),
    };
    memory(host)
        .silent
        .store(silent, std::sync::atomic::Ordering::Relaxed);
}

/// No background copy may start, so no write or timer waits for one. A move the person asked for
/// and a joining machine's adoption still copy to their one target.
pub(super) fn paused(host: &Host, v: &View) -> bool {
    v.hub.ready() && v.hub.grant.is_none() && (!enabled(host) || nobody_chosen(host, v))
}

/// Returns once the person turns copies off, so a copy under way ends with its locks instead of
/// holding every roster edit and timer until its receivers answer (#7510). Never for a move or an
/// adoption, which copy with the setting off too. One that starts after `v` was read reserves a
/// revision for its own target, so the copy that ends here was not its copy.
pub(super) async fn turned_off(host: &Host, v: &View) {
    let mut settings = host.watch_settings();
    if !v.hub.ready()
        || v.hub.grant.is_some()
        || settings
            .wait_for(|s| !s.hub_standby_replication)
            .await
            .is_err()
    {
        std::future::pending::<()>().await;
    }
}

/// Whether the person lets this machine hold a copy. An empty list lets GOAT choose.
pub(super) fn receives(host: &Host, v: &View, peer: &str) -> bool {
    let settings = host.watch_settings();
    let settings = settings.borrow();
    if !settings.hub_standby_replication {
        return v.hub.grant.as_ref().is_none_or(|g| g.machine == peer);
    }
    settings.hub_standby_machines.is_empty()
        || settings.hub_standby_machines.iter().any(|id| id == peer)
        || v.hub.transfer.as_ref().is_some_and(|t| t.target == peer)
        || v.hub.grant.as_ref().is_some_and(|g| g.machine == peer)
}

/// How many computers besides the owner hold a Hub copy. With the owner they are a majority of
/// the voters, so any majority left without the owner still includes a holder.
pub(super) fn standby_count(v: &View) -> usize {
    (v.voters.len() / 2).max(1)
}

/// Candidates for the Hub copy, best first: a joining machine's adoption, then online before offline, voters before learners, then a
/// computer that already holds or awaits the copy, so it does not move without a reason. Only the
/// leader knows who is online; elsewhere this starts with the leader and the other voters.
pub(super) fn ranked<'a>(v: &View, from: &'a BTreeSet<String>) -> Vec<&'a String> {
    let holds = |m: &String| {
        v.hub.copies().iter().any(|r| &r.replica == m)
            || v.hub.dirty.as_ref().is_some_and(|d| d.replicas.contains(m))
    };
    let mut ranked: Vec<_> = from.iter().filter(|m| **m != v.hub.owner).collect();
    let online = |m: &String| v.online.contains(m) || *m == v.leader;
    // Stable: equals keep the set's name order.
    let joins = |m: &String| v.hub.grant.as_ref().is_some_and(|g| &g.machine == m);
    ranked.sort_by_key(|m| (!joins(m), !online(m), !v.voters.contains(*m), !holds(m)));
    ranked
}

/// The computers that should hold the Hub copy, chosen from these. A person's own list
/// (hubStandbyMachines) is taken whole. Without one, GOAT chooses as many as the quorum needs. Only
/// the owner knows that list.
pub(super) fn standbys(host: &Host, v: &View, from: &BTreeSet<String>) -> BTreeSet<String> {
    let owner = v.me == v.hub.owner;
    let allowed = |m: &&String| !owner || receives(host, v, m);
    let count = if owner && chosen(host, v).is_some() {
        usize::MAX
    } else {
        standby_count(v)
    };
    let chosen = ranked(v, from).into_iter().filter(allowed).take(count);
    chosen.cloned().collect()
}

/// Prove the owner's lease at the quorum. With nothing certified there is nothing to invalidate.
pub(super) async fn lease(host: &Host, v: &View) -> Outcome<()> {
    let fence = v.fence.ok_or("Hub needs a live lease")?;
    if v.me == v.leader {
        v.require_leader()?;
        live(v, fence).await
    } else {
        // A follower may lag behind a committed move, so it reads again after the ordered check.
        confirmed_owner(host, v).await.map(drop)
    }
}

/// Withdraw a verified copy the owner will no longer keep current. Publishing the same roster
/// clears the receipts without sending anything.
pub(super) async fn withdraw(v: &View) -> Outcome<()> {
    v.apply(HubCommand::Roster {
        generation: v.hub.generation,
        roster_revision: v.hub.roster_revision,
        roster: v.hub.roster.clone(),
    })
    .await
}

/// Let go of a revision that still waits for a copy while copies are off (#7510): nothing will
/// make that copy, and until the revision ends no roster edit can be published. Returns the record
/// as it is then, unchanged where this owner may not end the revision. The caller holds admission.
pub(super) async fn release(host: &Host, v: View) -> Outcome<View> {
    if enabled(host)
        || !v.hub.ready()
        || v.hub.grant.is_some()
        || v.hub.dirty.is_none()
        || v.me != v.hub.owner
        || v.me != v.leader
    {
        return Ok(v);
    }
    if let Err(reason) = end_uncopied(host, &v).await {
        tracing::debug!(%reason, revision = v.hub.revision, "waiting Hub revision not released");
    }
    View::read(host).await
}

async fn end_uncopied(host: &Host, v: &View) -> Outcome<()> {
    // The receipts must name current members under the live lease.
    let dirty = local_reservation(host, v, false)?;
    require(!dirty.replicas.is_empty(), "no member can be named")?;
    let renewed;
    let v = if v.hub.dirty.as_ref() == Some(&dirty) {
        v
    } else {
        v.apply(HubCommand::Dirty { dirty }).await?;
        renewed = View::read(host).await?;
        &renewed
    };
    let waiting = v.hub.dirty.as_ref().ok_or("Hub revision changed")?;
    let none = |replica| expected(v, replica, HUB_NO_COPY_DIGEST);
    let receipts = waiting.replicas.iter().map(|r| none(r));
    let receipts = receipts.collect::<Outcome<_>>()?;
    v.apply(HubCommand::Clean {
        clean: HubClean { receipts },
    })
    .await?;
    // An unfinished roster edit is bound to this roster revision. Its own publication clears them.
    if active_roster(host, &v.hub).is_ok() {
        withdraw(&View::read(host).await?).await?;
    }
    Ok(())
}

/// The coordinator's pass while no copy may start.
pub(super) async fn idle(host: &Host, v: &View) -> Outcome<()> {
    // A chosen machine that only went offline keeps its copy until the next write outdates it.
    if enabled(host)
        || v.me != v.hub.owner
        || v.me != v.leader
        || (v.hub.clean.is_none() && v.hub.dirty.is_none())
        || v.fence.is_none()
    {
        return Ok(());
    }
    let _producer = host.roster_writer()?;
    let g = gates(host)?;
    let _admission = g.admission.lock().await;
    if v.hub.dirty.is_some() {
        return release(host, View::read(host).await?).await.map(drop);
    }
    if active_roster(host, &v.hub).is_err() {
        return Ok(());
    }
    let _drained = g.drain()?;
    let now = View::read(host).await?;
    if now.hub != v.hub || !paused(host, &now) {
        return Ok(());
    }
    withdraw(&now).await
}

/// An owner that does not lead asks the leader to open the revision its next copy needs. The
/// leader cannot see this machine's setting.
pub(super) async fn request(host: &Host, v: &View) -> Outcome<()> {
    let stale = match &v.hub.dirty {
        Some(dirty) => Some(dirty.fence) != v.fence,
        None => v.hub.copies().is_empty(),
    };
    if enabled(host) && v.me == v.hub.owner && v.me != v.leader && v.hub.ready() && stale {
        call(host, v, &v.leader, Request::Reserve {}).await?;
    }
    Ok(())
}

fn out_of_patience(pin: bool, failing: Option<std::time::Duration>) -> bool {
    let patience = if pin {
        MOVE_PATIENCE
    } else {
        ADOPTION_PATIENCE
    };
    failing.is_some_and(|failing| failing >= patience)
}

/// The move is not failing now: it went on, or it waits for the owner's lease to end.
pub(super) fn went_on(host: &Host) {
    let mut moving = memory(host)
        .moving
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, _, failing)) = moving.as_mut() {
        *failing = None;
    }
}

/// Whether the move `operation` can still be called off without leaving nobody able to write: this
/// machine leads, the record still waits for that move, and the voters are neither changing nor
/// already without the Hub's owner. The caller holds the coordinator's transition lock, as every
/// voter change does, so this stays true until its abort.
async fn may_call_off(host: &Host, operation: &str) -> Outcome<bool> {
    let now = View::read(host).await?;
    now.require_leader()?;
    let pending = now.hub.transfer.as_ref();
    Ok(!now.node.voters_changing()
        && now.voters.contains(&now.hub.owner)
        && pending.is_some_and(|t| t.operation == operation))
}

/// A requested move copies on demand, so its target can turn out to be full or gone, and it can
/// disappear after it confirmed its copy. Call the move off instead of holding this machine's bots
/// until that target returns.
pub(super) async fn give_up(host: &Host, v: &View, failed: bool) -> Outcome<()> {
    let pending = v.hub.transfer.as_ref().filter(|_| v.me == v.leader);
    let expired = {
        let mut moving = memory(host)
            .moving
            .lock()
            .map_err(|_| "Hub admission interrupted")?;
        let Some(t) = pending else {
            *moving = None;
            return Ok(());
        };
        let now = tokio::time::Instant::now();
        let (began, failing) = match moving.take() {
            Some((op, began, failing)) if op == t.operation => (began, failing),
            _ => (now, None),
        };
        let failing = failed.then(|| failing.unwrap_or(now));
        *moving = Some((t.operation.clone(), began, failing));
        out_of_patience(t.pin, failing.map(|since| now.duration_since(since)))
            || (v.me != v.hub.owner && now.duration_since(began) >= MOVE_LIMIT)
    };
    if expired
        && let Some(t) = pending
        && may_call_off(host, &t.operation).await?
    {
        tracing::warn!(target_machine = %t.target, adoption = !t.pin, "Hub move called off, its target stopped answering");
        cancel(host, &t.operation).await?;
    }
    Ok(())
}

/// Tests: the pending move has been failing for `since` already.
#[cfg(test)]
pub(in crate::bot::auto_hub) fn failing_since(host: &Host, since: std::time::Duration) {
    let mut moving = memory(host).moving.lock().unwrap();
    let (_, _, failing) = moving.as_mut().expect("a pending move");
    *failing = Some(tokio::time::Instant::now().checked_sub(since).unwrap());
}

#[cfg(test)]
#[test]
fn a_failing_move_is_called_off_at_its_limit_and_not_before() {
    let seconds = |s| Some(std::time::Duration::from_secs(s));
    for (pin, limit) in [(true, 60), (false, 15 * 60)] {
        assert!(!out_of_patience(pin, None));
        assert!(!out_of_patience(pin, seconds(limit - 1)));
        assert!(out_of_patience(pin, seconds(limit)));
    }
}
