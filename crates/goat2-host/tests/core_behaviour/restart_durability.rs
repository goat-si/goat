use super::*;
use goat2_contracts::ThreadCursor;

fn question_item(
    id: &ThreadId,
    item_id: &str,
    question: &str,
    eligible: Option<bool>,
) -> goat2_contracts::TurnItem {
    let mut item = late_text(id, item_id, "question");
    let mut body = serde_json::json!({
        "type": "user_input_request",
        "requestId": format!("native-{item_id}"),
        "questions": [{
            "id": "answer",
            "header": "Question",
            "question": question,
            "options": [{"label": "Continue", "description": "Keep going"}]
        }]
    });
    if let Some(eligible) = eligible {
        body["restartMessageEligible"] = serde_json::json!(eligible);
    }
    item.body = serde_json::from_value(body).unwrap();
    item
}

fn emit_question(t: &T, id: &ThreadId, key: &str, question: &str, eligible: Option<bool>) {
    let item = question_item(id, &format!("{key}-item"), question, eligible);
    t.fake.emit(
        id,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: t.fake.active_turn(id).unwrap(),
            key: key.into(),
            item_id: None,
            kind: RequestKind::Question,
            summary: question.into(),
            item: Some(Box::new(item)),
        },
    );
}

fn recovered_question(
    path: std::path::PathBuf,
    key: &'static str,
) -> (ThreadId, goat2_contracts::RequestId) {
    first_generation(path, move |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, key, Some("start")).await;
            eventually("turn running", || running(&t, &id)).await;
            emit_question(&t, &id, "question-key", "Which release?", Some(true));
            eventually("question opened", || !open_requests(&t, &id).is_empty()).await;
            let request_id = open_requests(&t, &id)[0].request_id.clone();
            (id, request_id)
        })
    })
}

fn resolution(
    id: &ThreadId,
    request_id: &goat2_contracts::RequestId,
    key: &str,
    outcome: RequestOutcome,
) -> ClientFrame {
    ClientFrame::ResolveRequest {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        request_id: request_id.clone(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    }
}

#[tokio::test]
async fn recovered_question_dismiss_closes_without_starting_a_run() {
    let keep = tempfile::tempdir().unwrap();
    let (id, request_id) = recovered_question(keep.path().to_path_buf(), "restart-dismiss");
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    t.host
        .command(resolution(
            &id,
            &request_id,
            "dismiss",
            RequestOutcome::Cancel,
        ))
        .await
        .unwrap();
    assert!(open_requests(&t, &id).is_empty());
    assert!(turns(&t, &id).is_empty());
    assert!(events(&t, &id).iter().any(|event| matches!(event,
        LogEvent::RequestResolved(r) if r.request_id == request_id && r.outcome == RequestOutcome::Cancel)));
    assert!(
        t.host
            .command(resolution(
                &id,
                &request_id,
                "dismiss-twice",
                RequestOutcome::Cancel
            ))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_new_question_supersedes_a_recovered_message_question() {
    let keep = tempfile::tempdir().unwrap();
    let (id, old_request) = recovered_question(keep.path().to_path_buf(), "restart-supersede");
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    assert!(
        open_requests(&t, &id)
            .iter()
            .any(|r| r.request_id == old_request)
    );
    assert!(!events(&t, &id).iter().any(|event| matches!(
        event,
        LogEvent::RequestResolved(r) if r.request_id == old_request
    )));
    send(&t, &id, "after-restart", "next", InputMode::Followup).await;
    eventually("new turn running", || running(&t, &id)).await;
    emit_question(&t, &id, "new-question", "What next?", Some(true));
    eventually("new question opened", || {
        open_requests(&t, &id)
            .iter()
            .any(|r| r.request_id != old_request)
    })
    .await;
    assert!(
        !open_requests(&t, &id)
            .iter()
            .any(|r| r.request_id == old_request)
    );
    assert!(events(&t, &id).iter().any(|event| matches!(event,
        LogEvent::RequestResolved(r) if r.request_id == old_request && r.outcome == RequestOutcome::Cancel)));
}

#[tokio::test]
async fn restart_cancels_requests_without_textual_recovery_provenance() {
    let keep = tempfile::tempdir().unwrap();
    let requests = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let mut opened = Vec::new();
            for key in ["approval", "questions"] {
                let id = start_user_thread(&t, key, Some("start")).await;
                eventually("turn running", || running(&t, &id)).await;
                if key == "approval" {
                    t.fake.emit(
                        &id,
                        goat2_host::engine::EngineEvent::RequestOpened {
                            turn_id: t.fake.active_turn(&id).unwrap(),
                            key: "approval-key".into(),
                            item_id: None,
                            kind: RequestKind::Approval,
                            summary: "Approve?".into(),
                            item: None,
                        },
                    );
                    eventually("approval opened", || !open_requests(&t, &id).is_empty()).await;
                    let request_id = open_requests(&t, &id)[0].request_id.clone();
                    opened.push((id, request_id));
                    continue;
                }
                for question in ["unmarked", "native", "empty", "wrong-item"] {
                    let before = open_requests(&t, &id).len();
                    if question == "wrong-item" {
                        let item = late_text(&id, "wrong-item", "not a question");
                        t.fake.emit(
                            &id,
                            goat2_host::engine::EngineEvent::RequestOpened {
                                turn_id: t.fake.active_turn(&id).unwrap(),
                                key: key.into(),
                                item_id: None,
                                kind: RequestKind::Question,
                                summary: "Wrong item".into(),
                                item: Some(Box::new(item)),
                            },
                        );
                    } else {
                        let (text, eligible) = match question {
                            "unmarked" => ("Unmarked?", None),
                            "native" => ("Native?", Some(false)),
                            _ => ("", Some(true)),
                        };
                        emit_question(&t, &id, question, text, eligible);
                    }
                    eventually("request opened", || open_requests(&t, &id).len() > before).await;
                    let requests = open_requests(&t, &id);
                    opened.push((id.clone(), requests[before].request_id.clone()));
                }
            }
            opened
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    for (id, request_id) in requests {
        assert!(open_requests(&t, &id).is_empty());
        assert!(events(&t, &id).iter().any(|event| matches!(event,
            LogEvent::RequestResolved(r) if r.request_id == request_id && r.outcome == RequestOutcome::Cancel)));
    }
}

async fn worker_without_run(t: &T, parent: &ThreadId, key: &str) -> ThreadId {
    t.host
        .command(start_frame(key, ThreadKind::Worker, None, Some(parent)))
        .await
        .unwrap()
        .thread_id
        .unwrap()
}

fn accepted_input(id: &str) -> LogEvent {
    LogEvent::InputAccepted(goat2_contracts::InputAccepted {
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: id.into(),
        from: InputSource::User,
        mode: InputMode::Followup,
        text: id.into(),
        attachments: vec![],
        context_records: vec![],
        client_request_id: id.into(),
        kind: None,
        source: None,
        request_hash: None,
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    })
}

fn run_started(run_id: &str, input_id: &str) -> LogEvent {
    LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: run_id.into(),
        input_ids: if input_id.is_empty() {
            vec![]
        } else {
            vec![input_id.into()]
        },
        generation: 1,
        engine_ref: None,
    })
}

fn run_finished(run_id: &str, outcome: RunOutcome) -> LogEvent {
    LogEvent::RunFinished(goat2_contracts::RunFinished {
        run_id: run_id.into(),
        outcome,
        stopped_by: None,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    })
}

fn child_started(parent: &ThreadId, child: &ThreadId, task: &str) -> LogEvent {
    LogEvent::ChildStarted(goat2_contracts::ChildStarted {
        child_thread_id: child.clone(),
        task: task.into(),
        by_item_id: format!("{parent}:task").into(),
    })
}

fn child_cursor(t: &T, child: &ThreadId) -> ThreadCursor {
    ThreadCursor {
        epoch: t.host.store().card(child).unwrap().epoch,
        seq: t.host.store().last_seq(child).unwrap(),
    }
}

#[tokio::test]
async fn persisted_blocked_report_wins_over_latest_answer_after_restart() {
    let keep = tempfile::tempdir().unwrap();
    let (parent, child, run_id) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let parent = main_bot(&t);
            let child = mcp_child(&t, &parent, "report-child").await;
            eventually("child report run", || running(&t, &child)).await;
            let caller = caller(&t, &child).await;
            let run_id = caller.run_id.clone();
            let answer = late_text(&child, "latest-answer", "latest answer only");
            t.fake.emit(
                &child,
                goat2_host::engine::EngineEvent::ItemCompleted {
                    turn_id: t.fake.active_turn(&child).unwrap(),
                    item: Box::new(answer),
                    locator: None,
                },
            );
            let result = t
                .host
                .mcp()
                .report_result(
                    &caller,
                    goat2_host::api::ReportResultArgs {
                        outcome: goat2_host::api::ReportOutcome::Blocked,
                        summary: "waiting on owner".into(),
                        branch: None,
                        commits: None,
                        pull_requests: None,
                        tests: None,
                        run_id: Some(run_id.clone()),
                    },
                )
                .await;
            assert!(matches!(result, SurfaceResult::Ok { .. }), "{result:?}");
            (parent, child, run_id)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    eventually("persisted blocked report", || events(&t, &parent).iter().any(|event| matches!(event,
        LogEvent::ChildReported(r) if r.child_thread_id == child && r.child_run_id.as_ref() == Some(&run_id)
            && r.status == ChildResultStatus::Failed && r.summary == "blocked: waiting on owner"))).await;
}

#[tokio::test]
async fn preregistered_second_round_without_input_is_not_started() {
    let keep = tempfile::tempdir().unwrap();
    let (parent, child) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let parent = main_bot(&t);
            let child = worker_without_run(&t, &parent, "second-round-child").await;
            let mut answer = late_text(&child, "old-answer", "old answer");
            answer.run_id = Some("run-1".into());
            let report = serde_json::from_value(serde_json::json!({
                "type": "thread.changed",
                "report": {"runId": "run-1", "outcome": "succeeded", "summary": "old report"}
            }))
            .unwrap();
            t.host
                .store()
                .append(
                    &child,
                    vec![
                        accepted_input("run-1-input"),
                        run_started("run-1", "run-1-input"),
                        LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
                            run_id: "run-1".into(),
                            item: answer,
                            engine_locator: None,
                            blob: None,
                            full_item: None,
                        })),
                        report,
                        run_finished("run-1", RunOutcome::Completed),
                    ],
                )
                .unwrap();
            let cursor = child_cursor(&t, &child);
            t.host
                .store()
                .append(
                    &parent,
                    vec![LogEvent::ChildReported(goat2_contracts::ChildReported {
                        child_thread_id: child.clone(),
                        child_run_id: Some("run-1".into()),
                        status: ChildResultStatus::Completed,
                        summary: "old report".into(),
                        child_cursor: cursor,
                    })],
                )
                .unwrap();
            let before = t.host.store().fold(&child).unwrap().counters.inputs;
            let clear = serde_json::from_value(
                serde_json::json!({"type": "thread.changed", "report": null}),
            )
            .unwrap();
            t.host.store().append(&child, vec![clear]).unwrap();
            let registration = serde_json::from_value(serde_json::json!({
                "type": "thread.changed",
                "childRegistration": {"childThreadId": child, "acceptedInputsBefore": before}
            }))
            .unwrap();
            t.host
                .store()
                .append(
                    &parent,
                    vec![registration, child_started(&parent, &child, "run 2")],
                )
                .unwrap();
            (parent, child)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    eventually("second round not started", || {
        events(&t, &parent).iter().any(|event| {
            matches!(event,
        LogEvent::ChildReported(r) if r.child_thread_id == child && r.child_run_id.is_none()
            && serde_json::to_value(&r.status).ok() == Some(serde_json::json!("not_started"))
            && r.summary.contains("no input"))
        })
    })
    .await;
}

#[tokio::test]
async fn completed_parent_recovers_a_torn_child_report_once() {
    let keep = tempfile::tempdir().unwrap();
    let (parent, child) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let parent = main_bot(&t);
            let child = worker_without_run(&t, &parent, "torn-child").await;
            t.host
                .store()
                .append(
                    &parent,
                    vec![
                        run_started("parent-done", ""),
                        run_finished("parent-done", RunOutcome::Completed),
                    ],
                )
                .unwrap();
            let cursor = child_cursor(&t, &child);
            t.host
                .store()
                .append(
                    &parent,
                    vec![LogEvent::ChildReported(goat2_contracts::ChildReported {
                        child_thread_id: child.clone(),
                        child_run_id: Some("torn-child-run".into()),
                        status: ChildResultStatus::Completed,
                        summary: "torn result".into(),
                        child_cursor: cursor,
                    })],
                )
                .unwrap();
            (parent, child)
        })
    });
    let wake_count = |t: &T| {
        events(t, &parent).iter().filter(|event| matches!(event,
        LogEvent::InputAccepted(input) if input.client_request_id == format!("child:{child}:torn-child-run"))).count()
    };
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    eventually("torn result wake", || wake_count(&t) == 1).await;
    t.host.shutdown().await;
    drop(t);
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 3).await;
    assert_eq!(wake_count(&t), 1);
}

#[tokio::test]
async fn mcp_child_followup_registers_before_restart() {
    let keep = tempfile::tempdir().unwrap();
    let (parent, child) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let parent = main_bot(&t);
            let child = mcp_child(&t, &parent, "mcp-followup").await;
            eventually("child running", || running(&t, &child)).await;
            t.fake.finish_turn(&child, "first result");
            eventually("first result reported", || {
                t.host
                    .store()
                    .fold(&parent)
                    .is_some_and(|fold| !fold.running_child_ids.contains(&child))
            })
            .await;
            eventually("parent wake running", || running(&t, &parent)).await;
            let me = caller(&t, &parent).await;
            let args = goat2_host::api::ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "second run".into(),
                mode: None,
                client_request_id: Some("second-run-key".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            };
            let sent = t.host.mcp().thread_send(&me, args.clone()).await;
            assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
            eventually("second run running", || running(&t, &child)).await;
            let retry = t.host.mcp().thread_send(&me, args).await;
            assert!(matches!(retry, SurfaceResult::Ok { .. }));
            (parent, child)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    eventually("MCP followup settled", || events(&t, &parent).iter().any(|event| matches!(event,
        LogEvent::ChildReported(r) if r.child_thread_id == child && r.status == ChildResultStatus::InterruptedByRestart))).await;
    assert_eq!(
        events(&t, &parent)
            .iter()
            .filter(|event| matches!(event,
        LogEvent::ChildStarted(started) if started.child_thread_id == child))
            .count(),
        2
    );
}

#[tokio::test]
async fn completed_wait_result_is_not_rewoken_after_restart() {
    let keep = tempfile::tempdir().unwrap();
    let (parent, child) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let parent = main_bot(&t);
            send(&t, &parent, "wait-complete", "work", InputMode::Followup).await;
            eventually("parent running", || running(&t, &parent)).await;
            let me = caller(&t, &parent).await;
            let host = t.host.clone();
            let waiting = tokio::spawn(async move {
                host.mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "wait result".into(),
                            mode: Some(StartMode::Wait),
                            ..thread_start_input("")
                        },
                    )
                    .await
            });
            eventually("wait child exists", || {
                t.host
                    .store()
                    .cards()
                    .iter()
                    .any(|card| card.kind == ThreadKind::Worker)
            })
            .await;
            let child = t
                .host
                .store()
                .cards()
                .into_iter()
                .find(|card| card.kind == ThreadKind::Worker)
                .unwrap()
                .id;
            eventually("wait child running", || running(&t, &child)).await;
            t.fake.finish_turn(&child, "delivered through wait");
            let result = waiting.await.unwrap();
            assert_eq!(child_id(&result), child);
            t.fake.finish_turn(&parent, "parent completed");
            eventually("parent completed", || {
                !running(&t, &parent)
                    && t.host
                        .store()
                        .fold(&parent)
                        .is_some_and(|fold| fold.last_run_outcome == Some(RunOutcome::Completed))
            })
            .await;
            (parent, child)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!events(&t, &parent).iter().any(|event| matches!(
        event,
        LogEvent::InputAccepted(input) if matches!(&input.from, InputSource::Child { thread_id } if thread_id == &child)
    )));
    assert!(turns(&t, &parent).is_empty());
}

#[tokio::test]
async fn direct_child_send_after_parent_delete_is_accepted() {
    let t = setup(manual()).await;
    let parent = main_bot(&t);
    let child = worker_without_run(&t, &parent, "orphaned-child").await;
    t.host.delete_thread(&parent).await.unwrap();
    send(
        &t,
        &child,
        "orphan-followup",
        "continue",
        InputMode::Followup,
    )
    .await;
    eventually("orphaned child running", || running(&t, &child)).await;
}

#[tokio::test]
async fn two_questions_in_one_dead_run_both_survive_without_silent_resolution() {
    let keep = tempfile::tempdir().unwrap();
    let (id, first, second) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "two-questions", Some("start")).await;
            eventually("turn running", || running(&t, &id)).await;
            emit_question(&t, &id, "first-question", "First?", Some(true));
            eventually("first open", || open_requests(&t, &id).len() == 1).await;
            let first = open_requests(&t, &id)[0].request_id.clone();
            emit_question(&t, &id, "second-question", "Second?", Some(true));
            eventually("second open", || open_requests(&t, &id).len() == 2).await;
            let second = open_requests(&t, &id)
                .iter()
                .find(|request| request.request_id != first)
                .unwrap()
                .request_id
                .clone();
            (id, first, second)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    let open = open_requests(&t, &id);
    assert_eq!(open.len(), 2, "{open:?}");
    assert!(open.iter().any(|request| request.request_id == first));
    assert!(open.iter().any(|request| request.request_id == second));
    assert!(!events(&t, &id).iter().any(|event| {
        matches!(event, LogEvent::RequestResolved(resolved) if resolved.request_id == first || resolved.request_id == second)
    }));
}

#[tokio::test]
async fn request_ask_explicitly_supersedes_a_recovered_question() {
    let keep = tempfile::tempdir().unwrap();
    let (id, old_request) = recovered_question(keep.path().to_path_buf(), "restart-agent-ask");
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    send(&t, &id, "agent-ask-run", "next", InputMode::Followup).await;
    eventually("agent run", || running(&t, &id)).await;
    let caller = caller(&t, &id).await;
    let answer = t
        .host
        .mcp()
        .request_ask(
            &caller,
            goat2_host::api::RequestAskArgs {
                kind: goat2_host::api::AskKind::Question,
                summary: "Newer agent question".into(),
                detail: None,
                options: vec![],
                recommended: None,
                questions: vec![],
                expires_at: None,
                non_blocking: None,
                client_request_id: Some("newer-agent-question".into()),
            },
        )
        .await;
    assert!(
        matches!(answer, SurfaceResult::NeedsHuman { .. }),
        "{answer:?}"
    );
    assert!(
        !open_requests(&t, &id)
            .iter()
            .any(|request| request.request_id == old_request)
    );
    assert!(events(&t, &id).iter().any(|event| matches!(
        event,
        LogEvent::RequestResolved(resolved) if resolved.request_id == old_request && resolved.outcome == RequestOutcome::Cancel
    )));
}

#[tokio::test]
async fn continued_round_without_accepted_input_does_not_reuse_its_previous_report() {
    let keep = tempfile::tempdir().unwrap();
    let (parent, child) = flaky_first_generation(keep.path().to_path_buf(), |t, fail_type| {
        Box::pin(async move {
            let parent = main_bot(&t);
            send(
                &t,
                &parent,
                "continue-parent",
                "review",
                InputMode::Followup,
            )
            .await;
            eventually("parent running", || running(&t, &parent)).await;
            let parent_caller = caller(&t, &parent).await;
            let child = child_id(
                &t.host
                    .mcp()
                    .thread_start(
                        &parent_caller,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "review round 1".into(),
                            role: Some(goat2_contracts::ThreadStartMcpRole::Review),
                            ..thread_start_input("")
                        },
                    )
                    .await,
            );
            eventually("round 1 running", || running(&t, &child)).await;
            let child_caller = caller(&t, &child).await;
            let reported = t
                .host
                .mcp()
                .report_result(
                    &child_caller,
                    goat2_host::api::ReportResultArgs {
                        outcome: goat2_host::api::ReportOutcome::Succeeded,
                        summary: "round 1 report".into(),
                        branch: None,
                        commits: None,
                        pull_requests: None,
                        tests: None,
                        run_id: None,
                    },
                )
                .await;
            assert!(matches!(reported, SurfaceResult::Ok { .. }));
            t.fake.finish_turn(&child, "round 1 answer");
            eventually("round 1 reported", || {
                events(&t, &parent).iter().any(|event| matches!(
                    event,
                    LogEvent::ChildReported(report) if report.child_thread_id == child && report.summary == "round 1 report"
                ))
            })
            .await;
            *fail_type.lock().unwrap() = Some("input.accepted");
            let continued = t
                .host
                .mcp()
                .thread_start(
                    &parent_caller,
                    ThreadStartMcpInput {
                        capabilities: None,
                        interaction_mode: None,
                        task: "review round 2".into(),
                        role: Some(goat2_contracts::ThreadStartMcpRole::Review),
                        continue_from: Some(
                            goat2_contracts::ProjectText::parse(child.as_str()).unwrap(),
                        ),
                        client_request_id: Some("review-round-2".into()),
                        ..thread_start_input("")
                    },
                )
                .await;
            assert!(
                matches!(continued, SurfaceResult::Error { .. }),
                "{continued:?}"
            );
            (parent, child)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    eventually("continued round not started", || {
        events(&t, &parent).iter().any(|event| {
            matches!(event,
                LogEvent::ChildReported(report) if report.child_thread_id == child
                    && report.child_run_id.is_none()
                    && serde_json::to_value(&report.status).ok() == Some(serde_json::json!("not_started"))
                    && report.summary.contains("no input"))
        })
    })
    .await;
}

/// A child linked to `parent` as a channel conversation (`wake_policy`), made from a worker's
/// own `thread.created` so every other field is a real one. The template worker stays a plain
/// child of `parent`: its own restart report is the control that wakes the parent.
async fn conversation_child(
    t: &T,
    parent: &ThreadId,
    id: &str,
    wake_policy: goat2_contracts::ParentWakePolicy,
) -> (ThreadId, ThreadId) {
    let template = worker_without_run(t, parent, &format!("{id}-template")).await;
    let Some(LogEvent::ThreadCreated(mut created)) = events(t, &template).into_iter().next() else {
        panic!("worker log starts with thread.created");
    };
    created
        .parent
        .as_mut()
        .expect("worker has a parent")
        .wake_policy = wake_policy;
    let child = ThreadId::new(id);
    t.host.store().create(&child, *created).unwrap();
    t.host
        .store()
        .append(parent, vec![child_started(parent, &child, "conversation")])
        .unwrap();
    (child, template)
}

fn child_wakes(t: &T, parent: &ThreadId, child: &ThreadId) -> usize {
    events(t, parent)
        .iter()
        .filter(|event| matches!(event,
            LogEvent::InputAccepted(input) if input.client_request_id.starts_with(&format!("child:{child}:"))))
        .count()
}

fn reported(t: &T, parent: &ThreadId, child: &ThreadId, status: &ChildResultStatus) -> bool {
    events(t, parent).iter().any(|event| {
        matches!(event,
        LogEvent::ChildReported(r) if r.child_thread_id == *child && r.status == *status)
    })
}

#[tokio::test]
async fn a_conversation_cut_by_restart_is_recorded_on_the_bot_without_a_wake() {
    let keep = tempfile::tempdir().unwrap();
    let (bot, quiet, legacy, template) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            let (quiet, template) = conversation_child(
                &t,
                &bot,
                "thr_conversation_quiet",
                goat2_contracts::ParentWakePolicy::EscalationOnly,
            )
            .await;
            // A Slack conversation from before links carried a policy.
            let (legacy, _) = conversation_child(
                &t,
                &bot,
                "thr_slack_legacy0001",
                goat2_contracts::ParentWakePolicy::Always,
            )
            .await;
            for child in [&quiet, &legacy] {
                t.host
                    .store()
                    .append(
                        child,
                        vec![accepted_input("in-1"), run_started("run-1", "in-1")],
                    )
                    .unwrap();
            }
            t.host.shutdown().await;
            (bot, quiet, legacy, template)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    // The plain worker's report still wakes the bot: settlement ran.
    eventually("plain worker wakes the bot", || {
        child_wakes(&t, &bot, &template) == 1
    })
    .await;
    for child in [&quiet, &legacy] {
        eventually("conversation result recorded", || {
            reported(&t, &bot, child, &ChildResultStatus::InterruptedByRestart)
        })
        .await;
        assert_eq!(child_wakes(&t, &bot, child), 0, "{child} woke the bot");
    }
    // The plain worker's wake ran a bot turn; it ends before the next restart.
    eventually("bot turn for the worker", || running(&t, &bot)).await;
    t.fake.finish_turn(&bot, "noted");
    eventually("bot idle", || !running(&t, &bot)).await;
    t.host.shutdown().await;
    drop(t);
    // A later start does not wake it for the recorded result either. Host::start returns after
    // settlement wrote every rewake, so the count is final here.
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 3).await;
    assert_eq!(child_wakes(&t, &bot, &quiet), 0);
    assert_eq!(child_wakes(&t, &bot, &legacy), 0);
}

#[tokio::test]
async fn a_failed_conversation_still_wakes_the_bot_after_restart() {
    let keep = tempfile::tempdir().unwrap();
    let (bot, quiet) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            let (quiet, _) = conversation_child(
                &t,
                &bot,
                "thr_conversation_failed",
                goat2_contracts::ParentWakePolicy::EscalationOnly,
            )
            .await;
            // The run reported a failure, then the host went down before it ended.
            let report = serde_json::from_value(serde_json::json!({
                "type": "thread.changed",
                "report": {"runId": "run-1", "outcome": "failed", "summary": "Slack token expired"}
            }))
            .unwrap();
            t.host
                .store()
                .append(
                    &quiet,
                    vec![accepted_input("in-1"), run_started("run-1", "in-1"), report],
                )
                .unwrap();
            t.host.shutdown().await;
            (bot, quiet)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    eventually("failure escalates to the bot", || {
        child_wakes(&t, &bot, &quiet) == 1 && reported(&t, &bot, &quiet, &ChildResultStatus::Failed)
    })
    .await;
}

#[tokio::test]
async fn a_completed_bot_is_not_rewoken_for_a_recorded_conversation_result() {
    let keep = tempfile::tempdir().unwrap();
    let (bot, quiet, template) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            let (quiet, template) = conversation_child(
                &t,
                &bot,
                "thr_conversation_done",
                goat2_contracts::ParentWakePolicy::EscalationOnly,
            )
            .await;
            t.host
                .store()
                .append(
                    &bot,
                    vec![
                        run_started("bot-done", ""),
                        run_finished("bot-done", RunOutcome::Completed),
                    ],
                )
                .unwrap();
            let report = |child: &ThreadId, run: &str| {
                LogEvent::ChildReported(goat2_contracts::ChildReported {
                    child_thread_id: child.clone(),
                    child_run_id: Some(run.into()),
                    status: ChildResultStatus::Completed,
                    summary: "answered in Slack".into(),
                    child_cursor: child_cursor(&t, child),
                })
            };
            // Torn after the bot's last run: the plain worker's result is rewoken, the
            // conversation's routine end is not.
            let events = vec![report(&quiet, "quiet-run"), report(&template, "plain-run")];
            t.host.store().append(&bot, events).unwrap();
            t.host.shutdown().await;
            (bot, quiet, template)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    eventually("plain result rewoken", || {
        events(&t, &bot).iter().any(|event| matches!(event,
            LogEvent::InputAccepted(input) if input.client_request_id == format!("child:{template}:plain-run")))
    })
    .await;
    assert_eq!(child_wakes(&t, &bot, &quiet), 0);
}

#[tokio::test]
async fn a_conversation_result_taken_by_a_wait_that_died_is_rewoken() {
    let keep = tempfile::tempdir().unwrap();
    let (bot, quiet) = first_generation(keep.path().to_path_buf(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            let (quiet, _) = conversation_child(
                &t,
                &bot,
                "thr_conversation_waited",
                goat2_contracts::ParentWakePolicy::EscalationOnly,
            )
            .await;
            // The bot's run waited on the conversation and took its result in the wait (no
            // wake input), then the host died before the run ended.
            let result = LogEvent::ChildReported(goat2_contracts::ChildReported {
                child_thread_id: quiet.clone(),
                child_run_id: Some("waited-run".into()),
                status: ChildResultStatus::Completed,
                summary: "answered in Slack".into(),
                child_cursor: child_cursor(&t, &quiet),
            });
            t.host
                .store()
                .append(&bot, vec![run_started("bot-waiting", ""), result])
                .unwrap();
            t.host.shutdown().await;
            (bot, quiet)
        })
    });
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 2).await;
    assert!(
        events(&t, &bot).iter().any(|event| matches!(event,
            LogEvent::InputAccepted(input) if input.client_request_id == format!("child:{quiet}:waited-run"))),
        "a result a dead wait took is never lost"
    );
}
