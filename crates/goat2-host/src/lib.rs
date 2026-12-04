//! GOAT 2 engine host (`goat2-host`).
//!
//! One process that ties the thread store, the engine drivers and the contracts together:
//! a mailbox and lane per thread, global caps, follow-up modes, child wake, restart settlement,
//! the agent MCP surface and the WebSocket API the UI uses. See `README.md` in this crate,
//! `docs/lanes/PART1.md` and `docs/structure/`.

#[cfg(all(test, unix))]
#[path = "../tests/support/write_script.rs"]
mod test_script;

pub mod api;
pub mod appearance;

/// The running test binary, for tests that re-run one test of it in a child process. On Linux it
/// is /proc/self/exe, which still executes the binary after the file was deleted mid-run (kache's
/// auto_clean_superseded_executables, or another build in the same target/, deletes superseded test
/// executables; std::env::current_exe then names a missing path and the spawn fails NotFound).
#[cfg(test)]
pub(crate) fn test_self_exe() -> std::path::PathBuf {
    if cfg!(target_os = "linux") {
        std::path::PathBuf::from("/proc/self/exe")
    } else {
        std::env::current_exe().unwrap()
    }
}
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
