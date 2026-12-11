//! Strictly REST-only Discord v10 passive channel reader and human-confirmed reply sender.
//!
//! This adapter intentionally opens **zero** Discord Gateway WebSocket connections, making it
//! structurally incapable of unprompted auto-replies in public channels. It supports only:
//! 1. Watermark-based incremental reads (`GET /channels/{channel_id}/messages`) sorted in ascending
//!    numeric snowflake order.
//! 2. Explicit, human-confirmed 1-click draft replies (`POST /channels/{channel_id}/messages`)
//!    with `allowed_mentions: { "parse": [] }` and strict pre-send vs ambiguous failure separation.

mod client;

pub use client::{
    DISCORD_API_V10_BASE_URL, DISCORD_MAX_FETCH_LIMIT, DISCORD_MAX_MESSAGE_CHARS,
    DISCORD_PASSIVE_TOKEN_SECRET_KEY, DiscordPassiveClient, DiscordPassiveConfig,
    DiscordPassiveError, DiscordPassiveMessage, DiscordPassiveToken, DiscordPostedMessage,
    compare_snowflakes, validate_snowflake,
};
