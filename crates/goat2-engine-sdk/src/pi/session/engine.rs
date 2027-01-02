//! The EngineSession implementation for Pi and its steer acknowledgement helpers.
use super::*;

#[async_trait]
impl EngineSession for PiSession {
    /// Prompt acknowledgement can reject a start after the writer has sent it.
    fn reports_turn_started(&self) -> bool {
        false
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_gated(inputs, settings, None).await
    }

    fn send_gate_support(&self) -> bool {
        true
    }

    /// P0-01.8: the prompt that starts a turn goes out under the turn's gate, or without one
    /// under the session's own ([PiSession::gate]: Pi sends the system prompt it was launched
    /// with, `--append-system-prompt`, with every model call a turn makes, and the first prompt
    /// carries the preamble). The permit is taken after the command lock, the configuration and
    /// the idle barrier, never while waiting for the state lock, and held across the prompt's
    /// state change and its write (the writer task writes and flushes it whole). Refused, the
    /// turn is `Declined` with nothing written or changed (a held wake stays held) and no retry;
    /// a stop while it waits declines it. Steers go through the session's gate too
    /// ([Self::steer]), and a continuation writes nothing to Pi.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _guard = self.command_lock.lock().await;
        if mixed_compact(&inputs) {
            return TurnStartResult::Declined {
                reason: "Context compaction must run as a separate turn.".into(),
            };
        }
        let raw_message = inputs
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let compact = compact_command(&inputs);
        let payload = if compact.is_some() {
            Ok((raw_message, Vec::new(), 0))
        } else {
            prompt_payload(
                &inputs,
                &self.thread_id,
                &self.cwd,
                self.attachments.as_ref(),
            )
            .await
        };
        let (mut message, images, pending_tokens) = match payload {
            Ok(v) => v,
            Err(reason) => return TurnStartResult::Declined { reason },
        };
        {
            let state = self.shared.lock().await;
            if state.exited {
                return TurnStartResult::Declined {
                    reason: self.says("exited; the session is over"),
                };
            }
            if state.unowned && state.wake.is_none() {
                return TurnStartResult::RefusedUnowned {
                    reason: self.says("has unowned native activity"),
                };
            }
            if state.turn.is_some() {
                return TurnStartResult::Declined {
                    reason: self.says("turn already active"),
                };
            }
        }
        if let Err(error) = self.apply_config(settings).await {
            return TurnStartResult::Declined {
                reason: error.to_string(),
            };
        }
        if let Some(refused) = self.idle_barrier().await {
            return refused;
        }
        let gate = gate.or_else(|| self.gate.clone());
        if compact.is_none()
            && let Some(declined) = self
                .maybe_run_pre_compaction(gate.as_ref(), pending_tokens)
                .await
        {
            return declined;
        }
        let command_candidate = message.trim_start().starts_with('/');
        let mut preamble = self.preamble.lock().await;
        if compact.is_none()
            && let Some(prefix) = preamble.as_ref()
        {
            message = format!("{prefix}\n\n{message}");
        }
        let turn = format!(
            "{}-{}",
            self.turn_prefix,
            self.next_turn.fetch_add(1, Ordering::Relaxed)
        );
        let id = self.client.next_id();
        let (permit, mut state) =
            match turn_control::permitted_state(&self.shared, &self.client, gate.as_ref()).await {
                Ok(permitted) => permitted,
                Err(reason) => return TurnStartResult::Declined { reason },
            };
        {
            if state.exited {
                return TurnStartResult::Declined {
                    reason: self.says("exited; the session is over"),
                };
            }
            if state.unowned && state.wake.is_none() {
                return TurnStartResult::RefusedUnowned {
                    reason: self.says("has unowned native activity"),
                };
            }
            state.translator.start_turn();
            if compact.is_none() {
                state.translator.record_user_prompt(&turn, &id, &message);
            }
            let strip_echoes = state.translator.had_echo_loop_in_session();
            state.turn = Some(turn.clone());
            state.last_turn = Some(turn.clone());
            state.pending_prompts.clear();
            state.pending_prompts.insert(
                id.clone(),
                if compact.is_some() {
                    PendingPrompt::CompactStart
                } else {
                    PendingPrompt::Start(None)
                },
            );
            state.idle_probe = None;
            state.settled = None;
            state.saw_activity = false;
            state.agent_running = false;
            state.command_candidate = command_candidate;
            state.start_user_pending = compact.is_none() && !command_candidate;
            state.compacting = false;
            state.deferred_failure = None;
            state.abort_pending = false;
            let request = match compact.clone() {
                Some(instructions) => compact_record(&id, instructions, strip_echoes),
                None => {
                    json!({"id": id, "type":"prompt","message":message,"images":images,"streamingBehavior":"steer"})
                }
            };
            // The writer holds the permit across the prompt's write and flush.
            let sent = self.client.send_under(&request, permit).await;
            if let Err(error) = sent {
                state.turn = None;
                state.pending_prompts.remove(&id);
                if matches!(error, CallError::SendRefused) {
                    return TurnStartResult::Declined {
                        reason: error.to_string(),
                    };
                }
                return TurnStartResult::Unknown {
                    reason: error.to_string(),
                };
            }
            state.retain_images(&id, request, gate);
            let wake = state.wake.take();
            if let Some((key, records)) = wake {
                state.unowned = false;
                let _ = self.events.send(EngineEvent::ContinuationWithdrawn { key });
                for record in records {
                    if record.get("type").and_then(Value::as_str) == Some("agent_settled") {
                        state.settled = Some(record);
                        state.agent_running = false;
                    } else {
                        if record.get("type").and_then(Value::as_str) == Some("agent_start") {
                            state.saw_activity = true;
                            state.agent_running = true;
                        }
                        for event in state.translator.translate(&record, &turn) {
                            let _ = self.events.send(event);
                        }
                    }
                }
            }
        }
        drop(state);
        watch_start_ack(
            self.shared.clone(),
            self.client.clone(),
            self.events.clone(),
            id,
        );
        if compact.is_none() {
            *preamble = None;
        }
        TurnStartResult::Accepted { turn_id: turn }
    }
    async fn start_continuation(
        &self,
        key: &str,
        _inputs: Vec<EngineInput>,
        _settings: &TurnSettings,
    ) -> TurnStartResult {
        let _guard = self.command_lock.lock().await;
        let mut state = self.shared.lock().await;
        if state.exited
            || state.turn.is_some()
            || state.wake.as_ref().is_none_or(|(held, _)| held != key)
        {
            return TurnStartResult::Declined {
                reason: "continuation no longer available".into(),
            };
        }
        let (_, records) = state.wake.take().expect("held wake");
        let turn = format!(
            "{}-{}",
            self.turn_prefix,
            self.next_turn.fetch_add(1, Ordering::Relaxed)
        );
        state.unowned = false;
        state.translator.start_turn();
        state.turn = Some(turn.clone());
        state.last_turn = Some(turn.clone());
        state.saw_activity = true;
        state.agent_running = true;
        state.settled = None;
        state.idle_probe = None;
        state.command_candidate = false;
        state.start_user_pending = false;
        state.compacting = false;
        state.deferred_failure = None;
        state.abort_pending = false;
        for record in records {
            if record.get("type").and_then(Value::as_str) == Some("agent_settled") {
                state.settled = Some(record);
                state.agent_running = false;
            } else {
                for event in state.translator.translate(&record, &turn) {
                    let _ = self.events.send(event);
                }
            }
        }
        if state.settled.is_some() {
            start_probe(
                &mut state,
                self.shared.clone(),
                self.client.clone(),
                self.events.clone(),
            )
            .await;
        }
        TurnStartResult::Accepted { turn_id: turn }
    }
    /// P0-01.8: a steer is a `prompt` (streamingBehavior 'steer'), and Pi sends the system
    /// prompt it was launched with (`--append-system-prompt`) with every model call: a steer
    /// accepted after the agent went idle (before the driver settled the turn) starts a new call
    /// with the session's memory. So it goes out under the session's gate ([PiSession::gate]),
    /// taken like a turn start's (never while waiting for the state lock) and held by the writer
    /// across the write and its flush. Refused (or Pi gone while it waits), the steer is
    /// `Declined` with nothing written or recorded; the host queues the input again as a
    /// followup, and the next turn start restarts a withdrawn session.
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let _guard = self.command_lock.lock().await;
        if mixed_compact(&inputs) {
            return SteerResult::Declined {
                reason: "Context compaction must run as a separate turn.".into(),
            };
        }
        let raw_message = inputs
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let compact = compact_command(&inputs);
        let payload = if compact.is_some() {
            Ok((raw_message, Vec::new(), 0))
        } else {
            prompt_payload(
                &inputs,
                &self.thread_id,
                &self.cwd,
                self.attachments.as_ref(),
            )
            .await
        };
        let (message, images, _) = match payload {
            Ok(v) => v,
            Err(reason) => return SteerResult::Declined { reason },
        };
        let (permit, mut state) =
            match turn_control::permitted_state(&self.shared, &self.client, self.gate.as_ref())
                .await
            {
                Ok(permitted) => permitted,
                Err(reason) => return SteerResult::Declined { reason },
            };
        if state.exited
            || state.turn.as_deref() != Some(turn_id)
            || state.deferred_failure.is_some()
            // A steer sent now would be read into a turn that fails.
            || state.translator.is_looping()
        {
            return SteerResult::Declined {
                reason: self.says("turn is not active"),
            };
        }
        let id = self.client.next_id();
        state.steer_inputs.insert(
            id.clone(),
            inputs.iter().map(|input| input.input_id.clone()).collect(),
        );
        state.idle_probe = None;
        let is_compact = compact.is_some();
        let (ack_tx, ack_rx) = oneshot::channel();
        state.pending_prompts.insert(
            id.clone(),
            if is_compact {
                PendingPrompt::CompactSteer
            } else {
                PendingPrompt::Steer(ack_tx, None)
            },
        );
        let strip_echoes = state.translator.had_echo_loop_in_session();
        let request = match compact {
            Some(instructions) => compact_record(&id, instructions, strip_echoes),
            None => {
                json!({"id":id,"type":"prompt","message":message,"images":images,"streamingBehavior":"steer"})
            }
        };
        let sent = self.client.send_under(&request, permit).await;
        state.retain_images(&id, request, self.gate.clone());
        drop(state);
        drop(_guard);
        if let Err(e) = sent {
            finish_uncertain_steer(&self.shared, &self.client, &self.events, &id).await;
            return SteerResult::Unknown {
                reason: e.to_string(),
            };
        }
        // v1 sends a compact steer without waiting (adapter.ts:2946-2962): Pi may open a dialog
        // first that the host cannot answer while steer() is pending. It settles later.
        if is_compact {
            return SteerResult::Accepted;
        }
        wait_steer(
            &self.shared,
            &self.client,
            &self.events,
            &id,
            ack_rx,
            TIMEOUT,
        )
        .await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let _guard = self.command_lock.lock().await;
        let abort_gen = {
            let mut state = self.shared.lock().await;
            if state.turn.as_deref() != Some(turn_id) {
                return Err(EngineError::Transport(self.says("turn is not active")));
            }
            state.translator.interrupt();
            if state.compacting
                || state.pending_prompts.values().any(|pending| {
                    matches!(
                        pending,
                        PendingPrompt::CompactStart
                            | PendingPrompt::CompactSteer
                            | PendingPrompt::CompactTaken { .. }
                    )
                })
            {
                state.cancel_unread(&self.events);
                let events = state
                    .translator
                    .translate(&json!({"type":"agent_settled"}), turn_id);
                for event in events {
                    let _ = self.events.send(event);
                }
                let process = state.exit_saying("stopped during compaction", &self.events);
                drop(state);
                if let Some(process) = process {
                    process.lock().await.kill_group();
                }
                return Ok(());
            }
            state.abort_pending = true;
            state.abort_generation = state.abort_generation.wrapping_add(1);
            state.idle_probe = None;
            state.abort_generation
        };
        struct AbortPendingGuard {
            shared: Arc<StateLock>,
            client: Arc<Client>,
            events: mpsc::UnboundedSender<EngineEvent>,
            turn_id: String,
            abort_gen: u64,
            disarmed: bool,
        }
        impl Drop for AbortPendingGuard {
            fn drop(&mut self) {
                if self.disarmed {
                    return;
                }
                let mut needs_probe = false;
                let mut locked = false;
                if let Ok(mut state) = self.shared.try_lock() {
                    locked = true;
                    if state.turn.as_deref() != Some(self.turn_id.as_str())
                        || state.abort_generation != self.abort_gen
                    {
                        return;
                    }
                    state.abort_pending = false;
                    needs_probe = state.settled.is_some()
                        && state.pending_prompts.is_empty()
                        && state.idle_probe.is_none();
                }
                if !locked || needs_probe {
                    let shared = Arc::clone(&self.shared);
                    let client = Arc::clone(&self.client);
                    let events = self.events.clone();
                    let turn_id = self.turn_id.clone();
                    let abort_gen = self.abort_gen;
                    tokio::spawn(async move {
                        let mut state = shared.lock().await;
                        if state.turn.as_deref() != Some(turn_id.as_str())
                            || state.abort_generation != abort_gen
                        {
                            return;
                        }
                        state.abort_pending = false;
                        if state.settled.is_some()
                            && state.pending_prompts.is_empty()
                            && state.idle_probe.is_none()
                        {
                            start_probe(&mut state, shared.clone(), client, events).await;
                        }
                    });
                }
            }
        }
        let mut abort_guard = AbortPendingGuard {
            shared: Arc::clone(&self.shared),
            client: Arc::clone(&self.client),
            events: self.events.clone(),
            turn_id: turn_id.to_owned(),
            abort_gen,
            disarmed: false,
        };
        if let Err(error) = self.client.call(json!({"type":"abort"})).await {
            self.finish_abort(turn_id, matches!(error, CallError::Remote(_)))
                .await;
            abort_guard.disarmed = true;
            return Err(self.err(error));
        }
        let cleared = self
            .client
            .call(json!({"type":"clear_queue"}))
            .await
            .map_err(|error| self.err(error));
        self.finish_abort(turn_id, false).await;
        abort_guard.disarmed = true;
        cleared.map(|_| ())
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let mut shared = self.shared.lock().await;
        if shared.exited {
            return Err(EngineError::Transport(
                self.says("exited; the session is over"),
            ));
        }
        let request = shared.requests.get(key).ok_or_else(|| {
            EngineError::Transport(format!("unknown {} UI request", self.profile.name()))
        })?;
        if request
            .deadline
            .is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
        {
            return Err(EngineError::Transport(format!(
                "expired {} UI request",
                self.profile.name()
            )));
        }
        let method = request.method.clone();
        let approval_key = request.approval_key.clone();
        let mut cacheable = !is_non_cacheable_approval(&approval_key.0, &approval_key.1);
        let mut approved_call = None;
        let mut refuses_others = false;
        let route = request.route.clone();
        let approval = method == "confirm" || matches!(request.form, Some(Form::Permission(_)));
        let mut body = json!({"type":"extension_ui_response","id":key});
        if method == "confirm" {
            match answer.outcome {
                RequestOutcome::Accept | RequestOutcome::AcceptForSession => {
                    body["confirmed"] = json!(true)
                }
                RequestOutcome::Decline => body["confirmed"] = json!(false),
                _ => body["cancelled"] = json!(true),
            }
        } else if let Some(Form::Permission(prompt)) = &request.form {
            // The engine's "Allow always" is stored on disk for the project, so a session-only
            // approval answers "Allow once" and GOAT remembers it below.
            cacheable = prompt.cacheable;
            match answer.outcome {
                RequestOutcome::Accept | RequestOutcome::AcceptForSession => {
                    body["value"] = json!(prompt.allow);
                    approved_call = prompt.call.clone();
                }
                RequestOutcome::Decline => {
                    body["value"] = json!(prompt.deny);
                    refuses_others = prompt.deny_refuses_others;
                }
                _ => body["cancelled"] = json!(true),
            }
        } else if let Some(Form::Questions(asked)) = &request.form {
            if let (Some(body), Value::Object(fields)) = (
                body.as_object_mut(),
                crate::pi::events::question_reply(asked, &answer),
            ) {
                body.extend(fields);
            }
        } else if let Some(value) = answer.text.or_else(|| {
            answer
                .answers
                .and_then(|map| map.get(key).and_then(Value::as_str).map(str::to_owned))
        }) {
            body["value"] = json!(value);
        } else {
            body["cancelled"] = json!(true);
        }
        let mut queued = None;
        if let (Some(route), Some(value)) = (route, body.get("value").and_then(Value::as_str))
            && !value.trim().is_empty()
            && !route.lines.iter().any(|line| line == value)
        {
            if value.encode_utf16().count() > 16384
                || shared.custom.total >= 64
                || shared
                    .custom
                    .queues
                    .get(&route.prefix)
                    .is_some_and(|q| q.len() >= 8)
                || CUSTOM_TOTAL
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                        (n < 256).then_some(n + 1)
                    })
                    .is_err()
            {
                return Err(EngineError::Transport(format!(
                    "Too many {} custom answers",
                    self.profile.name()
                )));
            }
            queued = Some((route.prefix, value.to_owned()));
            body["value"] = json!(route.sentinel);
        }
        if let Err(error) = self.client.conn.send(&body).await {
            if queued.is_some() {
                CUSTOM_TOTAL.fetch_sub(1, Ordering::Relaxed);
            }
            return Err(self.err(error));
        }
        if let Some((prefix, value)) = queued {
            shared
                .custom
                .queues
                .entry(prefix)
                .or_default()
                .push_back(value);
            shared.custom.total += 1;
        }
        shared.requests.remove(key);
        shared.approve_call(approved_call);
        if refuses_others {
            shared.denied.insert(key.to_owned());
        }
        if approval && cacheable && matches!(answer.outcome, RequestOutcome::AcceptForSession) {
            shared.approvals.insert(approval_key);
        }
        if let Some(event) = shared.translator.close_request(key) {
            let _ = self.events.send(event);
        }
        Ok(())
    }
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        let _guard = self.command_lock.lock().await;
        self.apply_config(settings).await
    }
    fn group_rss_bytes(&self) -> Option<u64> {
        group_rss_bytes_of(self.pgid).ok()
    }
    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }
    fn process_group_id(&self) -> Option<i32> {
        i32::try_from(self.pgid).ok()
    }
    /// Part 4 P4-D: a later Pi process continues the session with `--session <id>`.
    fn is_resumable(&self) -> bool {
        true
    }
    async fn shutdown(&self) {
        self.stop().await;
    }
    async fn force_shutdown(&self, reason: &str) {
        self.force_stop(reason).await;
    }
    /// True from the start of a stop, and before the Exited event of an engine that ended itself.
    fn is_exited(&self) -> bool {
        self.flags.exited.load(Ordering::SeqCst)
    }
    fn has_pending_background_work(&self) -> bool {
        self.flags.holds_work()
    }
    async fn background_work_now(&self) -> bool {
        self.needed_now().await
    }
    fn take_dropped_work_notice(&self) -> Option<String> {
        self.dropped_work()
    }
    fn running_program(&self) -> Option<goat2_engine_api::RunningProgram> {
        let path = self.program.path();
        Some(goat2_engine_api::RunningProgram {
            path: self.redaction.scrub_text(&path.to_string_lossy()),
            version: self.program.version(),
        })
    }
    /// A replaced program waits while this process still has work: a restart for it would end that.
    fn program_status(&self) -> goat2_engine_api::ProgramStatus {
        match self.program.status() {
            goat2_engine_api::ProgramStatus::Stale if self.flags.needs_process() => {
                goat2_engine_api::ProgramStatus::Unknown
            }
            status => status,
        }
    }
    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        if self.profile != PiProfile::Omo {
            return Err(EngineError::Unsupported(
                self.says("cannot stop one subagent"),
            ));
        }
        self.cancel_task(target_id).await
    }
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        Ok(self.shared.lock().await.translator.subagent_detail(item_id))
    }
}
pub(super) async fn finish_uncertain_steer(
    shared: &Arc<StateLock>,
    client: &Arc<Client>,
    tx: &mpsc::UnboundedSender<EngineEvent>,
    id: &str,
) {
    let mut state = shared.lock().await;
    if state.pending_prompts.remove(id).is_none() {
        return;
    }
    state.steer_inputs.remove(id);
    if state.settled.is_some()
        && state.pending_prompts.is_empty()
        && !state.abort_pending
        && state.turn.is_some()
    {
        start_probe(&mut state, shared.clone(), client.clone(), tx.clone()).await;
    }
}
pub(super) async fn wait_steer(
    shared: &Arc<StateLock>,
    client: &Arc<Client>,
    tx: &mpsc::UnboundedSender<EngineEvent>,
    id: &str,
    mut ack: oneshot::Receiver<Result<(), String>>,
    timeout: Duration,
) -> SteerResult {
    // Prompt steers only; a compact steer answers once written (steer()).
    match tokio::time::timeout(timeout, &mut ack).await {
        Ok(Ok(Ok(()))) => SteerResult::Accepted,
        Ok(Ok(Err(reason))) => SteerResult::Declined { reason },
        _ => {
            finish_uncertain_steer(shared, client, tx, id).await;
            SteerResult::Unknown {
                reason: format!(
                    "{} did not acknowledge the steer",
                    shared.lock().await.translator.name()
                ),
            }
        }
    }
}

struct PiRpcPreCompactionRunner {
    client: Arc<Client>,
    gate: Option<Arc<dyn SendGate>>,
    strip_echoes: bool,
}

#[async_trait]
impl crate::pi::pre_compaction::PreCompactionRunner for PiRpcPreCompactionRunner {
    async fn run_compact(
        &self,
        request: &crate::pi::pre_compaction::PreCompactionRequest,
    ) -> Result<
        crate::pi::pre_compaction::PreCompactionReport,
        crate::pi::pre_compaction::PreCompactionRunError,
    > {
        use crate::pi::pre_compaction::{
            PreCompactionRunError, classify_rpc_compact_error, extract_compact_report,
        };
        let mut record = json!({"type": "compact"});
        if let Some(instructions) = sanitize_compact_instructions(None, self.strip_echoes) {
            record["customInstructions"] = json!(instructions);
        }
        let outcome = match &self.gate {
            Some(gate) => {
                self.client
                    .call_gated_bounded(record, Arc::clone(gate), request.timeout)
                    .await
            }
            None => self.client.call_bounded(record, request.timeout).await,
        };
        match outcome {
            Ok(data) => Ok(extract_compact_report(&data)),
            Err(CallError::SendRefused) => Err(PreCompactionRunError::SendRefused),
            Err(CallError::Timeout(_)) => Err(PreCompactionRunError::TimedOut),
            Err(CallError::Remote(remote)) => Err(classify_rpc_compact_error(&remote.message)),
            Err(CallError::Transport(_) | CallError::NotSent(_)) => {
                Err(PreCompactionRunError::Transport)
            }
        }
    }
}

impl PiSession {
    async fn maybe_run_pre_compaction(
        &self,
        gate: Option<&Arc<dyn SendGate>>,
        pending_tokens: u64,
    ) -> Option<TurnStartResult> {
        use crate::pi::pre_compaction::PreCompactionOutcome;

        let (budget, gen_before, session_key, strip_echoes) = {
            let state = self.shared.lock().await;
            if state.exited || state.wake.is_some() {
                return None;
            }
            let budget = state.translator.turn_budget(pending_tokens)?;
            (
                budget,
                state.translator.compaction_generation(),
                state.session_file.clone(),
                state.translator.had_echo_loop_in_session(),
            )
        };

        let runner = PiRpcPreCompactionRunner {
            client: Arc::clone(&self.client),
            gate: gate.cloned(),
            strip_echoes,
        };
        match self
            .pre_compaction
            .maybe_pre_compact(
                &self.pre_compaction_policy,
                &self.provider_instance_id,
                &session_key,
                budget,
                &runner,
            )
            .await
        {
            PreCompactionOutcome::SendRefused => Some(TurnStartResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            }),
            PreCompactionOutcome::Compacted(report) => {
                let mut state = self.shared.lock().await;
                if state.translator.compaction_generation() == gen_before {
                    state
                        .translator
                        .record_pre_compaction_after(report.tokens_after);
                }
                None
            }
            PreCompactionOutcome::Skipped(_)
            | PreCompactionOutcome::TimedOut
            | PreCompactionOutcome::UnsupportedLatched
            | PreCompactionOutcome::Failed(_) => None,
        }
    }
}
