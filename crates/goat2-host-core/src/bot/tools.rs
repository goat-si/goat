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
use crate::core::actor::Msg;

/// v1 `BotToolNameList` (`botProfile.ts:27-29`): at most 256 names, each at most 256 characters.
pub const MAX_NAMES: usize = 256;
pub const MAX_NAME_CHARS: usize = 256;
/// The switch that turns bot tool limits on ([crate::core::HostOptions::bot_tools_enabled]).
pub const SWITCH_ENV: &str = "GOAT2_BOT_TOOLS";

/// Bot tool limits are off unless the host turns them on (`GOAT2_BOT_TOOLS=1`). S1c closes the
/// remote launch races; turning them on by default is the owner's decision (coordinator
/// 2026-12-05), made in its own one-line change.
pub fn switch_enabled(value: Option<&str>) -> bool {
    value == Some("1")
}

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

/// Persist cancellation of the bot's dispatched work before its profile is narrowed.
pub(crate) fn queue_remote_cancels(host: &Host, bot: &BotProfile) -> std::io::Result<usize> {
    let mut origins: HashSet<_> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter(|c| owner(host, c).is_some_and(|b| b.bot_id == bot.bot_id))
        .map(|c| c.id)
        .collect();
    origins.extend(host.inner.remote_dispatch.bot_dispatch_origins(&bot.bot_id));
    host.inner.remote_dispatch.queue_cancels_from(
        &origins,
        &stopped_reason(bot),
        Some(StoppedBy::ToolsChanged),
    )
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
        let cancelled = crate::core::commands::ask(host, &card.id, |tx| Msg::CancelTask {
            reason,
            stopped_by: Some(StoppedBy::ToolsChanged),
            reply: tx,
        })
        .await;
        match cancelled {
            Ok(outcome) if outcome.cancelled => stopped.push(card.id.clone()),
            Ok(_) => {}
            Err(refusal) => {
                tracing::warn!(thread = %card.id, bot = %bot.bot_id, reason = %refusal.message, "could not stop a thread after the bot's tools changed");
            }
        }
    }
    let host = host.clone();
    tokio::spawn(async move {
        crate::mcp::remote_dispatch::run_pending_cancels(
            &host,
            chrono::Utc::now().timestamp_millis(),
            true,
        )
        .await;
    });
    stopped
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
    host.inner.remote_dispatch.clone()
}

/// How many remote cancels still wait to reach their machine.
pub fn pending_remote_cancels(host: &Host) -> usize {
    host.inner.remote_dispatch.pending_cancels().len()
}
