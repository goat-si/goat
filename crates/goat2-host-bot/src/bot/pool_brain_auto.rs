//! Automatic fleets grant authority only on the current owner. The local revocation epoch
//! prevents an in-flight quorum reply from reinstalling a permit after a freeze or retirement.
use super::*;
use crate::bot::{pool, pool_sync, pool_view};
use goat2_host_ports::bot::brain_fence::{HUB_NO_ANSWER, HUB_NO_LEADER};

/// Manual entries retain the original gate semantics. An auto permit is usable only on
/// the exact record and roster for which the quorum confirmed it.
#[derive(Debug, Default)]
pub(crate) struct PermitCache {
    pub(super) recorded: std::collections::HashMap<ThreadId, Option<BrainPermit>>,
    pub(super) auto: std::collections::HashMap<ThreadId, Authority>,
    revoked: bool,
    pub(super) epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Authority {
    cluster: String,
    generation: u64,
    roster: u64,
    bot: String,
    main: pool::MainRef,
    epoch: u64,
}

pub(super) fn cache(host: &Host) -> std::sync::MutexGuard<'_, PermitCache> {
    host.bot_services()
        .brain_permits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn grant_guard(
    host: &Host,
    epoch: u64,
) -> Result<std::sync::MutexGuard<'_, PermitCache>, String> {
    let permits = cache(host);
    if permits.revoked || permits.epoch != epoch {
        return Err("Hub authority was revoked during renewal".into());
    }
    Ok(permits)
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

/// A retry decision is made here, before any refusal is rendered for a client.
#[derive(Debug)]
enum Gap {
    Inactive(&'static str),
    Frozen,
    NoQuorum,
    NoAnswer,
    Transfer,
    NotOwner(String),
    Worker,
    NotRostered,
    Journal(&'static str),
    Changed,
    Renew,
    Late,
    Unconfirmed(String),
}

impl From<Gap> for BrainRefusal {
    fn from(gap: Gap) -> Self {
        let detail = match gap {
            Gap::Inactive(why) => why,
            Gap::Frozen => "Hub bot writes are frozen",
            Gap::NoQuorum => HUB_NO_LEADER,
            Gap::NoAnswer => HUB_NO_ANSWER,
            Gap::Transfer => "Hub transfer is in progress",
            Gap::NotOwner(holder) => {
                return Self::NotHolder {
                    holder: Some(holder),
                };
            }
            Gap::Worker => "a Pool worker cannot hold the Hub brain",
            Gap::NotRostered => "the bot is inactive or missing from the Hub roster",
            Gap::Journal(why) => return Self::Unconfirmed(format!("the Pool journal {why}")),
            Gap::Changed => "Hub authority changed during the check",
            Gap::Renew => "the Hub lease has too little time left to confirm a write",
            Gap::Late => "the Hub confirmation arrived after its deadline",
            Gap::Unconfirmed(reason) => return Self::Unconfirmed(reason),
        };
        Self::Unconfirmed(detail.into())
    }
}

struct Owner {
    stamp: Authority,
    // None only for a missing or lapsed *local* grant.
    lease: Option<HeldBrain>,
}

fn current(host: &Host, node: &Arc<ControlNode>) -> bool {
    node.pool_enabled()
        && node.superseded().borrow().is_none()
        && host
            .control_plane()
            .node()
            .is_some_and(|n| Arc::ptr_eq(&n, node))
}

/// Read the mapping, role and lease together. No disk, registry or permit lock is taken
/// inside the applied-state read. Only the periodic keeper may take over from a peer.
fn owner(host: &Host, node: &Arc<ControlNode>, bot: &BotProfile) -> Result<Owner, Gap> {
    let epoch = cache(host).epoch;
    if !host.control_plane().is_auto() || !current(host, node) {
        return Err(Gap::Inactive("the automatic Hub record is unavailable"));
    }
    if bot.archived_at.is_some() || pool_sync::is_standin(&bot.bot_id) {
        return Err(Gap::NotRostered);
    }
    let view = node.metrics_view();
    let owner = node.read_applied(|s| {
        if s.lineage != *node.lineage() {
            return Err(Gap::Changed);
        }
        let hub = s
            .hub
            .as_ref()
            .ok_or(Gap::Inactive("the Hub is not initialized"))?;
        if hub.transfer.is_some() {
            return Err(Gap::Transfer);
        }
        let main = pool::applied_main(s).ok_or(Gap::Inactive("the Hub main is not installed"))?;
        if hub.reservations.get(&main.machine) != Some(&node.id()) {
            return Err(Gap::NotOwner(main.machine));
        }
        if s.pool_is_worker(&main.machine) {
            return Err(Gap::Worker);
        }
        if view.role != Some(goat2_control::status::MemberRole::Voter)
            || !view.voters.contains(&main.machine)
            || view.leader.is_none()
            || (view.leading && !view.quorum_fresh)
        {
            return Err(Gap::NoQuorum);
        }
        if !hub.roster.values().any(|id| id == bot.bot_id.as_str())
            || (main.bot_id == bot.bot_id.as_str()) != (bot.role == BotRole::Main)
        {
            return Err(Gap::NotRostered);
        }
        let now = s.clock_ms.max(node.now_ms());
        let lease = match s.pool.brain_lease.as_ref() {
            Some(l) if l.holder_machine != main.machine => {
                return Err(if l.live_at(now) {
                    Gap::NotOwner(l.holder_machine.clone())
                } else {
                    Gap::Inactive("waiting for the previous Hub lease takeover interval")
                });
            }
            Some(l) if l.holder_node != node.id() => return Err(Gap::Changed),
            Some(l) if l.live_at(now) => Some(HeldBrain::of(l)),
            _ => None,
        };
        Ok(Owner {
            stamp: Authority {
                cluster: s.lineage.id.clone(),
                generation: hub.generation,
                roster: hub.roster_revision,
                bot: bot.bot_id.to_string(),
                epoch,
                main,
            },
            lease,
        })
    })?;
    if bot.role != BotRole::Main {
        pool::installed_main(host, &owner.stamp.main).map_err(Gap::Inactive)?;
    }
    if !auto_enabled(host) {
        return Err(Gap::Frozen);
    }
    if !current(host, node) || cache(host).epoch != epoch {
        return Err(Gap::Changed);
    }
    Ok(owner)
}

// Journal reads are limited to admission and its post-quorum recheck. Read the
// applied state last, so the disk read cannot delay a snapshot past a transfer.
fn admission(host: &Host, node: &Arc<ControlNode>, bot: &BotProfile) -> Result<Owner, Gap> {
    let journal = read_journal(&host.options().data_dir)
        .map_err(|e| Gap::Unconfirmed(format!("Pool journal unreadable: {e}")))?;
    let current = owner(host, node, bot)?;
    let main = &current.stamp.main;
    if !journal.enrolled || journal.role != PoolRole::Desktop {
        return Err(Gap::Journal("does not name an enrolled desktop"));
    }
    if journal.local_main != LocalMain::Kept
        || journal.machine.as_ref() != Some(&main.machine)
        || journal.main.as_ref() != Some(main)
    {
        return Err(Gap::Journal(
            "does not keep the applied main on this machine",
        ));
    }
    Ok(current)
}

impl Owner {
    fn local_fence(&self, host: &Host) -> Option<u64> {
        let lease = self.lease.as_ref()?;
        held(host)
            .filter(|h| h.machine == lease.machine && h.fence == lease.fence)
            .map(|h| h.fence)
    }

    fn cached(&self, host: &Host, thread: &ThreadId) -> Result<BrainPermit, BrainRefusal> {
        let permits = cache(host);
        if permits.revoked
            || permits.epoch != self.stamp.epoch
            || permits.auto.get(thread) != Some(&self.stamp)
        {
            return Err(Gap::Changed.into());
        }
        let permit = permits
            .recorded
            .get(thread)
            .copied()
            .flatten()
            .ok_or(Gap::Changed)?;
        if !permit.valid_at(Instant::now(), now_ms()) {
            return Err(BrainRefusal::Expired);
        }
        if self.local_fence(host) != Some(permit.fence) {
            return Err(Gap::Changed.into());
        }
        Ok(permit)
    }
}

fn control_node(host: &Host) -> Result<Arc<ControlNode>, Gap> {
    host.control_plane()
        .node()
        .ok_or(Gap::Inactive("the Hub control node is unavailable"))
}

pub(super) fn recorded(
    host: &Host,
    thread: &ThreadId,
    bot: &BotProfile,
) -> Result<BrainPermit, BrainRefusal> {
    owner(host, &control_node(host)?, bot)?.cached(host, thread)
}

/// An on-demand renewal never waits for pool_join (the caller may hold it) or supplies
/// a takeover wait. An old owner's lease therefore cannot be bypassed by a write.
async fn renew(node: &Arc<ControlNode>, machine: &str) -> Result<u64, Gap> {
    let record = NodeBrain(node.clone());
    let answer = tokio::time::timeout(
        BRAIN_RENEW_EVERY,
        record.acquire(machine, node.id(), AUTO_BRAIN_TTL_MS, 0),
    )
    .await
    .map_err(|_| Gap::NoAnswer)?
    .map_err(Gap::Unconfirmed)?;
    match answer {
        Response::PoolBrain {
            granted: true,
            lease,
        } if lease.holder_machine == machine && lease.holder_node == node.id() => Ok(lease.fence),
        Response::PoolBrain { lease, .. } if lease.holder_machine != machine => {
            Err(Gap::NotOwner(lease.holder_machine))
        }
        Response::PoolRefused {
            reason: PoolRefusal::Worker,
        } => Err(Gap::Worker),
        Response::PoolRefused {
            reason: PoolRefusal::ClockSkew,
        } => Err(Gap::Inactive("the Hub clocks differ too much")),
        _ => Err(Gap::Changed),
    }
}

async fn confirm(node: &ControlNode, machine: &str, fence: u64) -> Result<BrainPermit, Gap> {
    let (sent, wall) = (Instant::now(), now_ms());
    let answer = node
        .check_brain_fence(machine, fence, BRAIN_CHECK_MARGIN_MS)
        .await
        .map_err(|e| Gap::Unconfirmed(e.to_string()))?;
    let lease = answer.lease.as_ref().ok_or(Gap::Changed)?;
    if lease.holder_machine != machine {
        return Err(Gap::NotOwner(lease.holder_machine.clone()));
    }
    if lease.fence != fence || lease.holder_node != node.id() {
        return Err(Gap::Changed);
    }
    if !answer.live {
        if !lease.live_at(answer.checked_at_ms.saturating_add(BRAIN_CHECK_MARGIN_MS)) {
            return Err(Gap::Renew);
        }
        return Err(Gap::Inactive(
            "the Hub did not confirm this lease and clock",
        ));
    }
    permit_of(&answer, sent, wall)
        .filter(|p| p.valid_at(Instant::now(), now_ms()))
        .ok_or(Gap::Late)
}

pub(super) async fn check(
    host: &Host,
    thread: &ThreadId,
    bot: &BotProfile,
) -> Result<(), BrainRefusal> {
    let node = control_node(host)?;
    let before = admission(host, &node, bot)?;
    if before.cached(host, thread).is_ok() {
        return Ok(());
    }
    let machine = &before.stamp.main.machine;
    let checked = match before.local_fence(host) {
        Some(fence) => confirm(&node, machine, fence).await,
        None => Err(Gap::Renew),
    };
    let (permit, renewed) = match checked {
        Err(Gap::Renew) => {
            if !auto_enabled(host)
                || !current(host, &node)
                || cache(host).epoch != before.stamp.epoch
            {
                return Err(Gap::Changed.into());
            }
            let fence = renew(&node, machine).await?;
            (confirm(&node, machine, fence).await?, true)
        }
        result => (result?, false),
    };
    let fresh = main_bot_of(host, thread).ok_or(Gap::NotRostered)?;
    let after = admission(host, &node, &fresh)?;
    let lease = after.lease.ok_or(Gap::Changed)?;
    if after.stamp != before.stamp || lease.fence != permit.fence {
        return Err(Gap::Changed.into());
    }
    let mut permits = cache(host);
    if permits.revoked || permits.epoch != before.stamp.epoch {
        return Err(Gap::Changed.into());
    }
    if !permit.valid_at(Instant::now(), now_ms()) {
        return Err(Gap::Late.into());
    }
    // A check is not itself a grant. It may not restore a fence the keeper
    // withdrew while the quorum reply was in flight.
    if renewed {
        set_held(host, Some(lease));
    } else if held(host).is_none_or(|h| h.machine != *machine || h.fence != permit.fence) {
        return Err(Gap::Changed.into());
    }
    permits.auto.insert(thread.clone(), before.stamp);
    permits.recorded.insert(thread.clone(), Some(permit));
    Ok(())
}

pub(super) fn accepts_peer(
    host: &Host,
    node: &Arc<ControlNode>,
    fence: &PeerBrainFence,
) -> Option<Authority> {
    if !auto_enabled(host) {
        return None;
    }
    let epoch = cache(host).epoch;
    if !current(host, node) || !node.lineage().is_auto() {
        return None;
    }
    let stamp = node.read_applied(|s| {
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
            main,
            epoch,
        })
    })?;
    (current(host, node) && auto_enabled(host) && cache(host).epoch == epoch).then_some(stamp)
}

pub(crate) async fn keep(host: &Host, node: Arc<ControlNode>) {
    let _join = host.bot_services().pool_join.lock().await;
    if !current(host, &node) {
        return;
    }
    if !auto_enabled(host) {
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
    let mapped = pool::mapped_main(host);
    let eligible = journal.enrolled
        && journal.role == PoolRole::Desktop
        && journal.local_main == LocalMain::Kept
        && node.metrics_view().role == Some(goat2_control::status::MemberRole::Voter)
        && mapped.as_ref().is_some_and(|b| {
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
        let result = keep_once(host, &NodeBrain(node.clone()), &me, now_ms(), &Instant::now).await;
        if cache(host).epoch != epoch || !current(host, &node) {
            // Revocation has already cleared the old lease. Do not erase a new grant.
            return;
        }
        if let Err(err) = result {
            tracing::debug!(target:"goat2_host_core::bot::pool_brain", %err, "automatic Pool brain unavailable");
            // An explicit refusal clears the grant in keep_once. A delayed renewal
            // alone cannot extend or invalidate an earlier, still-confirmed permit.
            let live = mapped
                .as_ref()
                .and_then(|bot| owner(host, &node, bot).ok())
                .is_some_and(|owner| owner.local_fence(host).is_some());
            if !live {
                set_held(host, None);
            }
        }
        if !auto_enabled(host) {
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
