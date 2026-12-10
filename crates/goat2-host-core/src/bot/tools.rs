//! A bot's tools (`BotProfile.tools`, v1 `botProfile.ts:30-46` @ 916b5ccc1b2).
//!
//! GOAT 2 cannot apply a narrower tool list to an engine yet, and neither could GOAT 1: a bot
//! whose tools are narrower than all does not run (v1 `botToolsRefusal`,
//! `apps/server/src/channels/channelBotTools.ts:16-22`, checked at every start by
//! `channelSessionProfileFence.ts:37-48`). Narrowing a bot's tools ends its running work at
//! once, each run with `run.finished` `stoppedBy: "tools_changed"` and v1's reason
//! "Stopped: <name>'s tools changed" (`channelBotToolRevocation.ts:7-41`), and replaces its
//! session (`channelBotToolRevocation.ts:43-47`; here [super::brief::SessionRecord::tools]).
//!
//! Ported: the narrowing rule ([BotTools::narrowed]), the refusal and stop copy, the work it
//! stops (v1 lists the bot's tasks that are dispatching, running or waiting for input; here
//! every thread of the bot with an active run: its own thread and the workers it started).

use std::collections::HashSet;

use goat2_contracts::{
    BotProfile, BotToolAllowlist, BotTools, StoppedBy, ThreadCard, ThreadKind, ThreadStatus,
};

use crate::core::Host;

/// v1 `BotToolNameList` (`botProfile.ts:27-29`): at most 256 names, each at most 256 characters.
pub const MAX_NAMES: usize = 256;
pub const MAX_NAME_CHARS: usize = 256;
/// The switch that turns bot tool limits on ([crate::core::HostOptions::bot_tools_enabled]).
pub const SWITCH_ENV: &str = "GOAT2_BOT_TOOLS";

/// v1 `task.cancelled` reason (`channelBotToolRevocation.ts:31`).
pub fn stopped_reason(bot: &BotProfile) -> String {
    format!("Stopped: {}'s tools changed", bot.name)
}

/// v1 `BotToolNameList`: each name trimmed and non-empty.
pub fn check(tools: &BotTools) -> Result<(), String> {
    for (kind, list) in [
        ("mcpServers", &tools.mcp_servers),
        ("skills", &tools.skills),
    ] {
        let BotToolAllowlist::Only(names) = list else {
            continue;
        };
        if names.len() > MAX_NAMES {
            return Err(format!("tools.{kind} lists more than {MAX_NAMES} names"));
        }
        for name in names {
            if name.trim().is_empty() || name.trim() != name {
                return Err(format!("tools.{kind} names must be trimmed and not empty"));
            }
            if name.chars().count() > MAX_NAME_CHARS {
                return Err(format!(
                    "tools.{kind} names must be at most {MAX_NAME_CHARS} characters"
                ));
            }
        }
    }
    Ok(())
}

/// The bot `card`'s runs belong to: the bot of its own thread, or of the thread that started
/// it on this machine (a local child or a `thread.launch`).
pub(crate) fn owner(host: &Host, card: &ThreadCard) -> Option<BotProfile> {
    if card.kind == ThreadKind::Bot {
        return super::registry::bot_of_thread(host, &card.id);
    }
    let parent = super::routing::parent_thread_id(host, card)?;
    super::registry::bot_of_thread(host, &parent)
}

/// v1 `botToolsRefusal` (`channelBotTools.ts:16-22`): why a run of `card` may not start, when
/// its bot's tools are narrower than all. The destination is where it would run (v1: the
/// provider's name).
pub(crate) fn refusal(host: &Host, card: &ThreadCard) -> Option<String> {
    let bot = owner(host, card)?;
    if !BotTools::narrowed(None, bot.tools.as_ref()) {
        return None;
    }
    let id = card.engine.provider_instance_id.as_str();
    let destination = host
        .inner
        .providers
        .instance(id)
        .and_then(|i| i.display_name.clone())
        .unwrap_or_else(|| id.to_owned());
    Some(format!(
        "{}'s tool limits can't be applied on {destination}.",
        bot.name
    ))
}

/// The stop reason for work launched from `thread` when that thread's bot has narrowed tools
/// (a remote launch that answered after the narrowing, S1b).
pub(crate) fn narrowed_reason(host: &Host, thread: &goat2_contracts::ThreadId) -> Option<String> {
    let card = host.inner.store.card(thread)?;
    let bot = owner(host, &card)?;
    BotTools::narrowed(None, bot.tools.as_ref()).then(|| stopped_reason(&bot))
}

/// v1 `stopForBotToolsChange` (`channelBotToolRevocation.ts:7-41`): cancel all work of `bot`
/// that is dispatching, running or waiting (v1 statuses `dispatching`, `running`,
/// `waiting_input`): every local thread of the bot (its own thread and its workers) that runs,
/// starts, waits for a run slot or has queued input is cancelled with the queue held; a running
/// run ends with `stoppedBy: "tools_changed"` and v1's reason. A start that already passed the
/// fence is caught either here (it is still starting) or by the second check before its run
/// begins ([crate::core::actor] `begin_run`). Threads the bot started on other machines are
/// cancelled there the same way: the cancels are written down first, tried at once and retried
/// with backoff until their machine answers ([crate::mcp::remote_dispatch::run_pending_cancels]);
/// a launch still in flight is cancelled when it answers. Returns the local threads it cancelled.
pub(crate) async fn stop_running(host: &Host, bot: &BotProfile) -> Vec<goat2_contracts::ThreadId> {
    let reason = stopped_reason(bot);
    let owned: Vec<ThreadCard> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter(|c| owner(host, c).is_some_and(|b| b.bot_id == bot.bot_id))
        .collect();
    let mut stopped = Vec::new();
    for card in &owned {
        let busy = card.active_run_id.is_some()
            || matches!(
                card.status,
                ThreadStatus::Queued | ThreadStatus::Running | ThreadStatus::NeedsYou
            );
        if !busy {
            continue;
        }
        let reason = Some(reason.clone());
        // Never queued behind a start in flight (Host::cancel_task).
        let cancelled = host
            .cancel_task(&card.id, reason, Some(StoppedBy::ToolsChanged))
            .await;
        match cancelled {
            Ok(outcome) if outcome.cancelled => stopped.push(card.id.clone()),
            Ok(_) => {}
            Err(refusal) => {
                tracing::warn!(thread = %card.id, bot = %bot.bot_id, reason = %refusal.message, "could not stop a thread after the bot's tools changed");
            }
        }
    }
    let origins: HashSet<goat2_contracts::ThreadId> = owned.into_iter().map(|c| c.id).collect();
    let (queued, _saved) = host.inner.mesh.remote_dispatch().queue_cancels_from(
        &origins,
        &reason,
        Some(StoppedBy::ToolsChanged),
    );
    if queued > 0 {
        let host = host.clone();
        tokio::spawn(async move {
            crate::mcp::remote_dispatch::run_pending_cancels(
                &host,
                chrono::Utc::now().timestamp_millis(),
                true,
            )
            .await;
        });
    }
    stopped
}

/// Retire active and idle provider sessions when the owning bot's capabilities narrow.
pub(crate) async fn stop_for_capabilities(host: &Host, bot: &BotProfile) -> Result<(), String> {
    let reason = format!("Stopped: {}'s capabilities changed", bot.name);
    let mut owned: Vec<(usize, ThreadCard)> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter_map(|card| capability_depth(host, &card, bot).map(|depth| (depth, card)))
        .collect();
    // Children first: a parent's normal cancellation cascade must not obscure their
    // capability-specific stop reason.
    owned.sort_by_key(|(depth, _)| std::cmp::Reverse(*depth));
    let mut failed = false;
    for (_, card) in &owned {
        let live = host
            .runtime_of(&card.id)
            .is_some_and(|runtime| runtime.session_alive || runtime.active_run.is_some())
            || matches!(
                card.status,
                ThreadStatus::Queued | ThreadStatus::Running | ThreadStatus::NeedsYou
            );
        if !live {
            continue;
        }
        // Never queued behind a start in flight (Host::stop_for_capability_change).
        if let Err(refusal) = host
            .stop_for_capability_change(&card.id, reason.clone())
            .await
        {
            failed = true;
            tracing::warn!(thread = %card.id, bot = %bot.bot_id, reason = %refusal.message, "could not stop a thread after capabilities narrowed");
        }
    }
    let origins: HashSet<_> = owned.into_iter().map(|(_, card)| card.id).collect();
    let (queued, _) = host.inner.mesh.remote_dispatch().queue_cancels_from(
        &origins,
        &reason,
        Some(StoppedBy::CapabilitiesChanged),
    );
    if queued > 0 {
        let host = host.clone();
        tokio::spawn(async move {
            crate::mcp::remote_dispatch::run_pending_cancels(
                &host,
                chrono::Utc::now().timestamp_millis(),
                true,
            )
            .await;
        });
    }
    if failed {
        Err("capabilities were saved but at least one session could not be stopped".into())
    } else {
        Ok(())
    }
}

fn capability_depth(host: &Host, card: &ThreadCard, bot: &BotProfile) -> Option<usize> {
    let mut pending = std::collections::VecDeque::from([(card.clone(), 0usize)]);
    let mut visited = HashSet::new();
    let mut direct_bot_id = false;
    while let Some((card, depth)) = pending.pop_front() {
        if !visited.insert(card.id.clone()) {
            continue;
        }
        if card.id == bot.session_thread_id {
            return Some(depth);
        }
        direct_bot_id |= card.bot_id.as_ref() == Some(&bot.bot_id);
        if visited.len() > 1024 {
            return None;
        }
        let mut parents = Vec::new();
        if let Some(parent) = card.parent {
            parents.push(parent.thread_id);
        }
        if let Some(launch) = card.launched_by
            && launch.environment_id.is_none()
        {
            parents.push(goat2_contracts::ThreadId::new(launch.thread_id.as_str()));
        }
        if let Some(side) = card.side_chat_of {
            parents.push(side);
        }
        if let Some(fork) = card.forked_from {
            parents.push(fork.thread_id);
        }
        pending.extend(
            parents
                .into_iter()
                .filter_map(|id| host.inner.store.card(&id).map(|card| (card, depth + 1))),
        );
    }
    direct_bot_id.then_some(0)
}

/// Try every queued remote cancel of narrowed bots now, whatever its backoff (tests, and a
/// person's retry); a failure still backs off from now.
pub async fn retry_remote_cancels(host: &Host) {
    crate::mcp::remote_dispatch::run_pending_cancels(
        host,
        chrono::Utc::now().timestamp_millis(),
        true,
    )
    .await;
}

/// Tests only: the host's remote dispatch service (legacy-peer and lost-answer hooks).
#[doc(hidden)]
pub fn remote_dispatch_for_tests(
    host: &Host,
) -> std::sync::Arc<crate::mcp::remote_dispatch::RemoteDispatchService> {
    host.inner.mesh.remote_dispatch().clone()
}

/// How many remote cancels still wait to reach their machine.
pub fn pending_remote_cancels(host: &Host) -> usize {
    host.inner.mesh.remote_dispatch().pending_cancels().len()
}
