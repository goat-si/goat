//! `/compact`, native fork, lazy reads and the probe's usage.

use goat2_contracts::{EngineDriver, EngineItemLocator, EngineRef, EngineTurnRef};
use goat2_engine_api::{EngineError, NativeForkSpec, ProbeOptions, ProbeUsageUpdate, TurnOutcome};

use super::*;

fn compaction(outcome: &str, status: &str, extra: Value) -> Value {
    let mut fields = json!({ "turnId": null, "trigger": "manual", "outcome": outcome });
    fields
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let mut frame = item("item/completed", "compact", "compaction", status, 1, fields);
    frame["params"].as_object_mut().unwrap().remove("turnId");
    frame
}

#[tokio::test]
async fn compact_runs_muses_own_compaction_and_never_a_prompt() {
    for (outcome, status, expected) in [
        ("compacted", "completed", TurnOutcome::Done),
        (
            "failed",
            "failed",
            TurnOutcome::Failed {
                reason: "Muse could not compact the conversation".into(),
            },
        ),
    ] {
        let fixture = Fixture::new(json!({
            "results": { "session/compact": { "status": "accepted" } },
            "after": { "session/compact": [[
                item("item/started", "compact", "compaction", "inProgress", 1, json!({ "turnId": null })),
                compaction(outcome, status, json!({ "revision": 2, "reason": "summarizer_failed" })),
            ]] },
        }));
        let mut handle = fixture.start(RuntimeMode::FullAccess).await;
        let turn = start_turn(&handle, " /compact\n", RuntimeMode::FullAccess).await;
        let events = until(&mut handle, finished).await;
        assert!(matches!(&events[0], EngineEvent::TurnStarted { turn: t, .. } if t.id == turn));
        let row = events.iter().find_map(completed_item).unwrap();
        assert!(
            matches!(row.body, TurnItemBody::Compaction { .. }),
            "{row:?}"
        );
        assert_eq!(
            events.last(),
            Some(&EngineEvent::TurnFinished {
                turn_id: turn,
                outcome: expected
            })
        );
        assert_eq!(fixture.frames("session/compact").len(), 1);
        assert!(fixture.frames("turn/start").is_empty());
        assert!(!handle.session.has_pending_background_work());
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn compact_with_nothing_to_do_finishes_and_a_refusal_is_declined() {
    let fixture = Fixture::new(json!({ "results": { "session/compact": {
        "status": "noop", "reason": "no_compactable_history",
    } } }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    start_turn(&handle, "/compact", RuntimeMode::FullAccess).await;
    let events = until(&mut handle, finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    // A message about the command is an ordinary prompt.
    start_turn(&handle, "/compact is slow, why?", RuntimeMode::FullAccess).await;
    assert_eq!(fixture.frames("session/compact").len(), 1);
    assert_eq!(fixture.frames("turn/start").len(), 1);
    handle.session.shutdown().await;

    let fixture = Fixture::new(json!({ "errors": { "session/compact": "commandRejected" } }));
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    let refused = handle
        .session
        .start_turn(input("/compact"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(refused, TurnStartResult::Declined { .. }),
        "{refused:?}"
    );
    start_turn(&handle, "go on", RuntimeMode::FullAccess).await;
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_running_compaction_can_be_stopped_and_leaves_a_wake_alone() {
    let fixture = Fixture::new(json!({
        "results": { "session/compact": { "status": "accepted" } },
        "after": { "session/compact": [[frame("turn/started", json!({ "turnId": "wake" }))]] },
    }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    let turn = start_turn(&handle, "/compact", RuntimeMode::FullAccess).await;
    until(&mut handle, |e| {
        matches!(e, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    handle.session.interrupt(&turn).await.unwrap();
    let events = until(&mut handle, finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    assert!(fixture.frames("turn/interrupt").is_empty());
    assert!(!handle.session.is_exited());
    handle.session.shutdown().await;
}

fn fork_spec(fixture: &Fixture, turn: Option<&str>) -> NativeForkSpec {
    NativeForkSpec {
        request_id: "request".into(),
        source: EngineRef {
            driver: EngineDriver::Muse,
            id: "source".into(),
        },
        source_turn: turn.map(|id| EngineTurnRef {
            driver: EngineDriver::Muse,
            id: id.into(),
        }),
        target_thread_id: ThreadId::from("target"),
        target_engine: fixture.engine(RuntimeMode::ApprovalRequired),
        target_instance: fixture.target(),
    }
}

#[tokio::test]
async fn fork_copies_the_session_through_the_chosen_turn() {
    let capabilities = MuseFactory::new().capabilities();
    assert!(capabilities.threads.can_fork_thread && capabilities.threads.can_fork_from_turn);
    let fixture = Fixture::new(
        json!({ "results": { "session/fork": { "session": { "sessionId": "forked" } } } }),
    );
    for turn in [None, Some("turn-7")] {
        let forked = MuseFactory::new()
            .fork(fork_spec(&fixture, turn))
            .await
            .unwrap();
        assert_eq!(
            forked,
            EngineRef {
                driver: EngineDriver::Muse,
                id: "forked".into()
            }
        );
    }
    let frames = fixture.frames("session/fork");
    assert_eq!(
        (&frames[0]["sessionId"], &frames[0]["excludeItems"]),
        (&json!("source"), &json!(true))
    );
    assert!(frames[0].get("cutPoint").is_none());
    assert_eq!(frames[1]["cutPoint"], json!({ "lastTurnId": "turn-7" }));
    assert!(fixture.frames("turn/start").is_empty() && fixture.frames("session/start").is_empty());
}

#[tokio::test]
async fn a_fork_falls_back_only_when_no_session_can_exist() {
    for (scenario, safe) in [
        (
            json!({ "errors": { "session/fork": "forkBoundaryInvalid" } }),
            true,
        ),
        (
            json!({ "errors": { "session/fork": "sessionInUse" } }),
            true,
        ),
        (json!({ "errors": { "session/fork": "internal" } }), false),
        (
            json!({ "results": { "session/fork": { "session": { "sessionId": "source" } } } }),
            false,
        ),
    ] {
        let fixture = Fixture::new(scenario.clone());
        let error = MuseFactory::new()
            .fork(fork_spec(&fixture, Some("t")))
            .await
            .unwrap_err();
        assert_eq!(
            matches!(error, EngineError::Unsupported(_)),
            safe,
            "{scenario}: {error:?}"
        );
    }
    let fixture = Fixture::new(json!({}));
    let mut foreign = fork_spec(&fixture, None);
    foreign.source.driver = EngineDriver::Codex;
    assert!(matches!(
        MuseFactory::new().fork(foreign).await,
        Err(EngineError::Unsupported(_))
    ));
    assert!(fixture.frames("initialize").is_empty());
}

fn output_ref(id: &str, bytes: usize) -> Value {
    json!({ "id": id, "kind": "tool_output", "uri": "muse://x", "byteLen": bytes, "availability": "available" })
}

fn page(content: &str, offset: usize, eof: bool) -> Value {
    json!({
        "content": content, "encoding": "utf8", "mediaType": "text/plain",
        "offsetBytes": offset, "byteLen": content.len(), "eof": eof,
    })
}

#[tokio::test]
async fn stored_output_is_read_in_pages_and_scrubbed() {
    let (head, tail) = SECRET.split_at(6);
    let first = format!("start {head}");
    let second = format!("{tail} end");
    let shell = json!({ "tool": "bash", "args": "{\"command\":\"ls\"}", "outputRef": output_ref("out", 40) });
    let fixture = Fixture::new(json!({
        "results": { "item/readOutput": [page(&first, 0, false), page(&second, first.len(), true)] },
        "after": { "turn/start": [[
            item("item/completed", "shell", "toolCall", "completed", 1, shell),
            completed(),
        ]] },
    }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    let events = until(&mut handle, finished).await;
    let Some(EngineEvent::ItemCompleted {
        item,
        locator: Some(locator),
        ..
    }) = events.iter().find(|e| completed_item(e).is_some())
    else {
        panic!("{events:#?}")
    };
    assert!(
        matches!(
            &item.body,
            TurnItemBody::CommandExecution {
                output: None,
                output_omitted: Some(true),
                ..
            }
        ),
        "output Muse kept but did not show is offered for a later read: {item:?}"
    );
    let read = handle.session.read_item(locator).await.unwrap();
    match &read.body {
        TurnItemBody::CommandExecution {
            input,
            output: Some(output),
            output_omitted,
            ..
        } => {
            assert_eq!(input, "ls");
            assert!(
                output.starts_with("start ") && output.ends_with(" end"),
                "{output}"
            );
            assert!(
                !output.contains(SECRET) && !output.contains(tail),
                "{output}"
            );
            assert_eq!(*output_omitted, None);
        }
        other => panic!("{other:?}"),
    }
    let reads = fixture.frames("item/readOutput");
    assert_eq!(reads.len(), 2);
    assert_eq!(
        (&reads[0]["itemId"], &reads[0]["outputRef"]),
        (&json!("shell"), &json!("out"))
    );
    assert_eq!(reads[1]["offsetBytes"], json!(first.len()));
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_item_from_before_a_resume_is_found_in_muses_history_and_bounds_hold() {
    let old = |id: &str, bytes: usize| {
        json!({
            "itemId": id, "turnId": "old", "kind": "toolCall", "status": "completed", "revision": 1,
            "tool": "search", "args": "{}", "outputRef": output_ref(id, bytes),
        })
    };
    let huge = goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES + 1;
    let fixture = Fixture::new(json!({ "results": {
        "session/read": { "history": { "mode": "inline", "items": [old("kept", 5), old("huge", huge)] } },
        "item/readOutput": page("found", 0, true),
    } }));
    let handle = fixture.start(RuntimeMode::FullAccess).await;
    let locator = |id: &str| EngineItemLocator {
        turn_id: "old".into(),
        item_id: id.into(),
    };
    let read = handle.session.read_item(&locator("kept")).await.unwrap();
    assert_eq!(read.id.as_str(), "old:kept");
    assert!(
        matches!(&read.body, TurnItemBody::DynamicTool { output: Some(o), .. } if *o == json!("found"))
    );
    for id in ["huge", "missing"] {
        let error = handle.session.read_item(&locator(id)).await.unwrap_err();
        assert!(
            matches!(error, EngineError::Unavailable(_)),
            "{id}: {error:?}"
        );
    }
    assert_eq!(
        fixture.frames("item/readOutput").len(),
        1,
        "nothing too large is fetched"
    );
    assert_eq!(
        fixture.frames("session/read")[0]["excludeItems"],
        json!(false)
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_subagents_result_is_read_from_its_item_and_consumed_only_when_missing() {
    let agent = |method: &str, id: &str, status: &str, revision: u32, extra: Value| {
        let mut fields = json!({ "subagentId": format!("s-{id}"), "objective": format!("look {SECRET}"), "durationMs": 1200 });
        fields
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        item(method, id, "subagent", status, revision, fields)
    };
    let result = json!({ "controlStatus": "resultReady", "result": { "summary": "short", "text": "the full answer" } });
    let fixture = Fixture::new(json!({ "after": {
        "turn/start": [[
            agent("item/completed", "done", "completed", 1, result.clone()),
            agent("item/started", "busy", "inProgress", 1, json!({ "controlStatus": "running" })),
            agent("item/completed", "blank", "completed", 1, json!({ "controlStatus": "resultReady", "result": { "summary": "" } })),
            agent("item/started", "ready", "inProgress", 1, json!({ "controlStatus": "resultReady" })),
            completed(),
        ]],
        "subagent/readResult": [[agent("item/updated", "ready", "inProgress", 2, result)]],
    } }));
    let mut handle = fixture.start(RuntimeMode::FullAccess).await;
    let turn = start_turn(&handle, "go", RuntimeMode::FullAccess).await;
    until(&mut handle, finished).await;
    let read = async |id: &str| {
        handle
            .session
            .read_subagent_detail(&format!("{turn}:{id}"))
            .await
            .unwrap()
    };
    let detail = read("done").await.unwrap();
    assert_eq!(detail.result.as_deref(), Some("the full answer"));
    assert_eq!(detail.duration_ms, Some(1200));
    let steps = serde_json::to_string(&detail.activity).unwrap();
    assert!(steps.contains("look") && !steps.contains(SECRET), "{steps}");
    assert!(read("busy").await.is_none());
    assert_eq!(read("blank").await.unwrap().result, None);
    assert!(read("unknown").await.is_none());
    assert!(
        fixture.frames("subagent/readResult").is_empty(),
        "a read never takes a result from the parent"
    );

    let detail = read("ready").await.unwrap();
    assert_eq!(detail.result.as_deref(), Some("the full answer"));
    let _ = read("ready").await;
    let consumed = fixture.frames("subagent/readResult");
    assert_eq!(consumed.len(), 1);
    assert_eq!(consumed[0]["subagentId"], "s-ready");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn the_probe_reads_the_subscription_usage() {
    let models =
        json!({ "providerId": "meta", "models": [{ "providerId": "meta", "modelId": "muse-a" }] });
    let usage = json!({ "usage": {
        "observedAtMs": 1_700_000_000_000u64, "tier": "pro",
        "window": { "usedPercent": 40, "windowDurationMins": 300, "resetsAtMs": 1_700_000_100_000u64 },
        "weekly": { "usedPercent": 10, "resetsAtMs": 1_700_000_200_000u64 },
    } });
    let probe = async |scenario: Value| {
        let fixture = Fixture::new(scenario);
        MuseFactory::new()
            .probe_instance_full(&fixture.target(), &ProbeOptions::default())
            .await
            .unwrap()
    };
    let outcome = probe(json!({ "models": models, "results": { "usage/read": usage } })).await;
    assert_eq!(outcome.probe.models.len(), 1);
    match outcome.usage {
        ProbeUsageUpdate::Snapshot(usage) => {
            assert_eq!(usage.provider_instance_id.as_str(), "muse");
            assert_eq!(usage.windows.len(), 2);
        }
        other => panic!("{other:?}"),
    }
    // Nothing observed yet, and a Muse without the method, both keep what the host knows.
    for scenario in [
        json!({ "models": models, "results": { "usage/read": {} } }),
        json!({ "models": models, "errors": { "usage/read": "methodNotFound" } }),
    ] {
        let outcome = probe(scenario).await;
        assert_eq!(outcome.usage, ProbeUsageUpdate::Unchanged);
        assert_eq!(
            outcome.probe.status,
            goat2_contracts::ServerProviderState::Ready
        );
    }
}
