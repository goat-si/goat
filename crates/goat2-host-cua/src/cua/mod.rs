//! Computer use (lane P3-U): the host side of goat-cu's cua-driver.
//!
//! The host runs the pinned driver as its own child (`cua-driver mcp --direct --embedded`), so
//! macOS attributes Accessibility and Screen Recording to the app the host runs in (GOAT 2 (Dev)):
//! the driver never prompts and never relaunches itself under its own identity. Every call goes
//! through [driver::CuaDriver]: typed requests and results come from goat-cu's own
//! `cua-driver-contract` crate at the driver's commit ([pin]), and the capability manifest
//! ([manifest], v1 ADR-0022) is the launch-time ceiling the driver enforces on every call. The
//! driver carries the input guards (security prompts, Save/Open dialogs, key hand-back, screen
//! lock, held-input journal); this module wires them to the host and never re-implements them.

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
pub mod window_liveness;
pub mod windows_identity;

pub use driver::{CuaDriver, CuaError, DriverLaunch, ToolReply};
pub use permissions::{HostTcc, Permission, PermissionStatus};

#[cfg(all(test, unix))]
mod test_script;

#[cfg(test)]
mod capabilities_tests;

#[cfg(test)]
mod v1_reply_tests;
