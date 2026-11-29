//! Bots on the host (PRD part2/bot.md): the bot registry and main bot, a bot's default model
//! resolved against the live provider catalog, bot notes (bot.md 6), the session brief and its
//! rotation, and the bot commands from the UI. The core calls in through single-call hooks (boundary agreed with lane E).

pub mod brief;
pub mod commands;
pub mod mcp;
pub mod models;
pub mod notes;
pub mod registry;

use goat2_contracts::{BotProfile, EngineRef, InputId, ThreadCard, ThreadKind};

use crate::core::Host;
use crate::engine::EngineInput;

/// Hook (host start): background work of the bot module.
pub(crate) fn start(host: &Host) {
    models::start(host);
}

/// Hook (before an engine start or a run on a live session): why the bot's engine session must
/// be replaced first, if it must. The caller stops a live session and starts fresh (no resume).
pub(crate) fn rotation_due(
    host: &Host,
    card: &ThreadCard,
    session_ref: Option<&EngineRef>,
) -> Option<&'static str> {
    if card.kind != ThreadKind::Bot {
        return None;
    }
    let bot = registry::bot_of_thread(host, &card.id)?;
    brief::rotation_reason(host, &bot, session_ref)
}

/// A brief waiting for the first turn of a new bot session.
#[derive(Debug, Clone)]
pub(crate) struct PendingBrief {
    bot: BotProfile,
    record: Option<brief::SessionRecord>,
}

/// Hook (first turn of a new engine session): a bot thread's first message carries the frozen
/// brief, as v1 sends its frozen prefix as the session's first message; a worker a bot started
/// gets v1's worker instruction around its task. Returns what [brief_taken] records once the
/// engine accepted the turn; None = nothing to add.
pub(crate) fn apply_brief(
    host: &Host,
    card: &ThreadCard,
    engine_ref: &EngineRef,
    inputs: &mut [EngineInput],
) -> Option<PendingBrief> {
    match card.kind {
        ThreadKind::Bot => {
            let bot = registry::bot_of_thread(host, &card.id)?;
            let ids: Vec<InputId> = inputs.iter().map(|i| i.input_id.clone()).collect();
            let first = inputs.first_mut()?;
            let (prefix, mut record) = brief::build(host, &bot, &first.text, &ids);
            record.engine_ref = Some(engine_ref.clone());
            first.text = prefix;
            Some(PendingBrief {
                bot,
                record: Some(record),
            })
        }
        ThreadKind::Worker => {
            let parent = card.parent.as_ref()?;
            let bot = registry::bot_of_thread(host, &parent.thread_id)?;
            let first = inputs.first_mut()?;
            first.text = brief::worker_prefix(host, &bot, &first.text, &card.id);
            Some(PendingBrief { bot, record: None })
        }
        ThreadKind::User | ThreadKind::Unknown(_) => None,
    }
}

/// Hook: the engine accepted the briefed turn; later starts resume this session.
pub(crate) fn brief_taken(host: &Host, pending: PendingBrief) {
    if let Some(record) = &pending.record
        && let Err(err) = brief::write_record(host, &pending.bot, record)
    {
        tracing::warn!(bot = %pending.bot.bot_id, %err, "bot session record not written");
    }
}
