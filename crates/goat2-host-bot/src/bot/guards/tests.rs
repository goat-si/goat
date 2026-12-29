use super::*;
use goat2_contracts::ChildResultStatus;
use std::time::Duration;

pub(in crate::bot) fn test_host() -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut opts =
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    (dir, host)
}

fn insert_test_report(host: &Host, input: &InputId, run: &RunId) {
    use goat2_host_ports::bot::held_results::{HeldResult, Reader};
    let result = HeldResult {
        input_id: input.clone(),
        thread_id: ThreadId::new("thread"),
        worker_id: ThreadId::new("child"),
        worker_run: None,
        title: "worker".into(),
        status: ChildResultStatus::Completed,
        silent: false,
        reported_at_ms: 0,
        reader: Some(Reader {
            run_id: run.clone(),
            after_seq: 0,
        }),
        wake: None,
        line_due: false,
    };
    held_results::with_held(host, |b| (b.hold(result), ()));
}

fn is_held(host: &Host, input: &InputId) -> bool {
    held_results::held(host, &ThreadId::new("thread"))
        .iter()
        .any(|h| &h.input_id == input)
}

#[test]
fn dropped_wake_remains_pending_and_unbound() {
    let (_dir, host) = test_host();
    let input = InputId::new("wake");
    let run = RunId::new("run");
    insert_test_report(&host, &input, &run);
    drop_inputs(&host, &run, std::slice::from_ref(&input));
    let held = held_results::held(&host, &ThreadId::new("thread"));
    assert_eq!(held[0].input_id, input);
    assert!(held[0].reader.is_none());
}

#[test]
fn final_answer_settles_new_child_after_an_earlier_result() {
    let (_dir, host) = test_host();
    let input = InputId::new("wake");
    let run = RunId::new("run");
    insert_test_report(&host, &input, &run);
    host.bot_services()
        .guards
        .lock()
        .unwrap()
        .runs
        .entry(run.clone())
        .or_default()
        .results = 1;
    run_finished(
        &host,
        &ThreadId::new("thread"),
        &run,
        &RunOutcome::Completed,
        "final answer",
    );
    assert!(!is_held(&host, &input));
}

#[tokio::test]
async fn worker_wake_without_human_anchor_nudges_then_notices_once() {
    let (_dir, host) = test_host();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap()
        .session_thread_id;
    let input = InputId::new("worker-wake");
    let run = RunId::new("worker-run");
    host.append(
        &thread,
        vec![
            LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: input.clone(),
                from: goat2_contracts::InputSource::Child {
                    thread_id: ThreadId::new("worker"),
                },
                mode: goat2_contracts::InputMode::Followup,
                text: "done".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "child:worker".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
                quoted_message: None,
                trigger: None,
            }),
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: vec![input],
                generation: 1,
                engine_ref: None,
            }),
            LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: run.clone(),
                outcome: RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            }),
        ],
    )
    .unwrap();
    check_promise(&host, &thread, &run, "I'll check later.").await;
    let guard_run = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let lines = host.store().read_after(&thread, 0).unwrap();
            let guard_input = lines.iter().find_map(|line| match &line.event {
                LogEvent::InputAccepted(input)
                    if input
                        .client_request_id
                        .starts_with("guard:fake-async-promise:") =>
                {
                    Some(&input.input_id)
                }
                _ => None,
            });
            if let Some(id) = guard_input
                && let Some(run) = lines.iter().find_map(|line| match &line.event {
                    LogEvent::RunStarted(started) if started.input_ids.contains(id) => {
                        Some(started.run_id.clone())
                    }
                    _ => None,
                })
            {
                break run;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        host.bot_services()
            .guards
            .lock()
            .unwrap()
            .promise_nudged_chains
            .get(&thread)
            .is_some_and(|c| c.nudged)
    );
    check_promise(&host, &thread, &guard_run, "I'll check later.").await;
    check_promise(&host, &thread, &guard_run, "I'll check later.").await;
    let lines = host.store().read_after(&thread, 0).unwrap();
    assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("guard:fake-async-promise:"))).count(), 1);
    assert_eq!(
        lines
            .iter()
            .filter(
                |l| matches!(&l.event, LogEvent::UserNotified(n) if n.kind == NotifyKind::Notice)
            )
            .count(),
        1
    );
    host.shutdown().await;
}

#[tokio::test]
async fn child_fallback_retries_after_a_transient_append_failure() {
    let dir = tempfile::tempdir().unwrap();
    let store = std::sync::Arc::new(crate::test_store::Counting::open(dir.path()));
    let mut opts =
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    opts.bot_guards.child_result_fallback_after = Duration::from_millis(100);
    opts.bot_guards.check_every = Duration::from_millis(50);
    let host = Host::open(
        opts,
        store.clone(),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap()
        .session_thread_id;
    store
        .fail_fallback_appends
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let outcome = crate::core::ChildOutcome {
        child_thread_id: ThreadId::new("child"),
        child_run_id: None,
        status: ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 0,
        },
    };
    watch_child_report(
        &host,
        &thread,
        &outcome,
        "worker",
        &InputId::new("wake"),
        None,
    );
    // No wake: the line is due at once, and its first write fails.
    held_results::person_stopped(&host, &thread);
    let work = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let work = host
                .store()
                .read_after(&thread, 0)
                .unwrap()
                .into_iter()
                .find_map(|line| match line.event {
                    LogEvent::UserNotified(n) if n.source == Some(NotificationSource::Fallback) => {
                        Some(n.work)
                    }
                    _ => None,
                });
            if let Some(work) = work {
                break work;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fallback retried after store recovers");
    let work = work.expect("the line names its work");
    assert_eq!(work.kind, goat2_contracts::NotifiedWorkKind::Child);
    assert_eq!(work.title, "worker");
    assert_eq!(work.state, ChildResultStatus::Completed);
    assert_eq!(work.thread_id, Some(ThreadId::new("child")));
    host.shutdown().await;
}

#[test]
fn nudge_is_stale_after_a_new_human_was_already_consumed() {
    let run = RunId::new("old");
    let finished = LogEvent::RunFinished(goat2_contracts::RunFinished {
        run_id: run.clone(),
        outcome: RunOutcome::Completed,
        stopped_by: None,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    });
    let human = LogEvent::InputAccepted(goat2_contracts::InputAccepted {
        input_id: InputId::new("human-new"),
        from: goat2_contracts::InputSource::User,
        mode: goat2_contracts::InputMode::Followup,
        text: "new".into(),
        attachments: vec![],
        context_records: vec![],
        client_request_id: "new".into(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        starts_run: true,
        model_override: None,
        quoted_message: None,
        trigger: None,
    });
    let lines = vec![
        goat2_contracts::LogLine::new(1, "2026-01-01T00:00:00Z", finished),
        goat2_contracts::LogLine::new(2, "2026-01-01T00:00:00Z", human),
    ];
    assert!(stale_promise_nudge(&lines, &run, false));
}

#[test]
fn promise_chain_nudges_once_then_notices_once() {
    let mut chain = ChainState::new(InputId::new("human"));
    assert_eq!(chain.violation(), PromiseAction::Nudge);
    assert_eq!(chain.violation(), PromiseAction::Notice);
    assert_eq!(chain.violation(), PromiseAction::None);
}

#[test]
fn final_text_drops_a_repeated_ack() {
    assert_eq!(
        final_text(Some("Checking the tests."), "Checking the tests. All pass."),
        "All pass."
    );
    assert_eq!(
        final_text(Some("Checking"), "Checking-in done"),
        "Checking-in done"
    );
    assert_eq!(final_text(None, "  done "), "done");
    assert_eq!(final_text(Some("Done."), "Done."), "");
}

#[test]
fn progress_lines() {
    assert_eq!(progress_line(&Progress::Composing), None);
    assert_eq!(progress_line(&Progress::Answering), None);
    assert_eq!(
        progress_line(&Progress::Working(vec![Step::Checks])).unwrap(),
        "Still on it. So far I've run a few checks. I'll reply here when it's done."
    );
    assert_eq!(
        progress_line(&Progress::Working(vec![
            Step::WebSearch,
            Step::Lookups,
            Step::Helper
        ]))
        .unwrap(),
        "Still on it. So far I've searched the web, looked a few things up and started a parallel check. I'll reply here when it's done."
    );
    assert!(
        progress_line(&Progress::Queued)
            .unwrap()
            .contains("finish the one before")
    );
}

/// The 20 s line is written for the person: it says what kind of work is going on, never the
/// raw command, tool name, path or search text the session used (argv can hold secrets).
#[test]
fn the_20s_line_is_plain_words_without_raw_commands_tools_or_paths() {
    let bodies = [
        TurnItemBody::CommandExecution {
            input: "curl -H 'Authorization: Bearer sk-SECRET123' https://internal.example/x".into(),
            command_actions: None,
            output: None,
            output_omitted: None,
            output_indicates_failure: None,
            exit_code: Some(0),
        },
        TurnItemBody::DynamicTool {
            tool_name: Some("mcp__goat__goat_call".into()),
            input: serde_json::json!({"path": "/Users/jun/.ssh/config"}),
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        },
        TurnItemBody::WebSearch {
            patterns: Some(vec!["jun private diagnosis".into()]),
            results: None,
        },
    ];
    let steps = bodies.iter().filter_map(work_step).collect::<Vec<_>>();
    let line = progress_line(&Progress::Working(steps)).expect("a working line");
    for raw in [
        "curl",
        "sk-SECRET123",
        "Bearer",
        "internal.example",
        "goat_call",
        "mcp__",
        ".ssh",
        "/Users",
        "diagnosis",
        "ran ",
        "called ",
    ] {
        assert!(!line.contains(raw), "{raw:?} leaked into {line:?}");
    }
    assert!(line.starts_with("Still on it"), "{line}");
    assert!(line.contains("searched the web"), "{line}");
    assert!(line.ends_with('.'), "{line}");
}

/// A session that handed the work to a worker (goat_call task.create, or the listed
/// thread.start tool) is told as delegated, not as lookups, and the line says the worker
/// reports back. The task text, the tool names and the path never reach the person.
#[test]
fn the_20s_line_says_a_worker_has_the_work_once_it_is_delegated() {
    let tool = |name: &str, input: serde_json::Value| TurnItemBody::DynamicTool {
        tool_name: Some(name.into()),
        input,
        output: None,
        output_omitted: None,
        tool_summary: None,
        output_meta: None,
    };
    let delegated = [
        tool(
            "mcp__goat__goat_call",
            serde_json::json!({"path": "task.create"}),
        ),
        tool(
            "goat.goat_call",
            serde_json::json!({"path": "thread.start"}),
        ),
        tool("mcp__goat__goat_task_create", serde_json::Value::Null),
        tool("goat.goat_thread_start", serde_json::Value::Null),
    ];
    for body in &delegated {
        assert_eq!(work_step(body), Some(Step::Delegated), "{body:?}");
    }
    // A plain lookup and the reply tool stay what they were.
    assert_eq!(
        work_step(&tool(
            "mcp__goat__goat_call",
            serde_json::json!({"path": "thread.list"})
        )),
        Some(Step::Lookups)
    );
    assert_eq!(
        work_step(&tool(
            "mcp__goat__goat_send_to_user",
            serde_json::Value::Null
        )),
        None
    );
    assert_eq!(
        work_step(&tool(
            "mcp__goat__goat_call",
            serde_json::json!({"path": "user.send"})
        )),
        None
    );
    let line = progress_line(&Progress::Working(vec![Step::WebSearch, Step::Delegated]))
        .expect("a working line");
    assert_eq!(
        line,
        "Still on it. So far I've searched the web and started the deeper work in the background. I'll reply here once it's ready."
    );
    for raw in ["task.create", "thread.start", "goat_", "mcp__", "path"] {
        assert!(!line.contains(raw), "{raw:?} leaked into {line:?}");
    }
    assert!(!line.to_lowercase().contains("stuck"), "{line}");
}

#[tokio::test]
async fn immediate_intent_nudges_once_ignoring_user_send_and_skips_fast_tier() {
    let (_dir, host) = test_host();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap()
        .session_thread_id;

    // 1. Fast-tier run: never nudges even if reply contains an immediate-intent phrase.
    let fast_in = InputId::new("in-fast");
    let fast_run = RunId::new("run-fast");
    host.append(
        &thread,
        vec![
            LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: fast_in.clone(),
                from: goat2_contracts::InputSource::User,
                mode: goat2_contracts::InputMode::Followup,
                text: "파일 수정해줘".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "ui-fast".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
                quoted_message: None,
                trigger: None,
            }),
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: fast_run.clone(),
                input_ids: vec![fast_in.clone()],
                generation: 1,
                engine_ref: None,
            }),
            LogEvent::InputDelivered(goat2_contracts::InputDelivered {
                input_id: fast_in,
                run_id: fast_run.clone(),
                delivered_as: goat2_contracts::DeliveredAs::Turn,
                outcome: goat2_contracts::DeliveryOutcome::Accepted,
            }),
            LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: fast_run.clone(),
                outcome: RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            }),
        ],
    )
    .unwrap();
    mark_fast_tier(&host, &fast_run);
    check_promise(&host, &thread, &fast_run, "파일에 추가할게.").await;
    let lines_after_fast = host.store().read_after(&thread, 0).unwrap();
    assert!(!lines_after_fast.iter().any(|l| matches!(
        &l.event,
        LogEvent::InputAccepted(i) if i.client_request_id.starts_with("guard:fake-async-promise:")
    )));

    // 2. Standard work turn with ONLY a goat_call {path: "user.send"} ack -> nudges with
    // immediate-intent wording (not background-work wording).
    let work_in = InputId::new("in-work");
    let work_run = RunId::new("run-work");
    host.append(
        &thread,
        vec![
            LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: work_in.clone(),
                from: goat2_contracts::InputSource::User,
                mode: goat2_contracts::InputMode::Followup,
                text: "아니 출처 고트 대화를 써달라고".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "ui-work".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
                quoted_message: None,
                trigger: None,
            }),
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: work_run.clone(),
                input_ids: vec![work_in.clone()],
                generation: 1,
                engine_ref: None,
            }),
            LogEvent::InputDelivered(goat2_contracts::InputDelivered {
                input_id: work_in,
                run_id: work_run.clone(),
                delivered_as: goat2_contracts::DeliveredAs::Turn,
                outcome: goat2_contracts::DeliveryOutcome::Accepted,
            }),
            LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
                run_id: work_run.clone(),
                blob: None,
                full_item: None,
                engine_locator: None,
                item: goat2_contracts::TurnItem {
                    id: goat2_contracts::ItemId::new("it-ack"),
                    thread_id: thread.clone(),
                    run_id: Some(work_run.clone()),
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 1,
                    status: goat2_contracts::TurnItemStatus::Completed,
                    title: None,
                    started_at: None,
                    updated_at: "2026-12-09T00:00:00Z".into(),
                    completed_at: None,
                    body: TurnItemBody::DynamicTool {
                        tool_name: Some("goat_call".into()),
                        input: serde_json::json!({"path": "user.send"}),
                        output: None,
                        output_omitted: None,
                        tool_summary: None,
                        output_meta: None,
                    },
                },
            })),
            LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: work_run.clone(),
                outcome: RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            }),
        ],
    )
    .unwrap();
    check_promise(
        &host,
        &thread,
        &work_run,
        "각 대화 사례에 원본 GOAT 스레드 링크를 직접 표기할게.",
    )
    .await;
    let nudge_text = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let lines = host.store().read_after(&thread, 0).unwrap();
            if let Some(found) = lines.iter().find_map(|line| match &line.event {
                LogEvent::InputAccepted(input)
                    if input.client_request_id
                        == format!("guard:fake-async-promise:{work_run}") =>
                {
                    Some(input.text.clone())
                }
                _ => None,
            }) {
                break found;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("immediate-intent nudge enqueued");
    assert!(nudge_text.contains("owed edit or lookup now"));
    assert!(!nudge_text.contains("pull_request.watch"));
    host.shutdown().await;
}

/// Review P1 (goat2_fix-bot-codex-no-response): a worker's wake whose final message only repeats
/// the ack and then says nothing ("Checking. NO_REPLY") is no answer, so the worker's own report
/// still goes out (its child fallback stays).
#[test]
fn a_placeholder_after_the_ack_keeps_the_child_report() {
    let (_dir, host) = test_host();
    let input = InputId::new("wake");
    let run = RunId::new("run");
    insert_test_report(&host, &input, &run);
    host.bot_services()
        .guards
        .lock()
        .unwrap()
        .runs
        .entry(run.clone())
        .or_default()
        .ack = Some("Checking.".into());
    run_finished(
        &host,
        &ThreadId::new("thread"),
        &run,
        &RunOutcome::Completed,
        "Checking. NO_REPLY",
    );
    assert!(is_held(&host, &input));
}

/// Review P1 (goat2_fix-bot-codex-no-response): a child that has not ended but does no work (no
/// run, idle card) is no work handed on, so it never holds back the honest no-reply line.
#[tokio::test]
async fn an_idle_child_is_no_work_handed_on() {
    let (_dir, host) = test_host();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap()
        .session_thread_id;
    let by_item = goat2_contracts::ItemId::new("call-1");
    let engine = host.store().card(&thread).unwrap().engine;
    let worker = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: goat2_contracts::ThreadKind::Worker,
            title: "idle worker".into(),
            bot_id: None,
            parent: Some(goat2_contracts::ParentRef {
                thread_id: thread.clone(),
                by_item_id: by_item.clone(),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine,
        },
    )
    .unwrap();
    host.append(
        &thread,
        vec![LogEvent::ChildStarted(goat2_contracts::ChildStarted {
            child_thread_id: worker.id.clone(),
            task: "look into it".into(),
            by_item_id: by_item,
        })],
    )
    .unwrap();
    assert_eq!(
        host.store().fold(&thread).unwrap().running_child_ids,
        vec![worker.id.clone()]
    );
    assert_eq!(
        host.store().card(&worker.id).unwrap().status,
        goat2_contracts::ThreadStatus::Idle
    );
    assert!(!work_handed_on(&host, &thread));
}
/// A closing footer that asks nothing never reaches the person; one that asks keeps its words.
#[test]
fn an_empty_needs_input_footer_is_dropped_from_the_answer() {
    assert_eq!(
        answer_text(None, "Done: deployed.\n\nNEEDS INPUT: none"),
        "Done: deployed."
    );
    assert_eq!(
        answer_text(None, "배포했어요.\n입력 필요: 없음"),
        "배포했어요."
    );
    assert_eq!(answer_text(None, "NEEDS INPUT: n/a"), "");
    let asks = "Ready.\nNEEDS INPUT: which branch?";
    assert_eq!(answer_text(None, asks), asks);
}

#[tokio::test]
async fn retry_respects_a_scheduled_fallback_but_not_an_earlier_bubble() {
    let (_dir, host) = test_host();
    let thread = ThreadId::new("retry");
    host.store()
        .create(&thread, crate::test_store::created())
        .unwrap();
    let run = RunId::new("routine");
    let line = |source| {
        LogEvent::UserNotified(UserNotified {
            work: None,
            stall: None,
            webhook: None,
            run_id: Some(run.clone()),
            kind: NotifyKind::Result,
            text: "Report".into(),
            source: Some(source),
        })
    };
    let event = line(NotificationSource::Session);
    let after = host.store().last_seq(&thread).unwrap();
    host.append(&thread, vec![line(NotificationSource::Fallback)])
        .unwrap();
    retry_line(&host, &thread, &run, after, &event)
        .await
        .unwrap();
    let lines = host.store().read_after(&thread, after).unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].event, line(NotificationSource::Fallback));

    // A separate result owed to a later input can still be retried.
    let next = lines[0].seq;
    retry_line(&host, &thread, &run, next, &event)
        .await
        .unwrap();
    let later = host.store().read_after(&thread, next).unwrap();
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].event, event);
}

/// A queued message whose guard is waiting (no run yet), as [watch] leaves it.
fn queued_guard(host: &Host, thread: &ThreadId, input: &InputId) -> Pending {
    let pending = Pending {
        thread: thread.clone(),
        accepted: Instant::now(),
        run: None,
        receipt: None,
        covered: false,
        lang: ReceiptLang::En,
    };
    host.bot_services()
        .guards
        .lock()
        .unwrap()
        .pending
        .insert(input.clone(), pending.clone());
    pending
}

/// A person's message waiting in the queue (no run).
fn queued(input: &InputId) -> LogEvent {
    LogEvent::InputAccepted(goat2_contracts::InputAccepted {
        input_id: input.clone(),
        from: goat2_contracts::InputSource::User,
        mode: goat2_contracts::InputMode::Followup,
        text: "and another thing".into(),
        attachments: vec![],
        context_records: vec![],
        client_request_id: format!("cid-{input}"),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    })
}

fn cancel(input: &InputId) -> LogEvent {
    LogEvent::InputChanged(goat2_contracts::InputChanged {
        input_id: input.clone(),
        text: None,
        mode: None,
        cancelled: Some(true),
        position: None,
        starts_run: None,
    })
}

fn host_lines(host: &Host, thread: &ThreadId) -> Vec<String> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::UserNotified(n) => Some(n.text),
            _ => None,
        })
        .collect()
}

async fn started_host() -> (tempfile::TempDir, Host, goat2_contracts::BotProfile) {
    let (dir, host) = test_host();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let bot = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap();
    (dir, host, bot)
}

/// A channel conversation of a bot (Telegram here) guards a person's message like the session:
/// its cancel ends the guard too.
#[tokio::test]
async fn a_cancel_in_a_channel_conversation_ends_its_guard() {
    let (_dir, host, bot) = started_host().await;
    let thread = ThreadId::new(format!(
        "{}c1",
        goat2_contracts::TELEGRAM_CONVERSATION_THREAD_PREFIX
    ));
    host.store()
        .create(
            &thread,
            goat2_contracts::ThreadCreated {
                kind: goat2_contracts::ThreadKind::Bot,
                bot_id: Some(bot.bot_id.clone()),
                ..crate::test_store::created()
            },
        )
        .unwrap();
    let input = InputId::new("queued-in-channel");
    host.append(&thread, vec![queued(&input)]).unwrap();
    let snapshot = queued_guard(&host, &thread, &input);
    host.append(&thread, vec![cancel(&input)]).unwrap();
    assert_eq!(
        commit(&host, &snapshot, &input, Source::Fallback, "line".into()),
        Committed::Cancelled
    );
    assert!(host_lines(&host, &thread).is_empty());
}

/// The guard's line and the cancel race for the thread's publication order: the cancel holds it
/// while the guard reaches its write. The line is decided inside that order, so it never lands
/// after the cancel.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_published_while_the_line_waits_ends_the_guard() {
    let (_dir, host, bot) = started_host().await;
    let thread = bot.session_thread_id.clone();
    let input = InputId::new("queued-racing");
    host.append(&thread, vec![queued(&input)]).unwrap();
    let snapshot = queued_guard(&host, &thread, &input);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let canceller = {
        let (host, thread, input) = (host.clone(), thread.clone(), input.clone());
        tokio::task::spawn_blocking(move || {
            host.append_decided(&thread, |_| {
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
                vec![cancel(&input)]
            })
            .unwrap()
        })
    };
    entered_rx.recv().unwrap();
    let guard = {
        let (host, input) = (host.clone(), input.clone());
        tokio::task::spawn_blocking(move || {
            commit(&host, &snapshot, &input, Source::Fallback, "line".into())
        })
    };
    // discipline-allow: test-fixed-sleep lets the guard reach the publication order the cancel holds; too short only lets the old code pass, it never fails the fix
    std::thread::sleep(Duration::from_millis(300));
    release_tx.send(()).unwrap();
    canceller.await.unwrap();
    // Cancelled when the guard reached the order first; Stale when the observer task ended the
    // guard first. Never a written line.
    let result = guard.await.unwrap();
    assert!(
        matches!(result, Committed::Cancelled | Committed::Stale),
        "{result:?}"
    );
    assert!(host_lines(&host, &thread).is_empty());
}

#[tokio::test]
async fn stranded_input_does_not_get_queued_fallback() {
    let (_dir, host, bot) = started_host().await;
    let thread = bot.session_thread_id;
    let input = InputId::new("stranded-guard");
    host.append(&thread, vec![queued(&input)]).unwrap();
    queued_guard(&host, &thread, &input);
    assert!(matches!(check(&host, &input).await, Checked::Later));
    assert!(host_lines(&host, &thread).is_empty());
    tokio::select! {
        biased;
        () = fixed(&host, &input) => panic!("guard stopped before the input bound"),
        () = std::future::ready(()) => {}
    }
    assert!(host_lines(&host, &thread).is_empty());
    // A stale runtime row must not win over the durable run end.
    host.runtime_update(&thread, |rt| rt.active_run = Some(RunId::new("other-run")));
    assert!(matches!(check(&host, &input).await, Checked::Later));
    assert!(host_lines(&host, &thread).is_empty());
    let first = InputId::new("first");
    host.append(
        &thread,
        vec![
            queued(&first),
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: RunId::new("other-run"),
                input_ids: vec![first.clone()],
                generation: 1,
                engine_ref: None,
            }),
        ],
    )
    .unwrap();
    queued_guard(&host, &thread, &first);
    assert!(matches!(check(&host, &first).await, Checked::Later));
    assert!(host_lines(&host, &thread).is_empty());
    // A steer overtakes the queued snapshot before the guard publishes its line.
    let steer = InputId::new("steering");
    host.append(&thread, vec![queued(&steer)]).unwrap();
    let pending = queued_guard(&host, &thread, &steer);
    let at = queued_at(&host, &thread, &steer).unwrap();
    host.append(
        &thread,
        vec![LogEvent::InputSteering(goat2_contracts::InputSteering {
            run_id: RunId::new("other-run"),
            input_id: steer.clone(),
        })],
    )
    .unwrap();
    assert_eq!(
        commit_at(
            &host,
            &pending,
            &steer,
            Source::Fallback,
            "stale".into(),
            Some(at)
        ),
        Committed::Stale
    );
    assert!(matches!(check(&host, &steer).await, Checked::Later));
    assert!(host_lines(&host, &thread).is_empty());
    assert!(matches!(check(&host, &input).await, Checked::Done));
    assert!(
        host_lines(&host, &thread)
            .iter()
            .any(|line| line.contains("before it"))
    );
}

/// Bug report 2026-12-18 (bot-host-noreply-harden): the agent ended its turn with NO_REPLY and
/// went on writing its template of the next prompt (GOAT's watchdog wake inside
/// <USER_REQUEST>). That is no answer: it never reaches the person and the worker's own report
/// still goes out.
const LEAKED_NO_REPLY: &str = "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH] Your worker for \"x\" (thr_1) stopped at 2026-12-18T01:02:03Z without reporting a result. Treat that work as failed: read its log, then retry it or tell the person.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-18T10:02:03+09:00.\n</ADDITIONAL_METADATA>";

#[test]
fn a_no_reply_with_a_leaked_prompt_echo_is_no_answer() {
    let (_dir, host) = test_host();
    let input = InputId::new("wake");
    let run = RunId::new("run");
    insert_test_report(&host, &input, &run);
    run_finished(
        &host,
        &ThreadId::new("thread"),
        &run,
        &RunOutcome::Completed,
        LEAKED_NO_REPLY,
    );
    assert!(is_held(&host, &input));
}

#[test]
fn answer_text_never_carries_a_leaked_prompt_echo() {
    assert_eq!(answer_text(None, LEAKED_NO_REPLY), "");
    assert_eq!(
        answer_text(Some("Checking."), "Checking. \u{60}NO_REPLY\u{60}"),
        ""
    );
    assert_eq!(
        answer_text(
            None,
            "The PR is open.\n\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH] x\n</USER_REQUEST>"
        ),
        "The PR is open."
    );
    for answer in [
        "The user asked for a summary. Done.",
        "NO_REPLY\nActually, the build passed.",
    ] {
        assert_eq!(answer_text(None, answer), answer);
    }
}

/// An answer settles other held results only when its run read a worker's report: a wake of the
/// host, another bot or a routine can be about anything.
#[tokio::test]
async fn only_an_answer_to_a_workers_report_settles_what_else_is_held() {
    let (_dir, host) = test_host();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let thread = (host.bots_snapshot().into_iter())
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap()
        .session_thread_id;
    let held_input = InputId::new("held");
    insert_test_report(&host, &held_input, &RunId::new("earlier"));
    held_results::with_held(&host, |b| {
        b.held[0].thread_id = thread.clone();
        b.held[0].reported_at_ms = chrono::Utc::now().timestamp_millis();
        (true, ())
    });
    let child = goat2_contracts::InputSource::Child {
        thread_id: ThreadId::new("remote-worker"),
    };
    for (name, from, left) in [
        ("system", goat2_contracts::InputSource::System, 1),
        ("report", child, 0),
    ] {
        let (input, run) = (InputId::new(name), RunId::new(name));
        host.append(
            &thread,
            vec![
                LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                    input_id: input.clone(),
                    from,
                    mode: goat2_contracts::InputMode::Followup,
                    text: "wake".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: name.into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: None,
                    source: None,
                    request_hash: None,
                    starts_run: true,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                }),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![input],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: run.clone(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
        run_finished(
            &host,
            &thread,
            &run,
            &RunOutcome::Completed,
            "Here is the answer.",
        );
        assert_eq!(held_results::held(&host, &thread).len(), left, "{name}");
    }
    host.shutdown().await;
}

#[tokio::test]
async fn silent_bot_item_cannot_become_the_first_ack() {
    let (_dir, host) = test_host();
    let run = RunId::new("run");
    host.bot_services()
        .guards
        .lock()
        .unwrap()
        .runs
        .insert(run.clone(), RunState::default());
    for text in ["`NO_REPLY`", "HEARTBEAT_OK", "Checking the build"] {
        observe(
            &host,
            Seen::Message {
                run: run.clone(),
                text: text.into(),
            },
        )
        .await;
    }
    let guards = host.bot_services().guards.lock().unwrap();
    assert_eq!(
        guards.runs[&run].first_message.as_deref(),
        Some("Checking the build")
    );
}
