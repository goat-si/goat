//! Host interface to goat-cu's pinned `cua-driver-contract` ([pin]).
//! The host launches `cua-driver mcp --direct --embedded` as a child so macOS attributes
//! Accessibility and Screen Recording to the host app. The driver never prompts or relaunches
//! under its own identity. All calls use [driver::CuaDriver]. The driver enforces the launch
//! [manifest] (v1 ADR-0022) and owns input guards for security prompts, file dialogs, key
//! hand-back, screen lock and held-input recovery.

pub mod action_outcome;
pub mod app_names;
pub mod approvals;
pub mod audit_lock;
pub mod audit_log;
pub mod capabilities;
pub mod cursor_sync;
pub mod desk_log;
pub mod desktop;
pub mod desktop_apps;
pub mod driver;
pub mod driver_outcome;
pub mod driver_setup;
pub mod engine;
pub mod helper;
pub mod human_input;
pub mod input_log;
pub mod js;
pub mod lease_messages;
pub mod leases;
pub mod live_control;
pub mod live_frames;
pub mod manifest;
pub mod native_recording;
pub mod overlay;
pub mod permission_request;
pub mod permissions;
pub mod pid_ownership;
pub mod pin;
pub mod private_mode;
pub mod provision;
pub mod refusal_routing;
pub mod save_panel_refusal;
pub mod screen_error;
pub mod self_ui_lease;
pub mod status;
pub mod terminal;
pub mod uipi;
mod window_focus;
pub mod window_liveness;
pub mod windows_hosted;
pub mod windows_identity;

pub use driver::{CuaDriver, CuaError, DriverLaunch, ToolReply};
pub use permissions::{HostTcc, Permission, PermissionStatus};

#[cfg(all(test, unix))]
mod test_script;

#[cfg(test)]
mod v1_reply_tests;

#[cfg(test)]
mod capabilities_tests;
