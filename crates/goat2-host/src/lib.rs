//! GOAT 2 engine host (`goat2-host`).
//!
//! One process that ties the thread store, the engine drivers and the contracts together:
//! a mailbox and lane per thread, global caps, follow-up modes, child wake, restart settlement,
//! the agent MCP surface and the WebSocket API the UI uses. See `README.md` in this crate,
//! `docs/lanes/PART1.md` and `docs/structure/`.

pub mod api;
pub mod appearance;

/// The running test binary (goat2-host-testkit).
#[cfg(test)]
pub(crate) use goat2_host_testkit::test_self_exe;
pub mod assets;
pub mod auth;
pub mod bot;
pub mod channels;
pub mod checkpoint;
pub mod cli;
pub mod config;
pub mod connect;
pub mod control;
pub mod control_plane;
pub mod core;
pub mod cua;
pub mod cursor;
pub mod dev_import;
pub mod device;
pub mod diagnostics;
pub mod engine;
pub mod files;
pub mod forge;
pub mod gateway;
pub mod grants;
pub mod html_render;
pub mod http_guard;
pub mod keep_awake;
pub mod lifecycle;
pub mod logging;
pub mod mcp;
pub mod mcp_servers;
pub mod memory;
pub mod pen_links;
pub mod pen_service;
pub mod pen_supervisor;
pub mod phone_pairing;
pub mod phones;
pub mod pressure;
pub mod projects;
pub mod providers;
pub mod remote_links;
pub mod remote_update;
pub mod remote_update_dispatch;
pub mod sandbox;
pub mod scheduled_tasks;
pub mod screen;
pub mod search;
pub mod secrets;
mod send_trace;
pub mod server;
pub mod settings;
pub mod skills;
pub mod speech;
pub mod ssh;
pub mod stall;
pub mod store;
pub mod terminal;
pub mod thread_actions;
pub mod update;
pub mod util;
pub mod vcs_refs;
pub mod worktree;
pub mod ws;

pub mod service;
