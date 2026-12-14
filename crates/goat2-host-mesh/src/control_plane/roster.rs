//! Read the installed owner mapping and bind its local archives to exact tombstones.
use goat2_contracts::{BotId, BotProfile, BotRole, ThreadId};
use goat2_control::{
    ControlNode,
    state::{HUB_ENTRY_VERSION, HubCommand, HubState, Response},
};
use goat2_host_api::{CommandError, Reason, command_error};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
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
pub struct Archived {
    cluster: String,
    key: String,
    thread: ThreadId,
    revision: u64,
    // Revision zero is reserved for a verified pre-Hub archive, which has
    // no tombstone. Bind it to its original stamp as well as the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restoring: Option<Restore>,
}

#[derive(Serialize, Deserialize)]
struct Restore {
    generation: u64,
    revision: u64,
    bot: BotId,
    archived_at: String,
}

fn next_revision(hub: &HubState) -> io::Result<u64> {
    hub.roster_revision
        .checked_add(1)
        .ok_or_else(|| io::Error::other("Hub roster revision exhausted"))
}

impl Archived {
    fn save(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(
            path.parent()
                .ok_or_else(|| io::Error::other("missing archive directory"))?,
        )?;
        goat2_host_kit::durable_fs::write_file_atomic(path, &serde_json::to_vec(self)?)
    }

    pub fn local_only(&self) -> bool {
        self.original_at.is_some()
    }

    pub fn published(&self, h: &HubState) -> bool {
        h.roster.contains_key(&self.key)
    }

    /// The editor holds exclusive admission. Persist the expected mapping
    /// before CAS so a restart after publication can finish the same restore.
    fn prepare_restore(
        mut self,
        path: &Path,
        h: &HubState,
        bot: &BotProfile,
        next: &mut BTreeMap<String, String>,
    ) -> io::Result<()> {
        if !self.published(h) {
            self.restoring = Some(Restore {
                generation: h.generation,
                revision: next_revision(h)?,
                bot: bot.bot_id.clone(),
                archived_at: bot
                    .archived_at
                    .clone()
                    .ok_or_else(|| io::Error::other("missing archive stamp"))?,
            });
            self.save(path)?;
            next.insert(self.key, bot.bot_id.to_string());
        }
        Ok(())
    }
}

// A Settings read may discover a legacy archive concurrently with another
// reader or an editor. Never replace a newer receipt with its discovery.
static DISCOVERY: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn record_archive(
    path: &Path,
    node: &ControlNode,
    hub: &HubState,
    bot: &BotProfile,
    key: String,
) -> io::Result<()> {
    let _lock = DISCOVERY
        .lock()
        .map_err(|_| io::Error::other("archive discovery interrupted"))?;
    Archived {
        cluster: node.lineage().id.clone(),
        key,
        thread: bot.session_thread_id.clone(),
        revision: next_revision(hub)?,
        original_at: None,
        restoring: None,
    }
    .save(path)
}

pub fn archive(
    path: &Path,
    node: &ControlNode,
    h: &HubState,
    bot: &BotProfile,
    archived_session: impl FnOnce() -> bool,
) -> io::Result<Option<Archived>> {
    let id = &bot.bot_id;
    let Some(stamp) = &bot.archived_at else {
        return Ok(None);
    };
    if bot.role != BotRole::Member || id.as_str() == "pool-standin" {
        return Ok(None);
    }
    let mapped = h.roster.values().any(|v| v == id.as_str());
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let key = format!("{}/{id}", h.owner);
            if h.generation != 1
                || mapped
                || h.roster.contains_key(&key)
                || h.tombstones.contains_key(&key)
                || !archived_session()
            {
                return Ok(None);
            }
            let _lock = DISCOVERY
                .lock()
                .map_err(|_| io::Error::other("archive discovery interrupted"))?;
            if path.try_exists()? {
                return Ok(None);
            }
            let receipt = Archived {
                cluster: node.lineage().id.clone(),
                key,
                thread: bot.session_thread_id.clone(),
                revision: 0,
                original_at: Some(stamp.clone()),
                restoring: None,
            };
            receipt.save(path)?;
            return Ok(Some(receipt));
        }
        Err(e) => return Err(e),
    };
    let Ok(receipt) = serde_json::from_slice::<Archived>(&bytes) else {
        return Ok(None);
    };
    if receipt.cluster != node.lineage().id
        || receipt.thread != bot.session_thread_id
        || receipt.key == h.main
    {
        return Ok(None);
    }
    let valid = if mapped {
        // An ordinary archived profile in the current mapping can also be
        // an interrupted archive. Only the exact restore intent can resume.
        h.roster.get(&receipt.key).is_some_and(|v| v == id.as_str())
            && receipt.restoring.as_ref().is_some_and(|r| {
                r.generation == h.generation
                    && r.revision == h.roster_revision
                    && &r.bot == id
                    && &r.archived_at == stamp
            })
    } else if let Some(original) = &receipt.original_at {
        receipt.revision == 0
            && original == stamp
            && receipt.key == format!("{}/{id}", h.owner)
            && h.main
                .split_once('/')
                .is_some_and(|(origin, _)| origin == h.owner)
            && !h.roster.contains_key(&receipt.key)
            && !h.tombstones.contains_key(&receipt.key)
            && archived_session()
    } else {
        h.tombstones.get(&receipt.key) == Some(&receipt.revision)
    };
    Ok(valid.then_some(receipt))
}

pub fn archived_key(
    path: &Path,
    node: &ControlNode,
    h: &HubState,
    bot: &BotProfile,
    archived_session: impl FnOnce() -> bool,
) -> Option<String> {
    archive(path, node, h, bot, archived_session)
        .ok()
        .flatten()
        .map(|receipt| receipt.key)
}

#[derive(Clone, Copy)]
pub enum Edit<'a> {
    Create,
    Archive(&'a BotId),
    Restore(&'a BotId),
    Delete(&'a BotId),
}

impl<'a> Edit<'a> {
    pub fn id(self) -> Option<&'a BotId> {
        match self {
            Self::Create => None,
            Self::Archive(id) | Self::Restore(id) | Self::Delete(id) => Some(id),
        }
    }

    #[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
    pub fn prepare(
        self,
        path: &Path,
        node: &ControlNode,
        h: &HubState,
        bot: &BotProfile,
        next: &mut BTreeMap<String, String>,
        archived_session: impl FnOnce() -> bool,
    ) -> Result<(), CommandError> {
        let missing = || command_error(Reason::BotNotFound, "bot not found");
        let failed = |e: io::Error| command_error(Reason::Internal, e.to_string());
        if self.id() != Some(&bot.bot_id) || bot.role == BotRole::Main {
            return Err(missing());
        }
        if matches!(self, Self::Archive(_)) {
            let key = next
                .iter()
                .find(|(_, physical)| physical.as_str() == bot.bot_id.as_str())
                .map(|(key, _)| key.clone())
                .filter(|key| key != &h.main)
                .ok_or_else(missing)?;
            next.remove(&key);
            return record_archive(path, node, h, bot, key).map_err(failed);
        }
        let receipt = archive(path, node, h, bot, archived_session)
            .map_err(failed)?
            .ok_or_else(missing)?;
        if matches!(self, Self::Restore(_)) {
            receipt
                .prepare_restore(path, h, bot, next)
                .map_err(failed)?;
        } else if receipt.published(h) {
            return Err(missing());
        }
        Ok(())
    }
}
