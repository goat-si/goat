//! GOAT 2 host: Slack Socket Mode runtime, bridge, command handler, and agent surface, moved up
//! out of `goat2-host-core` (P16-1 C1.5).
//!
//! `goat2-host-core` reaches this crate only through [goat2_host_core::channels::slack_runtime::SlackRuntimePort],
//! which [SlackDispatch] implements and `goat2-host` installs on [HostOptions::with_slack_runtime].

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::SlackChannelOp;
use goat2_host_channels::unified_manager::SlackRuntimeBridge;
use goat2_host_core::api::CommandReply;
use goat2_host_core::channels::slack_runtime::SlackRuntimePort;
use goat2_host_core::core::Host;

pub mod slack_runtime;

// Path aliases so moved files keep resolving `crate::...` paths cleanly.
pub(crate) use goat2_host_core::{api, bot, core, store};
#[cfg(test)]
pub(crate) use goat2_host_core::{engine, stall};

pub(crate) mod channels {
    pub use goat2_host_core::channels::attachments;
}

/// Installs the Slack channel runtime on [HostOptions::with_slack_runtime].
pub struct SlackDispatch;

#[async_trait]
impl SlackRuntimePort for SlackDispatch {
    fn start(&self, host: &Host) {
        slack_runtime::start(host);
    }

    fn fence_bridge_starts(&self, host: &Host) {
        slack_runtime::fence_bridge_starts(host);
    }

    async fn shutdown(&self, host: &Host) {
        slack_runtime::shutdown(host).await;
    }

    async fn handle_command(&self, host: &Host, request: SlackChannelOp) -> CommandReply {
        slack_runtime::handle_command(host, request).await
    }

    fn bridge(&self, host: &Host) -> Arc<dyn SlackRuntimeBridge> {
        Arc::new(slack_runtime::HostSlackBridge(host.clone()))
    }
}
