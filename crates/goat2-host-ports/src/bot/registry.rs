//! The bot registry's instructions limit (moved from goat2-host `bot/registry.rs`, PART_HOT Wave 2
//! W2-mcp): the bot store and the MCP router's `bot.create` / `bot.update` pre-validation both check it.

/// The bot store refuses instructions over 16384 UTF-8 bytes before writing (contracts check
/// the 16384-character limit; JSON Schema cannot count bytes).
pub fn instructions_fit(text: Option<&str>) -> bool {
    text.is_none_or(|t| t.len() <= goat2_contracts::limits::BOT_INSTRUCTIONS_MAX_BYTES)
}
