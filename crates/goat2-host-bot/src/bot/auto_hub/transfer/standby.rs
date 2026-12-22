//! Whether this owner copies its bots to standby machines in the background (a person's opt-in,
//! `hubStandbyReplication`, off by default). Off, the owner writes under its live lease alone: no
//! verified copy exists, so no other machine can take the Hub over until a person moves it.
use super::*;
use crate::api::WsHost as _;

/// How long a move whose copy keeps failing may hold bot writes before it is called off.
const MOVE_PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);
/// The same for a leader that does not own the bots: it cannot see the owner's copy fail.
const MOVE_LIMIT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// A requested move whose copy is pending: its operation, when it was first seen, and since when
/// its copy has been failing.
#[derive(Default)]
pub(super) struct Moving(Option<(String, tokio::time::Instant, Option<tokio::time::Instant>)>);

fn enabled(host: &Host) -> bool {
    host.watch_settings().borrow().hub_standby_replication
}

/// The person chose who may hold a copy and none of them is online. Only a leader hears its peers.
fn nobody_chosen(host: &Host, v: &View) -> bool {
    let settings = host.watch_settings();
    let chosen = &settings.borrow().hub_standby_machines;
    v.me == v.leader && !chosen.is_empty() && !chosen.iter().any(|id| v.online.contains(id))
}

/// No background copy may start, so no write or timer waits for one. A move the person asked for
/// and a joining machine's adoption still copy to their one target.
pub(super) fn paused(host: &Host, v: &View) -> bool {
    v.hub.ready() && v.hub.grant.is_none() && (!enabled(host) || nobody_chosen(host, v))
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

/// The coordinator's pass while no copy may start.
pub(super) async fn idle(host: &Host, v: &View) -> Outcome<()> {
    // A chosen machine that only went offline keeps its copy until the next write outdates it.
    if enabled(host)
        || v.me != v.hub.owner
        || v.me != v.leader
        || v.hub.clean.is_none()
        || v.fence.is_none()
        || active_roster(host, &v.hub).is_err()
    {
        return Ok(());
    }
    let _producer = host.roster_writer()?;
    let g = gates(host)?;
    let _admission = g.admission.lock().await;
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
        None => v.hub.clean.is_none(),
    };
    if enabled(host) && v.me == v.hub.owner && v.me != v.leader && v.hub.ready() && stale {
        call(host, v, &v.leader, Request::Reserve {}).await?;
    }
    Ok(())
}

/// A requested move copies on demand, so its target can turn out to be full or gone. Call the move
/// off instead of holding this machine's bots until that target returns.
pub(super) async fn give_up(host: &Host, v: &View, failed: bool) -> Outcome<()> {
    let g = gates(host)?;
    let pending = v
        .hub
        .transfer
        .as_ref()
        .filter(|t| t.pin && v.me == v.leader && v.hub.dirty.is_some());
    let expired = {
        let mut moving = g.moving.lock().map_err(|_| "Hub admission interrupted")?;
        let Some(t) = pending else {
            moving.0 = None;
            return Ok(());
        };
        let now = tokio::time::Instant::now();
        let (began, failing) = match moving.0.take() {
            Some((op, began, failing)) if op == t.operation => (began, failing),
            _ => (now, None),
        };
        let failing = failed.then(|| failing.unwrap_or(now));
        moving.0 = Some((t.operation.clone(), began, failing));
        failing.is_some_and(|since| now.duration_since(since) >= MOVE_PATIENCE)
            || (v.me != v.hub.owner && now.duration_since(began) >= MOVE_LIMIT)
    };
    if expired && let Some(t) = pending {
        tracing::warn!("Hub move called off, its target did not take the copy");
        cancel(host, &t.operation).await?;
    }
    Ok(())
}
