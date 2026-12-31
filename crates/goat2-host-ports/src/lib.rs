//! GOAT 2 host: host ports (PART_HOT Wave 2 W2-ports, `docs/lanes/PART_HOT_W2.md` §2). What the
//! host's core, its WebSocket router and its MCP router all name, moved down out of goat2-host so
//! those three can live in separate crates: the shared MCP model (the keyed-record store and its
//! domains, Code Mode probes, cell recovery, workspace paths, outbound caps) and the pure helpers the
//! routers and core share. goat2-host re-exports every item at its old path.
//!
//! Modules keep goat2-host's layout (`mcp`, `core`, ...) so moved files are git renames and their
//! `crate::...` paths still resolve.

pub mod agent_approvals;
pub mod api;
pub mod apps;
pub mod artifact_host;
pub mod board;
pub mod bot;
pub mod bot_channels;
pub use goat2_engine_api::brain_deadline;
pub mod checkpoint;
pub mod checkpoint_restore;
pub mod cloud;
pub mod control;
pub mod core;
pub mod dev_import;
pub mod external_jobs;
pub mod forge;
pub mod google_disconnect;
pub mod grants;
pub mod human_approval;
pub mod mcp;
pub mod mcp_oauth;
pub mod opencodex_child_link;
pub mod phone_policy;
pub use goat2_host_connectors as connectors;
pub use goat2_host_kit::process_bg;
pub mod push;
pub mod remote_phone;
pub mod remote_symmetry;
pub mod remote_thread_context;
pub mod scheduled_tasks;
pub mod source_point;
pub(crate) mod sync;
pub mod terminal;
pub mod thread_actions;
pub mod thread_rules;
pub mod usage_scope;
pub mod vcs_refs;
pub mod ws;

// Path aliases for the moved bodies: `crate::screen::...`, `crate::worktree::wiring::...`,
// `crate::server::make_staging_private` and the rest name what goat2-host re-exports at those paths.
pub(crate) use goat2_host_assets::{assets, files, html_render};
pub(crate) use goat2_host_cua as cua;
pub(crate) use goat2_host_device as device;
pub(crate) use goat2_host_diagnostics as diagnostics;
pub(crate) use goat2_host_engines::providers;
pub(crate) use goat2_host_gateway::mcp_servers;
pub(crate) use goat2_host_kit::{auth, util};
pub(crate) use goat2_host_memory as memory;
pub(crate) use goat2_host_mesh::{pen_links, phones};
pub(crate) use goat2_host_projects as projects;
pub use goat2_host_projects::check_secrets as check_project_secrets;
pub(crate) use goat2_host_screen::screen;
pub(crate) use goat2_host_search as search;
pub(crate) use goat2_host_secrets as secrets;
pub(crate) use goat2_host_skills as skills;
pub(crate) use goat2_host_store as store;

pub(crate) mod worktree {
    pub(crate) use goat2_host_worktree::*;

    pub(crate) mod wiring {
        pub(crate) use goat2_host_worktree::thread_cwd::{
            WorktreeCwdError, resolve_thread_cwd, thread_cwd_candidate,
        };
    }
}

pub(crate) mod server {
    // Windows keys use goat2_host_kit::owner_acl (verified owner-only DACL) instead.
    #[cfg(not(windows))]
    pub(crate) use goat2_host_kit::staging::make_staging_private;

    #[cfg(test)]
    pub(crate) mod test_support {
        pub(crate) use goat2_host_testkit::private_tempdir;
    }
}

pub mod untrusted;
