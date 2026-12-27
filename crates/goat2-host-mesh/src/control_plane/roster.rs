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
use std::sync::Arc;

pub struct View {
    pub node: Arc<ControlNode>,
    pub hub: HubState,
}

impl View {
    pub fn installed(cp: &super::ControlPlaneHandle, local: &str) -> Option<Self> {
        let node = cp.node()?;
        let hub = installed(&node, local)?;
        cp.node().filter(|now| Arc::ptr_eq(&node, now))?;
        Some(Self { node, hub })
    }

    pub fn contains(&self, bot: &BotProfile) -> bool {
        bot.archived_at.is_none()
            && self.hub.roster.iter().any(|(key, id)| {
                id == bot.bot_id.as_str() && (key == &self.hub.main) == (bot.role == BotRole::Main)
            })
    }

    #[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
    pub fn clean(&self) -> Result<(), CommandError> {
        if self.hub.dirty.is_some() || !self.node.metrics_view().leading {
            return Err(unavailable());
        }
        Ok(())
    }

    #[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
    pub fn insert(
        &self,
        next: &mut BTreeMap<String, String>,
        id: &BotId,
    ) -> Result<(), CommandError> {
        let key = format!("{}/{}", self.hub.owner, id);
        if next.contains_key(&key) || self.hub.tombstones.contains_key(&key) {
            return Err(unavailable());
        }
        next.insert(key, id.to_string());
        Ok(())
    }

    pub async fn commit(
        &self,
        current: Self,
        applied: impl FnOnce(),
        roster: BTreeMap<String, String>,
    ) -> Result<(), CommandError> {
        current.clean()?;
        let prior = &self.hub;
        if !Arc::ptr_eq(&self.node, &current.node)
            || prior.generation != current.hub.generation
            || prior.roster_revision != current.hub.roster_revision
        {
            return Err(unavailable());
        }
        publish(&self.node, prior, roster, applied).await
    }

    /// A mapped archived profile can only be one unfinished lifecycle edit.
    /// Reject ambiguous, missing or stale receipts before changing any state.
    #[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
    pub fn pending(
        &self,
        bots: Vec<BotProfile>,
        requested: Option<Edit<'_>>,
        path: impl Fn(&BotId) -> Option<std::path::PathBuf>,
    ) -> Result<Option<Pending>, CommandError> {
        let mut result = None;
        for bot in bots {
            let Some(stamp) = &bot.archived_at else {
                continue;
            };
            let Some((key, _)) = self
                .hub
                .roster
                .iter()
                .find(|(_, id)| id.as_str() == bot.bot_id.as_str())
            else {
                continue;
            };
            if result.is_some()
                || bot.role != BotRole::Member
                || key == &self.hub.main
                || bot.bot_id.as_str() == "pool-standin"
            {
                return Err(unavailable());
            }
            let bytes = std::fs::read(path(&bot.bot_id).ok_or_else(unavailable)?)
                .map_err(|_| unavailable())?;
            let receipt: Archived = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
            if receipt.cluster != self.node.lineage().id
                || receipt.thread != bot.session_thread_id
                || &receipt.key != key
            {
                return Err(unavailable());
            }
            result = Some(
                if receipt
                    .restoring
                    .as_ref()
                    .is_some_and(|r| r.matches(&self.hub, &bot.bot_id, stamp))
                {
                    Pending::Restore(bot.bot_id)
                } else if receipt.restoring.is_none()
                    && receipt.original_at.is_none()
                    && Some(receipt.revision) == self.hub.roster_revision.checked_add(1)
                    && receipt
                        .archiving
                        .as_ref()
                        .is_some_and(|r| r.matches(&self.hub, &bot.bot_id, stamp))
                {
                    Pending::Archive(bot.bot_id, stamp.clone())
                } else {
                    return Err(unavailable());
                },
            );
        }
        if let (Some(request), Some(pending)) = (requested, &result)
            && request.id() == pending.edit().id()
        {
            // Explicit retries run their own effect. Never turn a pending restore
            // into a new archive or delete (or vice versa).
            return match (request, pending) {
                (Edit::Archive(..), Pending::Archive(..))
                | (Edit::Restore(_), Pending::Restore(_)) => Ok(None),
                _ => Err(command_error(Reason::BotNotFound, "bot not found")),
            };
        }
        Ok(result)
    }
}

pub enum Pending {
    Archive(BotId, String),
    Restore(BotId),
}

impl Pending {
    pub fn edit(&self) -> Edit<'_> {
        match self {
            Self::Archive(id, stamp) => Edit::Archive(id, stamp),
            Self::Restore(id) => Edit::Restore(id),
        }
    }
}

pub fn installed(node: &ControlNode, local: &str) -> Option<HubState> {
    let metrics = node.metrics_view();
    if !node.pool_enabled()
        || node.superseded().borrow().is_some()
        || metrics.leader.is_none()
        || (metrics.leading && !metrics.quorum_fresh)
    {
        return None;
    }
    node.read_applied(|state| {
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
}

pub fn unavailable() -> CommandError {
    command_error(
        Reason::BrainFenced,
        "The Hub or its bot roster changed or is unavailable.",
    )
}

fn copy_pending() -> CommandError {
    command_error(
        Reason::BrainFenced,
        "The Hub is still waiting for a standby copy of its bots. Try again when a standby computer is online.",
    )
}

fn busy() -> CommandError {
    command_error(
        Reason::BrainFenced,
        "The Hub is still busy with other bot work or a standby copy. Try again in a moment.",
    )
}

/// Wait briefly for a transient in-flight Hub copy or seal a pending dirty revision before
/// opening a roster edit (#6828). Fails fast on non-Hub hosts, non-leaders, solo/unprotected
/// dirty revisions, or non-transient errors.
pub async fn enter_clean<G, F, Fut>(
    retryable: bool,
    mut read_view: impl FnMut() -> Result<Option<View>, Box<CommandError>>,
    mut try_edit: impl FnMut() -> Option<G>,
    mut in_write: impl FnMut() -> bool,
    mut flush: F,
) -> Result<(Option<G>, Option<View>), CommandError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let mut held = "Hub roster in use".to_owned();
        let Some(view) = read_view().map_err(|e| *e)? else {
            return Ok((None, None));
        };
        if !view.node.metrics_view().leading || in_write() {
            return Err(unavailable());
        }
        if let Some(guard) = try_edit() {
            let cur = read_view().map_err(|e| *e)?.ok_or_else(unavailable)?;
            if cur.clean().is_ok() {
                return Ok((Some(guard), Some(cur)));
            }
            if !retryable || cur.hub.dirty.is_none() {
                return Err(unavailable());
            }
            match tokio::time::timeout_at(deadline, flush()).await {
                Ok(Ok(())) => {
                    let after = read_view().map_err(|e| *e)?.ok_or_else(unavailable)?;
                    if after.hub.dirty.is_some() {
                        tracing::warn!("Hub roster edit refused, no machine can take its copy");
                        return Err(copy_pending());
                    }
                    after.clean()?;
                    return Ok((Some(guard), Some(after)));
                }
                Ok(Err(e)) if e == "Hub copy in progress" || e == "Hub writes still active" => {
                    held = e;
                }
                Ok(Err(reason)) => {
                    tracing::warn!(%reason, "Hub roster edit refused, its pending copy failed");
                    return Err(copy_pending());
                }
                Err(_) => {
                    tracing::warn!("Hub roster edit refused, its pending copy took too long");
                    return Err(copy_pending());
                }
            }
        } else if !retryable {
            return Err(unavailable());
        }
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!(reason = %held, "Hub roster edit refused, it waited too long");
            return Err(busy());
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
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
    restoring: Option<Intent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    archiving: Option<Intent>,
}

#[derive(Serialize, Deserialize)]
struct Intent {
    generation: u64,
    revision: u64,
    bot: BotId,
    archived_at: String,
}

impl Intent {
    fn matches(&self, hub: &HubState, id: &BotId, stamp: &str) -> bool {
        self.generation == hub.generation
            && self.revision == hub.roster_revision
            && &self.bot == id
            && self.archived_at == stamp
    }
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
            self.archiving = None;
            self.restoring = Some(Intent {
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
    stamp: &str,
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
        archiving: Some(Intent {
            generation: hub.generation,
            revision: hub.roster_revision,
            bot: bot.bot_id.clone(),
            archived_at: stamp.to_owned(),
        }),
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
                archiving: None,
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
            && receipt
                .restoring
                .as_ref()
                .is_some_and(|r| r.matches(h, id, stamp))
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
    Archive(&'a BotId, &'a str),
    Restore(&'a BotId),
    Delete(&'a BotId),
}

impl<'a> Edit<'a> {
    pub fn id(self) -> Option<&'a BotId> {
        match self {
            Self::Create => None,
            Self::Archive(id, _) | Self::Restore(id) | Self::Delete(id) => Some(id),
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
        if let Self::Archive(_, stamp) = self {
            let key = next
                .iter()
                .find(|(_, physical)| physical.as_str() == bot.bot_id.as_str())
                .map(|(key, _)| key.clone())
                .filter(|key| key != &h.main)
                .ok_or_else(missing)?;
            next.remove(&key);
            if bot.archived_at.is_some() {
                // A retry has already verified the exact receipt. Keep its original stamp.
                return Ok(());
            }
            return record_archive(path, node, h, bot, key, stamp).map_err(failed);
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
