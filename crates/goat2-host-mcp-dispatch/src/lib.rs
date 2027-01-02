//! GOAT 2 host: the MCP effects of the host, moved up out of goat2-host-core
//! (`docs/design/adr-host-core-upward-mcp-bot-split.md`, slice S2): `impl McpHost` and the methods behind
//! it (`core::mcp_ops`), and the host halves of the split dispatch files (`mcp::artifacts`,
//! `control_extended`, `device_dispatch`, `docs`, `environment`, `extra_dispatch`, `host_status`,
//! `part5_ops`, `ssh_connect`), and the caller side of `mcp::remote_dispatch`. [McpSurface] wraps a [goat2_host_core::core::Host] and implements
//! [goat2_host_ports::api::McpHost] (the orphan rule keeps that impl off `Host` in this crate); goat2-host
//! serves it to the MCP router and installs [McpDispatch] as the host's
//! [goat2_host_core::core::PeerToolSurface].
//!
//! The moved files keep goat2-host-core's layout and their `crate::...` paths: the crate root names
//! goat2-host-core's modules, and `core` and `mcp` add the moved modules to goat2-host-core's own.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub(crate) use goat2_host_core::{
    api, assets, auth, channels, checkpoint, device, diagnostics, engine, files, forge, grants,
    html_render, mcp_servers, memory, opencodex_child_sync, pen_links, projects, providers,
    secrets, skills, ssh, ssh_connect, store, terminal, thread_actions, util, vcs_refs, ws,
};

// Paths the moved tests and mcp::extra_dispatch::test_support name.
#[cfg(any(test, feature = "test-support"))]
pub(crate) use goat2_host_core::stall;
#[cfg(test)]
pub(crate) use goat2_host_core::{control_plane, gate_log, http_guard, pressure, push, service};

pub mod appearance {
    pub use goat2_host_core::appearance::*;
    pub mod mcp;
}

pub mod scheduled_tasks {
    pub use goat2_host_core::scheduled_tasks::*;
    pub mod gate;
}

pub mod core;
pub mod goat_apps;
pub mod live_actions;
pub mod mcp;
pub mod overload_alerts;
mod surface;
pub mod tool_batch;

#[cfg(any(test, feature = "test-support"))]
pub use surface::HostMcp;
pub use surface::{McpDispatch, McpSurface};

// goat2-host-core modules some of whose tests moved here with the MCP effects (they call McpHost on a
// whole Host). Each module re-exports its host-core namesake, so `crate::<module>::...` and the tests'
// `super::*` name the same items as before.
pub(crate) mod bot {
    pub use goat2_host_core::bot::*;

    #[cfg(test)]
    pub(crate) mod commands {
        pub use goat2_host_core::bot::commands::*;

        #[cfg(test)]
        mod tests;
    }

    pub(crate) mod pool_brain {
        pub use goat2_host_core::bot::pool_brain::*;

        #[cfg(test)]
        mod tests;
    }

    #[cfg(test)]
    mod pool_6312_tests;
    #[cfg(test)]
    mod tools_cancel_tests;
    #[cfg(test)]
    mod work_ledger_tests;
}

pub mod control {
    pub use goat2_host_control_runtime::control::*;

    pub mod preflight;

    #[cfg(test)]
    pub(crate) mod tests;
}

pub(crate) mod cua {
    pub use goat2_host_core::cua::*;

    pub(crate) mod desk {
        pub use goat2_host_core::cua::desk::*;

        #[cfg(test)]
        mod tests;
    }
}

pub(crate) mod screen {
    pub use goat2_host_core::screen::*;

    #[cfg(test)]
    mod engine_choice_host_tests;
    #[cfg(test)]
    mod headless_browser_host_tests;
    #[cfg(test)]
    mod site_notes_host_tests;
}

pub(crate) mod worktree {
    pub use goat2_host_worktree_runtime::worktree::*;

    #[cfg(test)]
    mod host_mcp_tests;
}
mod app_page_control;
mod chrome_authorizer;
mod mcp_thread_prompts;
