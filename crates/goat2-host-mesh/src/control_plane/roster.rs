//! Read the installed owner mapping and bind its local archives to exact tombstones.
use goat2_contracts::{BotProfile, BotRole, ThreadId};
use goat2_control::{
    ControlNode,
    state::{HUB_ENTRY_VERSION, HubCommand, HubState, Response},
};
use goat2_host_api::{CommandError, Reason, command_error};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub fn installed(node: &ControlNode, local: &str) -> Option<HubState> {
    let metrics = node.metrics_view();
    if !node.pool_enabled()
        || node.superseded().borrow().is_some()
        || metrics.leader.is_none()
        || (metrics.leading && !metrics.quorum_fresh)
    {
        return None;
    }
    node.try_read(|state| {
        let hub = state.hub.as_ref()?;
        let claim = state.pool.main.as_ref()?;
        (hub.ready()
            && state.lineage == *node.lineage()
            && local == hub.owner
            && metrics.role == Some(goat2_control::status::MemberRole::Voter)
            && hub.reservations.get(&hub.owner) == Some(&node.id())
            && state.entry_format_of(node.id()) >= HUB_ENTRY_VERSION
            && !state.pool_is_worker(&hub.owner)
            && metrics.voters.contains(&hub.owner)
            && state.home.as_ref() == Some(&hub.owner)
            && claim.machine == hub.owner
            && hub.roster.get(&hub.main) == Some(&claim.bot_id))
        .then(|| hub.clone())
    })
    .flatten()
}

pub fn unavailable() -> CommandError {
    command_error(
        Reason::BrainFenced,
        "The Hub or its bot roster changed or is unavailable.",
    )
}

/// Publish only the expected next revision. Notify the host at application,
/// then verify the exact mapping is still installed before acknowledging.
pub async fn publish(
    node: &ControlNode,
    prior: &HubState,
    roster: BTreeMap<String, String>,
    applied: impl FnOnce(),
) -> Result<(), CommandError> {
    let cmd = HubCommand::Roster {
        generation: prior.generation,
        roster_revision: prior.roster_revision,
        roster: roster.clone(),
    };
    let (_, reply) = node.propose(cmd.into()).await.map_err(|_| {
        command_error(
            Reason::UnknownOutcome,
            "Hub roster publication was interrupted.",
        )
    })?;
    let Response::HubApplied {
        generation,
        roster_revision,
        ..
    } = reply
    else {
        return Err(unavailable());
    };
    if generation != prior.generation
        || Some(roster_revision) != prior.roster_revision.checked_add(1)
    {
        return Err(unavailable());
    }
    applied();
    let applied = node
        .read(|s| {
            s.hub.as_ref().is_some_and(|h| {
                h.ready()
                    && h.generation == prior.generation
                    && h.roster_revision == roster_revision
                    && h.roster == roster
            })
        })
        .await;
    if !applied {
        return Err(unavailable());
    }
    Ok(())
}

/// A tombstone has no physical ID. Remember the exact binding at removal,
/// including the session ID, so neither a collision nor a past archive can
/// restore a different profile or replace an already restored logical bot.
#[derive(Serialize, Deserialize)]
struct Archived {
    cluster: String,
    key: String,
    thread: ThreadId,
    revision: u64,
}

pub fn record_archive(
    path: &Path,
    node: &ControlNode,
    hub: &HubState,
    bot: &BotProfile,
    key: String,
) -> std::io::Result<()> {
    let receipt = Archived {
        cluster: node.lineage().id.clone(),
        key,
        thread: bot.session_thread_id.clone(),
        revision: hub
            .roster_revision
            .checked_add(1)
            .ok_or_else(|| std::io::Error::other("Hub roster revision exhausted"))?,
    };
    std::fs::create_dir_all(
        path.parent()
            .ok_or_else(|| std::io::Error::other("missing archive directory"))?,
    )?;
    goat2_host_kit::durable_fs::write_file_atomic(path, &serde_json::to_vec(&receipt)?)
}

pub fn archived_key(
    path: &Path,
    node: &ControlNode,
    h: &HubState,
    bot: &BotProfile,
    archived_session: impl FnOnce() -> bool,
) -> Option<String> {
    let id = &bot.bot_id;

    if bot.archived_at.is_none()
        || bot.role != BotRole::Member
        || id.as_str() == "pool-standin"
        || h.roster.values().any(|v| v == id.as_str())
    {
        return None;
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        // Only the original owner can adopt a pre-Hub local archive. A missing
        // receipt never authorizes reusing a committed identity or tombstone.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && h.generation == 1 => {
            let key = format!("{}/{id}", h.owner);
            return (!h.roster.contains_key(&key)
                && !h.tombstones.contains_key(&key)
                && archived_session())
            .then_some(key);
        }
        Err(_) => return None,
    };
    let receipt: Archived = serde_json::from_slice(&bytes).ok()?;
    (receipt.cluster == node.lineage().id
        && receipt.thread == bot.session_thread_id
        && h.tombstones.get(&receipt.key) == Some(&receipt.revision))
    .then_some(receipt.key)
}
