//! Moved to goat2-host-channels (PART_HOT Wave 1a); `crate::channels::...` and
//! `goat2_host::channels::...` keep resolving (`slack_transport` among them). The Slack runtime that
//! wires the channel core to the host (threads, the native Slack bridge, the settings command)
//! lives here.

pub use goat2_host_channels::{
    sidecar, slack, slack_agent, slack_bridge, slack_native, slack_transport,
};

pub mod attachments;
pub mod slack_runtime;
