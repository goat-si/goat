//! GOAT 2 host: the host core (PART_HOT Wave 2 W2-core, `docs/lanes/PART_HOT_W2.md` §2): the `Host` actor
//! and its commands, bots, control, thread actions, scheduled tasks, grants, appearance, dev import,
//! lifecycle, the sandbox, every host half of the split MCP and WebSocket files, and the Wave 1 glue
//! files. It names goat2-host-ports and the crates below it, never the WebSocket, MCP or CLI routers;
//! goat2-host re-exports every module at its old path (`goat2_host::core::...`).
//!
//! Modules keep goat2-host's layout so moved files are git renames and their `crate::...` paths still
//! resolve.

pub mod api;
pub use goat2_host_assets::appearance;
pub mod artifacts;
pub mod auto_update;

pub mod assets;
pub mod bot;
pub mod channels;
pub mod checkpoint;
pub use goat2_host_mesh::code_join;
pub mod config;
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
pub mod gate_log;
pub mod gateway;
mod git_text;
#[cfg(test)]
use goat2_host_worktree::git_text_history;
pub mod grants;
pub mod html_render;
pub use goat2_host_mesh::identity;
pub use goat2_host_mesh::machine_invite;
pub mod keep_awake;
pub mod lifecycle;
pub mod mcp;
pub mod mcp_servers;
pub mod memory;
pub mod opencodex_child_link;
pub mod opencodex_child_sync;
pub mod phones;
pub mod pressure;
pub mod projects;
pub mod prompt_suggestions;
pub mod providers;
pub mod push;
pub mod remote_links;
pub mod runtime_locations;
pub mod sandbox;
pub mod scheduled_tasks;
pub mod screen;
pub mod search;
pub mod secrets;
mod send_trace;
pub mod settings;
pub mod skills;
pub mod speech;
pub mod ssh;
pub mod ssh_connect;
pub mod stall;
pub mod store;
pub use goat2_host_mesh::tailnet;
pub mod terminal;
#[cfg(any(test, feature = "test-support"))]
pub mod test_store;
pub mod thread_actions;
pub mod update;
pub mod util;
pub mod vcs_refs;
pub mod worktree;
pub mod ws;

pub mod service;

// Path aliases for the moved bodies: `crate::auth`, `crate::http_guard` and `crate::pen_links` name what
// goat2-host re-exports at those paths (its shim files keep the tests that need the facade),
// `crate::pen_service::pen_channel` is goat2-host-peer's, and `crate::server::...` names the host-process
// helpers that live in goat2-host-service and goat2-host-testkit.
pub use goat2_host_kit::{auth, http_guard};
pub use goat2_host_mesh::pen_links;

pub(crate) mod pen_service {
    pub(crate) use goat2_host_peer::pen::pen_channel;
}

pub(crate) mod server {
    #[cfg(test)]
    pub(crate) use goat2_host_service::host_process::HostJson;
    pub(crate) use goat2_host_service::host_process::HostJsonSnapshots;

    #[cfg(test)]
    pub(crate) mod test_support {
        pub(crate) use goat2_host_testkit::private_tempdir;
    }
}
