//! GOAT 2 host: the bot services, moved up out of goat2-host-core
//! (docs/design/adr-host-core-upward-mcp-bot-split.md, Wave B S3): session briefs and their rotation,
//! receipt guards for a person's messages, waits, the Pool (join, brain lease, replication, views), the
//! bot work ledger and its watchdog, proposals, bot notes over MCP and bot chat tabs.
//!
//! Host-core keeps the bot policy kernel (capabilities, registry, routing, escalation, asks, models,
//! model policy), the host-wide feed (attention, alerts, decisions, expiry), the bot commands (the
//! registry's write path) and the bot tool limits, and reaches this crate only
//! through [goat2_host_core::bot::runtime::BotRuntime], which [BotService] implements and the facade
//! installs through `HostOptions.bot_runtime`.
//!
//! Modules keep goat2-host-core's layout (`crate::bot::...`, `crate::core::...`) so moved files are git
//! renames and their paths still resolve.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub mod bot;

pub use bot::runtime::BotService;

// The host-core modules the moved files name by `crate::...` path.
pub(crate) use goat2_host_core::{api, control_plane, core, engine, memory, scheduled_tasks, util};
#[cfg(test)]
pub(crate) use goat2_host_core::{stall, store, test_store};
