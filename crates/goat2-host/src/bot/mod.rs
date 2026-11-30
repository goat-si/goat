//! Bots on the host (PRD part2/bot.md): the bot registry and main bot, a bot's default model
//! resolved against the live provider catalog, and the bot commands from the UI. The core calls
//! in through single-call hooks (boundary agreed with lane E).

pub mod commands;
pub mod models;
pub mod registry;

use crate::core::Host;

/// Hook (host start): background work of the bot module.
pub(crate) fn start(host: &Host) {
    models::start(host);
}
