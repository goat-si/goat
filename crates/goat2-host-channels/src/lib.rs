//! External messaging channels and pluggable sidecar integrations bridged into the GOAT 2 host.
//! Moved out of goat2-host (PART_HOT Wave 1a); `goat2_host::channels::...` keeps resolving.

pub mod discord_passive;
pub mod sidecar;
pub mod slack;
pub mod slack_agent;
pub mod slack_bridge;
pub mod slack_native;
pub mod slack_transport;

// The old in-crate paths `crate::secrets::...` and `crate::http_guard::...` keep resolving.
pub(crate) use goat2_host_kit::http_guard;
pub(crate) use goat2_host_secrets as secrets;
