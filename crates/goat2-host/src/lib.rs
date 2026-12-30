//! GOAT 2 engine host (`goat2-host`).
//!
//! One process that ties the thread store, the engine drivers and the contracts together:
//! a mailbox and lane per thread, global caps, follow-up modes, child wake, restart settlement,
//! the agent MCP surface and the WebSocket API the UI uses. See `README.md` in this crate,
//! `docs/lanes/PART1.md` and `docs/structure/`.
//!
//! After PART_HOT Wave 2 this crate is the composition root: `server` (the HTTP listener, version
//! stamps and the start functions), the Pen service and supervisor, logging, the bins and `tests/`.
//! Every other module lives in a `goat2-host-*` crate (`docs/structure/41_host_crates.md`) and keeps its
//! path here through one line below. A module that also has a part here (a router and a host half, or
//! tests that need the facade) is a local `pub mod` holding both.

pub use goat2_host_core::api;
pub use goat2_host_core::appearance;
pub use goat2_host_core::artifacts;
pub use goat2_host_core::assets;
pub mod auth;
pub use goat2_host_bot::bot;
pub use goat2_host_cli::cli;
pub use goat2_host_cloud::cloud;
pub use goat2_host_core::channels;
pub use goat2_host_core::checkpoint;
pub use goat2_host_core::config;
pub mod connect;
pub use goat2_host_control_runtime::control;
pub use goat2_host_core::control_plane;
pub mod core;
pub mod cua;
pub use goat2_host_core::cursor;
pub use goat2_host_core::dev_import;
pub use goat2_host_core::device;
pub use goat2_host_core::diagnostics;
pub use goat2_host_core::engine;
pub use goat2_host_core::files;
pub use goat2_host_core::forge;
pub use goat2_host_core::gateway;
pub use goat2_host_core::grants;
pub use goat2_host_core::html_render;
pub use goat2_host_core::identity;
pub mod http_guard;
pub use goat2_host_core::keep_awake;
pub use goat2_host_core::lifecycle;
pub mod logging;
pub mod mcp;
pub use goat2_host_core::mcp_servers;
pub use goat2_host_core::memory;
pub use goat2_host_mesh::pen_lan;
pub mod pen_links;
pub mod pen_service;
pub use goat2_host_mesh::pen_supervisor;
pub mod phone_pairing;
pub use goat2_host_core::phones;
pub use goat2_host_core::pressure;
pub use goat2_host_core::projects;
pub use goat2_host_core::providers;
pub use goat2_host_core::remote_links;
pub use goat2_host_core::sandbox;
pub use goat2_host_core::scheduled_tasks;
pub use goat2_host_core::screen;
pub mod search {
    pub use goat2_host_core::search::*;
    pub use goat2_host_ws::search::ws;
}
pub use goat2_host_core::secrets;
pub mod server;
pub use goat2_host_core::service;
pub use goat2_host_core::settings;
pub use goat2_host_core::skills;
pub use goat2_host_core::speech;
pub use goat2_host_core::ssh;
pub use goat2_host_core::stall;
pub use goat2_host_core::store;
pub use goat2_host_core::terminal;
pub use goat2_host_core::thread_actions;
pub use goat2_host_core::update;
pub use goat2_host_core::util;
pub use goat2_host_core::vcs_refs;
pub use goat2_host_worktree_runtime::worktree;
mod version;
pub mod ws {
    pub use goat2_host_core::ws::remote_panel;
    pub use goat2_host_ws::ws::*;
}
