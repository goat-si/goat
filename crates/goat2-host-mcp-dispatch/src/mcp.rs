//! goat2-host-core's `mcp` module and the host halves of the split dispatch files that moved up from it.

pub use goat2_host_core::mcp::*;

pub mod artifacts;
pub mod control_extended;
pub mod device_dispatch;
pub(crate) mod docs;
pub(crate) mod environment;
pub mod extra_dispatch;
pub mod host_status;
pub(crate) mod host_status_labels;
pub mod part5_ops;
pub(crate) mod project_secrets;
pub(crate) mod provider_lifecycle;
pub(crate) mod ssh_connect;
pub(crate) mod thread_groups;

pub mod remote_dispatch {
    pub use goat2_host_core::mcp::remote_dispatch::*;

    // Tests of goat2-host-core's remote dispatch that call McpHost on a whole Host.
    #[cfg(test)]
    mod agent_files_tests;
    #[cfg(test)]
    mod brain_tests;
    #[cfg(test)]
    mod cancel_pending_start_tests;
    #[cfg(test)]
    mod inbox_tests;
    #[cfg(test)]
    mod launch_recovery_tests;
    #[cfg(test)]
    mod repo_map_surface_tests;
    #[cfg(test)]
    mod surface_tests;
    #[cfg(test)]
    mod symmetry_tests;
    #[cfg(test)]
    mod unwatch_tests;
}
