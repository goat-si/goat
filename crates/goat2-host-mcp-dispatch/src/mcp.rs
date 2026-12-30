//! goat2-host-core's `mcp` module and the host halves of the split dispatch files that moved up from it.

pub use goat2_host_core::mcp::*;

pub mod artifacts;
pub mod control_extended;
pub(crate) mod control_plane;
pub mod device_dispatch;
pub(crate) mod docs;
pub(crate) mod environment;
pub(crate) mod external_jobs;
pub mod extra_dispatch;
pub(crate) mod fenced_paths;
pub mod host_status;
pub(crate) mod host_status_labels;
pub(crate) mod offload;
pub mod part5_ops;
pub mod pen_pairing;
pub(crate) mod project_secrets;
pub(crate) mod provider_lifecycle;
pub(crate) mod refusal;
pub(crate) mod ssh_connect;
pub(crate) mod thread_cleanup;
pub(crate) mod thread_groups;

pub mod remote_dispatch;
