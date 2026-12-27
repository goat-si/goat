//! Queue boundaries and holds: a person's queued follow-ups share one run, a `/goal` command takes
//! a turn of its own, an agent's explicit follow-up send queues, and host wakes never release a
//! person's Stop or an open usage limit. An unsure steer waits for a person across a restart.

use super::*;
use goat2_contracts::InputAccepted;
use goat2_host::engine::{EngineEvent, TurnOutcome};

fn accepted(t: &T, id: &ThreadId, key_prefix: &str) -> Vec<InputAccepted> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::InputAccepted(a) if a.client_request_id.starts_with(key_prefix) => Some(a),
            _ => None,
        })
        .collect()
}

async fn stop(t: &T, id: &ThreadId, key: &str) {
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
}

async fn resolve(
    t: &T,
    id: &ThreadId,
    request_id: goat2_contracts::RequestId,
    outcome: RequestOutcome,
    key: &str,
) {
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            request_id,
            outcome,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
}

fn open_request(t: &T, id: &ThreadId, kind: RequestKind) -> Option<goat2_contracts::RequestId> {
    t.host
        .store()
        .fold(id)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.kind == kind)
        .map(|r| r.request_id)
}

fn input_id(value: goat2_contracts::CommandValue) -> String {
    value.input_id.unwrap().to_string()
}

fn in_ms(offset_ms: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    goat2_host::thread_actions::format_ms(now + offset_ms)
}

/// The active turn reports a usage limit resetting at `reset_at` and fails.
fn hit_usage_limit(t: &T, id: &ThreadId, reset_at: String) {
    let turn_id = t.fake.active_turn(id).expect("active turn");
    assert!(t.fake.emit(
        id,
        EngineEvent::UsageLimited {
            turn_id: Some(turn_id.clone()),
            message: "limit".into(),
            reset_at: Some(reset_at),
        },
    ));
    assert!(t.fake.emit(
        id,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: TurnOutcome::Failed {
                reason: "limit".into(),
            },
        },
    ));
}

async fn set_auto_resume(t: &T, key: &str, on: bool) {
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": format!("r-{key}"),
        "clientRequestId": key,
        "autoResumeLimitedThreads": on,
        "snoozeLimitedThreads": false,
    }))
    .unwrap();
    t.host.command(frame).await.unwrap();
}

#[tokio::test]
async fn a_persons_queued_followups_run_together_as_separate_inputs() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "qh-co", Some("first")).await;
    eventually("running", || running(&t, &id)).await;
    let mut queued = Vec::new();
    for key in ["qh-co-1", "qh-co-2", "qh-co-3"] {
        queued.push(input_id(send(&t, &id, key, key, InputMode::Followup).await));
    }
    assert!(t.fake.finish_turn(&id, "ok"));
    eventually("second turn", || turns(&t, &id).len() == 2).await;
    assert_eq!(
        turns(&t, &id)[1],
        queued,
        "one run, each message its own input"
    );
    assert!(t.fake.finish_turn(&id, "ok"));
    eventually("idle", || {
        !running(&t, &id) && t.host.store().fold(&id).unwrap().queued_inputs.is_empty()
    })
    .await;
    assert_eq!(turns(&t, &id).len(), 2);
}

#[tokio::test]
async fn a_goal_command_queued_in_a_collect_run_takes_its_own_turn() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "qh-goal", Some("first")).await;
    eventually("running", || running(&t, &id)).await;
    let a = input_id(send(&t, &id, "qh-goal-a", "a", InputMode::Collect).await);
    let goal = input_id(send(&t, &id, "qh-goal-g", "/goal ship it", InputMode::Collect).await);
    let b = input_id(send(&t, &id, "qh-goal-b", "b", InputMode::Collect).await);
    for (n, expected) in [(2, &a), (3, &goal), (4, &b)] {
        assert!(t.fake.finish_turn(&id, "ok"));
        eventually("next turn", || turns(&t, &id).len() == n).await;
        assert_eq!(&turns(&t, &id)[n - 1], &vec![expected.clone()]);
    }
}

#[tokio::test]
async fn an_agents_explicit_followup_send_queues_and_an_omitted_mode_still_steers() {
    let t = setup(manual()).await;
    let target = start_user_thread(&t, "qh-send", Some("first")).await;
    eventually("target running", || running(&t, &target)).await;
    let bot = main_bot(&t);
    send(&t, &bot, "qh-send-bot", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let thread_send = |mode: Option<InputMode>, key: &str| {
        let host = t.host.clone();
        let me = me.clone();
        let target = target.clone();
        let key = key.to_owned();
        async move {
            let sent = host
                .mcp()
                .thread_send(
                    &me,
                    goat2_host::api::ThreadSendArgs {
                        thread_id: target,
                        host: None,
                        text: key.clone(),
                        mode,
                        client_request_id: Some(key),
                        wait_for_reply: None,
                        wait_timeout_ms: None,
                        reply_to: None,
                        attachments: None,
                        purpose: None,
                        subject: None,
                    },
                )
                .await;
            let SurfaceResult::Ok { value, .. } = sent else {
                panic!("{sent:?}")
            };
            value["inputId"].as_str().unwrap().to_owned()
        }
    };
    let queued = thread_send(Some(InputMode::Followup), "qh-send-followup").await;
    let fold = t.host.store().fold(&target).unwrap();
    assert!(
        fold.queued_inputs
            .iter()
            .any(|q| q.input_id.as_str() == queued && q.mode == InputMode::Followup),
        "an explicit follow-up waits for the turn to end: {:?}",
        fold.queued_inputs
    );
    assert!(t.fake.finish_turn(&target, "ok"));
    eventually("follow-up turn", || turns(&t, &target).len() == 2).await;
    assert_eq!(turns(&t, &target)[1], vec![queued]);
    eventually("follow-up turn running", || running(&t, &target)).await;
    // Without a mode the send still steers into the running turn.
    let steered = thread_send(None, "qh-send-default").await;
    assert!(events(&t, &target).iter().any(|e| matches!(e,
        LogEvent::InputDelivered(d) if d.input_id.as_str() == steered && d.delivered_as == DeliveredAs::Steer
    )));
}

/// F20: a host wake (here a background wait's completion) queues behind a person's Stop and never
/// releases it; the person's own message does.
#[tokio::test]
async fn a_host_wake_keeps_a_persons_stop_hold() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "qh-stop", Some("first")).await;
    eventually("running", || running(&t, &id)).await;
    let later = input_id(send(&t, &id, "qh-stop-later", "later", InputMode::Followup).await);
    stop(&t, &id, "qh-stop-stop").await;
    eventually("stopped and held", || {
        count(&t, &id, "run.finished") == 1 && !running(&t, &id) && t.host.is_queue_held(&id)
    })
    .await;
    t.host
        .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
        .await;
    let wake = accepted(&t, &id, "background-wait:");
    assert_eq!(wake.len(), 1, "the wake was queued");
    assert!(
        !wake[0].starts_run,
        "a host wake starts nothing under a Stop"
    );
    assert!(
        t.host.is_queue_held(&id),
        "a host wake never releases a person's Stop"
    );
    assert_eq!(count(&t, &id, "run.started"), 1);
    send(&t, &id, "qh-stop-go", "go on", InputMode::Followup).await;
    eventually("the person's send resumes the queue", || {
        turns(&t, &id).len() == 2
    })
    .await;
    assert!(!t.host.is_queue_held(&id));
    assert_eq!(turns(&t, &id)[1], vec![later]);
}

/// F24: under an open usage limit a host wake is queued, starts nothing and leaves the limit open;
/// once the person dismisses the limit the wake runs.
#[tokio::test]
async fn a_host_wake_neither_starts_nor_clears_an_open_usage_limit() {
    let t = setup(manual()).await;
    set_auto_resume(&t, "qh-ul-settings", false).await;
    let id = start_user_thread(&t, "qh-ul", Some("ship it")).await;
    eventually("running", || running(&t, &id)).await;
    hit_usage_limit(&t, &id, in_ms(600_000));
    eventually("limit open", || {
        count(&t, &id, "run.finished") == 1
            && open_request(&t, &id, RequestKind::UsageLimit).is_some()
    })
    .await;
    t.host
        .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
        .await;
    let wake = accepted(&t, &id, "background-wait:");
    assert_eq!(wake.len(), 1);
    assert!(
        !wake[0].starts_run,
        "a host wake starts no run under an open usage limit"
    );
    assert_eq!(count(&t, &id, "run.started"), 1);
    let limit = open_request(&t, &id, RequestKind::UsageLimit).expect("the limit stays open");
    resolve(&t, &id, limit, RequestOutcome::Cancel, "qh-ul-dismiss").await;
    eventually("the wake runs once the person dismissed the limit", || {
        turns(&t, &id).len() == 2
    })
    .await;
    assert_eq!(turns(&t, &id)[1], vec![wake[0].input_id.to_string()]);
}

/// A host wake waiting under an open usage limit does not keep auto-resume from retrying the
/// failed run when the limit resets.
#[tokio::test]
async fn auto_resume_retries_the_failed_run_although_a_host_wake_waits() {
    let t = setup(manual()).await;
    set_auto_resume(&t, "qh-ar-settings", true).await;
    let id = start_user_thread(&t, "qh-ar", Some("ship it")).await;
    eventually("running", || running(&t, &id)).await;
    hit_usage_limit(&t, &id, in_ms(1_500));
    eventually("limit open", || {
        count(&t, &id, "run.finished") == 1
            && open_request(&t, &id, RequestKind::UsageLimit).is_some()
    })
    .await;
    t.host
        .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
        .await;
    let retried = || {
        turns(&t, &id)
            .iter()
            .skip(1)
            .any(|turn| turn.iter().any(|input| input.starts_with("retry:")))
    };
    let start = Instant::now();
    while !retried() {
        assert!(
            start.elapsed() < WAIT,
            "the failed run was never retried: {:?}",
            turns(&t, &id)
        );
        if running(&t, &id) {
            t.fake.finish_turn(&id, "ok");
        }
        // discipline-allow: test-fixed-sleep bounded poll that finishes turns until the retry runs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(open_request(&t, &id, RequestKind::UsageLimit).is_none());
}

/// F25: a steer the engine may or may not have read waits for a person's Resend or Drop, also
/// after a restart; nothing runs by itself and the unsure message is never sent again on its own.
#[tokio::test]
async fn an_unknown_steer_stays_held_for_a_person_across_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, maybe, later) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "qh-unk", Some("first")).await;
            eventually("running", || running(&t, &id)).await;
            t.fake.push_steer_result(
                &id,
                SteerResult::Unknown {
                    reason: "timeout".into(),
                },
            );
            let maybe = input_id(send(&t, &id, "qh-unk-1", "maybe", InputMode::Steer).await);
            let later = input_id(send(&t, &id, "qh-unk-2", "later", InputMode::Followup).await);
            assert!(open_request(&t, &id, RequestKind::Resend).is_some());
            (id, maybe, later)
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let fold = t.host.store().fold(&id).unwrap();
    assert_eq!(fold.held_inputs.len(), 1, "the unsure steer is still held");
    let resend = open_request(&t, &id, RequestKind::Resend).expect("the person still decides");
    let fresh = input_id(send(&t, &id, "qh-unk-3", "fresh", InputMode::Followup).await);
    assert!(
        !accepted(&t, &id, "qh-unk-3")[0].starts_run,
        "the queue waits for the decision"
    );
    assert!(
        turns(&t, &id).is_empty(),
        "nothing ran by itself after the restart"
    );
    resolve(&t, &id, resend, RequestOutcome::Dropped, "qh-unk-drop").await;
    eventually("the queue runs after the person dropped it", || {
        !turns(&t, &id).is_empty()
    })
    .await;
    assert_eq!(turns(&t, &id)[0], vec![later, fresh]);
    assert!(!turns(&t, &id).iter().flatten().any(|input| input == &maybe));
    drop(keep);
}

/// Under an open usage limit a person's new message runs before a waiting host wake: the limit
/// stays open until the person's run starts (which withdraws it), then the wake runs.
#[tokio::test]
async fn a_persons_message_runs_before_a_waiting_host_wake_under_a_usage_limit() {
    let t = setup(manual()).await;
    set_auto_resume(&t, "qh-pf-settings", false).await;
    let id = start_user_thread(&t, "qh-pf", Some("ship it")).await;
    eventually("running", || running(&t, &id)).await;
    hit_usage_limit(&t, &id, in_ms(600_000));
    eventually("limit open", || {
        count(&t, &id, "run.finished") == 1
            && open_request(&t, &id, RequestKind::UsageLimit).is_some()
    })
    .await;
    t.host
        .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
        .await;
    let wake = accepted(&t, &id, "background-wait:")[0]
        .input_id
        .to_string();
    let go = input_id(send(&t, &id, "qh-pf-go", "go on", InputMode::Followup).await);
    eventually("the person's run", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![go]);
    assert!(t.fake.finish_turn(&id, "ok"));
    eventually(
        "the wake runs once the person's run cleared the limit",
        || turns(&t, &id).len() == 3,
    )
    .await;
    assert_eq!(turns(&t, &id)[2], vec![wake]);
    assert!(open_request(&t, &id, RequestKind::UsageLimit).is_none());
}

/// A person's message waiting for a run slot under an open usage limit still goes first when a
/// child's report arrives before the slot frees: the limit stays open until the person's run
/// starts, so the hold keeps picking the person over the report.
#[tokio::test]
async fn a_childs_report_arriving_later_does_not_pass_a_persons_message_under_a_usage_limit() {
    let t = setup(manual()).await;
    set_auto_resume(&t, "qh-cr-settings", false).await;
    let id = start_user_thread(&t, "qh-cr", Some("delegate")).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "child work".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    eventually("child running", || running(&t, &child)).await;
    hit_usage_limit(&t, &id, in_ms(600_000));
    eventually("limit open", || {
        count(&t, &id, "run.finished") == 1
            && open_request(&t, &id, RequestKind::UsageLimit).is_some()
    })
    .await;
    // Every other run slot busy: the person's message has to wait for one.
    for n in 0..3 {
        let busy = start_user_thread(&t, &format!("qh-cr-busy-{n}"), Some("work")).await;
        eventually("busy", || running(&t, &busy)).await;
    }
    let go = input_id(send(&t, &id, "qh-cr-go", "go on", InputMode::Followup).await);
    assert_eq!(turns(&t, &id).len(), 1, "no slot yet");
    // The child ends: its slot frees and its report reaches the thread.
    assert!(t.fake.finish_turn(&child, "child done"));
    eventually("the thread's next run", || turns(&t, &id).len() == 2).await;
    assert_eq!(
        turns(&t, &id)[1],
        vec![go],
        "the person's message runs before the report"
    );
    assert!(open_request(&t, &id, RequestKind::UsageLimit).is_none());
}
