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
use goat2_host_channels::slack::auth::{SlackAuthDecision, SlackAuthRequest, cap_runtime_mode};
// discipline-allow: suppression-reason the card builders moved to goat2-host-channels keep their names here
#[allow(clippy::wildcard_imports)]
use goat2_host_channels::slack_agent::cards::*;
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
        if let Some(state) = rt.agent.lock().threads.get_mut(thread_id) {
            state.shown = next;
        }
        if failed {
            return;
        }
    }
}

/// Shows that the bot is working: the agent session status, else (in a thread) the Assistant
/// thread status with its loading messages, else an `eyes` reaction on the message. Only a
/// workspace that lacks the method falls back; another failure shows nothing.
async fn show_busy(rt: &SlackRuntime, lease_seq: u64, target: &Target) -> Shown {
    let connection_id = &target.connection_id;
    let thread_ts = target.thread_ts().map(str::to_owned);
    let mut agent = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "mode": "agent",
        "channelId": target.channel_id,
        "status": "processing",
    });
    if let Some(ts) = &thread_ts {
        agent["threadTs"] = json!(ts);
    }
    match call(rt, "slack/set_status", agent).await {
        Ok(_) => {
            return Shown::Agent {
                channel_id: target.channel_id.clone(),
                thread_ts,
            };
        }
        Err(err) if !err.native_unavailable() => {
            debug_failure("agent status", rt, connection_id, &err);
            return Shown::Idle;
        }
        Err(_) => {}
    }
    if let Some(ts) = &thread_ts {
        let assistant = json!({
            "connectionId": connection_id,
            "leaseSeq": lease_seq,
            "mode": "assistant",
            "channelId": target.channel_id,
            "threadTs": ts,
            "status": LOADING_MESSAGES[0],
            "loadingMessages": LOADING_MESSAGES,
        });
        match call(rt, "slack/set_status", assistant).await {
            Ok(_) => {
                return Shown::Assistant {
                    channel_id: target.channel_id.clone(),
                    thread_ts: ts.clone(),
                };
            }
            Err(err) if !err.native_unavailable() => {
                debug_failure("assistant status", rt, connection_id, &err);
                return Shown::Idle;
            }
            Err(_) => {}
        }
    }
    let react = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "action": "add",
        "channelId": target.channel_id,
        "timestamp": target.message_ts,
        "name": "eyes",
    });
    match call(rt, "slack/react", react).await {
        Ok(_) => Shown::Eyes {
            channel_id: target.channel_id.clone(),
            ts: target.message_ts.clone(),
        },
        Err(err) => {
            debug_failure("eyes reaction", rt, connection_id, &err);
            Shown::Idle
        }
    }
}

/// Settles what [show_busy] showed: the session back to `active`, the Assistant status
/// cleared, the reaction removed.
async fn show_idle(rt: &SlackRuntime, lease_seq: u64, connection_id: &str, shown: &Shown) {
    let (method, params) = match shown {
        Shown::Idle => return,
        Shown::Agent {
            channel_id,
            thread_ts,
        } => {
            let mut params = json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "mode": "agent",
                "channelId": channel_id,
                "status": "active",
            });
            if let Some(ts) = thread_ts {
                params["threadTs"] = json!(ts);
            }
            ("slack/set_status", params)
        }
        Shown::Assistant {
            channel_id,
            thread_ts,
        } => (
            "slack/set_status",
            json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "mode": "assistant",
                "channelId": channel_id,
                "threadTs": thread_ts,
                "status": "",
            }),
        ),
        Shown::Eyes { channel_id, ts } => (
            "slack/react",
            json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "action": "remove",
                "channelId": channel_id,
                "timestamp": ts,
                "name": "eyes",
            }),
        ),
    };
    if let Err(err) = call(rt, method, params).await {
        debug_failure("status settle", rt, connection_id, &err);
    }
}

// ---------------------------------------------------------------------------------------------
// Session title

/// The first message of a new conversation names its Slack session (best effort: a channel
/// thread that is no agent session refuses it).
pub(crate) fn rename_session(rt: &Arc<SlackRuntime>, target: &Target, lease_seq: u64, text: &str) {
    let title = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| goat2_contracts::text::clamp_chars(l, 80))
        .unwrap_or_default();
    if title.is_empty() {
        return;
    }
    let mut params = json!({
        "connectionId": target.connection_id,
        "leaseSeq": lease_seq,
        "channelId": target.channel_id,
        "title": title,
    });
    if let Some(ts) = target.thread_ts() {
        params["threadTs"] = json!(ts);
    }
    let owner = rt.clone();
    let connection_id = target.connection_id.clone();
    rt.spawn_owned(async move {
        if let Err(err) = call(&owner, "slack/rename_session", params).await {
            debug_failure("session title", &owner, &connection_id, &err);
        }
    });
}
