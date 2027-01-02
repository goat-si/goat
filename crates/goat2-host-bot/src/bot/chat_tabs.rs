//! Bot chat tabs (#4246): more chats of one bot beside its session thread, each a `bot` thread
//! of the same bot with its own provider and model ([goat2_contracts::BotProfile::chat_tabs]).
//! A tab shares the bot's identity, instructions, memory, tools and capabilities because every
//! bot lookup by thread ([super::registry::bot_of_thread]) finds the bot through any of its
//! chats. Its model is its card's engine: changing it never changes the bot's default
//! (`change_thread` takes the thread path for a tab), and a new tab starts on the bot's default
//! unless the person picked another model.
//!
//! GOAT 1 had one fixed conversation per bot (`sessionThreadId`); the tab bar follows Orca's
//! bot chats as the issue asks. Closing a tab keeps its thread, so reopening (most recently
//! closed first, like reopening a closed view) brings the conversation back.

use std::sync::Arc;

use goat2_contracts::{
    BOT_CHAT_TABS_MAX, BOT_CHAT_TABS_OPEN_MAX, BotChatTab, BotChatTabAction, BotId, LogEvent,
    ModelSelection, ThreadChanged, ThreadKind, bot::closed_at_order_key,
};

use super::{HostBots as _, registry};
use crate::api::{CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::commands::{NewThread, create_thread, engine_config, start_runtime_mode};

async fn lock_bot_tabs(host: &Host, bot_id: &BotId) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = {
        let mut map = host
            .bot_services()
            .chat_tabs_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.entry(bot_id.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    lock.lock_owned().await
}

fn unlock_bot_tabs(host: &Host, bot_id: &BotId, guard: tokio::sync::OwnedMutexGuard<()>) {
    let mut map = host
        .bot_services()
        .chat_tabs_locks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    drop(guard);
    if let Some(entry) = map.get(bot_id)
        && Arc::strong_count(entry) == 1
    {
        map.remove(bot_id);
    }
}

/// `bot_chat_tab`: open, close or reopen one of a bot's chat tabs. Answers with the tab's thread
/// and the updated profile (also broadcast as `bot_changed`).
pub(crate) async fn bot_chat_tab(
    host: &Host,
    bot_id: &BotId,
    action: BotChatTabAction,
) -> CommandReply {
    let tabs_guard = lock_bot_tabs(host, bot_id).await;
    let result = bot_chat_tab_locked(host, bot_id, action).await;
    unlock_bot_tabs(host, bot_id, tabs_guard);
    result
}

async fn bot_chat_tab_locked(
    host: &Host,
    bot_id: &BotId,
    action: BotChatTabAction,
) -> CommandReply {
    let bot = host
        .roster_bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if bot.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before changing its chats",
        ));
    }
    let (thread_id, updated) = match action {
        BotChatTabAction::Open {
            title,
            model_selection,
        } => open_with_max(host, &bot, title, model_selection, BOT_CHAT_TABS_MAX).await?,
        BotChatTabAction::Close { thread_id } => {
            if thread_id == bot.session_thread_id {
                return Err(command_error(
                    Reason::NotAllowed,
                    "the bot's first chat cannot be closed",
                ));
            }
            let now = crate::util::now_rfc3339();
            let updated = update_tabs(host, bot_id, |tabs| {
                let tab = tabs.iter_mut().find(|t| t.thread_id == thread_id)?;
                if tab.closed_at.is_none() {
                    tab.closed_at = Some(now);
                }
                Some(())
            })?;
            (thread_id, updated)
        }
        BotChatTabAction::Reopen { thread_id } => {
            reopen_with_max_open(host, &bot, thread_id, BOT_CHAT_TABS_OPEN_MAX)?
        }
    };
    Ok(CommandValue {
        bot_id: Some(updated.bot_id.clone()),
        thread_id: Some(thread_id),
        bot: Some(Box::new(updated)),
        ..Default::default()
    })
}

/// Whether a thread's persisted fold and live runtime are completely idle, failing closed when
/// the fold cannot be read.
fn is_fold_and_runtime_idle(host: &Host, thread_id: &goat2_contracts::ThreadId) -> bool {
    let Ok(Some(fold)) = host.store().fold_checked(thread_id) else {
        return false;
    };
    let fold_idle = crate::core::peer_exec::fold_is_idle(&fold)
        && fold.open_requests.is_empty()
        && fold.running_child_ids.is_empty()
        && fold.running_child_registrations.is_empty()
        && fold.pending_handoff.is_none();
    if !fold_idle {
        return false;
    }
    host.runtime_of(thread_id)
        .is_none_or(|rt| !rt.busy && rt.active_run.is_none())
}

/// Whether a closed chat tab is idle and unattached to active work, so auto-eviction at the
/// tab cap can delete its thread cleanly without interrupting work or breaking references.
/// Every check fails closed when underlying state cannot be verified.
fn is_safe_to_evict(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
    cards: &[goat2_contracts::ThreadCard],
    bound_task_threads: Option<&std::collections::HashSet<String>>,
) -> bool {
    if !is_fold_and_runtime_idle(host, thread_id) {
        return false;
    }
    let has_child_or_side_chat = cards.iter().any(|c| {
        c.parent.as_ref().is_some_and(|p| p.thread_id == *thread_id)
            || c.side_chat_of.as_ref() == Some(thread_id)
    });
    if has_child_or_side_chat {
        return false;
    }
    let has_scheduled_task =
        bound_task_threads.is_none_or(|threads| threads.contains(thread_id.as_str()));
    if has_scheduled_task {
        return false;
    }
    if super::waits::has_thread_wait(host, thread_id) {
        return false;
    }
    let has_board = host
        .board()
        .threads_root()
        .join(thread_id.as_str())
        .join("board")
        .join("board.jsonl")
        .exists();
    !has_board
}

fn prune_deleted_tabs(host: &Host, bot_id: &BotId) {
    let _ = update_tabs(host, bot_id, |tabs| {
        let before = tabs.len();
        tabs.retain(|t| host.store().card(&t.thread_id).is_some());
        (tabs.len() != before).then_some(())
    });
}

fn count_live_open_tabs(host: &Host, bot: &goat2_contracts::BotProfile) -> usize {
    bot.chat_tabs
        .iter()
        .filter(|t| t.closed_at.is_none() && host.store().card(&t.thread_id).is_some())
        .count()
}

fn open_tabs_limit_error(max_open_tabs: usize) -> crate::api::CommandError {
    command_error(
        Reason::NotAllowed,
        format!("a bot keeps at most {max_open_tabs} open chats; close an old chat first"),
    )
}

#[allow(clippy::result_large_err)] // reason: returns the contracts CommandError, like the other bot commands
fn reopen_with_max_open(
    host: &Host,
    bot: &goat2_contracts::BotProfile,
    thread_id: Option<goat2_contracts::ThreadId>,
    max_open_tabs: usize,
) -> Result<(goat2_contracts::ThreadId, goat2_contracts::BotProfile), crate::api::CommandError> {
    let Some(thread_id) = thread_id.or_else(|| bot.last_closed_chat().cloned()) else {
        return Err(command_error(
            Reason::ThreadNotFound,
            "this bot has no closed chat to reopen",
        ));
    };
    if thread_id == bot.session_thread_id {
        return Err(command_error(
            Reason::InvalidRequest,
            "the bot's first chat is always open",
        ));
    }
    if host.store().card(&thread_id).is_none() {
        // Its thread is gone (deleted by hand): drop the tab so it is not offered again.
        let _ = update_tabs(host, &bot.bot_id, |tabs| {
            let before = tabs.len();
            tabs.retain(|t| t.thread_id != thread_id);
            (tabs.len() != before).then_some(())
        });
        return Err(command_error(
            Reason::ThreadNotFound,
            "this chat's thread no longer exists",
        ));
    }
    let Some(existing) = bot.chat_tabs.iter().find(|t| t.thread_id == thread_id) else {
        return Err(command_error(
            Reason::ThreadNotFound,
            "not one of this bot's chats",
        ));
    };
    if existing.closed_at.is_some() && count_live_open_tabs(host, bot) >= max_open_tabs {
        return Err(open_tabs_limit_error(max_open_tabs));
    }
    let updated = update_tabs(host, &bot.bot_id, |tabs| {
        let tab = tabs.iter_mut().find(|t| t.thread_id == thread_id)?;
        tab.closed_at = None;
        Some(())
    })?;
    Ok((thread_id, updated))
}

#[allow(clippy::result_large_err)] // reason: returns the contracts CommandError, like the other bot commands
async fn open_with_max(
    host: &Host,
    bot: &goat2_contracts::BotProfile,
    title: Option<String>,
    model_selection: Option<ModelSelection>,
    max_total_tabs: usize,
) -> Result<(goat2_contracts::ThreadId, goat2_contracts::BotProfile), crate::api::CommandError> {
    let max_open_tabs = max_total_tabs.min(BOT_CHAT_TABS_OPEN_MAX);
    // Validate the requested model before evicting any closed tab, so an invalid request
    // never deletes an existing conversation.
    let picked = model_selection.is_some();
    let selection = model_selection.unwrap_or_else(|| bot.default_model_selection.clone());
    if picked {
        match host
            .providers_service()
            .instance(selection.instance_id.as_str())
        {
            None => {
                return Err(command_error(
                    Reason::InvalidRequest,
                    format!("No provider instance {}.", selection.instance_id),
                ));
            }
            Some(instance) if !instance.enabled => {
                return Err(command_error(
                    Reason::InvalidRequest,
                    format!(
                        "provider {} is turned off in settings",
                        selection.instance_id
                    ),
                ));
            }
            Some(_) => {}
        }
        if let Err(unavailable) = super::model_policy::explicit_pick(host, &selection, true) {
            return Err(super::model_policy::command_refusal(&unavailable));
        }
    }
    let selection = super::models::sanitize_selection_options(host, &selection, true);

    // Enforce the open-tabs-only cap (#6599) before any closed-tab eviction: evicting closed
    // history cannot free an open slot.
    if count_live_open_tabs(host, bot) >= max_open_tabs {
        return Err(open_tabs_limit_error(max_open_tabs));
    }

    // A tab whose thread was deleted by hand no longer counts (and leaves the list below).
    let live = bot
        .chat_tabs
        .iter()
        .filter(|t| host.store().card(&t.thread_id).is_some())
        .count();
    let mut evicted = 0usize;
    if live >= max_total_tabs {
        // When total history hits the storage ceiling, delete the oldest idle closed tab(s)
        // (with 7-day soft-delete recovery when enabled) so daily users who open and close chats
        // never hit a dead end. Never drop a tab whose thread still exists: only remove entries
        // whose delete_thread succeeds.
        let mut closed_candidates: Vec<(&str, usize, goat2_contracts::ThreadId)> = bot
            .chat_tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let at = t.closed_at.as_deref()?;
                host.store()
                    .card(&t.thread_id)
                    .is_some()
                    .then(|| (at, i, t.thread_id.clone()))
            })
            .collect();
        closed_candidates.sort_by(|a, b| {
            closed_at_order_key(a.0)
                .cmp(&closed_at_order_key(b.0))
                .then(a.1.cmp(&b.1))
        });

        let cards = host.store().cards();
        let bound_task_threads: Option<std::collections::HashSet<String>> =
            host.scheduled_tasks().list_tasks(None).ok().map(|tasks| {
                tasks
                    .into_iter()
                    .filter_map(|t| t.bound_thread_id)
                    .collect()
            });
        let needed = live.saturating_add(1).saturating_sub(max_total_tabs);
        for (_, _, candidate_id) in closed_candidates {
            if evicted >= needed {
                break;
            }
            if !is_safe_to_evict(host, &candidate_id, &cards, bound_task_threads.as_ref()) {
                continue;
            }
            // Re-check fold/runtime idleness right before deletion to narrow any TOCTOU window.
            if !is_fold_and_runtime_idle(host, &candidate_id) {
                continue;
            }
            if host.delete_thread(&candidate_id).await.is_ok() {
                let mut view = bot.clone();
                view.session_thread_id = candidate_id;
                let _ = super::brief::forget_record(host, &view);
                // Persist removal immediately so any later failure (create_thread, append,
                // update_tabs, archive) cannot leave a dangling chat_tabs entry that breaks
                // Fleet Hub archive export.
                prune_deleted_tabs(host, &bot.bot_id);
                evicted += 1;
            }
        }
    }

    // Re-read the bot after any awaited eviction so archive/delete concurrent with eviction
    // is never bypassed.
    let current_bot = host
        .roster_bot(&bot.bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if current_bot.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before changing its chats",
        ));
    }
    if count_live_open_tabs(host, &current_bot) >= max_open_tabs {
        return Err(open_tabs_limit_error(max_open_tabs));
    }
    let live_after = current_bot
        .chat_tabs
        .iter()
        .filter(|t| host.store().card(&t.thread_id).is_some())
        .count();
    if live_after >= max_total_tabs {
        let closed_live_after = current_bot
            .chat_tabs
            .iter()
            .filter(|t| t.closed_at.is_some() && host.store().card(&t.thread_id).is_some())
            .count();
        let message = if closed_live_after == 0 {
            format!("a bot keeps at most {max_total_tabs} open chats; close an old chat first")
        } else {
            format!(
                "a bot keeps at most {max_total_tabs} chats, and every closed chat is still busy or bound to active work; close another chat or wait for it to finish"
            )
        };
        return Err(command_error(Reason::NotAllowed, message));
    }

    // The new chat runs as the bot's session thread runs now (its runtime mode), so a chat tab
    // never widens or narrows what the bot may do.
    let runtime_mode = host
        .store()
        .card(&current_bot.session_thread_id)
        .map(|card| card.engine.runtime_mode)
        .unwrap_or_else(|| start_runtime_mode(None, None));
    let person_title = title
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .map(|t| {
            goat2_contracts::text::clamp_chars(&t, goat2_contracts::limits::CARD_TITLE_MAX_CHARS)
        });
    let card = create_thread(
        host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Bot,
            title: person_title
                .clone()
                .unwrap_or_else(|| current_bot.name.clone()),
            bot_id: Some(current_bot.bot_id.clone()),
            parent: None,
            launched_by: None,
            side_chat_of: None,
            engine: engine_config(&selection, runtime_mode, host.options().default_cwd.clone()),
            bot_work_kind: None,
        },
    )
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    let thread_id = card.id.clone();
    if person_title.is_some()
        && let Err(e) = host.append(
            &thread_id,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title_source: Some(Some(goat2_contracts::TitleSource::Person)),
                ..Default::default()
            }))],
        )
    {
        let _ = host.delete_thread_hard(&thread_id).await;
        return Err(command_error(Reason::Internal, e.to_string()));
    }
    let updated = match update_tabs(host, &current_bot.bot_id, |tabs| {
        tabs.retain(|t| host.store().card(&t.thread_id).is_some());
        tabs.push(BotChatTab {
            thread_id: thread_id.clone(),
            closed_at: None,
        });
        Some(())
    }) {
        Ok(updated) => updated,
        Err(err) => {
            let _ = host.delete_thread_hard(&thread_id).await;
            return Err(err);
        }
    };
    Ok((thread_id, updated))
}

/// Change a bot's chat tabs under the profile write lock; `change` returns None when the tab is
/// not the bot's (answered `thread_not_found`).
#[allow(clippy::result_large_err)] // reason: returns the contracts CommandError, like the other bot commands
fn update_tabs(
    host: &Host,
    bot_id: &BotId,
    change: impl FnOnce(&mut Vec<BotChatTab>) -> Option<()>,
) -> Result<goat2_contracts::BotProfile, crate::api::CommandError> {
    let mut found = false;
    let updated = registry::update_bot_if(host, bot_id, |b| {
        let before = b.chat_tabs.clone();
        found = change(&mut b.chat_tabs).is_some();
        found && b.chat_tabs != before
    })
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if !found {
        return Err(command_error(
            Reason::ThreadNotFound,
            "not one of this bot's chats",
        ));
    }
    Ok(updated)
}

#[cfg(test)]
#[path = "chat_tabs_tests.rs"]
mod tests;
