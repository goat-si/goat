//! Host-side Slack runtime seam (`goat2-host-slack`, P16-1 C1.5).
//!
//! `goat2-host-core` interacts with the Slack Socket Mode runtime only through
//! [SlackRuntimeHandle] and [SlackRuntimePort], installed by `goat2-host` on
//! [crate::core::HostOptions::slack_runtime].

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::SlackChannelOp;
use goat2_host_channels::slack::SlackChannelManager;
use goat2_host_channels::slack::tools::SlackToolRuntime;
use goat2_host_channels::unified_manager::SlackRuntimeBridge;

pub use goat2_host_channels::slack_bridge::{
    TransportFactory, slack_factory, slack_factory_checked,
};
pub use goat2_host_channels::slack_oauth::DEFAULT_SLACK_CONNECTION_ID as DEFAULT_CONNECTION_ID;

use crate::api::{CommandReply, Reason, command_error};
use crate::core::{Host, HostOptions};

/// Live Slack runtime handle stored in `BotState.slack`.
pub trait SlackRuntimeHandle: Send + Sync + 'static {
    fn as_any_arc(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;
    fn serves(&self) -> bool;
    fn manager(&self) -> &Arc<SlackChannelManager>;
    fn holder(&self) -> &str;
    fn tools(&self) -> SlackToolRuntime<'_>;
}

/// Lifecycle, command, and bridge entrypoints implemented by `goat2-host-slack` (L6).
#[async_trait]
pub trait SlackRuntimePort: Send + Sync + 'static {
    fn start(&self, host: &Host);
    fn fence_bridge_starts(&self, host: &Host);
    async fn shutdown(&self, host: &Host);
    async fn handle_command(&self, host: &Host, request: SlackChannelOp) -> CommandReply;
    fn bridge(&self, host: &Host) -> Arc<dyn SlackRuntimeBridge>;
}

impl HostOptions {
    /// Installs the Slack channel runtime (`goat2-host-slack`).
    pub fn with_slack_runtime(mut self, runtime: Arc<dyn SlackRuntimePort>) -> Self {
        self.slack_runtime = Some(runtime);
        self
    }
}

/// Returns the active Slack runtime handle if started on `host`.
pub fn runtime(host: &Host) -> Option<Arc<dyn SlackRuntimeHandle>> {
    host.inner.bot.lock_slack().expect("slack runtime").clone()
}

/// Start the Slack runtime on `host` if installed.
pub(crate) fn start(host: &Host) {
    if let Some(port) = &host.inner.opts.slack_runtime {
        port.start(host);
    }
}

/// Fence new Slack bridge starts at the start of host shutdown.
pub(crate) fn fence_bridge_starts(host: &Host) {
    if let Some(port) = &host.inner.opts.slack_runtime {
        port.fence_bridge_starts(host);
    }
}

/// Shut down the Slack runtime on `host` if installed.
pub(crate) async fn shutdown(host: &Host) {
    if let Some(port) = &host.inner.opts.slack_runtime {
        port.shutdown(host).await;
    }
}

/// Execute a `slack_channel` settings command through the installed Slack runtime.
pub(crate) async fn handle_command(host: &Host, request: SlackChannelOp) -> CommandReply {
    let Some(port) = &host.inner.opts.slack_runtime else {
        return Err(command_error(
            Reason::NotAvailable,
            "Slack runtime is not installed on this host",
        ));
    };
    port.handle_command(host, request).await
}

/// Return the unified-channels Slack bridge adapter if the Slack runtime is installed.
pub(crate) fn bridge(host: &Host) -> Option<Arc<dyn SlackRuntimeBridge>> {
    host.inner
        .opts
        .slack_runtime
        .as_ref()
        .map(|port| port.bridge(host))
}
