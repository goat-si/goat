//! The local registry also contains retired histories and unrelated local bots.
//! Only the installed owner's applied mapping can promote a profile into the fleet.
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::control_plane::roster::{self, Pending, View, unavailable};
use goat2_contracts::{BotId, BotProfile, BotRole};
use goat2_control::{ControlNode, state::HubState};

use super::registry;
use crate::api::{CardUpdate, CommandError, CommandValue, Reason, WsHost, command_error};
use crate::bot::runtime::BotWrite;
use crate::core::Host;

fn missing() -> CommandError {
    command_error(Reason::BotNotFound, "bot not found")
}

// None is reserved for standalone/manual. Contention, an empty learner and
// an uninstalled generation must never fall through to the local registry.
#[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
fn read(host: &Host) -> Result<Option<View>, CommandError> {
    let Some(cp) = host.control_plane_slot().get().filter(|cp| cp.is_auto()) else {
        return if host.hub_managed() {
            Err(unavailable())
        } else {
            Ok(None)
        };
    };
    if (host.options().bot_runtime.is_some() && !host.bot_runtime().fleet_hub_enabled(host))
        || host.bot_runtime().bot_writes_frozen(host)
        || host.is_shutting_down()
    {
        return Err(unavailable());
    }
    let local = host.this_machine().ok_or_else(unavailable)?;
    View::installed(cp, &local.node_id)
        .map(Some)
        .ok_or_else(unavailable)
}

async fn commit(
    host: &Host,
    view: &View,
    next: BTreeMap<String, String>,
) -> Result<(), CommandError> {
    let current = read(host)?.ok_or_else(unavailable)?;
    view.commit(current, || host.notify_host_status(), next)
        .await
}

impl Host {
    pub fn remember_hub_archives(&self, node: &ControlNode, hub: &HubState) -> Result<(), String> {
        if hub.generation == 1 && hub.reservations.get(&hub.owner) == Some(&node.id()) {
            for bot in self.bots_snapshot() {
                archive(self, node, hub, &bot).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub fn roster_bots(&self) -> Vec<BotProfile> {
        self.project_bots(false)
    }

    pub(crate) fn project_bots(&self, management: bool) -> Vec<BotProfile> {
        let Ok(view) = read(self) else {
            return Vec::new();
        };
        let mut bots = self.bots_snapshot();
        if let Some(view) = view {
            bots.retain(|b| {
                view.contains(b)
                    || management
                        && archive(self, &view.node, &view.hub, b).is_ok_and(|a| a.is_some())
            });
        }
        bots
    }

    pub fn roster_bot(&self, id: &BotId) -> Option<BotProfile> {
        let view = read(self).ok()?;
        self.bot(id)
            .filter(|bot| view.is_none_or(|view| view.contains(bot)))
    }

    pub fn roster_main(&self) -> Option<BotProfile> {
        self.roster_bots()
            .into_iter()
            .find(|bot| bot.role == BotRole::Main)
    }
}

fn archive_path(host: &Host, id: &BotId) -> std::path::PathBuf {
    registry::bot_dir(&host.options().data_dir, id).join("roster-archive.json")
}

fn archive(
    host: &Host,
    node: &ControlNode,
    hub: &HubState,
    bot: &BotProfile,
) -> std::io::Result<Option<roster::Archived>> {
    if bot.archived_at.is_none() || !registry::is_safe_bot_id(&bot.bot_id) {
        return Ok(None);
    }
    roster::archive(&archive_path(host, &bot.bot_id), node, hub, bot, || {
        archived_session(host, bot)
    })
}

fn archived_session(host: &Host, bot: &BotProfile) -> bool {
    host.store().card(&bot.session_thread_id).is_some_and(|c| {
        c.kind == goat2_contracts::ThreadKind::Bot
            && c.machine.is_none()
            && c.bot_id.as_ref() == Some(&bot.bot_id)
            && c.archived_at.is_some()
    })
}

pub(crate) use roster::Edit;

#[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
fn prepare(
    host: &Host,
    view: &View,
    edit: Edit<'_>,
    next: &mut BTreeMap<String, String>,
) -> Result<(), CommandError> {
    let Some(id) = edit.id() else { return Ok(()) };
    let bot = host
        .bot(id)
        .filter(|_| registry::is_safe_bot_id(id))
        .ok_or_else(missing)?;
    edit.prepare(
        &archive_path(host, id),
        &view.node,
        &view.hub,
        &bot,
        next,
        || archived_session(host, &bot),
    )
}

// Keep the local operation and its command reply off the caller's stack.
// Restore and delete can be polled together on a 2 MiB runtime thread.
pub(crate) fn edit<'a, E: From<CommandError> + 'a>(
    host: &'a Host,
    edit: Edit<'a>,
    effect: impl Future<Output = Result<CommandValue, E>> + 'a,
) -> impl Future<Output = Result<CommandValue, E>> + 'a {
    Box::pin(EDITOR.scope(host.clone(), async move {
        let editor = enter(host, Some(edit)).await?;
        run_edit(host, editor.view, edit, Box::pin(effect)).await
    }))
}

tokio::task_local! { static EDITOR: Host; }

impl Host {
    /// Ordinary producers hold a shared guard during admission and sealing.
    /// Only the editor itself returns None, under its existing exclusive guard.
    /// Nested actor calls must borrow the command's BotWrite instead.
    pub fn roster_writer(&self) -> Result<Option<tokio::sync::RwLockReadGuard<'_, ()>>, String> {
        if EDITOR
            .try_with(|h| Arc::ptr_eq(&h.inner, &self.inner))
            .unwrap_or(false)
            && BotWrite::current(self).is_none()
        {
            return Ok(None);
        }
        self.bot_admission()
            .roster
            .try_read()
            .map(Some)
            .map_err(|_| "Hub roster edit in progress".into())
    }

    pub async fn reconcile_roster(&self) -> Result<(), String> {
        EDITOR
            .scope(self.clone(), enter(self, None))
            .await
            .map(drop)
            .map_err(|e| e.message)
    }
}

// Hold the same exclusive admission across recovery and the requested edit.
struct Editor<'a> {
    _guard: Option<tokio::sync::RwLockWriteGuard<'a, ()>>,
    _ticket: BotWrite,
    view: Option<View>,
}

async fn enter<'a>(
    host: &'a Host,
    requested: Option<Edit<'_>>,
) -> Result<Editor<'a>, CommandError> {
    let retryable = requested.is_some() && host.options().bot_runtime.is_some();
    let (guard, mut view) = roster::enter_clean(
        retryable,
        || read(host).map_err(Box::new),
        || host.bot_admission().try_edit(),
        || BotWrite::current(host).is_some(),
        || host.bot_runtime().finish_bot_write(host, true),
    )
    .await?;
    let _ticket = BotWrite::admit(host).map_err(|why| command_error(Reason::BrainFenced, why))?;

    if let Some(current) = &view
        && let Some(pending) = current.pending(host.bots_snapshot(), requested, |id| {
            registry::is_safe_bot_id(id).then(|| archive_path(host, id))
        })?
    {
        let edit = pending.edit();
        let effect = async {
            match &pending {
                Pending::Restore(id) => super::restore_local(host, id).await,
                Pending::Archive(id, stamp) => super::archive_local(host, id, stamp).await,
            }
        };
        Box::pin(run_edit(host, view, edit, Box::pin(effect))).await?;
        let current = read(host)?.ok_or_else(unavailable)?;
        current.clean()?;
        view = Some(current);
    }
    Ok(Editor {
        _guard: guard,
        _ticket,
        view,
    })
}

/// Stage under the normal bot guard. Actor requests share that guard. Release
/// the transfer writer and finish sealing BEFORE submitting the clean-only
/// roster CAS. Keep a separate local ticket through publication and resealing.
async fn run_edit<E: From<CommandError>>(
    host: &Host,
    view: Option<View>,
    edit: Edit<'_>,
    effect: impl Future<Output = Result<CommandValue, E>>,
) -> Result<CommandValue, E> {
    let mut next = view
        .as_ref()
        .map(|v| v.hub.roster.clone())
        .unwrap_or_default();
    let previous = if view.is_some() && matches!(edit, Edit::Create) {
        host.bots_snapshot()
    } else {
        Vec::new()
    };
    let begin = || async {
        host.bot_runtime()
            .begin_bot_write(host)
            .await
            .map_err(|why| command_error(Reason::BrainFenced, why))
    };
    let uncertain = |why| command_error(Reason::UnknownOutcome, why);
    let publish_first = matches!(edit, Edit::Delete(_) | Edit::Restore(_));
    if let Some(view) = &view
        && publish_first
    {
        // Keep files, archive stamps, paused routines and queue holds intact
        // through the first seal and CAS. An interrupted restore may have
        // published its exact mapping already.
        prepare(host, view, edit, &mut next)?;
        if matches!(edit, Edit::Delete(_)) || next != view.hub.roster {
            begin().await?.seal(host).await.map_err(uncertain)?;
            commit(host, view, next.clone()).await?;
        }
    }
    let write = begin().await?;
    let staged = write
        .scope(host, async {
            if let Some(view) = &view {
                if !publish_first {
                    prepare(host, view, edit, &mut next)?;
                } else if let Edit::Restore(id) = edit {
                    let now = read(host)?.ok_or_else(unavailable)?;
                    let bot = host.bot(id).ok_or_else(missing)?;
                    if !Arc::ptr_eq(&view.node, &now.node)
                        || now.hub.roster != next
                        || !archive(host, &now.node, &now.hub, &bot)
                            .ok()
                            .flatten()
                            .is_some_and(|a| a.published(&now.hub))
                    {
                        return Err(unavailable().into());
                    }
                }
            }
            effect.await
        })
        .await;
    write.seal(host).await.map_err(uncertain)?;
    let result = staged?;
    let Some(view) = view else { return Ok(result) };
    if publish_first {
        return Ok(result);
    }
    let id = result.bot_id.as_ref().ok_or_else(missing)?;
    if matches!(edit, Edit::Create) {
        if previous.iter().any(|bot| &bot.bot_id == id) {
            return if host.roster_bot(id).is_some() {
                Ok(result)
            } else {
                Err(missing().into())
            };
        }
        view.insert(&mut next, id)?;
    }
    commit(host, &view, next).await?;
    let update = if matches!(edit, Edit::Archive(..)) {
        CardUpdate::BotRemoved { bot_id: id.clone() }
    } else {
        CardUpdate::BotChanged(Arc::new(host.roster_bot(id).ok_or_else(unavailable)?))
    };
    let _ = host.cards_tx().send(update);
    // Roster invalidates the old manifest. Require a copy of the new allowlist.
    let seal = host
        .bot_runtime()
        .begin_bot_write(host)
        .await
        .map_err(uncertain)?;
    seal.seal(host).await.map_err(uncertain)?;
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
    ) && host.hub_managed()
}

/// A cached reply can carry the full profile. Check the current owner before
/// looking up receipts. Raw thread IDs on forwarded commands belong to the peer.
#[allow(clippy::result_large_err)] // reason: preserve the shared command error at admission
pub(crate) fn admit(
    host: &Host,
    frame: &crate::api::Command,
    local: bool,
) -> Result<(), CommandError> {
    use crate::api::Command;
    if !host.hub_managed() {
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
        Command::RestoreBot { bot_id, .. } | Command::DeleteBot { bot_id, .. } if !local => {
            let view = read(host)?.ok_or_else(unavailable)?;
            let bot = host.bot(bot_id).ok_or_else(missing)?;
            return archive(host, &view.node, &view.hub, &bot)
                .ok()
                .flatten()
                .filter(|a| {
                    !a.local_only()
                        && (!a.published(&view.hub) || matches!(frame, Command::RestoreBot { .. }))
                })
                .map(drop)
                .ok_or_else(missing);
        }
        Command::CreateBot { .. }
        | Command::ListBotProposals { .. }
        | Command::ResolveBotProposal { .. }
        | Command::ArchiveBot { .. }
        | Command::RestoreBot { .. }
        | Command::DeleteBot { .. } => {
            read(host)?.ok_or_else(unavailable)?;
            return Ok(());
        }
        Command::ChangeThread { thread_id, .. }
        | Command::ClearSession { thread_id, .. }
        | Command::RewindBranch { thread_id, .. }
        | Command::SwitchBranch { thread_id, .. }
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
        | Command::ResolveRequest { thread_id, .. }
        | Command::SendChatApproval { thread_id, .. } => {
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
