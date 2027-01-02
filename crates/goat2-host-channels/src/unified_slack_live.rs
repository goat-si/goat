//! Runtime glue between one-click Slack conversations and [SlackLive]: its hop, their replies on the
//! way to the outbox, and the Stop events the bridge forwards.

use std::sync::Arc;

use goat2_contracts::ThreadId;
use serde_json::Value;

use super::unified_outbox::{Replies, dispatch_outbound_for_thread};
use super::{
    ChannelReplyItem, RuntimeDeps, UnifiedChannelInboundSink, ensure_slack_lease, jstr,
    managed_slack, now_ms,
};
use crate::slack::dedup::DedupOutcome;
use crate::slack_agent::live::{ACTION_STOP, SlackHop, SlackLive, bridge_click};
use crate::slack_agent::{ReplyLine, unshown};

/// Live progress of this host's one-click Slack conversations.
pub(super) fn slack_live(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
) -> SlackLive {
    let (hop_deps, scan) = (deps.clone(), (deps.clone(), sink.clone()));
    SlackLive {
        state: deps.slack_live.clone(),
        hop: SlackHop::one_click(move |connection| managed_slack::live_io(&hop_deps, connection)),
        agent: deps.slack_agent.clone(),
        manager: deps.slack.clone(),
        conversations: deps.slack_streams.clone(),
        sink: sink.clone(),
        scan: Arc::new(move |thread| {
            let (deps, sink) = scan.clone();
            deps.live.clone().spawn(async move {
                dispatch_outbound_for_thread(&deps, Replies::Local(&sink), &thread).await;
            });
        }),
    }
}

/// Queues a one-click Slack conversation's new replies, without what a finished stream already shows.
pub(super) async fn dispatch(deps: &RuntimeDeps, source: Replies<'_>, tid: &ThreadId) {
    // A second reader with the old cursor would find the stream records gone and post the answer again.
    let _one = deps.slack_scan.lock().await;
    let tid_str = tid.as_str();
    let Some(conv) = deps.managed_slack_convs.get(tid_str) else {
        return;
    };
    let read = match &source {
        Replies::Local(sink) => sink.read_thread_reply_items(tid, conv.notified_seq).await,
        // The Hub's answers were never streamed here: without a run no record covers them.
        Replies::Hub(..) => source
            .read(
                tid,
                &conv.connection_id,
                tid_str,
                Some(&conv.reply_address),
                conv.notified_seq,
            )
            .await
            .map(|(replies, last)| (replies.into_iter().map(hub_reply).collect(), last)),
    };
    let Ok((replies, last)) = read else {
        return;
    };
    if replies.is_empty() {
        deps.live.outbox_read(tid, last);
        return;
    }
    // Read after the log: a stream that shows one of these lines was open before the line came. Its end reads again.
    if deps.slack_agent.stream_open(tid_str) {
        return;
    }
    let Some(lease_seq) = ensure_slack_lease(deps, &conv.connection_id) else {
        return;
    };
    let (keys, lines): (Vec<u64>, Vec<ReplyLine>) = replies
        .into_iter()
        .map(|reply| {
            let line = ReplyLine {
                text: reply.text,
                is_result: reply.is_result,
                run_id: reply.run_id,
            };
            (reply.seq, line)
        })
        .unzip();
    let records = match deps.slack_streams.as_ref().map(|s| s.streamed(tid_str)) {
        Some(Ok(records)) => records,
        Some(Err(err)) => {
            tracing::warn!(thread_id = %tid_str, %err, "managed slack replies not queued yet");
            return;
        }
        None => Vec::new(),
    };
    let (queue, consumed) = unshown(&records, &lines);
    let (now, mut all_ok) = (now_ms(), true);
    for (index, text) in queue {
        // Scan the full un-split reply before queueing any remainder or chunks so a broken stream
        // prefix or multi-chunk boundary can never release the tail of a secret.
        let reply_key = format!("reply:{tid_str}:{}", keys[index]);
        if let Err(hold) = super::check_channel_egress(
            "slack",
            &conv.connection_id,
            &format!("{tid_str}:{}", keys[index]),
            &lines[index].text,
        ) {
            if let Replies::Local(sink) = source {
                sink.on_egress_secret_held(&hold);
            }
            let (deps_r, cid_r, addr_r, key_r, text_r) = (
                deps.clone(),
                conv.connection_id.clone(),
                conv.reply_address.clone(),
                reply_key,
                text,
            );
            goat2_host_secrets::attach_egress_hold_replay(
                &hold.hold_id,
                Box::new(move || {
                    if let Some(lease) = ensure_slack_lease(&deps_r, &cid_r) {
                        goat2_host_secrets::grant_approved_egress_once(
                            "slack",
                            &format!("{cid_r}/{key_r}"),
                            text_r.as_bytes(),
                        );
                        for (idx, chunk) in crate::slack_native::format::chunk_slack_message(
                            &text_r,
                            crate::slack_native::format::DEFAULT_SLACK_CHUNK_CHARS,
                        )
                        .into_iter()
                        .enumerate()
                        {
                            let ck = match idx {
                                0 => key_r.clone(),
                                i => format!("{key_r}#{i}"),
                            };
                            goat2_host_secrets::grant_approved_egress_once(
                                "slack",
                                &format!("{cid_r}/{ck}"),
                                chunk.as_bytes(),
                            );
                        }
                        if let Err(err) = deps_r.slack.enqueue_reply(
                            &cid_r,
                            &deps_r.holder_id,
                            lease,
                            key_r,
                            addr_r,
                            text_r,
                            now_ms(),
                        ) {
                            tracing::warn!(connection_id = %cid_r, error = %err, "approved managed Slack egress replay failed to enqueue");
                        }
                        deps_r.managed_outbox_notify.notify_one();
                    } else {
                        tracing::warn!(connection_id = %cid_r, "approved managed Slack egress replay skipped: no active lease");
                    }
                }),
            );
            continue;
        }
        if deps
            .slack
            .enqueue_reply(
                &conv.connection_id,
                &deps.holder_id,
                lease_seq,
                reply_key,
                conv.reply_address.clone(),
                text,
                now,
            )
            .is_err()
        {
            all_ok = false;
            break;
        }
    }
    if all_ok && deps.managed_slack_convs.advance(tid_str, last, &consumed) {
        deps.live.outbox_read(tid, last);
    }
    deps.managed_outbox_notify.notify_one();
}

fn hub_reply((seq, text): (u64, String)) -> ChannelReplyItem {
    ChannelReplyItem {
        seq,
        run_id: None,
        text,
        is_result: true,
    }
}

/// A click or Slack's own session Stop, forwarded by the bridge at least once and perhaps late. The deployed bridge
/// may leave out which button was pressed ([crate::live_progress::slack::stop::SlackTurns::press]).
pub(super) async fn stop_frame(
    deps: &RuntimeDeps,
    sink: &Arc<dyn UnifiedChannelInboundSink>,
    connection_id: &str,
    team_id: &str,
    frame: &Value,
) -> Result<(), String> {
    let session = jstr(frame, "kind").as_deref() == Some("agent_session_stopped");
    let other = |key: &str, ours: &str| jstr(frame, key).is_some_and(|value| value != ours);
    if other("senderTeamId", team_id)
        || (!session && (other("eventType", "block_actions") || other("action_id", ACTION_STOP)))
    {
        return Ok(());
    }
    let Some(click) = bridge_click(connection_id, team_id, frame) else {
        return Ok(());
    };
    let Some(event) = jstr(frame, "dedupKey") else {
        return Ok(());
    };
    if !click.fresh(now_ms()) {
        tracing::info!(%connection_id, "managed slack Stop ignored: too old");
        return Ok(());
    }
    let claimed = deps
        .slack
        .dedup()
        .check_and_record(connection_id, Some(&event), None, now_ms())
        .map_err(|err| err.to_string())?;
    if claimed != DedupOutcome::Admitted {
        return Ok(());
    }
    let live = slack_live(deps, sink);
    if session {
        live.session_stopped(click, jstr(frame, "threadId").as_deref())
            .await;
    } else {
        live.clicked(click).await;
    }
    Ok(())
}
