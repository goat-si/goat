//! Native streaming: a watcher per conversation follows the thread's live text and streams each assistant message into
//! Slack, for personal bots and one-click alike. A durable record holds what Slack confirmed, so the outbox posts only
//! the rest.

use std::sync::Arc;

use goat2_contracts::{ContentStreamKind, LogEvent, ThreadId};
use goat2_host_api::ThreadLive;
use goat2_host_kit::push::silence;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::slack::conversations::SlackConversationStore;
use crate::slack_agent::live::SlackLive;
use crate::slack_agent::{GOAT_ICON, LiveText, STREAMED_KEEP_MS, Target, WATCH_IDLE};
use crate::slack_native::outbound_text::stream_piece;
use crate::slack_transport::SlackTransportError;
use crate::unified_manager::now_ms;

/// Watches the conversation unless it is watched already.
pub(crate) fn ensure_watcher(live: &SlackLive, thread: &ThreadId) {
    {
        let mut inner = live.agent.lock();
        let state = inner.threads.entry(thread.to_string()).or_default();
        if std::mem::replace(&mut state.watching, true) {
            return;
        }
    }
    let mut watching = Watching {
        live: live.clone(),
        thread: thread.clone(),
        marked: true,
    };
    // Refused once the host closes: dropping the guard unmarks the thread.
    let _started = live.spawn(async move { watching.watch().await });
}

/// Unmarks the thread however its watcher ends.
struct Watching {
    live: SlackLive,
    thread: ThreadId,
    marked: bool,
}

impl Drop for Watching {
    fn drop(&mut self) {
        let mut inner = self.live.agent.lock();
        if let Some(state) = inner.threads.get_mut(self.thread.as_str())
            && self.marked
        {
            state.watching = false;
            state.stream_active = false;
        }
    }
}

impl Watching {
    /// Follows a conversation thread's live text and streams each assistant message into Slack
    /// (chat.startStream, appends at most every [COALESCE], chat.stopStream). Ends after
    /// [WATCH_IDLE] with nothing to do once the bot is idle.
    ///
    /// It also scans the thread for the outbox on every `user.notified` line: the store publishes a
    /// card only when the card changes, and a run's result usually repeats the answer excerpt its
    /// final item already put on the card, so that line alone may never reach the outbound loop.
    async fn watch(&mut self) {
        let (live, thread) = (&self.live, &self.thread);
        let Some((mut rx, snapshot)) = live.sink.watch_thread_text(thread).await else {
            return;
        };
        let mut item: Option<LiveText> = snapshot
            .into_iter()
            .rev()
            .find(|s| s.stream_kind == ContentStreamKind::AssistantText)
            .map(|s| {
                let mut text = LiveText::new(s.item_id, s.stream, s.base);
                text.push(s.base, &s.text);
                text
            });
        loop {
            let due = item.as_ref().and_then(|i| i.due);
            let event = match due {
                Some(at) => tokio::select! {
                    event = rx.recv() => Some(event),
                    () = tokio::time::sleep_until(at) => None,
                },
                None => match tokio::time::timeout(WATCH_IDLE, rx.recv()).await {
                    Ok(event) => Some(event),
                    Err(_) => {
                        if item.is_none() {
                            let mut inner = live.agent.lock();
                            // Nothing shown, nothing open: the next message notes it again.
                            if live.current(thread).is_none() {
                                inner.threads.remove(thread.as_str());
                                self.marked = false;
                                return;
                            }
                        }
                        continue;
                    }
                },
            };
            match event {
                None => {
                    if let Some(text) = item.as_mut() {
                        flush(live, thread, text).await;
                    }
                }
                Some(Ok(ThreadLive::Text {
                    item_id,
                    stream,
                    offset,
                    stream_kind: ContentStreamKind::AssistantText,
                    text,
                })) => {
                    if item.as_ref().is_some_and(|i| i.item_id != item_id)
                        && let Some(done) = item.take()
                    {
                        finish(live, thread, done).await;
                    }
                    item.get_or_insert_with(|| LiveText::new(item_id, stream, offset))
                        .push(offset, &text);
                }
                Some(Ok(ThreadLive::TextDone { item_id })) => {
                    if item.as_ref().is_some_and(|i| i.item_id == item_id)
                        && let Some(done) = item.take()
                    {
                        finish(live, thread, done).await;
                    }
                }
                Some(Ok(ThreadLive::Line(line))) => {
                    match line.event {
                        LogEvent::UserNotified(_) => live.rescan(thread),
                        // A follow-up, or a message typed in GOAT: nobody followed it from Slack.
                        LogEvent::RunStarted(_) => live.follow_run(thread),
                        _ => {}
                    }
                }
                Some(Ok(ThreadLive::Reset { .. }) | Err(RecvError::Lagged(_))) => {
                    if let Some(mut done) = item.take() {
                        done.broken = true;
                        finish(live, thread, done).await;
                    }
                }
                Some(Err(RecvError::Closed)) => {
                    if let Some(done) = item.take() {
                        finish(live, thread, done).await;
                    }
                    return;
                }
                Some(Ok(_)) => {}
            }
        }
    }
}

/// Starts the item's stream (once its text gathered for [COALESCE](crate::slack_agent::COALESCE)) or appends what is
/// new.
async fn flush(live: &SlackLive, thread: &ThreadId, item: &mut LiveText) {
    item.due = None;
    item.settle();
    if item.broken || item.skip || item.sent >= item.text.len() {
        return;
    }
    if goat2_host_secrets::has_outbound_secret(item.text.as_bytes()) {
        // Hold off live streaming so the outbox egress gate catches the final message, logs the
        // redacted audit event, and emits the explicit human-review confirmation prompt.
        (item.broken, item.skip) = (item.ts.is_some(), item.ts.is_none());
        return;
    }
    if item.ts.is_none() {
        if silence::could_be_no_reply_placeholder_prefix(&item.text) {
            return;
        }
        // A reply that opens with a placeholder and an echoed prompt before its answer streams
        // from its answer: the echo never reaches Slack (verifier finding on #6384).
        item.sent = item.sent.max(silence::stream_visible_start(&item.text));
        if item.sent >= item.text.len() {
            return;
        }
    }
    let (Some(target), Some(store)) = (live.agent.target(thread.as_str()), &live.conversations)
    else {
        item.skip = true;
        return;
    };
    if !live.sink.live_output_allowed(thread) {
        // The rest is not this host's to show: the outbox decides about the answer.
        (item.broken, item.skip) = (item.ts.is_some(), item.ts.is_none());
        return;
    }
    let stream_text = if item.ended {
        item.text.as_str()
    } else {
        let safe_end = goat2_host_secrets::safe_stream_prefix_len(&item.text);
        if item.sent >= safe_end {
            return;
        }
        &item.text[..safe_end]
    };
    let Some(piece) = stream_piece(stream_text, item.sent, item.ended) else {
        return;
    };
    match item.ts.clone() {
        Some(ts) => append(live, store, &target, item, &ts, piece).await,
        None => start(live, store, thread, &target, item, piece).await,
    }
}

async fn append(
    live: &SlackLive,
    store: &Arc<SlackConversationStore>,
    target: &Target,
    item: &mut LiveText,
    ts: &str,
    (piece, end): (String, usize),
) {
    // What is about to be sent is saved first, what Slack confirmed right after.
    save_progress(store, item).await;
    let params = json!({
        "channelId": item.channel_id,
        "ts": ts,
        "markdownText": piece,
    });
    match call(live, target, "slack/stream_append", params).await {
        Ok(_) => {
            item.sent = end;
            save_progress(store, item).await;
        }
        Err(err) => {
            // The outbox posts what Slack did not confirm once the item ends ([finish]).
            live.debug_failure("stream append", target, &err);
            item.broken = true;
        }
    }
}

async fn start(
    live: &SlackLive,
    store: &Arc<SlackConversationStore>,
    thread: &ThreadId,
    target: &Target,
    item: &mut LiveText,
    (piece, end): (String, usize),
) {
    // Whatever goes wrong below, this item gets no stream and the outbox delivers it.
    item.skip = true;
    let Some(thread_ts) = target.thread_ts() else {
        return;
    };
    if !live.agent.stream_ok(&target.connection_id) {
        return;
    }
    // Opened only while the host still streams the item: its item.completed (and the result line
    // that may repeat it) comes after, so the outbox scan that reads that line sees this stream
    // as active and waits for it. Checked and marked under the lock the scan reads it under.
    {
        let mut inner = live.agent.lock();
        if !live.sink.thread_streams(thread, item.stream) {
            return;
        }
        inner
            .threads
            .entry(thread.to_string())
            .or_default()
            .stream_active = true;
    }
    item.run_id = live.sink.active_run(thread);
    // A stream needs its durable record (run and progress) first; without one the outbox has it.
    item.record = begin_record(store, thread, item).await;
    if item.record.is_some() {
        match open_stream(live, thread, target, thread_ts, &piece).await {
            Ok(answer) => {
                if let Some(ts) = answer["ts"].as_str() {
                    item.ts = Some(ts.to_owned());
                    item.channel_id = answer["channelId"]
                        .as_str()
                        .unwrap_or(&target.channel_id)
                        .to_owned();
                    item.sent = end;
                    item.skip = false;
                    save_progress(store, item).await;
                    return;
                }
            }
            Err(err) => {
                if err.native_unavailable() {
                    let mut inner = live.agent.lock();
                    inner.no_stream.insert(target.connection_id.clone());
                }
                live.debug_failure("stream start", target, &err);
            }
        }
    }
    live.agent.set_stream_active(thread.as_str(), false);
    live.rescan(thread);
}

/// Opens the stream under the bound bot's name, once more without it where Slack refuses the name.
async fn open_stream(
    live: &SlackLive,
    thread: &ThreadId,
    target: &Target,
    thread_ts: &str,
    text: &str,
) -> Result<Value, SlackTransportError> {
    let mut params = json!({
        "channelId": target.channel_id,
        "threadTs": thread_ts,
        "markdownText": text,
    });
    if !target.is_dm {
        params["recipientTeamId"] = json!(target.team_id);
        params["recipientUserId"] = json!(target.user_id);
    }
    let name = {
        let inner = live.agent.lock();
        let state = inner.threads.get(thread.as_str());
        state.and_then(|t| t.bot_name.clone())
    };
    if let Some(name) = name.filter(|_| live.agent.customize_ok(&target.connection_id)) {
        let mut named = params.clone();
        named["username"] = json!(name);
        named["iconUrl"] = json!(GOAT_ICON);
        match call(live, target, "slack/stream_start", named).await {
            Err(err) if err.slack_error() == Some("missing_scope") => {
                live.agent.mark_no_customize(&target.connection_id);
            }
            answer => return answer,
        }
    }
    call(live, target, "slack/stream_start", params).await
}

async fn call(
    live: &SlackLive,
    target: &Target,
    method: &str,
    params: Value,
) -> Result<Value, SlackTransportError> {
    live.hop.call(&target.connection_id, method, params).await
}

async fn begin_record(
    store: &Arc<SlackConversationStore>,
    thread: &ThreadId,
    item: &LiveText,
) -> Option<i64> {
    let run = item.run_id.clone()?;
    // What is skipped before the answer (an echoed prompt) counts as shown: the outbox never
    // posts it either.
    let (store, id, text, shown) = (
        store.clone(),
        thread.to_string(),
        item.text.clone(),
        item.sent,
    );
    tokio::task::spawn_blocking(move || {
        store.begin_streamed(&id, &run, &text, shown, now_ms(), STREAMED_KEEP_MS)
    })
    .await
    .ok()?
    .ok()
}

/// Saves a stream's progress (best effort: a stale record only makes the outbox repeat a chunk).
async fn save_progress(store: &Arc<SlackConversationStore>, item: &LiveText) {
    let Some(id) = item.record else {
        return;
    };
    let (store, text, shown) = (store.clone(), item.text.clone(), item.sent);
    let saved =
        tokio::task::spawn_blocking(move || store.progress_streamed(id, &text, shown)).await;
    if !matches!(saved, Ok(Ok(()))) {
        tracing::debug!("Slack stream progress not saved");
    }
}

/// The item ended. Its last text goes out as an append Slack confirms (never inside the stop),
/// then the stream stops. The stream's record holds what Slack confirmed (saved around every
/// send), so the outbox posts only what Slack did not confirm, whatever happened in between.
async fn finish(live: &SlackLive, thread: &ThreadId, mut item: LiveText) {
    let Some(ts) = item.ts.clone() else {
        return;
    };
    item.ended = true;
    flush(live, thread, &mut item).await;
    if let Some(target) = live.agent.target(thread.as_str()) {
        let stop = json!({"channelId": item.channel_id, "ts": ts});
        if let Err(err) = call(live, &target, "slack/stream_stop", stop).await {
            live.debug_failure("stream stop", &target, &err);
        }
    }
    live.agent.set_stream_active(thread.as_str(), false);
    live.rescan(thread);
}
