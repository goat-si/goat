//! Slack's agent and AI-app surface on the host: Stop pressed in Slack, suggested prompts, and inline
//! approval / question cards answered with Block Kit buttons. Live status, progress and streaming are
//! [goat2_host_channels::slack_agent::live], shared with one-click Slack.
//!
//! Every Slack call here is best effort: a failure is logged at debug and the durable outbox still
//! delivers every reply. Nothing here holds back an inbound handoff, and the outbox scan waits for
//! a stream only while that stream is being written ([AgentState::stream_open]).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2, `apps/server/src/channels/slack/`):
//! - `slackMessageFormatting.ts:114-184` slackChoiceBlocks: one section with the text and one
//!   `actions` block of plain-text buttons (label cut to 75 characters with an ellipsis, section
//!   to 3000, value at most 2000, `emoji: false`). Adapted: the action ids are this host's
//!   `goat_request_*` and the value names the request, so a click answers the request itself.
//! - `SlackChannelAdapter.ts:295-300,410-411`: a bound bot's reply carries its name as `username`
//!   with the GOAT icon, or `<name>: ` before the text without `chat:write.customize`.

use goat2_contracts::{RequestKind, RequestOpened, TurnItem, UserInputQuestion};
use goat2_host_channels::slack::auth::cap_runtime_mode;
// discipline-allow: suppression-reason the card builders moved to goat2-host-channels keep their names here
#[allow(clippy::wildcard_imports)]
use goat2_host_channels::slack_agent::cards::*;
use goat2_host_channels::slack_agent::ops as slack_ops;
// discipline-allow: suppression-reason the agent state moved to goat2-host-channels keeps its agent::<item> paths
#[allow(clippy::wildcard_imports)]
pub(crate) use goat2_host_channels::slack_agent::*;

// discipline-allow: suppression-reason agent is a part of slack_runtime and shares its imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;
use crate::core::actor::Msg;

mod events;
mod requests;

// discipline-allow: suppression-reason callers keep their agent::<item> paths into the split submodules
#[allow(clippy::wildcard_imports)]
pub(crate) use events::*;
// discipline-allow: suppression-reason callers keep their agent::<item> paths into the split submodules
#[allow(clippy::wildcard_imports)]
pub(crate) use requests::*;

async fn call(
    rt: &SlackRuntime,
    method: &str,
    params: Value,
) -> Result<Value, SlackTransportError> {
    rt.slot.request(method, params, REQUEST_TIMEOUT).await
}

fn debug_failure(what: &str, rt: &SlackRuntime, connection_id: &str, err: &SlackTransportError) {
    let err = rt.manager.redact_error(connection_id, &err.to_string());
    tracing::debug!(connection = %connection_id, %err, "Slack {what} failed (best effort)");
}
