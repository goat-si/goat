use super::*;

impl TeamRoutineStep {
    /// The bot that runs this step, by default the main one.
    pub(crate) fn bot(&self, host: &Host) -> Option<goat2_contracts::bot::BotProfile> {
        match &self.bot_id {
            Some(raw) => host.bot(&BotId::new(raw.clone())),
            None => (host.bots_snapshot().into_iter()).find(|b| b.role == BotRole::Main),
        }
    }
}

#[allow(clippy::too_many_arguments)] // reason: one step run needs the routine, firing and step context
pub(super) async fn execute(
    runner: &Runner,
    host: &Host,
    routine_id: &str,
    task_id: &str,
    firing_id: &str,
    step: &TeamRoutineStep,
    mut prompt: String,
    quoted: &[ThreadId],
    cwd: &Path,
    caller_mode: &RuntimeMode,
) -> TeamStepResult {
    // Per-step 0-token gate_script pre-check.
    if let Some(script) = step.gate_script.as_deref() {
        let step_firing = format!("{firing_id}:{}", step.id);
        match run_gate_script(GateExecutionRequest {
            task_id: routine_id,
            firing_id: &step_firing,
            script,
            cwd,
            timeout_ms: step.gate_timeout_ms,
            effective_runtime_mode: caller_mode,
        })
        .await
        {
            GateDecision::SkipNoop { .. } => {
                return step.without_run(TeamStepStatus::GateSkipped, None);
            }
            GateDecision::Failed { error } => {
                return step.without_run(TeamStepStatus::Failed, Some(error));
            }
            GateDecision::Proceed { output } => {
                if let Some(out) = output {
                    let nonce = uuid::Uuid::new_v4().simple().to_string();
                    prompt = crate::gate_script::append_framed_gate_output(&prompt, &out, &nonce);
                }
            }
        }
    }

    // Resolve target bot (archived/missing fail closed).
    let Some(bot) = step.bot(host) else {
        return step.without_run(
            TeamStepStatus::Failed,
            Some("target bot not found".to_owned()),
        );
    };
    let tid = bot.session_thread_id.clone();
    let result = |status, output, error| TeamStepResult {
        step_id: step.id.clone(),
        bot_id: Some(bot.bot_id.as_str().to_owned()),
        thread_id: Some(tid.as_str().to_owned()),
        status,
        output,
        error,
    };
    let failed = |error| result(TeamStepStatus::Failed, None, Some(error));
    if bot.archived_at.is_some() {
        return failed("target bot is archived".to_owned());
    }

    // Privilege-ceiling check against target bot thread's effective runtime mode.
    if let Some(card) = host.store().card(&tid)
        && runtime_mode_rank(caller_mode) < runtime_mode_rank(&card.engine.runtime_mode)
    {
        return failed(
            "caller runtime mode cannot dispatch into a higher-privilege bot".to_owned(),
        );
    }

    if let Err(refusal) = host.admit_from_senders(&tid, quoted) {
        return failed(refusal.message());
    }

    // Pool brain fence check (prevents split-brain duplicate runs on losing desktops).
    if let Err(reason) = crate::bot::output_allowed(host, &tid).await {
        return failed(format!("pool brain fenced: {reason}"));
    }

    let step_req_id = format!(
        "{}{routine_id}:{firing_id}:{}",
        goat2_host_ports::scheduled_tasks::TEAM_STEP_PREFIX,
        step.id
    );
    // Recursion guard: this step's run counts as a scheduled firing while it runs (and no longer
    // after), so it cannot create or fire schedules; the bot's session thread stays unmarked.
    let active_step = goat2_host_ports::scheduled_tasks::guards::ActiveRunGuard::register(
        runner.active_runs(),
        // Multiple schedules may reference the same routine. Deletion targets only its own steps.
        task_id.to_owned(),
        step_req_id.clone(),
        tid.clone(),
        false,
        false,
    );

    let (mut live_rx, _) = host.watch(&tid);
    let input = NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: prompt,
        attachments: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: step_req_id,
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };

    let (tx, rx) = oneshot::channel();
    if !host.send(&tid, Msg::Input(input, tx)) {
        return failed("target bot thread actor unavailable".to_owned());
    }
    let ack = match rx.await {
        Ok(Ok(ack)) => ack,
        Ok(Err(refusal)) => {
            return failed(format!("step input refused: {}", refusal.message));
        }
        Err(_) => {
            return failed("bot thread actor stopped before admitting step".to_owned());
        }
    };
    active_step.set_input_and_run(&ack.input_id, ack.run_id.as_ref());

    let timeout_ms = step
        .timeout_ms
        .unwrap_or(DEFAULT_STEP_TIMEOUT_MS)
        .clamp(MIN_STEP_TIMEOUT_MS, MAX_STEP_TIMEOUT_MS);
    let mut tracked_run = ack.run_id.clone();
    let wait_res = tokio::time::timeout(Duration::from_millis(timeout_ms), async {
        loop {
            match live_rx.recv().await {
                Ok(ThreadLive::Line(line)) => match &line.event {
                    LogEvent::RunStarted(rs)
                        if tracked_run.is_none() && rs.input_ids.contains(&ack.input_id) =>
                    {
                        active_step.set_run_id(&rs.run_id);
                        tracked_run = Some(rs.run_id.clone());
                    }
                    LogEvent::RunFinished(finished)
                        if tracked_run.as_ref() == Some(&finished.run_id) =>
                    {
                        return Ok((finished.run_id.clone(), finished.outcome.clone()));
                    }
                    _ => {}
                },
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    return Err("bot thread live stream closed".to_owned());
                }
            }
        }
    })
    .await;
    if wait_res.is_err() {
        // The step stopped waiting but its run goes on: it stays a scheduled run (no schedule
        // writes, marked children) until it finishes.
        let input_id = ack.input_id.clone();
        let task = tokio::spawn(async move {
            let _active_step = active_step;
            loop {
                match live_rx.recv().await {
                    Ok(ThreadLive::Line(line)) => match &line.event {
                        LogEvent::InputChanged(change)
                            if change.input_id == input_id && change.cancelled == Some(true) =>
                        {
                            return;
                        }
                        LogEvent::RunStarted(rs)
                            if tracked_run.is_none() && rs.input_ids.contains(&input_id) =>
                        {
                            _active_step.set_run_id(&rs.run_id);
                            tracked_run = Some(rs.run_id.clone());
                        }
                        LogEvent::RunFinished(finished)
                            if tracked_run.as_ref() == Some(&finished.run_id) =>
                        {
                            return;
                        }
                        _ => {}
                    },
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        });
        host.track(&task);
    }

    match wait_res {
        Ok(Ok((run_id, RunOutcome::Completed))) => {
            let output = read_redacted_last_assistant_output(host, &tid, &run_id);
            result(TeamStepStatus::Succeeded, output, None)
        }
        Ok(Ok((_, outcome))) => failed(format!("step run ended with {}", outcome.as_str())),
        Ok(Err(err)) => failed(err),
        Err(_) => failed(format!("step timed out after {timeout_ms} ms")),
    }
}

fn read_redacted_last_assistant_output(
    host: &Host,
    tid: &ThreadId,
    run_id: &RunId,
) -> Option<String> {
    let last = host.store().last_seq(tid)?;
    let (lines, _) = host
        .store()
        .read_page(tid, last.saturating_add(1), 64)
        .ok()?;
    let values = host.approval_values();
    for line in lines.iter().rev() {
        if let LogEvent::ItemCompleted(done) = &line.event
            && &done.run_id == run_id
            && done.item.parent_item_id.is_none()
            && let TurnItemBody::AssistantMessage { text, .. } = &done.item.body
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let pass1 = redact_text(&values.redact(trimmed));
                let bounded = goat2_contracts::text::clamp_bytes(&pass1, MAX_STEP_OUTPUT_BYTES);
                return Some(redact_text(&values.redact(&bounded)));
            }
        }
    }
    None
}

fn runtime_mode_rank(mode: &RuntimeMode) -> u8 {
    match mode {
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}
