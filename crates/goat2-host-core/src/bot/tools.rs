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

use goat2_contracts::{BotProfile, BotToolAllowlist, BotTools, StoppedBy, ThreadCard, ThreadKind};

use crate::core::Host;

/// v1 `BotToolNameList` (`botProfile.ts:27-29`): at most 256 names, each at most 256 characters.
pub const MAX_NAMES: usize = 256;
pub const MAX_NAME_CHARS: usize = 256;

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

/// v1 `stopForBotToolsChange` (`channelBotToolRevocation.ts:7-41`): end every running thread of
/// `bot` (its own thread and its workers) with `stoppedBy: "tools_changed"`. Returns the
/// threads it interrupted.
pub(crate) async fn stop_running(host: &Host, bot: &BotProfile) -> Vec<goat2_contracts::ThreadId> {
    let reason = stopped_reason(bot);
    let running: Vec<ThreadCard> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter(|c| c.active_run_id.is_some())
        .filter(|c| owner(host, c).is_some_and(|b| b.bot_id == bot.bot_id))
        .collect();
    let mut stopped = Vec::new();
    for card in running {
        let args = crate::api::InterruptArgs {
            thread_id: card.id.clone(),
            run_id: card.active_run_id.clone(),
            reason: Some(reason.clone()),
            stopped_by: Some(StoppedBy::ToolsChanged),
            stop_cascade: false,
            client_request_id: None,
        };
        // Held like a person's Stop (PART1 "Stop holds the queue"): v1 cancels the work, so a
        // stopped worker's report does not wake the bot into a refused start.
        match host.interrupt_thread(args, true).await {
            Ok(outcome) if outcome.status == crate::api::InterruptStatus::Interrupted => {
                stopped.push(card.id.clone());
            }
            Ok(_) => {}
            Err(refusal) => {
                tracing::warn!(thread = %card.id, bot = %bot.bot_id, reason = %refusal.message, "could not stop a run after the bot's tools changed");
            }
        }
    }
    stopped
}
