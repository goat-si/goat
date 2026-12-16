//! Automatic records apply a committed main and never feed local members to the legacy importer.
use super::*;
use crate::bot::{pool_brain, pool_view};
use goat2_control::state::{ControlState, HUB_ENTRY_VERSION};

pub(crate) fn automatic(host: &Host) -> bool {
    host.hub_managed()
}

/// Resolve the logical main only when Home, the roster and the physical claim agree.
pub(crate) fn applied_main(state: &ControlState) -> Option<MainRef> {
    let hub = state.hub.as_ref()?;
    let main = state.pool.main.as_ref()?;
    if !hub.ready()
        || state.home.as_ref() != Some(&hub.owner)
        || main.machine != hub.owner
        || hub.roster.get(&hub.main) != Some(&main.bot_id)
    {
        return None;
    }
    Some(MainRef {
        bot_id: main.bot_id.clone(),
        machine: main.machine.clone(),
    })
}

/// The physical main on the current owner. An entry being applied must never hide the
/// mapping. Look up the local profile only after releasing the record's read lock.
pub fn mapped_main(host: &Host) -> Option<BotProfile> {
    if !automatic(host) {
        return host.bot(&BotId::from("goat"));
    }
    let cp = host.control_plane();
    if !cp.is_auto() || !pool_brain::auto_enabled(host) {
        return None;
    }
    let node = cp.node()?;
    if !node.pool_enabled() || node.superseded().borrow().is_some() {
        return None;
    }
    let main = node.read_applied(|s| {
        let main = applied_main(s)?;
        (s.lineage == *node.lineage()
            && !s.pool_is_worker(&main.machine)
            && s.hub.as_ref()?.reservations.get(&main.machine) == Some(&node.id()))
        .then_some(main)
    })?;
    let profile = installed_main(host, &main).ok()?;
    (cp.node()
        .is_some_and(|current| Arc::ptr_eq(&current, &node))
        && node.superseded().borrow().is_none()
        && pool_brain::auto_enabled(host))
    .then_some(profile)
}

pub(crate) fn installed_main(host: &Host, main: &MainRef) -> Result<BotProfile, &'static str> {
    let profile = host
        .bot(&BotId::from(main.bot_id.as_str()))
        .ok_or("mapped main is not installed")?;
    if profile.role != BotRole::Main
        || profile.archived_at.is_some()
        || crate::bot::pool_sync::is_standin(&profile.bot_id)
    {
        return Err("mapped main is inactive");
    }
    Ok(profile)
}

/// Explicit wake after applying membership, promotion or a change in ownership. Node selection
/// happens inside the same lock as journal publication, including on a handle that was replaced.
pub async fn reconcile_auto(host: &Host) -> Result<(), String> {
    let _guard = host.bot_services().pool_join.lock().await;
    let cp = host.control_plane();
    if !cp.is_auto()
        || !cp.is_active()
        || !host
            .bot_services()
            .pool_on
            .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Err("automatic Pool is not active".into());
    }
    let node = cp.node().ok_or("automatic control node missing")?;
    if !node.pool_enabled() || node.superseded().borrow().is_some() {
        return Err("automatic control node cannot join the Pool".into());
    }
    let health = cp.health_snapshot().await;
    let machine = health
        .machine_id
        .ok_or("automatic machine identity missing")?;
    let member = health
        .members
        .iter()
        .find(|m| m.node_id == node.id() && m.machine == machine)
        .ok_or("waiting for membership on this learner")?;
    let mut journal = read_journal(&host.options().data_dir).map_err(|e| e.to_string())?;
    if journal.role != PoolRole::Desktop
        || node.metrics_view().role == Some(goat2_control::status::MemberRole::Witness)
    {
        return Err("only a desktop can enroll in the automatic Pool".into());
    }
    if node.read(|s| s.entry_format_of(node.id())).await < HUB_ENTRY_VERSION {
        return Err("waiting for the local entry format".into());
    }
    let bootstrap = member.voter
        && health.is_leader
        && health.members.len() == 1
        && node
            .read(|s| s.home.as_ref() == Some(&machine) && s.pool.main.is_none() && s.hub.is_none())
            .await;
    if bootstrap {
        if local_main_bot(host).is_none() {
            registry::retry_initial_main(host)?;
        }
        let bot = local_main_bot(host)
            .filter(|b| b.archived_at.is_none() && !crate::bot::pool_sync::is_standin(&b.bot_id))
            .ok_or("the founding desktop has no eligible main")?;
        if !journal.enrolled || journal.machine.as_ref() != Some(&machine) {
            journal.machine = Some(machine.clone());
            journal.enrolled = true;
            save(&host.options().data_dir, &journal)?;
        }
        let (_, answer) = node
            .propose_or_forward(Command::PoolMainClaim {
                bot_id: bot.bot_id.to_string(),
                machine: machine.clone(),
                node: node.id(),
            })
            .await
            .map_err(|e| e.to_string())?;
        if !matches!(answer, Response::PoolMain { won: true, .. }) {
            return Err("initial automatic main claim was not granted".into());
        }
    }
    let main = node
        .read(|s| {
            if s.entry_format_of(node.id()) < HUB_ENTRY_VERSION || s.lineage != *node.lineage() {
                return None;
            }
            if let Some(hub) = &s.hub {
                if hub.reservations.get(&machine) != Some(&node.id())
                    || hub
                        .grant
                        .as_ref()
                        .is_some_and(|grant| grant.machine == machine)
                {
                    return None;
                }
                return applied_main(s);
            }
            // The initial claim precedes Hub initialization. A learner never treats an empty
            // replica or an incomplete snapshot as a solo record.
            let claim = s.pool.main.as_ref()?;
            (member.voter
                && health.members.len() == 1
                && s.home.as_ref() == Some(&machine)
                && claim.machine == machine)
                .then(|| MainRef {
                    machine: machine.clone(),
                    bot_id: claim.bot_id.clone(),
                })
        })
        .await
        .ok_or("waiting for the applied Pool owner and entry format")?;
    if !cp.is_active()
        || cp
            .node()
            .is_none_or(|current| !Arc::ptr_eq(&current, &node))
    {
        return Err("automatic control node changed during reconciliation".into());
    }
    if apply_main(host, &machine, main, journal)? {
        // End coordinator backoff when the learner has applied its format and the
        // journal is ready. Only a changed journal triggers another reconciliation.
        host.bot_services().auto_hub.wake.notify_one();
    }
    pool_view::refresh(host);
    host.bot_services().proactive.wake.notify_one();
    host.notify_host_status();
    Ok(())
}

pub(super) fn apply_main(
    host: &Host,
    machine: &str,
    main: MainRef,
    mut j: JoinJournal,
) -> Result<bool, String> {
    let data_dir = &host.options().data_dir;
    let mut previous = j.clone();
    j.enrolled = true;
    j.machine = Some(machine.to_owned());
    j.main = Some(main.clone());
    let local_owner = machine == main.machine;
    if local_owner {
        installed_main(host, &main)?;
    }
    // An install can publish a new physical main alongside the former solo profile.
    // Never let that profile, or a leftover v1 stand-in, shadow the committed owner.
    let pending = match &j.local_main {
        LocalMain::Archive { bot_id, .. } | LocalMain::Discard { bot_id } => Some(bot_id.clone()),
        _ => None,
    };
    for bot in host.bots_snapshot() {
        if (local_owner && main.bot_id == bot.bot_id.as_str())
            || (bot.role != BotRole::Main && Some(&bot.bot_id) != pending.as_ref())
        {
            continue;
        }
        let bot_id = bot.bot_id;
        let name = bot.name;
        j.local_main = LocalMain::Archive {
            bot_id: bot_id.clone(),
            name: name.clone(),
            noticed: false,
        };
        save(data_dir, &j)?;
        previous = j.clone();
        // The manual archive command cancels queued inputs in every tab. The coordinator
        // has already drained writers. Retain the complete thread store untouched.
        registry::update_bot_if(host, &bot_id, |profile| {
            if profile.role == BotRole::Member && profile.archived_at.is_some() {
                return false;
            }
            profile.role = BotRole::Member;
            profile
                .archived_at
                .get_or_insert_with(crate::util::now_rfc3339);
            true
        })
        .map_err(|e| e.to_string())?
        .ok_or("automatic main disappeared during archive")?;
        j.local_main = LocalMain::Archived { bot_id, name };
    }
    if local_owner {
        j.local_main = LocalMain::Kept;
    } else if !matches!(j.local_main, LocalMain::Archived { .. }) {
        j.local_main = LocalMain::Absent;
    }
    if j == previous {
        return Ok(false);
    }
    save(data_dir, &j)?;
    Ok(true)
}
