//! Live tool rows, subagents, workflows with their children, and provider retries.

use goat2_contracts::TurnItemStatus;
use goat2_engine_api::ProgramStatus;

use super::*;

#[tokio::test]
async fn running_tools_are_shown_before_they_finish() {
    let running =
        |id: &str, kind: &str, extra: Value| item("item/started", id, kind, "inProgress", 1, extra);
    let command = format!("{{\"command\":\"deploy {SECRET}\"}}");
    let fixture = Fixture::new(json!({ "after": { "turn/start": [[
        running("shell", "toolCall", json!({ "tool": "bash", "args": command })),
        running("typed", "userShell", json!({ "commandText": "pwd" })),
        running("edit", "toolCall", json!({ "tool": "edit", "args": "{\"path\":\"a.txt\"}" })),
        running("todo", "toolCall", json!({ "tool": "write_todos" })),
        running("text", "agentMessage", json!({ "text": "" })),
        item("item/completed", "shell", "toolCall", "completed", 2,
            json!({ "tool": "bash", "args": command, "visibleOutput": "done" })),
        completed(),
    ]] } }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    let turn = start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    let events = until(&mut handle, finished).await;
    let started: Vec<_> = events.iter().filter_map(started_item).collect();
    let ids: Vec<_> = started
        .iter()
        .map(|item| item.id.as_str().to_string())
        .collect();
    assert_eq!(
        ids,
        ["shell", "typed", "edit"].map(|id| format!("{turn}:{id}"))
    );
    for item in &started {
        assert_eq!(item.status, TurnItemStatus::Running);
        assert!(item.started_at.is_some() && item.completed_at.is_none());
    }
    match &started[0].body {
        TurnItemBody::CommandExecution {
            input,
            output,
            output_omitted,
            ..
        } => {
            assert!(
                input.contains("deploy") && !input.contains(SECRET),
                "{input}"
            );
            assert_eq!((output, output_omitted), (&None, &None));
        }
        other => panic!("{other:?}"),
    }
    let position = |found: &dyn Fn(&EngineEvent) -> bool| events.iter().position(found).unwrap();
    let is_shell = |item: &TurnItem| item.id.as_str().ends_with(":shell");
    assert!(
        position(&|e| started_item(e).is_some_and(is_shell))
            < position(&|e| completed_item(e).is_some_and(is_shell))
    );
    handle.session.shutdown().await;
}

fn child(id: &str, attempt: u32, status: &str, extra: Value) -> Value {
    let mut child = json!({ "childId": id, "attempt": attempt, "status": status, "label": format!("Label {id}") });
    child
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    child
}

#[tokio::test]
async fn a_workflow_and_its_children_are_live_subagents_beyond_their_turn() {
    let workflow = |method: &str, status: &str, revision: u32, children: Value, extra: Value| {
        let mut fields =
            json!({ "workflowRunId": "run", "entryId": "review", "children": children });
        fields
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        item(method, "flow", "workflow", status, revision, fields)
    };
    let fixture = Fixture::new(json!({ "after": {
        "turn/start": [[
            workflow("item/started", "inProgress", 1, json!([child("a", 1, "running", json!({}))]), json!({})),
            workflow("item/updated", "inProgress", 2, json!([
                child("a", 1, "completed", json!({ "terminal": "completed" })),
                child("b", 1, "completed", json!({ "terminal": "completed", "failureKind": "tool_error", "failureReason": "no disk" })),
                child("b", 2, "running", json!({ "phase": "retry" })),
            ]), json!({})),
            completed(),
        ]],
        "session/setApprovalMode": [[
            workflow("item/completed", "completed", 3, json!([
                child("a", 1, "completed", json!({ "terminal": "completed" })),
                child("b", 1, "completed", json!({ "terminal": "completed", "failureKind": "tool_error" })),
                child("b", 2, "completed", json!({ "terminal": "completed" })),
            ]), json!({ "finalSummary": "all reviewed" })),
        ]],
    } }));
    let mut handle = fixture.start(RuntimeMode::ApprovalRequired).await;
    let turn = start_turn(&handle, "go", RuntimeMode::ApprovalRequired).await;
    let events = until(&mut handle, finished).await;

    let started: Vec<_> = events
        .iter()
        .filter_map(started_item)
        .filter_map(subagent_id)
        .collect();
    assert_eq!(started, ["run", "run:a:1", "run:b:2"]);
    let done: Vec<_> = events
        .iter()
        .filter_map(completed_item)
        .map(|item| (subagent_id(item).unwrap(), item.status.clone()))
        .collect();
    assert_eq!(
        done,
        [
            ("run:a:1", TurnItemStatus::Completed),
            ("run:b:1", TurnItemStatus::Failed)
        ],
        "the workflow and its running child stay open"
    );
    let child_item = events.iter().filter_map(started_item).nth(1).unwrap();
    assert_eq!(
        child_item.parent_item_id.as_ref().unwrap().as_str(),
        format!("{turn}:flow")
    );
    let updates: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                title,
                ..
            } => Some((subagent_id.as_str(), status.clone(), title.as_deref())),
            _ => None,
        })
        .collect();
    assert!(
        updates.contains(&("run", TurnItemStatus::Running, Some("review"))),
        "{updates:?}"
    );
    assert!(
        updates.contains(&("run:b:2", TurnItemStatus::Running, Some("Label b"))),
        "{updates:?}"
    );
    assert!(handle.session.has_pending_background_work());

    handle
        .session
        .set_config(&settings(RuntimeMode::Auto))
        .await
        .unwrap();
    let late = until(&mut handle, |e| {
        completed_item(e).is_some_and(|item| subagent_id(item) == Some("run"))
    })
    .await;
    let finished_ids: Vec<_> = late
        .iter()
        .filter_map(completed_item)
        .filter_map(subagent_id)
        .collect();
    assert_eq!(finished_ids, ["run:b:2", "run"], "each once");
    match late.last().unwrap() {
        EngineEvent::ItemCompleted { turn_id, item, .. } => {
            assert_eq!(*turn_id, turn, "filed under the turn that started it");
            assert!(
                matches!(&item.body, TurnItemBody::Subagent { result: Some(r), .. } if r == "all reviewed")
            );
        }
        _ => unreachable!(),
    }
    assert!(!handle.session.has_pending_background_work());
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_refused_start_keeps_the_end_of_an_earlier_agent() {
    let agent = |method: &str, status: &str, revision: u32| {
        let mut frame = item(
            method,
            "agent",
            "subagent",
            status,
            revision,
            json!({ "subagentId": "s" }),
        );
        // Named by its own turn, never by the one being refused.
        frame["params"].as_object_mut().unwrap().remove("turnId");
        frame["params"]["item"]["turnId"] = json!("earlier");
        frame
    };
    let fixture = Fixture::new(json!({
        // The end of the agent arrives while the second start waits for its answer.
        "before": { "turn/start": [[], [agent("item/completed", "completed", 2)]] },
        "after": { "turn/start": [[item("item/started", "agent", "subagent", "inProgress", 1, json!({ "subagentId": "s" })), completed()]] },
        "refuse": { "turn/start": 1 },
    }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    let first = start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    until(&mut handle, finished).await;
    assert_eq!(handle.session.program_status(), ProgramStatus::Unknown);
    let refused = handle
        .session
        .start_turn(input("next"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(refused, TurnStartResult::Declined { .. }),
        "{refused:?}"
    );
    let events = until(&mut handle, |e| completed_item(e).is_some()).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::ItemCompleted { turn_id, .. }) if *turn_id == first)
    );
    assert!(!handle.session.has_pending_background_work());
    assert_eq!(handle.session.program_status(), ProgramStatus::Current);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_subagent_still_running_at_exit_is_closed_as_cancelled() {
    let fixture = Fixture::new(json!({ "after": { "turn/start": [[
        item("item/started", "agent", "subagent", "inProgress", 1, json!({ "subagentId": "s", "objective": "look" })),
        completed(),
    ]] } }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    let events = until(&mut handle, finished).await;
    assert!(
        events.iter().filter_map(completed_item).next().is_none(),
        "{events:#?}"
    );
    handle.session.shutdown().await;
    let events = until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    let item = events.iter().find_map(completed_item).unwrap();
    assert_eq!(item.status, TurnItemStatus::Cancelled);
}

#[tokio::test]
async fn a_provider_retry_is_reported_at_once_and_without_provider_text() {
    let retry = |method: &str, attempt: u32, extra: Value| {
        let mut fields = json!({
            "attempt": attempt, "nextAttempt": attempt + 1, "maxAttempts": 4, "retryDelayMs": 1500,
        });
        fields
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        frame(method, fields)
    };
    let fixture = Fixture::new(json!({ "after": { "turn/start": [[
        retry("turn/retryScheduled", 1, json!({ "reason": format!("key {SECRET} refused"), "httpStatus": 503 })),
        retry("turn/modelRetryScheduled", 2, json!({ "errorKind": "server_error" })),
    ]], "turn/steer": [[completed()]] } }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    let turn = start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    // The turn is still open: the retries must not wait for its end.
    let mut seen = 0;
    let events = loop {
        let mut events = until(&mut handle, |e| {
            matches!(e, EngineEvent::ProviderRetry { .. })
        })
        .await;
        seen += 1;
        if seen == 2 {
            break events.pop().unwrap();
        }
        let Some(EngineEvent::ProviderRetry {
            turn_id,
            failure,
            retry,
        }) = events.last()
        else {
            unreachable!()
        };
        assert_eq!(*turn_id, turn);
        assert_eq!(
            (retry.attempt, retry.max_attempts, retry.retry_delay_ms),
            (1, Some(3), Some(1500))
        );
        assert!(failure.message.contains("503") && !failure.message.contains(SECRET));
        assert_eq!(failure.retryable, Some(true));
    };
    let EngineEvent::ProviderRetry { failure, retry, .. } = events else {
        unreachable!()
    };
    assert_eq!(retry.attempt, 2);
    assert_eq!(failure.code.as_deref(), Some("server_error"));
    handle.session.steer(&turn, input("more")).await;
    let rest = until(&mut handle, finished).await;
    assert!(
        rest.iter().filter_map(completed_item).next().is_none(),
        "the host files the retry row"
    );
    handle.session.shutdown().await;
}
