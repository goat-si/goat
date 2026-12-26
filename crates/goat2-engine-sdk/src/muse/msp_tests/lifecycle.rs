//! Exit, idle protection, forced stop, program identity and `TurnStarted`.

#[cfg(unix)]
use goat2_engine_api::{ProgramStatus, TurnOutcome};

use super::*;

#[tokio::test]
async fn turn_started_names_the_run_before_the_turns_first_event() {
    let fixture = Fixture::new(json!({ "after": { "turn/start": [[
        item("item/completed", "m", "agentMessage", "completed", 1, json!({ "text": "hi" })),
        completed(),
    ]] } }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    assert!(handle.session.reports_turn_started());
    let turn_id = start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    let events = until(&mut handle, finished).await;
    match &events[0] {
        EngineEvent::TurnStarted { run_id, turn } => {
            assert_eq!(run_id.as_str(), "run-1");
            assert_eq!(turn.id, turn_id);
        }
        other => panic!("first event: {other:?}"),
    }
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, EngineEvent::TurnStarted { .. }))
            .count(),
        1
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_exited_session_says_so_and_holds_no_work() {
    let fixture = Fixture::new(json!({ "after": { "turn/start": [[{ "exit": true }]] } }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    assert!(!handle.session.is_exited());
    let _ = handle
        .session
        .start_turn(input("go"), &settings(RuntimeMode::FullAccess))
        .await;
    until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert!(handle.session.is_exited());
    assert!(!handle.session.has_pending_background_work());

    let fixture = Fixture::new(json!({}));
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    handle.session.shutdown().await;
    assert!(handle.session.is_exited());
}

#[tokio::test]
async fn a_running_turn_an_open_request_and_a_held_wake_are_pending_work() {
    let approval = json!({
        "turnId": "background", "approvalId": "a", "subagentOrigin": {},
        "subject": { "kind": "shell", "command": "ls" },
        "availableChoices": [{ "choiceId": "yes", "decision": "approved", "scope": "once" }],
    });
    let fixture = Fixture::new(json!({ "after": {
        "turn/start": [[], [completed(), frame("turn/started", json!({ "turnId": "wake" }))]],
        "turn/interrupt": [[frame("approval/requested", approval)]],
        "approval/decide": [[frame("approval/resolved", json!({ "turnId": "background", "approvalId": "a" }))]],
    } }));
    let mode = RuntimeMode::ApprovalRequired;
    let mut handle = fixture.start(mode.clone()).await;
    assert!(!handle.session.has_pending_background_work());
    let turn = start_turn(&handle, "go", mode.clone()).await;
    assert!(
        handle.session.has_pending_background_work(),
        "a running turn"
    );
    handle.session.interrupt(&turn).await.unwrap();
    let opened = until(&mut handle, |e| {
        matches!(e, EngineEvent::SessionRequestOpened { .. })
    })
    .await;
    assert!(handle.session.has_pending_background_work(), "a request");
    let Some(EngineEvent::SessionRequestOpened { key, .. }) = opened.last() else {
        unreachable!()
    };
    let answer = goat2_engine_api::RequestAnswer {
        outcome: goat2_contracts::RequestOutcome::Accept,
        text: None,
        answers: None,
    };
    handle.session.answer_request(key, answer).await.unwrap();
    until(&mut handle, |e| {
        matches!(e, EngineEvent::RequestClosed { .. })
    })
    .await;
    assert!(!handle.session.has_pending_background_work());

    start_turn(&handle, "again", mode).await;
    until(&mut handle, |e| {
        matches!(e, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    assert!(handle.session.has_pending_background_work(), "a held wake");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn work_left_running_by_the_foreground_protects_the_process_until_it_ends() {
    let tool = |status: &str, revision: u32, extra: Value| {
        let method = if status == "inProgress" {
            "item/updated"
        } else {
            "item/completed"
        };
        item(method, "tool", "toolCall", status, revision, extra)
    };
    for (extra, foreground_completed, terminal) in [
        (json!({ "background": true }), false, "completed"),
        (json!({ "background": true }), false, "failed"),
        (json!({}), true, "completed"),
    ] {
        let mut first = vec![tool("inProgress", 1, extra)];
        if foreground_completed {
            first.push(frame(
                "turn/foregroundCompleted",
                json!({ "blockingAgents": ["reminder"] }),
            ));
        }
        first.push(frame("turn/completed", json!({ "terminal": terminal })));
        let fixture = Fixture::new(json!({ "after": {
            "turn/start": [first],
            "session/setApprovalMode": [[
                tool("completed", 2, json!({})),
                frame("session/contextUsage", json!({ "usedTokens": 1 })),
            ]],
        } }));
        let mut handle = fixture.start(RuntimeMode::ApprovalRequired).await;
        let turn = start_turn(&handle, "go", RuntimeMode::ApprovalRequired).await;
        let events = until(&mut handle, finished).await;
        let tool_row = |item: &TurnItem| item.id.as_str().ends_with(":tool");
        assert!(!events.iter().filter_map(completed_item).any(tool_row));
        assert!(handle.session.has_pending_background_work());
        handle
            .session
            .set_config(&settings(RuntimeMode::AutoAcceptEdits))
            .await
            .unwrap();
        let late = until(&mut handle, |e| matches!(e, EngineEvent::TokenUsage { .. })).await;
        let ended: Vec<_> = late
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { turn_id, .. } => Some(turn_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(ended, [turn], "its row is filed once, when it ends");
        assert!(!handle.session.has_pending_background_work());
        handle.session.shutdown().await;
    }
}

/// The fake answered the handshake, so it runs before the bound is measured.
#[cfg(unix)]
#[tokio::test]
async fn a_forced_stop_kills_a_stuck_host_without_the_drain() {
    let fixture = Fixture::new(json!({ "ignoreEof": true, "ignoreTerm": true }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    let group = handle.session.process_group_id().unwrap();
    let began = std::time::Instant::now();
    handle.session.force_shutdown("stopped by the person").await;
    let took = began.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(
        took >= Duration::from_millis(250),
        "TERM gets its grace: {took:?}"
    );
    // SAFETY: signal 0 only checks whether the group exists.
    assert_eq!(unsafe { libc::kill(-group, 0) }, -1);
    assert!(handle.session.is_exited());
    let events = until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        }
    )));
    assert_eq!(
        events.last(),
        Some(&EngineEvent::Exited {
            reason: "stopped by the person".into()
        })
    );
    handle.session.force_shutdown("again").await;
    handle.session.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_forced_stop_cuts_a_running_graceful_stop_short() {
    let fixture = Fixture::new(json!({ "ignoreEof": true }));
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    let began = std::time::Instant::now();
    tokio::join!(handle.session.shutdown(), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        handle.session.force_shutdown("now").await;
    });
    assert!(
        began.elapsed() < Duration::from_secs(3),
        "{:?}",
        began.elapsed()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_replaced_cli_makes_the_running_session_stale() {
    let mut fixture = Fixture::new(json!({}));
    let link = fixture.root.join("muse");
    std::os::unix::fs::symlink(fake_muse(), &link).unwrap();
    fixture.binary = link.clone();
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    let program = handle.session.running_program().unwrap();
    assert_eq!(program.path, link.to_string_lossy());
    assert_eq!(program.version.as_deref(), Some("1.4.6"));
    assert_eq!(handle.session.program_status(), ProgramStatus::Current);

    std::fs::remove_file(&link).unwrap();
    assert_eq!(handle.session.program_status(), ProgramStatus::Unknown);
    let other = fixture.root.join("muse-next");
    std::fs::copy(fake_muse(), &other).unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    assert_eq!(handle.session.program_status(), ProgramStatus::Stale);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_abandoned_start_never_leaves_the_session_busy() {
    let fixture =
        Fixture::new(json!({ "delayMs": { "session/setModel": 200, "turn/start": 200 } }));
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    let abandon = async |settings: TurnSettings, method: &str| {
        let sent = async {
            while fixture.frames(method).is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            started = handle.session.start_turn(input("go"), &settings) => panic!("too early: {started:?}"),
            sent = tokio::time::timeout(WAIT, sent) => sent.unwrap(),
        }
        assert!(!handle.session.has_pending_background_work(), "{method}");
    };
    // Nothing of the turn went out yet: the next start runs.
    let mut other = settings(RuntimeMode::FullAccess);
    other.model_selection = model("muse-b");
    abandon(other, "session/setModel").await;
    start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    handle.session.shutdown().await;

    // The turn went out: whether it runs is unknown, and it is never sent twice.
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    let sent = fixture.frames("turn/start").len();
    let same = settings(RuntimeMode::FullAccess);
    let start = handle.session.start_turn(input("go"), &same);
    tokio::select! {
        started = start => panic!("too early: {started:?}"),
        () = async {
            while fixture.frames("turn/start").len() == sent {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        } => {}
    }
    assert!(!handle.session.has_pending_background_work());
    let again = handle
        .session
        .start_turn(input("go"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(again, TurnStartResult::Declined { .. }),
        "{again:?}"
    );
    handle.session.shutdown().await;
}
