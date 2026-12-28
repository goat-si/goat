use super::*;

pub fn schedule_created(host: &Host, run: &RunId) {
    host.bot_services()
        .guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .scheduled_runs
        .insert(run.clone());
}

pub fn schedule_finished(host: &Host, run: &RunId) {
    host.bot_services()
        .guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .scheduled_runs
        .remove(run);
}

pub fn mark_fast_tier(host: &Host, run: &RunId) {
    host.bot_services()
        .guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .fast_tier_runs
        .insert(run.clone());
}

pub async fn check_promise(host: &Host, thread: &ThreadId, run: &RunId, answer: &str) {
    use crate::bot::async_promise::{
        OpenObligations, PromiseCheck, check_unbacked_async_promise,
        check_unexecuted_immediate_intent, reply_may_be_unexecuted_immediate_intent,
    };
    let fence = host.fence_lock(thread);
    let _held = fence.lock_owned().await;
    let (scheduled, is_fast_tier) = {
        let mut guards = host
            .bot_services()
            .guards
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            usize::from(guards.scheduled_runs.remove(run)),
            guards.fast_tier_runs.remove(run),
        )
    };
    let Some(fold) = host.store().fold(thread) else {
        return;
    };
    if fold.queued_inputs.iter().any(|q| q.source.is_human()) {
        return;
    }
    let children = fold
        .running_child_ids
        .iter()
        .filter(|id| {
            host.runtime_of(id)
                .is_some_and(|rt| rt.active_run.is_some())
        })
        .count();
    let ledger = crate::bot::registry::bot_of_thread(host, thread).map_or(0, |bot| {
        crate::bot::work_ledger::with(host, |ledger| {
            ledger
                .entries
                .iter()
                .filter(|e| {
                    e.bot_id == bot.bot_id
                        && matches!(
                            e.state,
                            crate::bot::work_ledger::WorkState::Running
                                | crate::bot::work_ledger::WorkState::Queued
                        )
                })
                .count()
        })
    });
    let watches = host.pr_watch_count(thread);
    // A bot's `bot.wait_until` watches for it and wakes it when the condition holds: that backs
    // a "I'll tell you when it's done" as much as a running worker does.
    let waits = crate::bot::registry::bot_of_thread(host, thread)
        .map_or(0, |bot| crate::bot::active_wait_count(host, &bot.bot_id));
    let open = OpenObligations {
        running_children: children,
        open_ledger_entries: ledger,
        active_waits: waits,
        active_pr_watches: watches,
        scheduled_tasks_created_in_run: scheduled,
        open_human_asks: fold
            .open_requests
            .iter()
            .filter(|r| crate::bot::asks::is_agent_ask(r))
            .count(),
    };
    if open.any() {
        return;
    }
    let async_check = check_unbacked_async_promise(answer, open);
    let needs_immediate_check = matches!(async_check, PromiseCheck::Clean)
        && reply_may_be_unexecuted_immediate_intent(answer, open, is_fast_tier);
    if matches!(async_check, PromiseCheck::Clean) && !needs_immediate_check {
        return;
    }
    let Ok(lines) = host.store().read_after(thread, 0) else {
        return;
    };
    let mut in_run = false;
    let mut did_real_work = false;
    if needs_immediate_check {
        for line in &lines {
            match &line.event {
                LogEvent::RunStarted(started) if &started.run_id == run => in_run = true,
                LogEvent::RunFinished(finished) if &finished.run_id == run => in_run = false,
                LogEvent::ChildStarted(_) if in_run => did_real_work = true,
                LogEvent::ItemCompleted(done)
                    if &done.run_id == run && work_step(&done.item.body).is_some() =>
                {
                    did_real_work = true;
                }
                _ => {}
            }
        }
    }
    let inputs = lines.iter().find_map(|line| match &line.event {
        LogEvent::RunStarted(started) if &started.run_id == run => Some(&started.input_ids),
        _ => None,
    });
    let mut carried = inputs.cloned().unwrap_or_default();
    for line in &lines {
        if let LogEvent::InputDelivered(delivered) = &line.event
            && &delivered.run_id == run
            && delivered.outcome == goat2_contracts::DeliveryOutcome::Accepted
            && !carried.contains(&delivered.input_id)
        {
            carried.push(delivered.input_id.clone());
        }
    }
    let accepted: Vec<_> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::InputAccepted(input) if carried.contains(&input.input_id) => Some(input),
            _ => None,
        })
        .collect();
    let user_text = accepted
        .iter()
        .rev()
        .find(|input| input.from.is_human())
        .map_or("", |input| input.text.as_str());
    let check = match async_check {
        PromiseCheck::Clean => {
            check_unexecuted_immediate_intent(user_text, answer, open, did_real_work, is_fast_tier)
        }
        other => other,
    };
    let is_immediate = match check {
        PromiseCheck::Clean => return,
        PromiseCheck::UnbackedPromise { .. } => false,
        PromiseCheck::UnexecutedIntent { .. } => true,
    };
    let guard_input = accepted.iter().any(|input| {
        input
            .client_request_id
            .starts_with("guard:fake-async-promise:")
    });
    let anchor = accepted
        .iter()
        .rev()
        .find(|input| input.from.is_human())
        .or_else(|| {
            carried.iter().find_map(|id| {
                accepted.iter().find(|input| {
                    &input.input_id == id
                        && !input
                            .client_request_id
                            .starts_with("guard:fake-async-promise:")
                })
            })
        })
        .map(|input| input.input_id.clone());
    // GOAT refused the work itself: another turn would be refused the same way.
    if PolicyStop::of_run(host, thread, run).is_some() {
        return;
    }
    if crate::bot::output_allowed(host, thread).await.is_err()
        || crate::bot::output_still_valid(host, thread).is_err()
    {
        tracing::debug!(target: "goat2_host_core::bot::guards", %thread, "promise guard fenced");
        return;
    }
    let action = {
        let mut guards = host
            .bot_services()
            .guards
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(anchor) = anchor
            && guards
                .promise_nudged_chains
                .get(thread)
                .is_none_or(|chain| chain.anchor != anchor)
        {
            reset_promise_chain(&mut guards, thread, anchor);
        }
        let Some(chain) = guards.promise_nudged_chains.get_mut(thread) else {
            return;
        };
        if guard_input && !chain.nudged {
            return;
        }
        chain.violation()
    };
    let (nudge_text, notice_text) = if is_immediate {
        (
            "Your last reply said you would perform an edit or lookup, but no tool ran. Execute the owed edit or lookup now, or clarify directly if this reply is already the complete answer or a question for the person.",
            "Note: no tool ran for this request yet.",
        )
    } else {
        (
            "Your last reply promised background work or a later report, but nothing is running. Start the real work now (task.create, thread.wait, pull_request.watch, schedule.create, or a human ask), or reply honestly that nothing is running in the background.",
            "Note: no background task or watcher is currently running for this request.",
        )
    };
    match action {
        PromiseAction::Nudge => {
            let input = crate::core::actor::NewInput {
                caller_run: None,
                from: goat2_contracts::InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: nudge_text.into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: Some(goat2_contracts::InputMode::Followup),
                client_request_id: format!("guard:fake-async-promise:{run}"),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None,
                trigger: None,
            };
            let (tx, _rx) = tokio::sync::oneshot::channel();
            if !host.send(thread, crate::core::actor::Msg::Input(input, tx)) {
                tracing::warn!(target: "goat2_host_core::bot::guards", %thread, "promise guard input not enqueued");
            }
        }
        PromiseAction::Notice => {
            let event = LogEvent::UserNotified(UserNotified {
                work: None,
                stall: None,
                webhook: None,
                run_id: Some(run.clone()),
                kind: NotifyKind::Notice,
                text: notice_text.into(),
                source: Some(NotificationSource::Fixed),
            });
            if let Err(err) = host.append(thread, vec![event]) {
                tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "promise guard notice failed");
            }
        }
        PromiseAction::None => {}
    }
}
