//! GOAT 2 host: the host core (PART_HOT Wave 2 W2-core, `docs/lanes/PART_HOT_W2.md` §2): the `Host` actor
//! and its commands, bots, control, thread actions, scheduled tasks, grants, appearance, dev import,
//! lifecycle, the sandbox, every host half of the split MCP and WebSocket files, and the Wave 1 glue
//! files. It names goat2-host-ports and the crates below it, never the WebSocket, MCP or CLI routers;
//! goat2-host re-exports every module at its old path (`goat2_host::core::...`).

pub use goat2_host_assets::{appearance, assets, files, html_render};
pub use goat2_host_engines::engine;
pub use goat2_host_gateway::mcp_servers;
pub use goat2_host_kit::{auth, http_guard, keep_awake, pressure, settings, stall, util};
pub use goat2_host_mesh::{
    code_join, control_plane, identity, machine_invite, pen_links, phones, remote_links, tailnet,
};
pub use goat2_host_ports::{api, checkpoint, vcs_refs};
pub use goat2_host_projects::sandbox;
pub use goat2_host_screen::{cursor, screen};
pub use goat2_host_service::{config, ssh, update};

pub mod artifacts;
pub mod auto_update;
pub mod bot;
pub mod channels;
pub mod control;
pub mod core;
pub mod cua;
pub mod dev_import;
pub use goat2_host_device as device;
pub mod diagnostics;
pub mod forge;
pub mod gate_log;
pub mod gateway;
mod git_text;
#[cfg(test)]
use goat2_host_worktree::git_text_history;
mod google_disconnect;
pub mod grants;
pub mod lifecycle;
pub mod mcp;
pub mod memory;
pub mod opencodex_child_sync;
pub mod projects;
pub mod prompt_suggestions;
pub mod providers;
pub mod push;
pub mod runtime_locations;
pub mod scheduled_tasks;
pub mod search;
pub mod secrets;
use goat2_host_mesh::send_trace;
pub use goat2_host_skills as skills;
pub use goat2_host_speech as speech;
pub mod ssh_connect;
pub use goat2_host_store as store;
pub mod terminal;
#[cfg(any(test, feature = "test-support"))]
pub mod test_store;
pub mod thread_actions;
pub mod worktree;
pub mod ws;

pub mod service;

pub(crate) mod pen_service {
    pub(crate) use goat2_host_peer::pen::pen_channel;
}

pub(crate) mod server {
    #[cfg(test)]
    pub(crate) use goat2_host_service::host_process::{HostJson, HostJsonSnapshots};

    #[cfg(test)]
    pub(crate) mod test_support {
        pub(crate) use goat2_host_testkit::private_tempdir;
    }
}
