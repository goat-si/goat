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

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub use goat2_host_bot::bot;
pub use goat2_host_cli::{cli, connect};
pub use goat2_host_cloud::cloud;
pub use goat2_host_control_runtime::control;
pub use goat2_host_core::{
    api, appearance, artifacts, assets, channels, checkpoint, config, control_plane, cursor,
    dev_import, device, diagnostics, engine, files, forge, gateway, grants, html_render, identity,
    keep_awake, lifecycle, mcp_servers, memory, phones, pressure, projects, providers,
    remote_links, sandbox, scheduled_tasks, screen, secrets, service, settings, skills, speech,
    ssh, stall, store, terminal, thread_actions, update, util, vcs_refs,
};
pub use goat2_host_mesh::{pen_lan, pen_links, pen_supervisor};
pub use goat2_host_worktree_runtime::worktree;
pub use goat2_host_ws::phone_pairing;

pub mod auth;
pub mod core;
pub mod cua;
pub mod http_guard;
pub mod logging;
pub mod mcp;
pub mod pen_service;
pub mod search {
    pub use goat2_host_core::search::*;
    pub use goat2_host_ws::search::ws;
}
pub mod server;
mod version;
pub mod ws {
    pub use goat2_host_core::ws::remote_panel;
    pub use goat2_host_ws::ws::*;
}
