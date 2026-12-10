//! Host-core's side of the bot modules that moved to goat2-host-bot: each keeps its old
//! `crate::bot::<module>` path for the stay-side callers, with the data types and pure items they
//! name, and forwards the rest to the installed [crate::bot::runtime::BotRuntime].

pub mod brief;
pub mod chat_tabs;
pub mod commands;
pub mod guards;
pub mod mcp;
pub mod pool;
pub mod pool_brain;
pub mod pool_sync;
pub mod pool_view;
pub mod proposals;
pub mod tools;
pub mod waits;
pub mod watchdog;
pub mod work_ledger;
