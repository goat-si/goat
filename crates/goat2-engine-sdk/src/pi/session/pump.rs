//! The inbound record pump of a Pi session and the Pi process spawn.
use super::*;
use crate::pi::events::{Unattended, asked_questions, gate_signal, take_call_id, unattended};

pub(super) async fn pump(
    mut inbound: mpsc::UnboundedReceiver<Inbound>,
    mut startup: VecDeque<Inbound>,
    shared: Arc<StateLock>,
    tx: mpsc::UnboundedSender<EngineEvent>,
    client: Arc<Client>,
) {
    while let Some(msg) = match startup.pop_front() {
        Some(msg) => Some(msg),
        None => inbound.recv().await,
    } {
        match msg {
            Inbound::Closed(reason) => {
                let mut state = shared.lock().await;
                if !state.exited
                    && let Some((key, _)) = state.wake.take()
                {
                    let _ = tx.send(EngineEvent::ContinuationWithdrawn { key });
                }
                state.exit(reason, &tx);
                return;
            }
            Inbound::Record(mut record) => {
                let mut state = shared.lock().await;
                if state.exited {
                    // Records Pi wrote before it was stopped are not events of this session.
                    continue;
                }
                if record.get("type").and_then(Value::as_str) == Some("response") {
                    let id = record.get("id").and_then(Value::as_str).unwrap_or("");
                    if state.denied.remove(id) {
                        // Prompts the engine wrote before this reply were refused with this one.
                        if record.get("success").and_then(Value::as_bool) == Some(true) {
                            state.close_refused_prompts(&tx);
                        }
                        continue;
                    }
                    if (state.barriers.contains_key(id) || state.idle_probe.as_deref() == Some(id))
                        && record.get("success").and_then(Value::as_bool) == Some(true)
                        && changed_session(&state, &record["data"])
                    {
                        let process = state.exit_saying(
                            "session file changed; cannot safely resume this session",
                            &tx,
                        );
                        drop(state);
                        if let Some(process) = process {
                            process.lock().await.kill_group();
                        }
                        return;
                    }
                    if let Some(barrier) = state.barriers.remove(id) {
                        let reply = state.read_state(&record);
                        // Whoever asked reads the flags this guard writes.
                        drop(state);
                        let _ = barrier.send(reply);
                        continue;
                    }
                    let mut size_failure = None;
                    if image_retry::rejected(&record) {
                        size_failure = Some(crate::inline_image::SizeError::Payload.to_string());
                        if let Some(prompt) = state.take_image_prompt(id) {
                            drop(state);
                            match prompt
                                .retry(id, image_retry::refusal(&record), &shared, &client, &tx)
                                .await
                            {
                                Ok(next) => {
                                    if let Some(next) = next {
                                        watch_start_ack(
                                            shared.clone(),
                                            client.clone(),
                                            tx.clone(),
                                            next,
                                        );
                                    }
                                    continue;
                                }
                                Err(image_retry::RetryFailure::Exited) => return,
                                Err(image_retry::RetryFailure::Declined(reason)) => {
                                    size_failure = Some(reason)
                                }
                            }
                            state = shared.lock().await;
                        }
                    }
                    if let Some(pending) = state.pending_prompts.remove(id) {
                        let name = state.translator.name();
                        let success = record.get("success").and_then(Value::as_bool) == Some(true);
                        if let Some(input_ids) = state.steer_inputs.remove(id)
                            && let Some(turn_id) = state.turn.clone()
                        {
                            if !success {
                                // An accepted compact steer Pi rejects never ran; a rejected
                                // prompt steer was never accepted (its steer() is Declined).
                                if matches!(pending, PendingPrompt::CompactSteer) {
                                    let _ = tx.send(EngineEvent::SteerUpdated {
                                        turn_id,
                                        input_ids,
                                        status: SteerStatus::Cancelled {
                                            reason: format!("{name} compact failed."),
                                        },
                                    });
                                }
                            } else if record.pointer("/data/disposition").and_then(Value::as_str)
                                == Some("queued")
                            {
                                state.unread_steers.push_back(input_ids);
                            } else {
                                let _ = tx.send(EngineEvent::SteerUpdated {
                                    turn_id,
                                    input_ids,
                                    status: SteerStatus::Completed,
                                });
                            }
                        }
                        let is_start = matches!(
                            pending,
                            PendingPrompt::Start(_)
                                | PendingPrompt::ResizingStart
                                | PendingPrompt::CompactStart
                                | PendingPrompt::CompactTaken { start: true }
                        );
                        let is_compact = matches!(
                            pending,
                            PendingPrompt::CompactStart
                                | PendingPrompt::CompactSteer
                                | PendingPrompt::CompactTaken { .. }
                        );
                        if is_start
                            && record.pointer("/data/disposition").and_then(Value::as_str)
                                == Some("handled")
                        {
                            state.start_user_pending = false;
                        }
                        if let PendingPrompt::Steer(sender, _) = pending {
                            // Pi's error text is never passed on (fixed reason).
                            let reason = crate::pi::failure::safe(
                                state.translator.name(),
                                record.get("error").and_then(Value::as_str),
                                "rejected the steer.",
                            );
                            let _ = sender.send(if success {
                                Ok(())
                            } else {
                                Err(size_failure.clone().unwrap_or(reason))
                            });
                        }
                        // A failed compact steer only settles that steer (Cancelled above, or
                        // already Completed at compaction_start); the turn continues, as v1
                        // only logs it (adapter.ts:2046-2054). A failed start fails the turn.
                        if !success && is_start && !(is_compact && state.compacting) {
                            if let Some(turn) = state.turn.clone() {
                                // Pi's compact error text is not passed on (fixed reason).
                                let reason = if is_compact {
                                    format!("{name} compact failed.")
                                } else if let Some(reason) = size_failure {
                                    reason
                                } else {
                                    crate::pi::failure::safe(
                                        state.translator.name(),
                                        record.get("error").and_then(Value::as_str),
                                        "rejected the prompt.",
                                    )
                                };
                                if state.written_compact_steers() {
                                    // Pi may still run a written compact steer: keep the turn
                                    // until Pi answers it; prompt steers awaiting their ack
                                    // answer Unknown.
                                    state.pending_prompts.retain(|_, pending| {
                                        matches!(
                                            pending,
                                            PendingPrompt::CompactSteer
                                                | PendingPrompt::CompactTaken { start: false }
                                        )
                                    });
                                    let kept: HashSet<String> =
                                        state.pending_prompts.keys().cloned().collect();
                                    state.steer_inputs.retain(|id, _| kept.contains(id));
                                    state.deferred_failure = Some(reason);
                                } else {
                                    state.fail_turn(&turn, &reason, &tx);
                                }
                            }
                        } else if let Some(reason) = state.deferred_failure.clone()
                            && !state.written_compact_steers()
                        {
                            if let Some(turn) = state.turn.clone() {
                                state.fail_turn(&turn, &reason, &tx);
                            }
                        } else if state.pending_prompts.is_empty()
                            && !state.abort_pending
                            && state.turn.is_some()
                            && (state.settled.is_some()
                                || ((is_start || is_compact)
                                    && !state.saw_activity
                                    && (state.command_candidate
                                        || record
                                            .pointer("/data/disposition")
                                            .and_then(Value::as_str)
                                            == Some("handled"))))
                        {
                            if state.settled.is_none() {
                                state.settled = Some(json!({"type":"agent_settled"}));
                            }
                            start_probe(&mut state, shared.clone(), client.clone(), tx.clone())
                                .await;
                        }
                        continue;
                    }
                    if state.idle_probe.as_deref() == Some(id) {
                        if record.get("success").and_then(Value::as_bool) != Some(true) {
                            let marker = client.next_id();
                            state.idle_probe = Some(marker.clone());
                            retry_probe(
                                shared.clone(),
                                client.clone(),
                                tx.clone(),
                                marker,
                                state.probe_attempt,
                                PROBE_RETRY_DELAY,
                            );
                            continue;
                        }
                        state.idle_probe = None;
                        state.read_state(&record);
                        if EngineState(&record["data"]).between_runs()
                            && state.pending_prompts.is_empty()
                            && !state.abort_pending
                            && !state.compacting
                            && let Some(turn) = state.turn.clone()
                        {
                            let settled = state
                                .settled
                                .take()
                                .unwrap_or_else(|| json!({"type":"agent_settled"}));
                            let stats_id = client.next_id();
                            if let Ok(stats) = client
                                .conn
                                .call(
                                    stats_id.clone(),
                                    &json!({"type":"get_session_stats","id":stats_id}),
                                    Duration::from_secs(2),
                                )
                                .await
                                && let Some(event) = state.translator.stats_usage(&stats, &turn)
                            {
                                let _ = tx.send(event);
                            }
                            let events = state.translator.translate(&settled, &turn);
                            state.cancel_unread(&tx);
                            state.turn = None;
                            state.end_turn_requests();
                            for event in events {
                                let _ = tx.send(event);
                            }
                        }
                        continue;
                    }
                }
                if let Some(on) = gate_signal(&record) {
                    state.goat_gate = on;
                    continue;
                }
                // Only GOAT's own gate, while it runs, asks a second time about a call.
                let approved_call = (record["type"] == "extension_ui_request")
                    .then(|| take_call_id(&mut record))
                    .flatten()
                    .is_some_and(|call| state.goat_gate && state.approved_calls.remove(&call));
                match state
                    .answer_unattended(&record, approved_call, &client, &tx)
                    .await
                {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => {
                        let process = state.exit(error.to_string(), &tx);
                        drop(state);
                        if let Some(process) = process {
                            process.lock().await.kill_group();
                        }
                        return;
                    }
                }
                let record_type = record.get("type").and_then(Value::as_str).unwrap_or("");
                match record_type {
                    // A background wake must not buffer them.
                    "extension_event" => {
                        let turn = state.turn.clone().or_else(|| state.last_turn.clone());
                        for event in state.translator.omo_event(&record, turn.as_deref()) {
                            let _ = tx.send(event);
                        }
                        continue;
                    }
                    "subscription_limits" => {
                        if let Some(event) = state.translator.omo_limits(&record) {
                            let _ = tx.send(event);
                        }
                        continue;
                    }
                    // Nothing here reads it.
                    "question_updated" => continue,
                    // The whole set each time, empty once nothing runs past its turn any more.
                    "background_set" => {
                        let listed = record["items"].as_array().map_or(0, |i| i.len() as u64);
                        state.background_items =
                            listed.saturating_add(record["omittedItems"].as_u64().unwrap_or(0));
                        continue;
                    }
                    // A turn never waits for this: agent_settled comes before the state follows.
                    "session_lifecycle" => {
                        state.record_owed(OwedWork::from_lifecycle(&record["lifecycle"]));
                        continue;
                    }
                    // Activity GOAT never took over ended by itself.
                    "agent_settled" if state.turn.is_none() && state.wake.is_none() => {
                        state.unowned = false;
                    }
                    "question_resolved" => {
                        if let Some(id) = record.get("id").and_then(Value::as_str)
                            && state.requests.remove(id).is_some()
                            && let Some(event) = state.translator.close_request(id)
                        {
                            let _ = tx.send(event);
                        }
                        continue;
                    }
                    "tool_execution_end" => {
                        if let Some(call) = record.get("toolCallId").and_then(Value::as_str) {
                            state.approved_calls.remove(call);
                        }
                    }
                    _ => {}
                }
                let dialog = record_type == "extension_ui_request"
                    && record
                        .get("method")
                        .and_then(Value::as_str)
                        .is_some_and(|method| {
                            matches!(
                                method,
                                "confirm" | "select" | "input" | "editor" | "question"
                            )
                        });
                if state.turn.is_none() && record_type == "agent_start" && state.wake.is_none() {
                    let key = client.next_id();
                    state.unowned = true;
                    state.wake = Some((key.clone(), vec![record]));
                    let _ = tx.send(EngineEvent::ContinuationRequested {
                        key,
                        text: format!("{} background activity", state.translator.name()),
                        trigger: None,
                    });
                    continue;
                }
                if state.turn.is_none()
                    && state.wake.is_some()
                    && !dialog
                    && record_type != "response"
                    && !record_type.starts_with("t3.")
                {
                    const MAX_WAKE_RECORDS: usize = 4_096;
                    let is_delta = is_wake_delta(&record);
                    let is_settled = record_type == "agent_settled";
                    let limit = if is_settled {
                        MAX_WAKE_RECORDS
                    } else {
                        MAX_WAKE_RECORDS - 1
                    };
                    let mut overflowed = false;
                    {
                        let records = &mut state.wake.as_mut().expect("wake").1;
                        if records.len() < limit {
                            records.push(record);
                        } else if is_delta {
                            // Streaming deltas are redundant once the wake buffer fills; the
                            // corresponding `*_end` / `tool_execution_end` record carries the full
                            // finalized content.
                        } else {
                            records.retain(|existing| !is_wake_delta(existing));
                            if records.len() < limit {
                                records.push(record);
                            } else {
                                overflowed = true;
                            }
                        }
                    }
                    if overflowed {
                        if let Some((key, _)) = state.wake.take() {
                            let _ = tx.send(EngineEvent::ContinuationWithdrawn { key });
                        }
                        let process = state.exit_saying(
                            "background activity exceeded the buffered event limit",
                            &tx,
                        );
                        drop(state);
                        if let Some(process) = process {
                            process.lock().await.kill_group();
                        }
                        return;
                    }
                    continue;
                }
                if state.turn.is_none()
                    && record_type == "compaction_end"
                    && !record["result"].is_null()
                {
                    let tokens_after = record
                        .pointer("/result/estimatedTokensAfter")
                        .and_then(Value::as_f64)
                        .map(|n| n.trunc().max(0.0))
                        .filter(|n| *n <= 9_007_199_254_740_991.0)
                        .map(|n| n as u64);
                    state.translator.record_pre_compaction_after(tokens_after);
                    continue;
                }
                if state.turn.is_none()
                    && record.get("type").and_then(Value::as_str) == Some("extension_ui_request")
                    && record.get("method").and_then(Value::as_str) == Some("setWidget")
                    && let Some(turn) = state.last_turn.clone()
                {
                    for event in state.translator.translate(&record, &turn) {
                        let _ = tx.send(event);
                    }
                    continue;
                }
                // A question the agent does not wait for outlives its turn.
                let runless = dialog
                    && (state.turn.is_none()
                        || (record["method"] == "question" && record["waitForAnswer"] == false));
                if let Some(turn) = state
                    .turn
                    .clone()
                    .or_else(|| runless.then(|| "session".into()))
                {
                    if record.get("type").and_then(Value::as_str) == Some("message_start")
                        && record.pointer("/message/role").and_then(Value::as_str) == Some("user")
                    {
                        if state.start_user_pending {
                            state.start_user_pending = false;
                        } else if let Some(input_ids) = state.unread_steers.pop_front() {
                            let _ = tx.send(EngineEvent::SteerUpdated {
                                turn_id: turn.clone(),
                                input_ids,
                                status: SteerStatus::Completed,
                            });
                        }
                    }
                    if record_type == "agent_start" {
                        state.saw_activity = true;
                        state.agent_running = true;
                        state.idle_probe = None;
                    }
                    // An output record can precede agent_start. Invalidate
                    // replay without changing settlement of unrelated prompts.
                    if !state.saw_activity
                        && (matches!(
                            record_type,
                            "turn_start"
                                | "message_update"
                                | "tool_execution_start"
                                | "tool_execution_update"
                                | "tool_execution_end"
                        ) || (matches!(record_type, "message_start" | "message_end")
                            && record["message"]["role"] == "assistant"))
                    {
                        for pending in state.pending_prompts.values_mut() {
                            if let PendingPrompt::Start(slot) = pending {
                                *slot = None;
                            }
                        }
                    }
                    if record.get("type").and_then(Value::as_str) == Some("compaction_start") {
                        state.idle_probe = None;
                        state.compacting = true;
                        if record
                            .get("reason")
                            .and_then(Value::as_str)
                            .is_none_or(|reason| reason == "manual")
                        {
                            take_compact(&mut state, &turn, &tx);
                        }
                    }
                    if record.get("type").and_then(Value::as_str) == Some("agent_settled") {
                        state.settled = Some(record);
                        state.agent_running = false;
                        if state.pending_prompts.is_empty() && !state.abort_pending {
                            start_probe(&mut state, shared.clone(), client.clone(), tx.clone())
                                .await;
                        }
                        continue;
                    }
                    if record.get("type").and_then(Value::as_str) == Some("compaction_end") {
                        state.compacting = false;
                        if state.settled.is_some()
                            && state.pending_prompts.is_empty()
                            && !state.abort_pending
                        {
                            start_probe(&mut state, shared.clone(), client.clone(), tx.clone())
                                .await;
                        }
                    }
                    if record.get("type").and_then(Value::as_str) == Some("extension_ui_request")
                        && let (Some(id), Some(method)) = (
                            record.get("id").and_then(Value::as_str),
                            record.get("method").and_then(Value::as_str),
                        )
                        && dialog
                    {
                        if state.requests.contains_key(id) {
                            continue;
                        }
                        if method == "input"
                            && record.get("placeholder").and_then(Value::as_str) == Some("")
                        {
                            let title = record.get("title").and_then(Value::as_str).unwrap_or("");
                            let prefix = state
                                .custom
                                .queues
                                .keys()
                                .filter(|p| title.starts_with(p.as_str()))
                                .max_by_key(|p| p.len())
                                .cloned();
                            if let Some(prefix) = prefix {
                                let answer = state.custom.queues[&prefix]
                                    .front()
                                    .cloned()
                                    .expect("nonempty custom queue");
                                if let Err(error) = client.conn.send(&json!({"type":"extension_ui_response","id":id,"value":answer})).await {
                                    let process = state.exit(error.to_string(), &tx);
                                    drop(state);
                                    if let Some(process) = process {
                                        process.lock().await.kill_group();
                                    }
                                    return;
                                }
                                let queue =
                                    state.custom.queues.get_mut(&prefix).expect("custom queue");
                                queue.pop_front();
                                if queue.is_empty() {
                                    state.custom.queues.remove(&prefix);
                                }
                                state.custom.total -= 1;
                                CUSTOM_TOTAL.fetch_sub(1, Ordering::Relaxed);
                                continue;
                            }
                        }
                        let permission = state.translator.permission_prompt(&record);
                        let field = |name| record.get(name).and_then(Value::as_str).unwrap_or("");
                        let approval_key = permission
                            .as_ref()
                            .map(|prompt| prompt.key.clone())
                            .unwrap_or_else(|| {
                                (field("title").to_owned(), field("message").to_owned())
                            });
                        let cacheable = match &permission {
                            Some(prompt) => prompt.cacheable,
                            None => {
                                method == "confirm"
                                    && !is_non_cacheable_approval(&approval_key.0, &approval_key.1)
                            }
                        };
                        if cacheable && state.approvals.contains(&approval_key) {
                            let reply = match &permission {
                                Some(prompt) => {
                                    json!({"type":"extension_ui_response","id":id,"value":prompt.allow})
                                }
                                None => {
                                    json!({"type":"extension_ui_response","id":id,"confirmed":true})
                                }
                            };
                            if let Err(error) = client.conn.send(&reply).await {
                                let process = state.exit(error.to_string(), &tx);
                                drop(state);
                                if let Some(process) = process {
                                    process.lock().await.kill_group();
                                }
                                return;
                            }
                            state.approve_call(permission.and_then(|prompt| prompt.call));
                            continue;
                        }
                        let form = match (permission, asked_questions(&record)) {
                            (Some(prompt), _) => Some(Form::Permission(Box::new(prompt))),
                            (None, Some(asked)) => Some(Form::Questions(asked)),
                            (None, None) => None,
                        };
                        // The engine times its questions itself and reports the end.
                        let deadline = record
                            .get("timeout")
                            .filter(|_| method != "question")
                            .and_then(Value::as_f64)
                            .filter(|n| *n != 0.0 && n.is_finite())
                            .and_then(|n| {
                                tokio::time::Instant::now().checked_add(Duration::from_secs_f64(
                                    (n.max(0.0) / 1000.0).min(3153600000.0),
                                ))
                            });
                        let token = client.next_id();
                        let route = state
                            .translator
                            .structured_question(&record)
                            .map(|(_, route)| route);
                        state.requests.insert(
                            id.to_owned(),
                            UiRequest {
                                runless,
                                method: method.to_owned(),
                                form,
                                approval_key,
                                token: token.clone(),
                                deadline,
                                expiry: None,
                                route,
                            },
                        );
                        if let Some(deadline) = deadline {
                            let shared = shared.clone();
                            let client = client.clone();
                            let tx = tx.clone();
                            let expiry_id = id.to_owned();
                            let task = tokio::spawn(async move {
                                tokio::time::sleep_until(deadline).await;
                                let mut state = shared.lock().await;
                                if state
                                    .requests
                                    .get(&expiry_id)
                                    .is_some_and(|r| r.token == token)
                                {
                                    let _ = client.conn.send(&json!({"type":"extension_ui_response","id":expiry_id,"cancelled":true})).await;
                                    state.requests.remove(&expiry_id);
                                    if let Some(event) = state.translator.close_request(&expiry_id)
                                    {
                                        let _ = tx.send(event);
                                    }
                                }
                            });
                            if let Some(request) = state.requests.get_mut(id) {
                                request.expiry = Some(task.abort_handle());
                            }
                        }
                    }
                    let output = if runless {
                        state.translator.session_request(&record)
                    } else {
                        state.translator.translate(&record, &turn)
                    };
                    for event in output {
                        let event = match event {
                            EngineEvent::RequestOpened {
                                key,
                                item_id,
                                kind,
                                summary,
                                item,
                                ..
                            } if runless => EngineEvent::SessionRequestOpened {
                                key,
                                item_id,
                                kind,
                                summary,
                                item,
                            },
                            other => other,
                        };
                        if matches!(event, EngineEvent::TurnFinished { .. }) {
                            state.cancel_unread(&tx);
                            state.turn = None;
                            state.end_turn_requests();
                        }
                        let _ = tx.send(event);
                    }
                    let loop_stop = if state.translator.take_thinking_stop() {
                        Some((
                            goat2_engine_api::empty_thinking_failure(state.translator.name())
                                .message,
                            thinking_stop::LoopStopPolicy::KillIfStuck,
                        ))
                    } else if state.translator.take_echo_loop_stop() {
                        Some((
                            goat2_engine_api::echo_loop_failure(state.translator.name()).message,
                            thinking_stop::LoopStopPolicy::ResponseOnly,
                        ))
                    } else {
                        None
                    };
                    if let Some((fallback_reason, policy)) = loop_stop
                        && let Some(turn) = state.turn.clone()
                    {
                        // The turn stays open until the queue is cleared too.
                        state.abort_pending = true;
                        state.idle_probe = None;
                        thinking_stop::stop_loop_turn(
                            turn,
                            fallback_reason,
                            policy,
                            shared.clone(),
                            client.clone(),
                            tx.clone(),
                        );
                    }
                }
            }
        }
    }
}
impl Shared {
    /// Answer what no card is shown for: a request GOAT cannot present, a confirm for a call
    /// already approved, and the native prompt of a GOAT tool that GOAT's extension asks about
    /// next, with its full arguments. True when the record is done with.
    async fn answer_unattended(
        &mut self,
        record: &Value,
        approved_call: bool,
        client: &Client,
        tx: &mpsc::UnboundedSender<EngineEvent>,
    ) -> Result<bool, CallError> {
        if record["type"] != "extension_ui_request" {
            return Ok(false);
        }
        let Some(id) = record.get("id").and_then(Value::as_str) else {
            return Ok(false);
        };
        if let Some(Unattended { reply, notice }) = unattended(record, || client.next_id()) {
            if let Some(reply) = reply {
                client.conn.send(&reply).await?;
            }
            if let (Some(notice), Some(turn)) = (notice, self.turn.clone()) {
                let _ = tx.send(self.translator.notice(&turn, id, notice));
            }
            return Ok(true);
        }
        let reply = if approved_call {
            json!({"type":"extension_ui_response","id":id,"confirmed":true})
        } else if self.goat_gate
            && let Some(prompt) = self
                .translator
                .permission_prompt(record)
                .filter(|prompt| prompt.goat_tool)
        {
            json!({"type":"extension_ui_response","id":id,"value":prompt.allow})
        } else {
            return Ok(false);
        };
        client.conn.send(&reply).await?;
        Ok(true)
    }

    /// Close the cards of the native prompts a denial refused with it.
    fn close_refused_prompts(&mut self, tx: &mpsc::UnboundedSender<EngineEvent>) {
        let refused: Vec<String> = self
            .requests
            .iter()
            .filter(|(_, request)| {
                matches!(&request.form, Some(Form::Permission(prompt)) if prompt.deny_refuses_others)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in refused {
            self.requests.remove(&id);
            if let Some(event) = self.translator.close_request(&id) {
                let _ = tx.send(event);
            }
        }
    }
}

/// Streaming delta records whose finalized content is delivered by a subsequent `*_end` or
/// `tool_execution_end` record; safe to compact when an unadopted background wake fills its buffer.
fn is_wake_delta(record: &Value) -> bool {
    match record.get("type").and_then(Value::as_str) {
        Some("tool_execution_update") => true,
        Some("message_update") => matches!(
            record
                .pointer("/assistantMessageEvent/type")
                .and_then(Value::as_str),
            Some("text_delta" | "thinking_delta" | "toolcall_delta")
        ),
        _ => false,
    }
}

pub(in crate::pi) fn spawn(
    launch: &Launch,
) -> Result<(ChildProcess, Arc<Client>, mpsc::UnboundedReceiver<Inbound>), EngineError> {
    let (child, stdin, stdout) = spawn_pipes(launch)?;
    let (conn, inbound) = Connection::start(stdin, stdout, PiDialect);
    Ok((
        child,
        Arc::new(Client {
            conn,
            next: AtomicU64::new(1),
        }),
        inbound,
    ))
}

pub(in crate::pi) fn spawn_discovery(
    launch: &Launch,
) -> Result<(ChildProcess, Client, oneshot::Receiver<bool>), EngineError> {
    let (child, stdin, stdout) = spawn_pipes(launch)?;
    let (stdout, empty) = crate::process::StartupOutput::observe(stdout);
    let (conn, _) = Connection::start_io(stdin, stdout, PiDialect);
    Ok((
        child,
        Client {
            conn,
            next: AtomicU64::new(1),
        },
        empty,
    ))
}

fn spawn_pipes(
    launch: &Launch,
) -> Result<
    (
        ChildProcess,
        tokio::process::ChildStdin,
        tokio::process::ChildStdout,
    ),
    EngineError,
> {
    let mut child = ChildProcess::spawn(launch)
        .map_err(|e| EngineError::Unavailable(format!("agent process could not start: {e}")))?;
    let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        child.kill_group();
        return Err(EngineError::StartFailed(
            "agent process has no stdio".into(),
        ));
    };
    Ok((child, stdin, stdout))
}
