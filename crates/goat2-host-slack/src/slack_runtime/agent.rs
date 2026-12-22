//! Slack's agent and AI-app surface on the host: the live status of a conversation's bot (an
//! agent session status, an Assistant thread status, or an `eyes` reaction where the workspace
//! has neither), native streaming of the bot's text, Stop pressed in Slack, suggested prompts, the
//! session title, and inline approval / question cards answered with Block Kit buttons.
//!
//! Every Slack call here is best effort: a failure is logged at debug and the durable outbox still
//! delivers every reply. Nothing here holds back an inbound handoff, and the outbox scan waits for
//! a stream only while that stream is being written ([AgentState::plan_replies]).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2, `apps/server/src/channels/slack/`):
//! - `slackMessageFormatting.ts:114-184` slackChoiceBlocks: one section with the text and one
//!   `actions` block of plain-text buttons (label cut to 75 characters with an ellipsis, section
//!   to 3000, value at most 2000, `emoji: false`). Adapted: the action ids are this host's
//!   `goat_request_*` and the value names the request, so a click answers the request itself.
//! - `SlackChannelAdapter.ts:295-300,410-411`: a bound bot's reply carries its name as `username`
//!   with the GOAT icon, or `<name>: ` before the text without `chat:write.customize`.

use goat2_contracts::{
    ContentStreamKind, RequestKind, RequestOpened, StoppedBy, TurnItem, UserInputQuestion,
};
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
use crate::api::ThreadLive;
use crate::core::actor::Msg;

mod events;
mod requests;
mod stream;

// discipline-allow: suppression-reason callers keep their agent::<item> paths into the split submodules
#[allow(clippy::wildcard_imports)]
pub(crate) use events::*;
// discipline-allow: suppression-reason callers keep their agent::<item> paths into the split submodules
#[allow(clippy::wildcard_imports)]
pub(crate) use requests::*;
// discipline-allow: suppression-reason callers keep their agent::<item> paths into the split submodules
#[allow(clippy::wildcard_imports)]
use stream::*;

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

// ---------------------------------------------------------------------------------------------
// Live status

/// A run of the conversation's bot started (`busy`) or the bot is idle again: the Slack status
/// follows, and a started run gets a stream watcher.
pub(crate) fn run_changed(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str, busy: bool) {
    rt.agent
        .lock()
        .threads
        .entry(thread_id.to_owned())
        .or_default()
        .want_busy = busy;
    if busy {
        ensure_watcher(host, rt, thread_id);
    }
    rt.follow_progress(thread_id, progress::ProgressEdge::Run(busy));
    respin_status(rt, thread_id);
}

/// Runs [reconcile_status] on its own task (it waits on the transport).
pub(crate) fn respin_status(rt: &Arc<SlackRuntime>, thread_id: &str) {
    let owner = rt.clone();
    let id = thread_id.to_owned();
    rt.spawn_owned(async move { reconcile_status(&owner, &id).await });
}

/// Brings what Slack shows in line with what the bot does, one change at a time per
/// conversation. A failed change is not retried until the next run event.
pub(crate) async fn reconcile_status(rt: &Arc<SlackRuntime>, thread_id: &str) {
    let ops = rt
        .agent
        .lock()
        .threads
        .entry(thread_id.to_owned())
        .or_default()
        .ops
        .clone();
    let _one = ops.lock().await;
    for _ in 0..4 {
        let (want, shown, target) = {
            let inner = rt.agent.lock();
            let Some(state) = inner.threads.get(thread_id) else {
                return;
            };
            (state.want_busy, state.shown.clone(), state.target.clone())
        };
        let Some(target) = target else {
            return;
        };
        let Some(lease_seq) = rt.running_lease(&target.connection_id) else {
            return;
        };
        let next = match (want, &shown) {
            (true, Shown::Idle) => show_busy(rt, lease_seq, &target).await,
            (false, Shown::Idle) | (true, _) => return,
            (false, shown) => {
                show_idle(rt, lease_seq, &target.connection_id, shown).await;
                Shown::Idle
            }
        };
        let failed = want && next == Shown::Idle;
        let refresh = matches!(next, Shown::Assistant { .. });
        let mut epoch = 0;
        if let Some(state) = rt.agent.lock().threads.get_mut(thread_id) {
            state.shown = next;
            state.shown_epoch += 1;
            epoch = state.shown_epoch;
        }
        if refresh {
            let (owner, id) = (rt.clone(), thread_id.to_owned());
            rt.spawn_owned(async move { keep_status(&owner, &id, epoch).await });
        }
        if failed {
            return;
        }
    }
}

/// Sets the Assistant status of show number `epoch` again until something else is shown.
async fn keep_status(rt: &SlackRuntime, thread_id: &str, epoch: u64) {
    loop {
        tokio::time::sleep(STATUS_REFRESH).await;
        let Some(ops) = rt
            .agent
            .lock()
            .threads
            .get(thread_id)
            .map(|s| s.ops.clone())
        else {
            return;
        };
        let _one = ops.lock().await;
        let (shown, target) = {
            let inner = rt.agent.lock();
            match inner.threads.get(thread_id) {
                Some(state) if state.shown_epoch == epoch && state.want_busy => {
                    (state.shown.clone(), state.target.clone())
                }
                _ => return,
            }
        };
        let Some(connection_id) = target.map(|t| t.connection_id) else {
            return;
        };
        let Some(lease_seq) = rt.running_lease(&connection_id) else {
            return;
        };
        if !slack_ops::refresh_busy(
            &rt.slot,
            &rt.manager,
            lease_seq,
            &connection_id,
            &shown,
            REQUEST_TIMEOUT,
        )
        .await
        {
            return;
        }
    }
}

async fn show_busy(rt: &SlackRuntime, lease_seq: u64, target: &Target) -> Shown {
    slack_ops::show_busy(&rt.slot, &rt.manager, lease_seq, target, REQUEST_TIMEOUT).await
}

async fn show_idle(rt: &SlackRuntime, lease_seq: u64, connection_id: &str, shown: &Shown) {
    slack_ops::show_idle(
        &rt.slot,
        &rt.manager,
        lease_seq,
        connection_id,
        shown,
        REQUEST_TIMEOUT,
    )
    .await;
}

pub(crate) fn rename_session(rt: &Arc<SlackRuntime>, target: &Target, lease_seq: u64, text: &str) {
    let Some(params) = slack_ops::build_rename_session_params(target, lease_seq, text) else {
        return;
    };
    let owner = rt.clone();
    let connection_id = target.connection_id.clone();
    rt.spawn_owned(async move {
        if let Err(err) = call(&owner, "slack/rename_session", params).await {
            debug_failure("session title", &owner, &connection_id, &err);
        }
    });
}
