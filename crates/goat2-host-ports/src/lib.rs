//! GOAT 2 host: host ports (PART_HOT Wave 2 W2-ports, `docs/lanes/PART_HOT_W2.md` §2). What the
//! host's core, its WebSocket router and its MCP router all name, moved down out of goat2-host so
//! those three can live in separate crates: the shared MCP model (the keyed-record store and its
//! domains, Code Mode probes, cell recovery, workspace paths, outbound caps) and the pure helpers the
//! routers and core share. goat2-host re-exports every item at its old path.
//!
//! Modules keep goat2-host's layout (`mcp`, `core`, ...) so moved files are git renames and their
//! `crate::...` paths still resolve.

pub mod bot;
pub mod control;
pub mod core;
pub mod mcp;
pub mod scheduled_tasks;
pub mod ws;

// Path aliases for the moved bodies: `crate::api::...`, `crate::screen::...` and
// `crate::server::make_staging_private` name what goat2-host re-exports at those paths.
pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_gateway::mcp_servers;
pub(crate) use goat2_host_kit::auth;
pub(crate) use goat2_host_screen::screen;
pub(crate) use goat2_host_secrets as secrets;
pub(crate) use goat2_host_store as store;

pub(crate) mod server {
    pub(crate) use goat2_host_kit::staging::make_staging_private;

    #[cfg(test)]
    pub(crate) mod test_support {
        pub(crate) use goat2_host_testkit::private_tempdir;
    }
}
