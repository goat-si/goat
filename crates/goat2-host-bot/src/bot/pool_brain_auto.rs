//! Automatic fleets grant authority only on the current owner. The local revocation epoch
//! prevents an in-flight quorum reply from reinstalling a permit after a freeze or retirement.
use super::*;
use crate::bot::{pool, pool_sync, pool_view};

/// Manual entries retain the original gate semantics. An auto permit is usable only on
/// the exact record and roster for which the quorum confirmed it.
#[derive(Debug, Default)]
pub(crate) struct PermitCache {
    pub(super) recorded: std::collections::HashMap<ThreadId, Option<BrainPermit>>,
    pub(super) auto: std::collections::HashMap<ThreadId, Authority>,
    revoked: bool,
    epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Authority {
    cluster: String,
    generation: u64,
    roster: u64,
    bot: String,
    epoch: u64,
}

pub(super) fn cache(host: &Host) -> std::sync::MutexGuard<'_, PermitCache> {
    host.bot_services()
        .brain_permits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn auto_enabled(host: &Host) -> bool {
    host.bot_services().pool_on.load(Ordering::Relaxed)
        && !cache(host).revoked
        && !host.bot_runtime().bot_writes_frozen(host)
}

/// Fences outstanding checks as well as permits already returned to the caller.
pub fn revoke_auto(host: &Host) {
    let mut permits = cache(host);
    permits.revoked = true;
    permits.epoch = permits.epoch.wrapping_add(1);
    permits.recorded.clear();
    permits.auto.clear();
    set_held(host, None);
    *host
        .bot_services()
        .brain_takeover
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    drop(permits);
    pool_view::set_brain(host, None);
    host.notify_host_status();
}

pub fn resume_auto(host: &Host) {
    let mut permits = cache(host);
    if permits.revoked {
        set_held(host, None);
        permits.revoked = false;
        drop(permits);
        host.bot_services().proactive.wake.notify_one();
        host.notify_host_status();
    }
}

fn authority(host: &Host, bot: &BotProfile, machine: &str, fence: u64) -> Option<Authority> {
    let cp = host.control_plane();
    if !cp.is_active()
        || !cp.is_auto()
        || !auto_enabled(host)
        || bot.archived_at.is_some()
        || pool_sync::is_standin(&bot.bot_id)
    {
        return None;
    }
    let epoch = cache(host).epoch;
    let node = cp.node()?;
    if !node.pool_enabled() || node.superseded().borrow().is_some() {
        return None;
    }
    let view = node.metrics_view();
    if view.role != Some(goat2_control::status::MemberRole::Voter)
        || view.leader.is_none()
        || (view.leading && !view.quorum_fresh)
    {
        return None;
    }
    node.try_read(|s| {
        let main = pool::applied_main(s)?;
        let hub = s.hub.as_ref()?;
        let lease = s.pool.brain_lease.as_ref()?;
        if main.machine != machine
            || s.pool_is_worker(machine)
            || hub.reservations.get(machine) != Some(&node.id())
            || !hub.roster.values().any(|id| id == bot.bot_id.as_str())
            || (main.bot_id == bot.bot_id.as_str()) != (bot.role == BotRole::Main)
            || lease.holder_machine != machine
            || lease.fence != fence
            || !lease.live_at(now_ms())
            || s.lineage != *node.lineage()
        {
            return None;
        }
        Some(Authority {
            cluster: s.lineage.id.clone(),
            generation: hub.generation,
            roster: hub.roster_revision,
            bot: bot.bot_id.to_string(),
            epoch,
        })
    })?
}

pub(super) fn valid(host: &Host, thread: &ThreadId, permit: &BrainPermit) -> bool {
    let Some(bot) = main_bot_of(host, thread) else {
        return false;
    };
    let Some(lease) = held(host).filter(|l| l.fence == permit.fence) else {
        return false;
    };
    let Some(stamp) = authority(host, &bot, &lease.machine, permit.fence) else {
        return false;
    };
    let permits = cache(host);
    !permits.revoked
        && permits.auto.get(thread) == Some(&stamp)
        && permits.recorded.get(thread) == Some(&Some(*permit))
}

pub(super) async fn check(
    host: &Host,
    thread: &ThreadId,
    bot: &BotProfile,
) -> Result<(), BrainRefusal> {
    let stale = || BrainRefusal::Stale { holder: None };
    let journal = read_journal(&host.options().data_dir)
        .map_err(|e| BrainRefusal::Unconfirmed(e.to_string()))?;
    let machine = journal.machine.as_deref().ok_or_else(stale)?;
    if !journal.enrolled
        || journal.local_main != LocalMain::Kept
        || journal.role != PoolRole::Desktop
        || journal.main.as_ref().is_none_or(|m| m.machine != machine)
    {
        return Err(stale());
    }
    let mapped = pool::mapped_main(host).ok_or_else(stale)?;
    if journal
        .main
        .as_ref()
        .is_none_or(|m| m.bot_id != mapped.bot_id.as_str())
    {
        return Err(stale());
    }
    let lease = held(host).ok_or_else(stale)?;
    if lease.machine != machine {
        return Err(stale());
    }
    let stamp = authority(host, bot, machine, lease.fence).ok_or_else(stale)?;
    if reusable_permit(host, thread, machine).is_some() {
        return Ok(());
    }
    let node = host.control_plane().node().ok_or_else(stale)?;
    let permit = gate(host, &NodeBrain(node), machine).await?;
    let fresh = main_bot_of(host, thread).ok_or_else(stale)?;
    if permit.fence != lease.fence
        || authority(host, &fresh, machine, permit.fence).as_ref() != Some(&stamp)
    {
        return Err(stale());
    }
    let mut permits = cache(host);
    if permits.revoked || permits.epoch != stamp.epoch {
        return Err(stale());
    }
    permits.auto.insert(thread.clone(), stamp);
    permits.recorded.insert(thread.clone(), Some(permit));
    Ok(())
}

pub(super) fn accepts_peer(host: &Host, fence: &PeerBrainFence) -> Option<Authority> {
    if !auto_enabled(host) {
        return None;
    }
    let epoch = cache(host).epoch;
    let cp = host.control_plane();
    if !cp.is_active() {
        return None;
    }
    let node = cp.node()?;
    if !node.pool_enabled() || node.superseded().borrow().is_some() {
        return None;
    }
    node.try_read(|s| {
        let main = pool::applied_main(s)?;
        let hub = s.hub.as_ref()?;
        (main.machine == fence.machine
            && !s.pool_is_worker(&fence.machine)
            && hub.reservations.values().any(|id| *id == node.id())
            && hub.roster.values().any(|id| id == &fence.bot_id)
            && fence.bot_id != pool_sync::STANDIN_BOT_ID
            && s.lineage == *node.lineage())
        .then(|| Authority {
            cluster: s.lineage.id.clone(),
            generation: hub.generation,
            roster: hub.roster_revision,
            bot: fence.bot_id.clone(),
            epoch,
        })
    })?
}

pub(crate) async fn keep(host: &Host, node: Arc<ControlNode>) {
    let _join = host.bot_services().pool_join.lock().await;
    let cp = host.control_plane();
    if !cp.is_active()
        || cp
            .node()
            .is_none_or(|current| !Arc::ptr_eq(&current, &node))
        || !auto_enabled(host)
    {
        set_held(host, None);
        return;
    }
    let Ok(journal) = read_journal(&host.options().data_dir) else {
        set_held(host, None);
        return;
    };
    let Some(machine) = journal.machine.clone() else {
        set_held(host, None);
        return;
    };
    let epoch = cache(host).epoch;
    let eligible = journal.enrolled
        && journal.role == PoolRole::Desktop
        && journal.local_main == LocalMain::Kept
        && node.metrics_view().role == Some(goat2_control::status::MemberRole::Voter)
        && pool::mapped_main(host).is_some_and(|b| {
            journal
                .main
                .as_ref()
                .is_some_and(|m| m.machine == machine && m.bot_id == b.bot_id.as_str())
        });
    if eligible {
        let was_held = held(host).is_some();
        let me = BrainCtx {
            machine: machine.clone(),
            node: node.id(),
            role: PoolRole::Desktop,
        };
        if let Err(err) =
            keep_once(host, &NodeBrain(node.clone()), &me, now_ms(), &Instant::now).await
        {
            tracing::debug!(target:"goat2_host_core::bot::pool_brain", %err, "automatic Pool brain unavailable");
            set_held(host, None);
        }
        let changed = cache(host).epoch != epoch;
        if changed || !auto_enabled(host) {
            set_held(host, None);
            return;
        }
        if !was_held && held(host).is_some() {
            host.bot_services().proactive.wake.notify_one();
        }
    } else {
        set_held(host, None);
    }
    pool_view::refresh_brain(host, &node, &machine, true).await;
}

#[cfg(test)]
pub(crate) fn expire_permit(host: &Host, thread: &ThreadId) -> bool {
    let mut cache = cache(host);
    if let Some(Some(permit)) = cache.recorded.get_mut(thread) {
        permit.until_wall_ms = 0;
        return true;
    }
    false
}
