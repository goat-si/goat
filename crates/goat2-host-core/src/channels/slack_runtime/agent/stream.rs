//! Native streaming: a watcher per conversation follows the thread's live text and streams each
//! assistant message into Slack.

// discipline-allow: suppression-reason split out of agent.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) fn ensure_watcher(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str) {
    {
        let mut inner = rt.agent.lock();
        let state = inner.threads.entry(thread_id.to_owned()).or_default();
        if state.watching {
            return;
        }
        state.watching = true;
    }
    let spawned = rt.spawn_owned(watch(host.clone(), rt.clone(), thread_id.to_owned()));
    if !spawned && let Some(state) = rt.agent.lock().threads.get_mut(thread_id) {
        state.watching = false;
    }
}

/// Follows a conversation thread's live text and streams each assistant message into Slack
/// (chat.startStream, appends at most every [COALESCE], chat.stopStream). Ends after
/// [WATCH_IDLE] with nothing to do once the bot is idle.
///
/// It also scans the thread for the outbox on every `user.notified` line: the store publishes a
/// card only when the card changes, and a run's result usually repeats the answer excerpt its
/// final item already put on the card, so that line alone may never reach the outbound loop.
pub(super) async fn watch(host: Host, rt: Arc<SlackRuntime>, thread_id: String) {
    let tid = ThreadId::new(thread_id.clone());
    let (mut rx, snapshot) = host.watch(&tid);
    let mut item: Option<LiveText> = snapshot
        .into_iter()
        .rev()
        .find(|s| s.stream_kind == ContentStreamKind::AssistantText)
        .map(|s| {
            let mut live = LiveText::new(s.item_id, s.stream, s.base);
            live.push(s.base, &s.text);
            live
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
                        let mut inner = rt.agent.lock();
                        let state = inner.threads.entry(thread_id.clone()).or_default();
                        if !state.want_busy {
                            state.watching = false;
                            // Nothing shown, nothing open: the next message notes it again.
                            if state.shown == Shown::Idle && !state.stream_active {
                                inner.threads.remove(&thread_id);
                            }
                            return;
                        }
                    }
                    continue;
                }
            },
        };
        match event {
            None => {
                if let Some(live) = item.as_mut() {
                    flush(&host, &rt, &thread_id, live).await;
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
                    finish(&host, &rt, &thread_id, done).await;
                }
                item.get_or_insert_with(|| LiveText::new(item_id, stream, offset))
                    .push(offset, &text);
            }
            Some(Ok(ThreadLive::TextDone { item_id })) => {
                if item.as_ref().is_some_and(|i| i.item_id == item_id)
                    && let Some(done) = item.take()
                {
                    finish(&host, &rt, &thread_id, done).await;
                }
            }
            Some(Ok(ThreadLive::Line(line))) => {
                if matches!(line.event, goat2_contracts::LogEvent::UserNotified(_)) {
                    rescan(&host, &rt, &thread_id);
                }
            }
            Some(
                Ok(ThreadLive::Reset { .. })
                | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)),
            ) => {
                if let Some(mut done) = item.take() {
                    done.broken = true;
                    finish(&host, &rt, &thread_id, done).await;
                }
            }
            Some(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                if let Some(done) = item.take() {
                    finish(&host, &rt, &thread_id, done).await;
                }
                if let Some(state) = rt.agent.lock().threads.get_mut(&thread_id) {
                    state.watching = false;
                }
                return;
            }
            Some(Ok(_)) => {}
        }
    }
}

/// Starts the item's stream (once its text gathered for [COALESCE]) or appends what is new.
pub(super) async fn flush(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    thread_id: &str,
    live: &mut LiveText,
) {
    live.due = None;
    if live.broken || live.skip || live.sent >= live.text.len() {
        return;
    }
    let Some(target) = rt.agent.target(thread_id) else {
        live.skip = true;
        return;
    };
    let Some(lease_seq) = rt.running_lease(&target.connection_id) else {
        live.skip = true;
        return;
    };
    let pending = live.text[live.sent..].to_owned();
    if let Some(ts) = live.ts.clone() {
        // What is about to be sent is saved first, what Slack confirmed right after.
        save_progress(rt, live.record, &live.text, live.sent).await;
        let append = json!({
            "connectionId": target.connection_id,
            "leaseSeq": lease_seq,
            "channelId": live.channel_id,
            "ts": ts,
            "markdownText": pending,
        });
        match call(rt, "slack/stream_append", append).await {
            Ok(_) => {
                live.sent = live.text.len();
                save_progress(rt, live.record, &live.text, live.sent).await;
            }
            Err(err) => {
                // The outbox posts what Slack did not confirm once the item ends ([finish]).
                debug_failure("stream append", rt, &target.connection_id, &err);
                live.broken = true;
            }
        }
        return;
    }
    let Some(thread_ts) = target.thread_ts().map(str::to_owned) else {
        live.skip = true;
        return;
    };
    if !rt.agent.stream_ok(&target.connection_id) {
        live.skip = true;
        return;
    }
    // Opened only while the host still streams the item: its item.completed (and the result line
    // that may repeat it) comes after, so the outbox scan that reads that line sees this stream
    // as active and waits for it. Checked and marked under the lock the scan reads it under.
    {
        let mut inner = rt.agent.lock();
        let tid = ThreadId::new(thread_id.to_owned());
        if !host
            .live_streams(&tid, &[live.stream])
            .contains(&live.stream)
        {
            live.skip = true;
            return;
        }
        inner
            .threads
            .entry(thread_id.to_owned())
            .or_default()
            .stream_active = true;
    }
    live.run_id = host
        .inner
        .store
        .card(&ThreadId::new(thread_id.to_owned()))
        .and_then(|c| c.active_run_id)
        .map(|run| run.as_str().to_owned());
    // A stream needs its durable record (run and progress) first; without one the outbox has it.
    live.record = match live.run_id.clone() {
        Some(run_id) => {
            let store = rt.conversations.clone();
            let (id, text) = (thread_id.to_owned(), live.text.clone());
            tokio::task::spawn_blocking(move || {
                store.begin_streamed(&id, &run_id, &text, 0, now_ms(), STREAMED_KEEP_MS)
            })
            .await
            .ok()
            .and_then(Result::ok)
        }
        None => None,
    };
    if live.record.is_none() {
        live.skip = true;
        rt.agent.set_stream_active(thread_id, false);
        rescan(host, rt, thread_id);
        return;
    }
    let bot_name = rt
        .agent
        .lock()
        .threads
        .get(thread_id)
        .and_then(|t| t.bot_name.clone());
    let mut start = json!({
        "connectionId": target.connection_id,
        "leaseSeq": lease_seq,
        "channelId": target.channel_id,
        "threadTs": thread_ts,
        "markdownText": pending,
    });
    // An app DM needs no recipient; in a channel the stream names the person it answers.
    if !target.is_dm {
        start["recipientTeamId"] = json!(target.team_id);
        start["recipientUserId"] = json!(target.user_id);
    }
    let customized = bot_name.is_some() && rt.agent.customize_ok(&target.connection_id);
    if let (true, Some(name)) = (customized, &bot_name) {
        start["username"] = json!(name);
        start["iconUrl"] = json!(GOAT_ICON);
    }
    let mut started = call(rt, "slack/stream_start", start.clone()).await;
    if customized
        && let Err(err) = &started
        && err.slack_error() == Some("missing_scope")
    {
        rt.agent.mark_no_customize(&target.connection_id);
        if let Some(fields) = start.as_object_mut() {
            fields.remove("username");
            fields.remove("iconUrl");
        }
        started = call(rt, "slack/stream_start", start).await;
    }
    match started {
        Ok(answer) => {
            if let Some(ts) = answer.get("ts").and_then(Value::as_str) {
                live.ts = Some(ts.to_owned());
                live.channel_id = answer
                    .get("channelId")
                    .and_then(Value::as_str)
                    .unwrap_or(&target.channel_id)
                    .to_owned();
                live.sent = live.text.len();
                save_progress(rt, live.record, &live.text, live.sent).await;
                return;
            }
            live.skip = true;
        }
        Err(err) => {
            if err.native_unavailable() {
                rt.agent
                    .lock()
                    .no_stream
                    .insert(target.connection_id.clone());
            }
            debug_failure("stream start", rt, &target.connection_id, &err);
            live.skip = true;
        }
    }
    // No stream after all: the outbox delivers the item.
    rt.agent.set_stream_active(thread_id, false);
    rescan(host, rt, thread_id);
}

/// Saves a stream's progress (best effort: a stale record only makes the outbox repeat a chunk).
pub(super) async fn save_progress(
    rt: &SlackRuntime,
    record: Option<i64>,
    text: &str,
    shown_len: usize,
) {
    let Some(id) = record else {
        return;
    };
    let store = rt.conversations.clone();
    let text = text.to_owned();
    let saved =
        tokio::task::spawn_blocking(move || store.progress_streamed(id, &text, shown_len)).await;
    if !matches!(saved, Ok(Ok(()))) {
        tracing::debug!("Slack stream progress not saved");
    }
}

/// The item ended. Its last text goes out as an append Slack confirms (never inside the stop),
/// then the stream stops. The stream's record holds what Slack confirmed (saved around every
/// send), so the outbox posts only what Slack did not confirm, whatever happened in between.
pub(super) async fn finish(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    thread_id: &str,
    mut live: LiveText,
) {
    let Some(ts) = live.ts.clone() else {
        return;
    };
    if !live.broken && live.sent < live.text.len() {
        flush(host, rt, thread_id, &mut live).await;
    }
    stop_stream(rt, thread_id, &live, &ts).await;
    rt.agent.set_stream_active(thread_id, false);
    rescan(host, rt, thread_id);
}

/// Ends the stream in Slack (best effort: its text is already there, or the outbox posts it).
pub(super) async fn stop_stream(
    rt: &Arc<SlackRuntime>,
    thread_id: &str,
    live: &LiveText,
    ts: &str,
) {
    let Some(target) = rt.agent.target(thread_id) else {
        return;
    };
    let Some(lease_seq) = rt.running_lease(&target.connection_id) else {
        return;
    };
    let stop = json!({
        "connectionId": target.connection_id,
        "leaseSeq": lease_seq,
        "channelId": live.channel_id,
        "ts": ts,
    });
    if let Err(err) = call(rt, "slack/stream_stop", stop).await {
        debug_failure("stream stop", rt, &target.connection_id, &err);
    }
}

/// Lines the outbox scan left while a stream was open go out now.
pub(super) fn rescan(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str) {
    let host = host.clone();
    let owner = rt.clone();
    let id = thread_id.to_owned();
    rt.spawn_owned(async move { super::flow::scan_thread(&host, &owner, &id).await });
}
