//! The local registry also contains retired histories and unrelated local bots.
//! Only the installed owner's applied mapping can promote a profile into the fleet.
use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::{BotId, BotProfile, BotRole, ThreadId};
use goat2_control::{
    ControlNode,
    state::{HUB_ENTRY_VERSION, HubCommand, HubState, Response},
};
use serde::{Deserialize, Serialize};

use super::registry;
use crate::api::{CardUpdate, CommandError, CommandValue, Reason, WsHost, command_error};
use crate::bot::runtime::BotWrite;
use crate::core::Host;

fn unavailable() -> CommandError {
    command_error(
        Reason::BrainFenced,
        "The Hub or its bot roster changed or is unavailable.",
    )
}

fn missing() -> CommandError {
    command_error(Reason::BotNotFound, "bot not found")
}

struct View {
    node: Arc<ControlNode>,
    hub: HubState,
}

impl View {
    // None is reserved for standalone/manual. Contention, an empty learner and
    // an uninstalled generation must never fall through to the local registry.
    #[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
    fn read(host: &Host) -> Result<Option<Self>, CommandError> {
        let Some(cp) = host.control_plane_slot().get().filter(|cp| cp.is_auto()) else {
            return Ok(None);
        };
        let node = cp.node().ok_or_else(unavailable)?;
        let metrics = node.metrics_view();
        let local = host.this_machine().ok_or_else(unavailable)?;
        if (host.options().bot_runtime.is_some() && !host.bot_runtime().fleet_hub_enabled(host))
            || !node.pool_enabled()
            || node.superseded().borrow().is_some()
            || host.bot_runtime().bot_writes_frozen(host)
            || host.is_shutting_down()
            || metrics.leader.is_none()
            || (metrics.leading && !metrics.quorum_fresh)
        {
            return Err(unavailable());
        }
        let hub = node
            .try_read(|state| {
                let hub = state.hub.as_ref()?;
                let claim = state.pool.main.as_ref()?;
                (hub.ready()
                    && state.lineage == *node.lineage()
                    && local.node_id == hub.owner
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
            .ok_or_else(unavailable)?;
        if !cp.node().is_some_and(|now| Arc::ptr_eq(&node, &now)) {
            return Err(unavailable());
        }
        Ok(Some(Self { node, hub }))
    }

    fn contains(&self, bot: &BotProfile) -> bool {
        bot.archived_at.is_none()
            && self.hub.roster.iter().any(|(key, id)| {
                id == bot.bot_id.as_str() && (key == &self.hub.main) == (bot.role == BotRole::Main)
            })
    }

    #[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
    fn clean(&self) -> Result<(), CommandError> {
        if self.hub.dirty.is_some() || !self.node.metrics_view().leading {
            return Err(unavailable());
        }
        Ok(())
    }

    async fn commit(
        &self,
        host: &Host,
        roster: BTreeMap<String, String>,
    ) -> Result<(), CommandError> {
        let current = Self::read(host)?.ok_or_else(unavailable)?;
        current.clean()?;
        let prior = &self.hub;
        if !Arc::ptr_eq(&self.node, &current.node)
            || prior.generation != current.hub.generation
            || prior.roster_revision != current.hub.roster_revision
        {
            return Err(unavailable());
        }
        let cmd = HubCommand::Roster {
            generation: prior.generation,
            roster_revision: prior.roster_revision,
            roster: roster.clone(),
        };
        let (_, reply) = self.node.propose(cmd.into()).await.map_err(|_| {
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
        host.notify_host_status();
        let applied = self
            .node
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
}

impl Host {
    /// Client and dispatch projections. Local-only management, startup and
    /// transfer code use bot()/bots_snapshot() with the owning host explicitly.
    pub fn roster_bots(&self) -> Vec<BotProfile> {
        match View::read(self) {
            Ok(None) => self.bots_snapshot(),
            Ok(Some(view)) => self
                .bots_snapshot()
                .into_iter()
                .filter(|bot| view.contains(bot))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn roster_bot(&self, id: &BotId) -> Option<BotProfile> {
        let view = View::read(self).ok()?;
        self.bot(id)
            .filter(|bot| view.is_none_or(|view| view.contains(bot)))
    }

    pub fn roster_main(&self) -> Option<BotProfile> {
        self.roster_bots()
            .into_iter()
            .find(|bot| bot.role == BotRole::Main)
    }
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

fn archive_path(host: &Host, id: &BotId) -> std::path::PathBuf {
    registry::bot_dir(&host.options().data_dir, id).join("roster-archive.json")
}

impl Archived {
    #[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
    fn save(host: &Host, view: &View, bot: &BotProfile, key: String) -> Result<(), CommandError> {
        let receipt = Self {
            cluster: view.node.lineage().id.clone(),
            key,
            thread: bot.session_thread_id.clone(),
            revision: view
                .hub
                .roster_revision
                .checked_add(1)
                .ok_or_else(unavailable)?,
        };
        let path = archive_path(host, &bot.bot_id);
        let dir = path.parent().ok_or_else(unavailable)?;
        std::fs::create_dir_all(dir).map_err(|e| command_error(Reason::Internal, e.to_string()))?;
        let bytes = serde_json::to_vec(&receipt)
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
        goat2_host_kit::durable_fs::write_file_atomic(&path, &bytes)
            .map_err(|e| command_error(Reason::Internal, e.to_string()))
    }

    fn key(host: &Host, view: &View, bot: &BotProfile) -> Option<String> {
        let bytes = std::fs::read(archive_path(host, &bot.bot_id)).ok()?;
        let receipt: Self = serde_json::from_slice(&bytes).ok()?;
        (receipt.cluster == view.node.lineage().id
            && receipt.thread == bot.session_thread_id
            && view.hub.tombstones.get(&receipt.key) == Some(&receipt.revision)
            && !view.hub.roster.values().any(|id| id == bot.bot_id.as_str()))
        .then_some(receipt.key)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Edit<'a> {
    Create,
    Archive(&'a BotId),
    Restore(&'a BotId),
    Delete(&'a BotId),
}

#[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
fn prepare(
    host: &Host,
    view: &View,
    edit: Edit<'_>,
    next: &mut BTreeMap<String, String>,
) -> Result<(), CommandError> {
    let id = match edit {
        Edit::Create => return Ok(()),
        Edit::Archive(id) | Edit::Restore(id) | Edit::Delete(id) => id,
    };
    let bot = host
        .bot(id)
        .filter(|b| registry::is_safe_bot_id(id) && b.role != BotRole::Main)
        .ok_or_else(missing)?;
    if matches!(edit, Edit::Archive(_)) {
        let key = next
            .iter()
            .find(|(_, physical)| physical.as_str() == id.as_str())
            .map(|(key, _)| key.clone())
            .filter(|key| key != &view.hub.main)
            .ok_or_else(missing)?;
        next.remove(&key);
        Archived::save(host, view, &bot, key)?;
    } else {
        let key = Archived::key(host, view, &bot).ok_or_else(missing)?;
        if matches!(edit, Edit::Restore(_)) {
            next.insert(key, id.to_string());
        } else if bot.archived_at.is_none() {
            return Err(missing());
        }
    }
    Ok(())
}

// Keep the local operation and its command reply off the caller's stack.
// Restore and delete can be polled together on a 2 MiB runtime thread.
pub(crate) fn edit<'a, E: From<CommandError> + 'a>(
    host: &'a Host,
    edit: Edit<'a>,
    effect: impl Future<Output = Result<CommandValue, E>> + 'a,
) -> impl Future<Output = Result<CommandValue, E>> + 'a {
    Box::pin(edit_inner(host, edit, Box::pin(effect)))
}

/// Stage under the normal bot guard. Actor requests share that guard. Release
/// the transfer writer and finish sealing BEFORE submitting the clean-only
/// roster CAS. Keep a separate local ticket through publication and resealing.
async fn edit_inner<E: From<CommandError>>(
    host: &Host,
    edit: Edit<'_>,
    effect: impl Future<Output = Result<CommandValue, E>>,
) -> Result<CommandValue, E> {
    let _editor = if host
        .control_plane_slot()
        .get()
        .is_some_and(|cp| cp.is_auto())
    {
        Some(host.try_roster_edit().ok_or_else(unavailable)?)
    } else {
        None
    };
    let view = View::read(host)?;
    if let Some(view) = &view {
        view.clean()?;
        if BotWrite::current(host).is_some() {
            return Err(unavailable().into());
        }
    }
    let _ticket = BotWrite::admit(host).map_err(|why| command_error(Reason::BrainFenced, why))?;

    let mut next = view
        .as_ref()
        .map(|v| v.hub.roster.clone())
        .unwrap_or_default();
    let previous = if view.is_some() && matches!(edit, Edit::Create) {
        host.bots_snapshot()
            .into_iter()
            .map(|bot| bot.bot_id)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if let (Some(view), Edit::Delete(_)) = (&view, edit) {
        // Destructive purge is permitted only after the tombstone and revision
        // have survived a clean quorum CAS. A refusal must preserve the files.
        prepare(host, view, edit, &mut next)?;
        let guard = host
            .bot_runtime()
            .begin_bot_write(host)
            .await
            .map_err(|why| command_error(Reason::BrainFenced, why))?;
        guard
            .finish(host)
            .await
            .map_err(|why| command_error(Reason::UnknownOutcome, why))?;
        view.commit(host, next.clone()).await?;
    }
    let write = host
        .bot_runtime()
        .begin_bot_write(host)
        .await
        .map_err(|why| command_error(Reason::BrainFenced, why))?;
    let staged = write
        .scope(host, async {
            if let Some(view) = &view
                && !matches!(edit, Edit::Delete(_))
            {
                prepare(host, view, edit, &mut next)?;
            }
            effect.await
        })
        .await;
    let uncertain = |why| command_error(Reason::UnknownOutcome, why);
    write.finish(host).await.map_err(uncertain)?;
    let result = staged?;
    let Some(view) = view else { return Ok(result) };
    if matches!(edit, Edit::Delete(_)) {
        return Ok(result);
    }
    let id = result.bot_id.as_ref().ok_or_else(missing)?;
    if matches!(edit, Edit::Create) {
        if previous.contains(id) {
            return if host.roster_bot(id).is_some() {
                Ok(result)
            } else {
                Err(missing().into())
            };
        }
        let key = format!("{}/{}", view.hub.owner, id);
        if next.contains_key(&key) || view.hub.tombstones.contains_key(&key) {
            return Err(unavailable().into());
        }
        next.insert(key, id.to_string());
    }
    view.commit(host, next).await?;
    match edit {
        Edit::Archive(_) => {
            let _ = host
                .cards_tx()
                .send(CardUpdate::BotRemoved { bot_id: id.clone() });
        }
        Edit::Create | Edit::Restore(_) => {
            let profile = host.roster_bot(id).ok_or_else(unavailable)?;
            let _ = host
                .cards_tx()
                .send(CardUpdate::BotChanged(Arc::new(profile)));
        }
        Edit::Delete(_) => {}
    }
    // Roster invalidates the old manifest. Require a copy of the new allowlist.
    let seal = host
        .bot_runtime()
        .begin_bot_write(host)
        .await
        .map_err(uncertain)?;
    seal.finish(host).await.map_err(uncertain)?;
    Ok(result)
}

pub(crate) fn publishes(host: &Host, frame: &crate::api::Command) -> bool {
    use crate::api::Command;
    matches!(
        frame,
        Command::CreateBot { .. }
            | Command::ArchiveBot { .. }
            | Command::RestoreBot { .. }
            | Command::DeleteBot { .. }
            | Command::ResolveBotProposal { accept: true, .. }
    ) && host
        .control_plane_slot()
        .get()
        .is_some_and(|cp| cp.is_auto())
}

/// A cached reply can carry the full profile. Check the current owner before
/// looking up receipts. Raw thread IDs on forwarded commands belong to the peer.
#[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
pub(crate) fn admit(host: &Host, frame: &crate::api::Command) -> Result<(), CommandError> {
    use crate::api::Command;
    if !host
        .control_plane_slot()
        .get()
        .is_some_and(|cp| cp.is_auto())
    {
        return Ok(());
    }
    let id = match frame {
        Command::UpdateBot { bot_id, .. }
        | Command::ResetBotMemory { bot_id, .. }
        | Command::BotChatTab { bot_id, .. }
        | Command::ListBotWork { bot_id, .. }
        | Command::ListBotNotes { bot_id, .. }
        | Command::WriteBotNotes { bot_id, .. } => bot_id.clone(),
        Command::MemoryEffectivePrompt {
            bot_id: Some(id), ..
        } => BotId::new(id),
        Command::CreateBot { .. }
        | Command::ListBotProposals { .. }
        | Command::ResolveBotProposal { .. }
        | Command::ArchiveBot { .. }
        | Command::RestoreBot { .. }
        | Command::DeleteBot { .. } => {
            View::read(host)?.ok_or_else(unavailable)?;
            return Ok(());
        }
        Command::ChangeThread { thread_id, .. }
        | Command::ClearSession { thread_id, .. }
        | Command::DeleteThread { thread_id, .. }
        | Command::ArchiveThread { thread_id, .. }
        | Command::ResumeQueue { thread_id, .. }
        | Command::HoldQueue { thread_id, .. }
        | Command::EditQueued { thread_id, .. }
        | Command::ListQueued { thread_id, .. }
        | Command::CancelQueued { thread_id, .. }
        | Command::ReorderQueued { thread_id, .. }
        | Command::PromoteToSteer { thread_id, .. }
        | Command::RetryThread { thread_id, .. }
        | Command::GoalControl { thread_id, .. }
        | Command::ResolveRequest { thread_id, .. } => {
            let Some(card) = host
                .store()
                .card(thread_id)
                .filter(|c| c.kind == goat2_contracts::ThreadKind::Bot)
            else {
                return Ok(());
            };
            card.bot_id.ok_or_else(missing)?
        }
        _ => return Ok(()),
    };
    host.roster_bot(&id).map(|_| ()).ok_or_else(missing)
}
