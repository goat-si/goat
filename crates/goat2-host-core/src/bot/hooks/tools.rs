//! Host-core's side of `crate::bot::tools` (goat2-host-bot): the bot tools switch, the refusal of a
//! narrowed bot's tools, and the queue of remote cancels (held by the host's remote dispatch).

use goat2_contracts::{ThreadCard, ThreadId};

use crate::core::Host;

/// The switch that turns bot tool limits on ([crate::core::HostOptions::bot_tools_enabled]).
pub const SWITCH_ENV: &str = "GOAT2_BOT_TOOLS";

pub(crate) fn refusal(host: &Host, card: &ThreadCard) -> Option<String> {
    host.bot_runtime().tool_refusal(host, card)
}

pub(crate) fn narrowed_reason(host: &Host, thread: &ThreadId) -> Option<String> {
    host.bot_runtime().narrowed_reason(host, thread)
}

/// Try every queued remote cancel of narrowed bots now, whatever its backoff (tests, and a
/// person's retry); a failure still backs off from now.
pub async fn retry_remote_cancels(host: &Host) {
    crate::mcp::remote_dispatch::run_pending_cancels(
        host,
        chrono::Utc::now().timestamp_millis(),
        true,
    )
    .await;
}

/// Tests only: the host's remote dispatch service (legacy-peer and lost-answer hooks).
#[doc(hidden)]
pub fn remote_dispatch_for_tests(
    host: &Host,
) -> std::sync::Arc<crate::mcp::remote_dispatch::RemoteDispatchService> {
    host.inner.mesh.remote_dispatch().clone()
}

/// How many remote cancels still wait to reach their machine.
pub fn pending_remote_cancels(host: &Host) -> usize {
    host.inner.mesh.remote_dispatch().pending_cancels().len()
}

/// Queue a cancel of every thread `origins` dispatched to another machine (`mcp::remote_dispatch`'s
/// `RemoteDispatchService::queue_cancels_from`), for a bot whose tools or capabilities narrowed.
pub fn queue_cancels_from(
    host: &Host,
    origins: &std::collections::HashSet<ThreadId>,
    reason: &str,
    stopped_by: Option<goat2_contracts::StoppedBy>,
) -> (usize, bool) {
    host.inner
        .mesh
        .remote_dispatch()
        .queue_cancels_from(origins, reason, stopped_by)
}
