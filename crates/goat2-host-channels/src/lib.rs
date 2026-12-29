//! External messaging channels and pluggable sidecar integrations bridged into the GOAT 2 host.
//! Moved out of goat2-host (PART_HOT Wave 1a); `goat2_host::channels::...` keeps resolving.

pub mod agent_rule;
pub mod app_event_sink;
mod app_links;
pub mod attachments;
pub mod bot_address;
pub mod bridge_client;
pub mod channel_scope;
mod channel_tools;
pub mod discord;
pub mod discord_passive;
pub mod email_trigger;
mod fenced_upload;
mod link_revocation;
mod live_progress;
mod outbox_fence;
pub mod provenance;
pub mod sidecar;
pub mod sidecar_bridge;
pub mod slack;
pub mod slack_agent;
pub mod slack_attachments_extract;
pub mod slack_bridge;
pub mod slack_native;
pub mod slack_oauth;
pub mod slack_transport;
pub mod telegram;
pub mod unified_manager;
pub mod unified_runtime;
mod util;
pub mod watch;

// The old in-crate paths `crate::secrets::...` and `crate::http_guard::...` keep resolving.
pub(crate) use goat2_host_kit::http_guard;
pub(crate) use goat2_host_secrets as secrets;
