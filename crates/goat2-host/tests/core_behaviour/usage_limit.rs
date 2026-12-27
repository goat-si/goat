//! Domain 3 P1: `EngineEvent::UsageLimited` -> thread-level `RequestKind::UsageLimit` card
//! lifecycle, `HostSettings.snooze_limited_threads`, and `HostSettings.auto_resume_limited_threads`.

use super::*;
use goat2_contracts::{
    InputAccepted, InputId, NeedsYou, RequestKind, RequestOutcome, RunOutcome, ThreadStatus,
};
use goat2_host::engine::{EngineEvent, TurnOutcome};

fn future_rfc3339(offset_ms: i64) -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + offset_ms;
    goat2_host::thread_actions::format_ms(ms)
}

async fn set_usage_limit_settings(
    t: &T,
    key: &str,
    snooze: Option<bool>,
    auto_resume: Option<bool>,
) {
    let mut payload = serde_json::json!({
        "type": "update_settings",
        "reqId": format!("r-{key}"),
        "clientRequestId": key,
    });
    if let Some(v) = snooze {
        payload["snoozeLimitedThreads"] = serde_json::json!(v);
    }
    if let Some(v) = auto_resume {
        payload["autoResumeLimitedThreads"] = serde_json::json!(v);
    }
    let frame: ClientFrame = serde_json::from_value(payload).unwrap();
    t.host.command(frame).await.unwrap();
}

fn emit_usage_limited(t: &T, id: &ThreadId, message: &str, reset_at: Option<String>) {
    let turn_id = t.fake.active_turn(id).expect("active turn");
    assert!(t.fake.emit(
        id,
        EngineEvent::UsageLimited {
            turn_id: Some(turn_id),
            message: message.to_owned(),
            reset_at,
        },
    ));
}

fn fail_active_turn(t: &T, id: &ThreadId, reason: &str) {
    let turn_id = t.fake.active_turn(id).expect("active turn");
    assert!(t.fake.emit(
        id,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: TurnOutcome::Failed {
                reason: reason.to_owned(),
            },
        },
    ));
}

fn open_usage_limits(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RequestOpened> {
    t.host
        .store()
        .fold(id)
        .unwrap()
        .open_requests
        .into_iter()
        .filter(|r| r.kind == RequestKind::UsageLimit)
        .collect()
}

fn withdrawn_usage_limits(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RequestResolved> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RequestResolved(r)
                if r.request_id.as_str().starts_with("usage_limit:")
                    && r.outcome == RequestOutcome::Withdrawn =>
            {
                Some(r)
            }
            _ => None,
        })
        .collect()
}

fn run_starts(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RunStarted> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RunStarted(s) => Some(s),
            _ => None,
        })
        .collect()
}

fn run_finishes(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RunFinished> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RunFinished(f) => Some(f),
            _ => None,
        })
        .collect()
}

fn assert_retry_has_durable_run_guard(t: &T, id: &ThreadId, run: &goat2_contracts::RunId) {
    let log = events(t, id);
    let retry = log.iter().position(|event| matches!(event,
        LogEvent::InputAccepted(input) if input.input_id.as_str().starts_with(&format!("retry:{run}:"))
    )).expect("retry input");
    assert!(log[..retry].iter().rev().any(|event| matches!(event,
        LogEvent::RequestOpened(request) if request.request_id.as_str().ends_with(&format!(":{run}"))
            && request.request_id.as_str().starts_with("usage_limit:")
    )), "a run-scoped usage-limit guard must precede the retry admission");
}

#[tokio::test]
async fn usage_limit_cancel_dismisses_and_clears_owned_snooze() {
    let t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-dismiss-settings", Some(true), Some(false)).await;
    let id = start_user_thread(&t, "ul-dismiss-start", Some("try this")).await;
    eventually("run active", || running(&t, &id)).await;
    emit_usage_limited(&t, &id, "limit", Some(future_rfc3339(2_000)));
    fail_active_turn(&t, &id, "limit");
    eventually("limit open and snoozed", || {
        run_finishes(&t, &id).len() == 1
            && open_usage_limits(&t, &id).len() == 1
            && t.host.store().card(&id).unwrap().snoozed_until.is_some()
    })
    .await;
    let mut second = open_usage_limits(&t, &id)[0].clone();
    second.request_id =
        goat2_contracts::RequestId::new(format!("usage_limit:2:{}", run_starts(&t, &id)[0].run_id));
    t.host
        .store()
        .append(&id, vec![LogEvent::RequestOpened(second)])
        .unwrap();
    let request_id = open_usage_limits(&t, &id)[0].request_id.clone();
    let frame = |outcome, key: &str| ClientFrame::ResolveRequest {
        machine: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        request_id: request_id.clone(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    };
    for (outcome, key) in [
        (RequestOutcome::Accept, "ul-dismiss-accept"),
        (RequestOutcome::Answered, "ul-dismiss-answered"),
        (RequestOutcome::Decided, "ul-dismiss-decided"),
        (RequestOutcome::Withdrawn, "ul-dismiss-withdrawn"),
    ] {
        let refusal = t.host.command(frame(outcome, key)).await.unwrap_err();
        assert_eq!(refusal.reason, "invalid_request");
    }
    t.host
        .command(frame(RequestOutcome::Cancel, "ul-dismiss-cancel"))
        .await
        .unwrap();
    assert!(open_usage_limits(&t, &id).is_empty());
    assert!(t.host.store().card(&id).unwrap().snoozed_until.is_none());
    assert!(events(&t, &id).iter().any(|event| matches!(event,
        LogEvent::RequestResolved(r) if r.request_id == request_id
        && r.outcome == RequestOutcome::Cancel && r.text.as_deref() == Some("dismissed")
    )));
    assert_eq!(
        events(&t, &id)
            .iter()
            .filter(|event| matches!(event,
                LogEvent::RequestResolved(r) if r.request_id.as_str().starts_with("usage_limit:")
                    && r.outcome == RequestOutcome::Cancel && r.text.as_deref() == Some("dismissed")
            ))
            .count(),
        2
    );
    let resolved_seqs: Vec<_> = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::RequestResolved(r)
                if r.request_id.as_str().starts_with("usage_limit:")
                    && r.outcome == RequestOutcome::Cancel =>
            {
                Some(line.seq)
            }
            _ => None,
        })
        .collect();
    assert_eq!(resolved_seqs[1], resolved_seqs[0] + 1);
    assert!(!matches!(
        t.host.store().card(&id).unwrap().needs_you,
        Some(NeedsYou {
            kind: RequestKind::UsageLimit,
            ..
        })
    ));
    set_usage_limit_settings(&t, "ul-dismiss-enable-auto", None, Some(true)).await;
    // discipline-allow: test-fixed-sleep negative assertion window after the dismissed reset
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(
        run_starts(&t, &id).len(),
        1,
        "dismissed limit must not auto-resume"
    );
    send(
        &t,
        &id,
        "ul-dismiss-next",
        "next message",
        InputMode::Followup,
    )
    .await;
    eventually("new message starts", || run_starts(&t, &id).len() == 2).await;
}

#[tokio::test]
async fn usage_limit_retry_after_cancel_uses_expected_run() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "ul-dismiss-retry-start", Some("retry me")).await;
    eventually("run active", || running(&t, &id)).await;
    emit_usage_limited(&t, &id, "limit", Some(future_rfc3339(600_000)));
    fail_active_turn(&t, &id, "limit");
    eventually("failed", || {
        run_finishes(&t, &id).len() == 1 && open_usage_limits(&t, &id).len() == 1
    })
    .await;
    let request_id = open_usage_limits(&t, &id)[0].request_id.clone();
    let run_id = run_starts(&t, &id)[0].run_id.clone();
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r-ul-dismiss-retry".into(),
            client_request_id: "ul-dismiss-retry".into(),
            thread_id: id.clone(),
            request_id,
            outcome: RequestOutcome::Cancel,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-ul-dismiss-retry-run".into(),
            client_request_id: "ul-dismiss-retry-run".into(),
            thread_id: id.clone(),
            skip_setup: None,
            expected_run_id: Some(run_id.clone()),
        })
        .await
        .unwrap();
    eventually("retry starts", || run_starts(&t, &id).len() == 2).await;
    let log = events(&t, &id);
    let cancelled = log.iter().position(|event| matches!(event, LogEvent::RequestResolved(r) if r.outcome == RequestOutcome::Cancel)).unwrap();
    let retry = log.iter().position(|event| matches!(event, LogEvent::InputAccepted(i) if i.input_id.as_str().starts_with(&format!("retry:{run_id}:")))).unwrap();
    assert!(log[cancelled + 1..retry].iter().any(|event| matches!(event, LogEvent::RequestOpened(r) if r.request_id.as_str().ends_with(&format!(":{run_id}")))), "retry after dismissal must reopen a run-scoped guard");
    let _ = t
        .host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-ul-dismiss-retry-repeat".into(),
            client_request_id: "ul-dismiss-retry-repeat".into(),
            thread_id: id.clone(),
            skip_setup: None,
            expected_run_id: Some(run_id.clone()),
        })
        .await;
    let retry_count = events(&t, &id).into_iter().filter(|event| matches!(event,
        LogEvent::InputAccepted(input) if input.input_id.as_str().starts_with(&format!("retry:{run_id}:"))
    )).count();
    assert_eq!(retry_count, 1);
}

#[tokio::test]
async fn usage_limit_session_retry_replays_latest_failed_run() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "ul-session-retry-start", Some("try again")).await;
    eventually("run active", || running(&t, &id)).await;
    fail_active_turn(&t, &id, "session limit");
    eventually("run failed", || run_finishes(&t, &id).len() == 1).await;
    assert!(t.fake.emit(
        &id,
        EngineEvent::UsageLimited {
            turn_id: None,
            message: "session limit".into(),
            reset_at: Some(future_rfc3339(600_000)),
        }
    ));
    eventually("failed with session limit", || {
        run_finishes(&t, &id).len() == 1 && open_usage_limits(&t, &id).len() == 1
    })
    .await;
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-ul-session-retry".into(),
            client_request_id: "ul-session-retry".into(),
            thread_id: id.clone(),
            skip_setup: None,
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("session retry starts", || run_starts(&t, &id).len() == 2).await;
    assert_retry_has_durable_run_guard(&t, &id, &run_starts(&t, &id)[0].run_id);
}

#[tokio::test]
async fn usage_limit_retry_keeps_the_quote_of_the_message() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "ul-quote-start", None).await;
    let quote = serde_json::json!({ "excerpt": "the quoted words", "messageId": "m-1" });
    let send = serde_json::from_value(serde_json::json!({
        "type": "send_input", "reqId": "q", "clientRequestId": "ul-quote", "threadId": id,
        "text": "why?", "mode": "followup", "quotedMessage": quote,
    }))
    .unwrap();
    t.host.command(send).await.unwrap();
    eventually("run active", || running(&t, &id)).await;
    emit_usage_limited(&t, &id, "limit", Some(future_rfc3339(600_000)));
    fail_active_turn(&t, &id, "limit");
    eventually("failed", || {
        run_finishes(&t, &id).len() == 1 && open_usage_limits(&t, &id).len() == 1
    })
    .await;
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-ul-quote-retry".into(),
            client_request_id: "ul-quote-retry".into(),
            thread_id: id.clone(),
            skip_setup: None,
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("retry starts", || run_starts(&t, &id).len() == 2).await;
    let quotes: Vec<_> = events(&t, &id)
        .into_iter()
        .filter_map(|event| match event {
            LogEvent::InputAccepted(input) => {
                Some(serde_json::to_value(input.quoted_message).unwrap())
            }
            _ => None,
        })
        .collect();
    assert_eq!(quotes, [quote.clone(), quote]);
}

#[tokio::test]
async fn usage_limit_session_retry_refuses_without_failed_run() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "ul-session-success-start", Some("finished")).await;
    eventually("run active", || running(&t, &id)).await;
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("run completed", || run_finishes(&t, &id).len() == 1).await;
    assert!(t.fake.emit(
        &id,
        EngineEvent::UsageLimited {
            turn_id: None,
            message: "session limit".into(),
            reset_at: None
        }
    ));
    eventually("session limit open", || {
        open_usage_limits(&t, &id).len() == 1
    })
    .await;
    let err = t
        .host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-ul-session-success".into(),
            client_request_id: "ul-session-success".into(),
            thread_id: id,
            skip_setup: None,
            expected_run_id: None,
        })
        .await
        .unwrap_err();
    assert!(
        err.message.contains("usage limit") && err.message.contains("failed run"),
        "{err:?}"
    );
}

#[tokio::test]
async fn usage_limit_manual_retry_clears_actor_owned_snooze() {
    let t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-owned-snooze", Some(true), Some(false)).await;
    let id = start_user_thread(&t, "ul-owned-start", Some("retry")).await;
    eventually("run active", || running(&t, &id)).await;
    emit_usage_limited(&t, &id, "limit", Some(future_rfc3339(600_000)));
    fail_active_turn(&t, &id, "limit");
    eventually("failed and snoozed", || {
        run_finishes(&t, &id).len() == 1
            && t.host.store().card(&id).unwrap().snoozed_until.is_some()
    })
    .await;
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-ul-owned-retry".into(),
            client_request_id: "ul-owned-retry".into(),
            thread_id: id.clone(),
            skip_setup: None,
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("retry started and unsnoozed", || {
        run_starts(&t, &id).len() == 2 && t.host.store().card(&id).unwrap().snoozed_until.is_none()
    })
    .await;
}

#[tokio::test]
async fn usage_limit_event_opens_card_and_clears_only_on_active_turn_output_or_stop() {
    let t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-card-settings", Some(true), Some(false)).await;
    let id = start_user_thread(&t, "ul-card-start", Some("check status")).await;
    eventually("running", || running(&t, &id)).await;

    let reset_at = future_rfc3339(600_000);
    emit_usage_limited(
        &t,
        &id,
        "5-hour usage limit reached.",
        Some(reset_at.clone()),
    );

    eventually("usage_limit request opened", || {
        !open_usage_limits(&t, &id).is_empty()
    })
    .await;
    let reqs = open_usage_limits(&t, &id);
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].run_id, None, "thread-level request");
    assert_eq!(reqs[0].expires_at.as_deref(), Some(reset_at.as_str()));
    assert_eq!(reqs[0].summary, "5-hour usage limit reached.");

    let card = t.host.store().card(&id).unwrap();
    assert_eq!(card.status, ThreadStatus::NeedsYou);
    assert_eq!(
        card.needs_you,
        Some(NeedsYou {
            kind: RequestKind::UsageLimit,
            summary: "5-hour usage limit reached.".into(),
            request_id: Some(reqs[0].request_id.clone()),
        })
    );
    assert_eq!(card.open_asks, 0);
    assert_eq!(card.snoozed_until.as_deref(), Some(reset_at.as_str()));

    // Another turn's late item must NOT clear the active turn's usage limit.
    let mut other = late_text(&id, "other-turn-item", "noise");
    other.status = goat2_contracts::TurnItemStatus::Completed;
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: "unrelated-turn".into(),
            item: Box::new(other),
            locator: None,
        },
    ));
    // discipline-allow: test-fixed-sleep negative assertion window confirming other-turn events do not clear usage_limit
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        open_usage_limits(&t, &id).len(),
        1,
        "other-turn events must not withdraw usage_limit"
    );

    // Active-turn model output withdraws the usage limit AND clears the actor-owned snooze.
    let active_turn = t.fake.active_turn(&id).unwrap();
    assert!(t.fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: active_turn,
            item_id: "answer-1".into(),
            text: "recovered".into(),
        },
    ));
    eventually("usage_limit withdrawn on active-turn output", || {
        open_usage_limits(&t, &id).is_empty()
            && t.host.store().card(&id).unwrap().snoozed_until.is_none()
    })
    .await;
    assert_eq!(withdrawn_usage_limits(&t, &id).len(), 1);

    // Emitting UsageLimited again and then StopThread also withdraws cleanly.
    emit_usage_limited(&t, &id, "Hit again", Some(future_rfc3339(600_000)));
    eventually("second usage_limit opened", || {
        open_usage_limits(&t, &id).len() == 1
    })
    .await;
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r-ul-stop".into(),
            client_request_id: "ul-stop".into(),
            thread_id: id.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("stopped withdraws usage_limit", || {
        run_finishes(&t, &id).len() == 1 && open_usage_limits(&t, &id).is_empty()
    })
    .await;
    assert_eq!(run_finishes(&t, &id)[0].outcome, RunOutcome::Interrupted);
    assert_eq!(withdrawn_usage_limits(&t, &id).len(), 2);
}

#[tokio::test]
async fn snooze_limited_threads_flag_controls_auto_snooze_and_preserves_manual_snooze() {
    let t = setup(manual()).await;
    // Default: snooze_limited_threads is false.
    let id_off = start_user_thread(&t, "ul-snooze-off", Some("go off")).await;
    eventually("off running", || running(&t, &id_off)).await;
    let reset_off = future_rfc3339(600_000);
    emit_usage_limited(&t, &id_off, "Limited while off", Some(reset_off));
    fail_active_turn(&t, &id_off, "Limited while off");
    eventually("off failed with open usage_limit", || {
        run_finishes(&t, &id_off).len() == 1 && open_usage_limits(&t, &id_off).len() == 1
    })
    .await;
    let card_off = t.host.store().card(&id_off).unwrap();
    assert_eq!(
        card_off.snoozed_until, None,
        "snooze_limited_threads=false must not snooze"
    );

    // Enable snooze_limited_threads: a usage-limited thread is snoozed until reset_at.
    set_usage_limit_settings(&t, "ul-snooze-enable", Some(true), Some(false)).await;
    let id_on = start_user_thread(&t, "ul-snooze-on", Some("go on")).await;
    eventually("on running", || running(&t, &id_on)).await;
    let reset_on = future_rfc3339(600_000);
    emit_usage_limited(&t, &id_on, "Limited while on", Some(reset_on.clone()));
    eventually("on snoozed", || {
        t.host
            .store()
            .card(&id_on)
            .unwrap()
            .snoozed_until
            .as_deref()
            == Some(reset_on.as_str())
    })
    .await;

    // If the user manually unsnoozes, a duplicate UsageLimited for the same reset_at does NOT
    // re-snooze it.
    let unsnooze: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "unsnooze_thread",
        "reqId": "r-unsnooze",
        "clientRequestId": "ul-manual-unsnooze",
        "threadId": id_on,
    }))
    .unwrap();
    t.host.command(unsnooze).await.unwrap();
    assert_eq!(t.host.store().card(&id_on).unwrap().snoozed_until, None);
    emit_usage_limited(&t, &id_on, "Duplicate limit", Some(reset_on.clone()));
    // discipline-allow: test-fixed-sleep negative assertion window confirming manual unsnooze is not overwritten
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        t.host.store().card(&id_on).unwrap().snoozed_until,
        None,
        "manual unsnooze must not be clobbered for the same reset_at"
    );

    // If the user sets a manual snooze, clearing the limit must NOT clear the user's snooze.
    let manual_until = future_rfc3339(1_200_000);
    let snooze: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "snooze_thread",
        "reqId": "r-manual-snooze",
        "clientRequestId": "ul-manual-snooze",
        "threadId": id_on,
        "snoozedUntil": manual_until,
    }))
    .unwrap();
    t.host.command(snooze).await.unwrap();
    assert!(t.fake.finish_turn(&id_on, "done"));
    eventually("finished and cleared limit", || {
        run_finishes(&t, &id_on).len() == 1 && open_usage_limits(&t, &id_on).is_empty()
    })
    .await;
    assert_eq!(
        t.host
            .store()
            .card(&id_on)
            .unwrap()
            .snoozed_until
            .as_deref(),
        Some(manual_until.as_str()),
        "manual snooze must survive usage_limit clearance"
    );
}

#[tokio::test]
async fn auto_resume_stays_manual_when_off_and_resumes_immediately_when_enabled() {
    let t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-auto-off", Some(false), Some(false)).await;
    let id = start_user_thread(&t, "ul-auto-off-thread", Some("ship patch")).await;
    eventually("run 1 active", || running(&t, &id)).await;

    let reset_at = future_rfc3339(180);
    emit_usage_limited(&t, &id, "Usage limit hit", Some(reset_at));
    fail_active_turn(&t, &id, "Usage limit hit");
    eventually("run 1 failed with usage_limit open", || {
        run_finishes(&t, &id).len() == 1 && open_usage_limits(&t, &id).len() == 1
    })
    .await;

    // Wait well past reset_at with auto_resume_limited_threads=false: no 2nd run may start.
    // discipline-allow: test-fixed-sleep negative assertion window past reset_at confirming auto_resume=false stays manual
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(
        run_starts(&t, &id).len(),
        1,
        "auto_resume_limited_threads=false must stay manual past reset_at"
    );
    assert_eq!(open_usage_limits(&t, &id).len(), 1);

    // Enabling auto_resume_limited_threads AFTER reset_at passed must immediately resume the due
    // thread without waiting for another card change.
    set_usage_limit_settings(&t, "ul-auto-enable", None, Some(true)).await;
    eventually("auto-resumed into run 2", || {
        run_starts(&t, &id).len() == 2 && running(&t, &id) && open_usage_limits(&t, &id).is_empty()
    })
    .await;
    assert_eq!(withdrawn_usage_limits(&t, &id).len(), 1);
    assert!(t.fake.finish_turn(&id, "shipped"));
    eventually("run 2 completed", || run_finishes(&t, &id).len() == 2).await;
    assert_eq!(run_finishes(&t, &id)[1].outcome, RunOutcome::Completed);

    // Also prove manual RetryThread works while auto_resume_limited_threads=false.
    set_usage_limit_settings(&t, "ul-auto-off-2", Some(false), Some(false)).await;
    let id_manual = start_user_thread(&t, "ul-manual-retry", Some("manual retry me")).await;
    eventually("manual run 1 active", || running(&t, &id_manual)).await;
    emit_usage_limited(
        &t,
        &id_manual,
        "Manual limit",
        Some(future_rfc3339(600_000)),
    );
    fail_active_turn(&t, &id_manual, "Manual limit");
    eventually("manual run 1 failed", || {
        run_finishes(&t, &id_manual).len() == 1 && open_usage_limits(&t, &id_manual).len() == 1
    })
    .await;
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-ul-manual-retry".into(),
            client_request_id: "ul-manual-retry-cmd".into(),
            thread_id: id_manual.clone(),
            skip_setup: None,
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("manual retry started run 2", || {
        run_starts(&t, &id_manual).len() == 2
            && running(&t, &id_manual)
            && open_usage_limits(&t, &id_manual).is_empty()
    })
    .await;
    assert!(t.fake.finish_turn(&id_manual, "manual done"));
    eventually("manual run 2 completed", || {
        run_finishes(&t, &id_manual).len() == 2
    })
    .await;
}

#[tokio::test]
async fn snooze_and_auto_resume_together_snooze_until_reset_then_wake_and_resume() {
    let t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-both-on", Some(true), Some(true)).await;
    let id = start_user_thread(&t, "ul-both-thread", Some("finish after reset")).await;
    eventually("run 1 active", || running(&t, &id)).await;

    let reset_at = future_rfc3339(350);
    emit_usage_limited(&t, &id, "Usage limit", Some(reset_at.clone()));
    fail_active_turn(&t, &id, "Usage limit");
    eventually("failed and snoozed", || {
        run_finishes(&t, &id).len() == 1
            && open_usage_limits(&t, &id).len() == 1
            && t.host.store().card(&id).unwrap().snoozed_until.as_deref() == Some(reset_at.as_str())
    })
    .await;

    // At reset_at, the wake timer retires the snooze and auto-resumes the thread.
    eventually("woken and auto-resumed", || {
        run_starts(&t, &id).len() == 2
            && running(&t, &id)
            && open_usage_limits(&t, &id).is_empty()
            && t.host.store().card(&id).unwrap().snoozed_until.is_none()
    })
    .await;
    assert!(t.fake.finish_turn(&id, "done after reset"));
    eventually("run 2 completed", || run_finishes(&t, &id).len() == 2).await;
    assert_eq!(run_finishes(&t, &id)[1].outcome, RunOutcome::Completed);
}

#[tokio::test]
async fn auto_resume_does_not_fire_when_another_request_is_open() {
    let t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-other-req", Some(false), Some(true)).await;
    let id = start_user_thread(&t, "ul-other-req-thread", Some("need approval")).await;
    eventually("run 1 active", || running(&t, &id)).await;

    let reset_at = future_rfc3339(150);
    emit_usage_limited(&t, &id, "Usage limit", Some(reset_at));
    fail_active_turn(&t, &id, "Usage limit");
    eventually("run 1 failed with usage_limit open", || {
        run_finishes(&t, &id).len() == 1 && open_usage_limits(&t, &id).len() == 1
    })
    .await;

    // Open a non-usage-limit thread-level Question request before/around reset: auto-resume must
    // skip while another request is open.
    t.host
        .store()
        .append(
            &id,
            vec![LogEvent::RequestOpened(goat2_contracts::RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                computer_use_app: None,
                opened_at: None,
                request_id: "ask-block-1".into(),
                run_id: None,
                item_id: None,
                kind: RequestKind::Question,
                summary: "Confirm action?".into(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: None,
                expires_at: None,
                secret: None,
                handoff: None,
                code_cell_approval: None,
            })],
        )
        .unwrap();

    // discipline-allow: test-fixed-sleep negative assertion window past reset_at confirming open non-usage-limit ask blocks auto-resume
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(
        run_starts(&t, &id).len(),
        1,
        "auto-resume must not fire while a non-usage-limit request is open"
    );
    assert_eq!(open_usage_limits(&t, &id).len(), 1);
}

#[tokio::test]
async fn multi_input_usage_limit_replays_in_one_run_and_recovers_from_partial_crash_across_restart()
{
    let mut t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-crash-off", Some(false), Some(false)).await;
    let id = start_user_thread(&t, "ul-crash-thread", None).await;
    // Queue two Collect inputs so run 1 carries BOTH inputs together.
    send(&t, &id, "ul-collect-1", "part one", InputMode::Collect).await;
    send(&t, &id, "ul-collect-2", "part two", InputMode::Collect).await;
    eventually("run 1 active with two inputs", || {
        running(&t, &id) && run_starts(&t, &id).len() == 1
    })
    .await;
    let run1 = run_starts(&t, &id)[0].clone();
    assert_eq!(
        run1.input_ids.len(),
        2,
        "expected both Collect inputs in run 1: {run1:?}"
    );

    let reset_at = future_rfc3339(150);
    emit_usage_limited(&t, &id, "Multi-input limit", Some(reset_at));
    fail_active_turn(&t, &id, "Multi-input limit");
    eventually("run 1 failed with usage_limit open", || {
        run_finishes(&t, &id).len() == 1 && open_usage_limits(&t, &id).len() == 1
    })
    .await;

    // Simulate a mid-retry crash: retry input 1 of 2 AND an unrelated interleaved human input
    // were persisted while RequestKind::UsageLimit is still open (before input 2 and withdrawal).
    let partial_retry_id = InputId::new(format!("retry:{}:{}", run1.run_id, run1.input_ids[0]));
    t.host
        .store()
        .append(
            &id,
            vec![
                LogEvent::InputAccepted(InputAccepted {
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    input_id: partial_retry_id.clone(),
                    from: InputSource::User,
                    mode: InputMode::Followup,
                    text: "part one".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: partial_retry_id.as_str().to_owned(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: false,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                }),
                LogEvent::InputAccepted(InputAccepted {
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    input_id: InputId::new("in-interleaved"),
                    from: InputSource::User,
                    mode: InputMode::Followup,
                    text: "interleaved later".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: "ul-interleaved".into(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: false,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                }),
            ],
        )
        .unwrap();

    // Restart the host while auto_resume_limited_threads is still FALSE:
    // usage_limit_retry_pending() MUST hold the partially admitted retry from starting prematurely!
    let dir = t._dir.take().unwrap();
    let path = dir.path().to_path_buf();
    t.host.shutdown().await;
    drop(t);

    let reopened = open_at(&path, Some(dir), FakeEngine::new(manual()), 2).await;
    // discipline-allow: test-fixed-sleep negative assertion window confirming partial retry stays held across restart
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(
        run_starts(&reopened, &id).len(),
        1,
        "partial retry admission must NOT start prematurely while UsageLimit is open and auto_resume is off"
    );
    assert_eq!(open_usage_limits(&reopened, &id).len(), 1);

    // Now enable auto_resume_limited_threads: recovery admits the missing 2nd retry input,
    // withdraws UsageLimit, and starts ONE run carrying BOTH original inputs together!
    set_usage_limit_settings(&reopened, "ul-crash-auto-on", None, Some(true)).await;
    eventually("recovered run 2 active", || {
        run_starts(&reopened, &id).len() == 2
            && running(&reopened, &id)
            && open_usage_limits(&reopened, &id).is_empty()
    })
    .await;
    let run2 = run_starts(&reopened, &id)[1].clone();
    let expected_retry_1 = InputId::new(format!("retry:{}:{}", run1.run_id, run1.input_ids[0]));
    let expected_retry_2 = InputId::new(format!("retry:{}:{}", run1.run_id, run1.input_ids[1]));
    assert_eq!(
        run2.input_ids,
        vec![expected_retry_1, expected_retry_2],
        "both retried inputs must replay together in ONE run, separate from the interleaved input"
    );

    // Finish run 2 -> interleaved message runs cleanly in run 3.
    assert!(reopened.fake.finish_turn(&id, "retried both"));
    eventually("interleaved runs in run 3", || {
        run_starts(&reopened, &id).len() == 3 && running(&reopened, &id)
    })
    .await;
    assert_eq!(
        run_starts(&reopened, &id)[2].input_ids,
        vec![InputId::new("in-interleaved")]
    );
    assert!(reopened.fake.finish_turn(&id, "interleaved done"));
    eventually("all 3 runs completed", || {
        run_finishes(&reopened, &id).len() == 3
    })
    .await;
}

async fn retry_partial_recovery_from_session_or_dismissed(session: bool) {
    let mut t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-partial-settings", Some(false), Some(false)).await;
    let id = start_user_thread(&t, "ul-partial-start", None).await;
    send(&t, &id, "ul-partial-one", "one", InputMode::Collect).await;
    send(&t, &id, "ul-partial-two", "two", InputMode::Collect).await;
    eventually("two inputs running", || {
        running(&t, &id) && run_starts(&t, &id).len() == 1
    })
    .await;
    let run = run_starts(&t, &id)[0].clone();
    assert_eq!(run.input_ids.len(), 2);
    if !session {
        emit_usage_limited(&t, &id, "limit", Some(future_rfc3339(600_000)));
    }
    fail_active_turn(&t, &id, "limit");
    eventually("run failed", || run_finishes(&t, &id).len() == 1).await;
    if session {
        assert!(t.fake.emit(
            &id,
            EngineEvent::UsageLimited {
                turn_id: None,
                message: "limit".into(),
                reset_at: Some(future_rfc3339(600_000))
            }
        ));
    }
    eventually("limit open", || open_usage_limits(&t, &id).len() == 1).await;
    let old = open_usage_limits(&t, &id).remove(0);
    if !session {
        t.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: "r-ul-partial-dismiss".into(),
                client_request_id: "ul-partial-dismiss".into(),
                thread_id: id.clone(),
                request_id: old.request_id.clone(),
                outcome: RequestOutcome::Cancel,
                text: None,
                answers: None,
                option_id: None,
            })
            .await
            .unwrap();
    }
    // Model the durable prefix of a retry interrupted after its first input.
    let mut guard = old.clone();
    guard.request_id = goat2_contracts::RequestId::new(format!("usage_limit:2:{}", run.run_id));
    let mut batch = vec![LogEvent::RequestOpened(guard)];
    if session {
        batch.push(LogEvent::RequestResolved(
            goat2_contracts::RequestResolved {
                request_id: old.request_id,
                outcome: RequestOutcome::Withdrawn,
                option_id: None,
                text: Some("retry admission moved to originating run".into()),
                answers: None,
            },
        ));
    }
    let mut first = events(&t, &id)
        .into_iter()
        .find_map(|event| match event {
            LogEvent::InputAccepted(input) if input.input_id == run.input_ids[0] => Some(input),
            _ => None,
        })
        .unwrap();
    first.input_id = InputId::new(format!("retry:{}:{}", run.run_id, run.input_ids[0]));
    first.client_request_id = first.input_id.as_str().to_owned();
    first.mode = InputMode::Followup;
    first.starts_run = false;
    batch.push(LogEvent::InputAccepted(first));
    t.host.store().append(&id, batch).unwrap();
    let dir = t._dir.take().unwrap();
    let path = dir.path().to_path_buf();
    t.host.shutdown().await;
    drop(t);
    let reopened = open_at(&path, Some(dir), FakeEngine::new(manual()), 2).await;
    // discipline-allow: test-fixed-sleep negative assertion window for restart recovery
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(
        run_starts(&reopened, &id).len(),
        1,
        "partial retry must remain held"
    );
    reopened
        .host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-ul-partial-retry".into(),
            client_request_id: "ul-partial-retry".into(),
            thread_id: id.clone(),
            skip_setup: None,
            expected_run_id: Some(run.run_id.clone()),
        })
        .await
        .unwrap();
    eventually("whole retry starts", || {
        run_starts(&reopened, &id).len() == 2
    })
    .await;
    assert_eq!(
        run_starts(&reopened, &id)[1].input_ids,
        run.input_ids
            .iter()
            .map(|input| InputId::new(format!("retry:{}:{input}", run.run_id)))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn usage_limit_session_partial_retry_recovers_after_restart() {
    retry_partial_recovery_from_session_or_dismissed(true).await;
}

#[tokio::test]
async fn usage_limit_dismissed_partial_retry_recovers_after_restart() {
    retry_partial_recovery_from_session_or_dismissed(false).await;
}

#[tokio::test]
async fn auto_resume_preserves_manual_snooze_while_manual_retry_unsnoozes() {
    let t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-manual-snz-settings", Some(true), Some(false)).await;
    let id = start_user_thread(&t, "ul-manual-snz-auto", Some("auto keep snooze")).await;
    eventually("run 1 active", || running(&t, &id)).await;

    // Emit usage limit with auto_resume off so the manual snooze is guaranteed to be applied
    // before auto-resume fires (deterministic even under heavy CPU load).
    let reset_at = future_rfc3339(150);
    emit_usage_limited(&t, &id, "Usage limit", Some(reset_at));
    fail_active_turn(&t, &id, "Usage limit");
    eventually("run 1 failed with usage_limit", || {
        run_finishes(&t, &id).len() == 1 && open_usage_limits(&t, &id).len() == 1
    })
    .await;

    let longer_manual = future_rfc3339(1_200_000);
    let snooze: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "snooze_thread",
        "reqId": "r-longer-manual",
        "clientRequestId": "ul-longer-manual",
        "threadId": id,
        "snoozedUntil": longer_manual,
    }))
    .unwrap();
    t.host.command(snooze).await.unwrap();
    assert_eq!(
        t.host.store().card(&id).unwrap().snoozed_until.as_deref(),
        Some(longer_manual.as_str())
    );
    assert_eq!(run_starts(&t, &id).len(), 1);

    // Enable auto-resume: it triggers once reset_at passes, starts run 2, withdraws UsageLimit,
    // AND preserves the longer manual snooze.
    set_usage_limit_settings(&t, "ul-manual-snz-auto-on", None, Some(true)).await;
    eventually("auto-resumed into run 2", || {
        run_starts(&t, &id).len() == 2 && running(&t, &id) && open_usage_limits(&t, &id).is_empty()
    })
    .await;
    assert_eq!(
        t.host.store().card(&id).unwrap().snoozed_until.as_deref(),
        Some(longer_manual.as_str()),
        "auto-resume must not clear a user's manual snooze"
    );
    assert!(t.fake.finish_turn(&id, "done quietly"));
    eventually("run 2 completed", || run_finishes(&t, &id).len() == 2).await;

    // By contrast, an explicit manual RetryThread DOES unsnooze the thread.
    set_usage_limit_settings(&t, "ul-manual-snz-off", Some(false), Some(false)).await;
    let id_manual = start_user_thread(&t, "ul-manual-snz-retry", Some("manual unsnooze")).await;
    eventually("manual run 1 active", || running(&t, &id_manual)).await;
    emit_usage_limited(&t, &id_manual, "Usage limit", Some(future_rfc3339(600_000)));
    fail_active_turn(&t, &id_manual, "Usage limit");
    eventually("manual run 1 failed", || {
        run_finishes(&t, &id_manual).len() == 1 && open_usage_limits(&t, &id_manual).len() == 1
    })
    .await;
    let manual_snooze_2 = future_rfc3339(1_200_000);
    let snooze2: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "snooze_thread",
        "reqId": "r-manual-snooze-2",
        "clientRequestId": "ul-manual-snooze-2",
        "threadId": id_manual,
        "snoozedUntil": manual_snooze_2,
    }))
    .unwrap();
    t.host.command(snooze2).await.unwrap();
    t.host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-manual-retry-unsnooze".into(),
            client_request_id: "ul-manual-retry-unsnooze".into(),
            thread_id: id_manual.clone(),
            skip_setup: None,
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("manual retry unsnoozed and started run 2", || {
        run_starts(&t, &id_manual).len() == 2
            && running(&t, &id_manual)
            && t.host
                .store()
                .card(&id_manual)
                .unwrap()
                .snoozed_until
                .is_none()
    })
    .await;
}

/// goat-si/goat#5084: a usage limit whose reset the provider did not name still expires, at
/// GOAT's next look (marked as such, never snoozed to). Later notices of the same run keep that
/// request; auto-resume fires at it; the next limited run looks again twice as late; a reset that
/// arrives later replaces the guess once.
#[tokio::test]
async fn an_unknown_reset_expires_on_a_backoff_auto_resumes_and_yields_to_a_known_reset() {
    let t = setup_with(manual(), |o| {
        o.usage_limit_recheck = Duration::from_millis(400);
    })
    .await;
    set_usage_limit_settings(&t, "ul-unknown-settings", Some(true), Some(true)).await;
    let id = start_user_thread(&t, "ul-unknown-thread", Some("keep going")).await;
    eventually("run 1 active", || running(&t, &id)).await;

    let before = goat2_host::thread_actions::now_ms();
    emit_usage_limited(&t, &id, "Usage limit reached", None);
    emit_usage_limited(&t, &id, "Usage limit reached", None);
    eventually("one usage limit open", || {
        open_usage_limits(&t, &id).len() == 1
    })
    .await;
    let after = goat2_host::thread_actions::now_ms();
    let first = open_usage_limits(&t, &id).remove(0);
    assert!(
        first
            .context
            .as_deref()
            .is_some_and(|c| c.contains("did not say when this limit resets")),
        "{first:?}"
    );
    let expires_ms =
        goat2_host::thread_actions::parse_ms(first.expires_at.as_deref().unwrap()).unwrap();
    assert!(
        (before + 400..=after + 400).contains(&expires_ms),
        "first look 400 ms after the notice: {before}..{after} -> {expires_ms}"
    );
    assert_eq!(
        t.host.store().card(&id).unwrap().snoozed_until,
        None,
        "a guessed reset never snoozes the thread"
    );
    assert!(
        withdrawn_usage_limits(&t, &id).is_empty(),
        "duplicate notices do not churn"
    );

    fail_active_turn(&t, &id, "Usage limit reached");
    eventually("auto-resumed into run 2 at the first look", || {
        run_starts(&t, &id).len() == 2 && running(&t, &id) && open_usage_limits(&t, &id).is_empty()
    })
    .await;

    // Run 2 hits the limit again: the next look is twice as late.
    let before = goat2_host::thread_actions::now_ms();
    emit_usage_limited(&t, &id, "Usage limit reached", None);
    eventually("second guess open", || {
        open_usage_limits(&t, &id).len() == 1
    })
    .await;
    let after = goat2_host::thread_actions::now_ms();
    let second = open_usage_limits(&t, &id).remove(0);
    let expires_ms =
        goat2_host::thread_actions::parse_ms(second.expires_at.as_deref().unwrap()).unwrap();
    assert!(
        (before + 800..=after + 800).contains(&expires_ms),
        "second look twice as late: {before}..{after} -> {expires_ms}"
    );

    // The provider names the reset: the guess is replaced once, by a request without the mark.
    let withdrawn_before = withdrawn_usage_limits(&t, &id).len();
    let reset_at = future_rfc3339(600_000);
    emit_usage_limited(&t, &id, "Usage limit reached", Some(reset_at.clone()));
    emit_usage_limited(&t, &id, "Usage limit reached", Some(reset_at.clone()));
    eventually("guess replaced by the reset", || {
        let open = open_usage_limits(&t, &id);
        open.len() == 1
            && open[0].expires_at.as_deref() == Some(reset_at.as_str())
            && open[0].context.is_none()
    })
    .await;
    assert_eq!(withdrawn_usage_limits(&t, &id).len(), withdrawn_before + 1);
}

/// goat-si/goat#5084: a usage-limit request an older build wrote without an expiry is no longer
/// tracked forever: auto-resume looks at it a first recheck after it opened.
#[tokio::test]
async fn a_usage_limit_written_without_an_expiry_is_auto_resumed() {
    let t = setup_with(manual(), |o| {
        o.usage_limit_recheck = Duration::from_millis(300);
    })
    .await;
    set_usage_limit_settings(&t, "ul-legacy-settings", Some(false), Some(true)).await;
    let id = start_user_thread(&t, "ul-legacy-thread", Some("resume me")).await;
    eventually("run 1 active", || running(&t, &id)).await;
    let run_id = t.host.store().card(&id).unwrap().active_run_id.unwrap();
    fail_active_turn(&t, &id, "Usage limit reached");
    eventually("run 1 failed", || run_finishes(&t, &id).len() == 1).await;

    t.host
        .store()
        .append(
            &id,
            vec![LogEvent::RequestOpened(goat2_contracts::RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                computer_use_app: None,
                opened_at: None,
                request_id: goat2_contracts::RequestId::new(format!("usage_limit:1:{run_id}")),
                run_id: None,
                item_id: None,
                kind: RequestKind::UsageLimit,
                summary: "Usage limit reached.".into(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: None,
                expires_at: None,
                secret: None,
                handoff: None,
                code_cell_approval: None,
            })],
        )
        .unwrap();
    eventually("legacy limit auto-resumed into run 2", || {
        run_starts(&t, &id).len() == 2 && running(&t, &id) && open_usage_limits(&t, &id).is_empty()
    })
    .await;
    assert_eq!(withdrawn_usage_limits(&t, &id).len(), 1);
}

/// goat-si/goat#5084: the host's own usage snapshot names a reset only when every exhausted window
/// has one (GOAT 1 codexUsageLimitResetAt). One spent window without a reset leaves the reset
/// unknown: GOAT's next look, not the other window's earlier reset.
#[tokio::test]
async fn the_host_snapshot_reset_waits_for_every_exhausted_window() {
    let t = setup(manual()).await;
    set_usage_limit_settings(&t, "ul-host-snap", Some(false), Some(false)).await;
    let id = start_user_thread(&t, "ul-host-snap-thread", Some("go")).await;
    eventually("run 1 active", || running(&t, &id)).await;
    let instance = t
        .host
        .store()
        .card(&id)
        .unwrap()
        .engine
        .provider_instance_id;
    let soon = future_rfc3339(3_600_000);
    let later = future_rfc3339(7_200_000);
    let snapshot = |checked_at: &str, second_reset: Option<&str>| {
        serde_json::from_value::<goat2_contracts::ProviderUsageSnapshot>(serde_json::json!({
            "providerInstanceId": instance.as_str(),
            "checkedAt": checked_at,
            "windows": [
                {"id": "primary", "label": "5h", "kind": "session", "usedPercent": 100.0, "resetsAt": soon},
                {"id": "secondary", "label": "Weekly", "kind": "weekly", "usedPercent": 100.0, "resetsAt": second_reset},
            ],
        }))
        .unwrap()
    };
    let emit_usage = |checked_at: &str, second_reset: Option<&str>| {
        assert!(t.fake.emit(
            &id,
            EngineEvent::ProviderUsage {
                usage: snapshot(checked_at, second_reset),
            },
        ));
    };
    emit_usage("2026-11-30T00:00:01Z", None);
    eventually("snapshot recorded", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.checked_at == "2026-11-30T00:00:01Z")
    })
    .await;
    emit_usage_limited(&t, &id, "Usage limit reached", None);
    eventually("usage limit open", || open_usage_limits(&t, &id).len() == 1).await;
    let open = open_usage_limits(&t, &id).remove(0);
    assert!(open.context.is_some(), "reset unknown: {open:?}");
    assert_ne!(open.expires_at.as_deref(), Some(soon.as_str()));

    // Both spent windows name their reset: the later one is the reset, replacing the guess.
    emit_usage("2026-11-30T00:00:02Z", Some(later.as_str()));
    eventually("snapshot updated", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.checked_at == "2026-11-30T00:00:02Z")
    })
    .await;
    emit_usage_limited(&t, &id, "Usage limit reached", None);
    eventually("known reset replaces the guess", || {
        let open = open_usage_limits(&t, &id);
        open.len() == 1
            && open[0].context.is_none()
            && open[0]
                .expires_at
                .as_deref()
                .and_then(goat2_host::thread_actions::parse_ms)
                == goat2_host::thread_actions::parse_ms(&later)
    })
    .await;
}
