use super::*;
#[path = "audio.rs"]
mod audio;
use goat2_contracts::ProviderOptionDescriptor;
use goat2_engine_codex::{probe::model_from_codex, runtime::reasoning_effort};

fn model(slug: &str, efforts: &[&str]) -> Value {
    json!({"id":slug,"model":slug,"displayName":slug,"description":"","hidden":false,
        "isDefault":false,"defaultReasoningEffort":"low",
        "supportedReasoningEfforts":efforts.iter().map(|e| json!({"reasoningEffort":e,"description":""})).collect::<Vec<_>>()})
}

fn turn_settings(mode: Option<bool>, effort: &str) -> TurnSettings {
    let mut settings = settings(RuntimeMode::ApprovalRequired);
    let mut options = vec![
        json!({"id":"reasoningEffort","value":effort}),
        json!({"id":"serviceTier","value":"fast"}),
    ];
    if let Some(enabled) = mode {
        options.push(json!({"id":"persistenceMode","value":enabled}));
    }
    settings.model_selection.options = Some(serde_json::from_value(json!(options)).unwrap());
    settings.interaction_mode = goat2_contracts::ProviderInteractionMode::Plan;
    settings
}

#[test]
fn catalog_separates_opt_in_from_ordinary_efforts() {
    for capable in [false, true] {
        let mut steps = vec!["low", "high"];
        if capable {
            steps.push("persistent");
        }
        let listed = model_from_codex(&model(MODEL, &steps)).unwrap();
        let descriptors = listed.capabilities.unwrap().option_descriptors.unwrap();
        let advertised = descriptors.iter().any(|descriptor| {
            matches!(descriptor, ProviderOptionDescriptor::Boolean { id, current_value: None, .. }
                if id == "persistenceMode")
        });
        assert_eq!(advertised, capable);
        let ProviderOptionDescriptor::Select {
            options,
            current_value,
            ..
        } = &descriptors[0]
        else {
            panic!("missing effort choices")
        };
        assert_eq!(
            options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            ["low", "high"]
        );
        assert_eq!(current_value.as_deref(), Some("low"));
    }
}

#[test]
fn explicit_choice_overrides_saved_effort() {
    for (mode, saved, expected) in [
        (Some(true), "high", "persistent"),
        (None, "persistent", "persistent"),
        (Some(false), "high", "high"),
        (Some(false), "persistent", "medium"),
    ] {
        assert_eq!(
            reasoning_effort(&turn_settings(mode, saved).model_selection).as_deref(),
            Some(expected)
        );
    }
}

#[tokio::test]
async fn foreign_turn_cannot_take_a_mode_change_as_a_steer() {
    for (mode, effort) in [
        (Some(true), "low"),
        (Some(false), "low"),
        (None, "persistent"),
    ] {
        let (mut entries, thread) = busy_resume_prefix();
        entries.extend([turns_list(50, &thread), foreign_running(50)]);
        let t = synthetic("foreign-mode", entries);
        let h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
        let result = h
            .session
            .start_turn(input("goat-input-1", "hi"), &turn_settings(mode, effort))
            .await;
        assert!(
            matches!(result, TurnStartResult::RefusedUnowned { .. }),
            "{result:?}"
        );
        finish(h).await;
    }
}

fn prefix() -> (Vec<Entry>, String) {
    let t = basic_with_config(json!({"result":{"config":{}}}), "auto");
    let thread = recorded_thread(&t);
    let entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    (entries, thread)
}

fn verified_prefix() -> (Vec<Entry>, String) {
    let (mut entries, thread) = prefix();
    entries.push(startup_goal_read(&thread, 901));
    entries.push(emit(json!({"id":901,"result":{"goal":null}})));
    (entries, thread)
}

fn list(id: u64, params: Value) -> Entry {
    expect(json!({"id":id,"method":"model/list","params":params}))
}

fn catalog() -> Vec<Entry> {
    vec![
        list(80, json!({})),
        emit(json!({"id":80,"result":{"data":[model("other",&["low"])],"nextCursor":"next"}})),
        list(81, json!({"cursor":"next"})),
        emit(
            json!({"id":81,"result":{"data":[model(MODEL,&["low","persistent"])],"nextCursor":null}}),
        ),
    ]
}

fn start_frames(thread: &str, rpc: u64, effort: &str) -> Vec<Entry> {
    let mut template = basic_turn_start_template(thread);
    template["params"]["serviceTier"] = json!("fast");
    template["params"]["effort"] = json!(effort);
    template["params"]["collaborationMode"] =
        json!({"mode":"plan","settings":{"model":MODEL,"reasoning_effort":effort}});
    template["params"]["input"][0]["text"] = json!("hi");
    let mut entries = later_turn(&template, rpc, thread, &format!("turn-{rpc}"));
    if let Entry::ExpectOutbound { wildcards, .. } = &mut entries[2] {
        *wildcards = vec!["/params/cwd".into()];
    }
    if effort == "persistent" {
        entries.splice(2..2, catalog());
    }
    entries
}

async fn send(h: &EngineHandle, mode: Option<bool>, effort: &str) -> TurnStartResult {
    h.session
        .start_turn(input("goat-input-1", "hi"), &turn_settings(mode, effort))
        .await
}

#[tokio::test]
async fn paged_opt_in_and_explicit_disable_restore_effort_on_the_same_session() {
    for (mode, saved) in [(Some(true), "low"), (None, "persistent")] {
        let (mut entries, thread) = prefix();
        entries.extend(start_frames(&thread, 60, "persistent"));
        entries.push(thread_idle(&thread));
        entries.push(turn_completed(&thread, "turn-60", "completed"));
        entries.extend(start_frames(&thread, 61, "low"));
        entries.push(turn_completed(&thread, "turn-61", "completed"));
        let mut h = start(
            &synthetic("mode-round-trip", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        assert_eq!(accepted(send(&h, mode, saved).await), "turn-60");
        until(&mut h, is_finished).await;
        assert_eq!(accepted(send(&h, Some(false), "low").await), "turn-61");
        until(&mut h, is_finished).await;
        finish(h).await;
    }
}

#[tokio::test]
async fn absent_malformed_or_cyclic_catalog_declines_before_sending() {
    for answer in [
        json!({"result":{"data":[model(MODEL,&["low"]),model("other",&["persistent"])]}}),
        json!({"result":{"data":[model(MODEL,&["persistent"]),{}]}}),
        json!({"error":{"code":-32601,"message":"unavailable"}}),
        json!({"result":{"data":[model(MODEL,&["persistent"])],"nextCursor":"next"}}),
    ] {
        let (mut entries, thread) = prefix();
        entries.extend(start_frames(&thread, 60, "persistent").into_iter().take(5));
        let mut frame = answer;
        frame["id"] = json!(81);
        entries.push(emit(frame));
        let h = start(
            &synthetic("mode-refused", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        let result = send(&h, None, "persistent").await;
        assert!(
            matches!(&result,TurnStartResult::Declined {reason} if reason.contains("persistence mode")),
            "{result:?}"
        );
        finish(h).await;
    }
}

fn interrupt(thread: &str, rpc: u64) -> Entry {
    expect(
        json!({"id":rpc,"method":"turn/interrupt","params":{"threadId":thread,"turnId":"turn-60"}}),
    )
}

#[tokio::test]
async fn pause_requires_a_real_interruption_while_stop_keeps_its_completion_rule() {
    for (pause, status, expected) in [
        (true, "completed", TurnOutcome::Done),
        (true, "interrupted", TurnOutcome::Interrupted),
        (
            true,
            "failed",
            TurnOutcome::Failed {
                reason: "the turn failed".into(),
            },
        ),
        (false, "completed", TurnOutcome::Interrupted),
    ] {
        let (mut entries, thread) = verified_prefix();
        entries.extend(start_frames(&thread, 60, "persistent"));
        entries.push(interrupt(&thread, 90));
        entries.push(turn_completed(&thread, "turn-60", status));
        entries.push(emit(json!({"id":90,"result":{}})));
        let mut h = start(
            &synthetic("pause-finish", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        until(&mut h, |e| {
            matches!(e, EngineEvent::GoalUpdated { goal: None })
        })
        .await;
        let turn = accepted(send(&h, Some(true), "low").await);
        assert!(h.session.pause_persistence("other").await.is_err());
        if pause {
            h.session.pause_persistence(&turn).await.unwrap();
        } else {
            h.session.interrupt(&turn).await.unwrap();
        }
        let events = until(&mut h, is_finished).await;
        assert!(
            matches!(events.last(),Some(EngineEvent::TurnFinished {turn_id,outcome}) if turn_id == &turn && *outcome == expected),
            "{events:?}"
        );
        assert!(h.session.pause_persistence(&turn).await.is_err());
        finish(h).await;
    }
}

#[tokio::test]
async fn refused_pause_leaves_the_turn_controllable() {
    let (mut entries, thread) = verified_prefix();
    entries.extend(start_frames(&thread, 60, "persistent"));
    entries.push(interrupt(&thread, 90));
    entries.push(emit(
        json!({"id":90,"error":{"code":-32600,"message":"refused"}}),
    ));
    entries.push(interrupt(&thread, 91));
    entries.push(emit(json!({"id":91,"result":{}})));
    entries.push(turn_completed(&thread, "turn-60", "interrupted"));
    let mut h = start(
        &synthetic("pause-refused", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    let turn = accepted(send(&h, Some(true), "low").await);
    assert!(h.session.pause_persistence(&turn).await.is_err());
    h.session.pause_persistence(&turn).await.unwrap();
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn foreign_turn_arriving_during_configuration_cannot_take_the_input() {
    for (mode, effort) in [
        (Some(true), "low"),
        (Some(false), "low"),
        (None, "persistent"),
    ] {
        let (mut entries, thread) = prefix();
        let mut frames = start_frames(
            &thread,
            60,
            if mode == Some(false) {
                "low"
            } else {
                "persistent"
            },
        );
        frames.truncate(frames.len() - 3);
        let config = frames.remove(0);
        entries.push(config);
        entries.extend(foreign_started(&thread, "foreign-turn"));
        entries.extend(frames);
        let h = start(
            &synthetic("foreign-during-mode", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        let result = send(&h, mode, effort).await;
        assert!(
            matches!(result, TurnStartResult::RefusedUnowned { .. }),
            "{result:?}"
        );
        finish(h).await;
    }
}

#[tokio::test]
async fn ordinary_turn_or_active_goal_cannot_be_paused_and_stop_still_works() {
    for goal in [false, true] {
        let (mut entries, thread) = verified_prefix();
        entries.extend(start_frames(
            &thread,
            60,
            if goal { "persistent" } else { "low" },
        ));
        if goal {
            entries.push(goal_updated(&thread, "active"));
        }
        entries.push(marker(1));
        if goal {
            entries.extend(goal_pause(89, &thread));
        }
        entries.extend(turn_interrupt(90, &thread, "turn-60"));
        entries.push(turn_completed(&thread, "turn-60", "interrupted"));
        let mut h = start(
            &synthetic("pause-ineligible", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        until(&mut h, |e| {
            matches!(e, EngineEvent::GoalUpdated { goal: None })
        })
        .await;
        let turn = accepted(send(&h, Some(goal), "low").await);
        until_marker(&mut h).await;
        assert!(matches!(
            h.session.pause_persistence(&turn).await,
            Err(goat2_engine_api::EngineError::NotAllowed(_))
        ));
        h.session.interrupt(&turn).await.unwrap();
        until(&mut h, is_finished).await;
        finish(h).await;
    }
}

#[tokio::test]
async fn mismatched_start_reply_never_grants_ownership() {
    for (mode, effort) in [
        (Some(true), "low"),
        (Some(false), "low"),
        (None, "persistent"),
    ] {
        let (mut entries, thread) = prefix();
        let mut frames = start_frames(
            &thread,
            60,
            if mode == Some(false) {
                "low"
            } else {
                "persistent"
            },
        );
        frames.pop();
        let Some(Entry::EmitInbound { frame, .. }) = frames.last_mut() else {
            panic!("missing reply")
        };
        frame["result"]["turn"]["clientTurnId"] = json!("another-run");
        entries.extend(frames);
        let h = start(
            &synthetic("foreign-reply", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        let result = send(&h, mode, effort).await;
        assert!(
            matches!(result, TurnStartResult::Unknown { .. }),
            "{result:?}"
        );
        assert!(h.session.pause_persistence("turn-60").await.is_err());
        finish(h).await;
    }
}

#[tokio::test]
async fn not_started_turn_cannot_be_paused() {
    let (mut entries, thread) = verified_prefix();
    let mut frames = start_frames(&thread, 60, "persistent");
    frames.pop();
    let Some(Entry::EmitInbound { frame, .. }) = frames.last_mut() else {
        panic!("missing reply")
    };
    frame["result"]["turn"]
        .as_object_mut()
        .unwrap()
        .remove("status");
    entries.extend(frames);
    let mut h = start(
        &synthetic("pause-too-soon", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    let turn = accepted(send(&h, Some(true), "low").await);
    assert!(matches!(
        h.session.pause_persistence(&turn).await,
        Err(goat2_engine_api::EngineError::NotAllowed(_))
    ));
    finish(h).await;
}

#[tokio::test]
async fn disconnect_before_interrupt_answer_cannot_confirm_pause() {
    let (mut entries, thread) = verified_prefix();
    entries.extend(start_frames(&thread, 60, "persistent"));
    entries.push(interrupt(&thread, 90));
    entries.push(Entry::RuntimeExit {
        status: goat2_engine_codex::transcript::ExitKind::Error,
        error: None,
    });
    let mut h = start(
        &synthetic("pause-disconnect", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    let turn = accepted(send(&h, Some(true), "low").await);
    assert!(h.session.pause_persistence(&turn).await.is_err());
    let events = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert!(!events.iter().any(is_finished));
    assert!(h.session.pause_persistence(&turn).await.is_err());
}

#[tokio::test]
async fn duplicate_pause_is_refused_while_waiting_for_the_finish() {
    let (mut entries, thread) = verified_prefix();
    entries.extend(start_frames(&thread, 60, "persistent"));
    entries.extend(turn_interrupt(90, &thread, "turn-60"));
    let mut h = start(
        &synthetic("pause-pending", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    let turn = accepted(send(&h, Some(true), "low").await);
    h.session.pause_persistence(&turn).await.unwrap();
    assert!(matches!(
        h.session.pause_persistence(&turn).await,
        Err(goat2_engine_api::EngineError::NotAllowed(_))
    ));
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    finish(h).await;
}

#[tokio::test]
async fn goal_activation_blocks_pause_before_the_goal_is_published() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    let read = entries
        .iter()
        .position(|e| method_of(e) == Some("thread/goal/get"))
        .unwrap();
    entries.splice(
        read..read,
        [
            startup_goal_read(&thread, 901),
            emit(json!({"id":901,"result":{"goal":null}})),
        ],
    );
    let start = entries
        .iter()
        .position(|e| method_of(e) == Some("turn/start"))
        .unwrap();
    let Entry::ExpectOutbound { frame, .. } = &mut entries[start] else {
        panic!("missing start")
    };
    frame["params"]["effort"] = json!("persistent");
    frame["params"]["collaborationMode"]["settings"]["reasoning_effort"] = json!("persistent");
    entries.splice(start..start, catalog());
    entries.push(marker(1));
    let mut h = super::start(
        &synthetic("pause-goal-pending", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    let mut settings = settings(RuntimeMode::ApprovalRequired);
    settings.model_selection.options =
        Some(serde_json::from_value(json!([{"id":"persistenceMode","value":true}])).unwrap());
    assert_eq!(
        accepted(
            h.session
                .start_turn(input("goat-input-1", "/goal keep going"), &settings)
                .await
        ),
        turn
    );
    until_marker(&mut h).await;
    assert!(matches!(
        h.session.pause_persistence(&turn).await,
        Err(goat2_engine_api::EngineError::NotAllowed(_))
    ));
    finish(h).await;
}

#[tokio::test]
async fn goal_activated_while_reading_catalog_blocks_persistence_resume() {
    for id in ["persist:key:run", "retry:previous:persist:key:run"] {
        let (mut entries, thread) = prefix();
        let mut frames = start_frames(&thread, 60, "persistent");
        frames.truncate(frames.len() - 3);
        frames.insert(frames.len() - 1, goal_updated(&thread, "active"));
        entries.extend(frames);
        let mut h = start(
            &synthetic("resume-racing-goal", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        let result = h
            .session
            .start_turn(input(id, "hi"), &turn_settings(Some(true), "low"))
            .await;
        assert!(
            matches!(result,TurnStartResult::Declined{ref reason} if reason.contains("goal")),
            "{result:?}"
        );
        until(&mut h, |e| matches!(e, EngineEvent::GoalUpdated { .. })).await;
        finish(h).await;
    }
}

#[test]
fn retry_id_preserves_the_session_binding_only_for_persistence() {
    for (id, expected) in [
        ("persist:key:run", Some("persist:key:run")),
        ("retry:r:persist:key:run", Some("persist:key:run")),
        ("retry:r:retry:p:persist:key:run", Some("persist:key:run")),
        ("retry:r:in_1", None),
        ("retry::persist:key:run", None),
        ("in_1:persist:key:run", None),
    ] {
        assert_eq!(
            goat2_engine_api::persistence_resume_id(&InputId::new(id)),
            expected
        );
    }
}

#[tokio::test]
async fn pending_finish_behind_an_active_steer_cannot_be_paused() {
    let (mut entries, thread) = verified_prefix();
    entries.extend(start_frames(&thread, 60, "persistent"));
    entries.push(adopting_steer(90, &thread, "turn-60", "goat-input-2"));
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    entries.push(marker(1));
    let mut h = start(
        &synthetic("pause-pending-finish", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    let turn = accepted(send(&h, Some(true), "low").await);
    {
        let steer = h.session.steer(&turn, input("goat-input-2", "hi"));
        tokio::pin!(steer);
        loop {
            tokio::select! {
                result = &mut steer => panic!("steer unexpectedly settled: {result:?}"),
                event = tokio::time::timeout(Duration::from_secs(10),h.events.recv()) => match event.unwrap().unwrap() {
                    EngineEvent::ProviderUsage {..} => break,
                    EngineEvent::TurnFinished {..} | EngineEvent::Exited{..} => panic!("turn ended before steer settled"),
                    _ => {}
                }
            }
        }
        assert!(matches!(
            h.session.pause_persistence(&turn).await,
            Err(goat2_engine_api::EngineError::NotAllowed(_))
        ));
    }
    finish(h).await;
}

fn cold_session() -> (Vec<Entry>, String) {
    let (mut entries, thread) = busy_resume_prefix();
    let Some(Entry::EmitInbound { frame, .. }) = entries.last_mut() else {
        panic!("expected resume reply")
    };
    frame["result"]["thread"]["status"] = json!({"type":"idle"});
    entries.push(startup_goal_read(&thread, 901));
    (entries, thread)
}

#[tokio::test]
async fn cold_resume_waits_for_the_goal_after_the_last_catalog_page() {
    for (answer, allowed) in [
        (json!({"id":901,"result":{"goal":null}}), true),
        (
            json!({"id":901,"result":{"goal":{"objective":"work","status":"active","tokensUsed":0,"timeUsedSeconds":0}}}),
            false,
        ),
        (
            json!({"id":901,"result":{"goal":{"status":"invalid"}}}),
            false,
        ),
        (
            json!({"id":901,"error":{"code":-32601,"message":"unavailable"}}),
            false,
        ),
    ] {
        let (mut entries, thread) = cold_session();
        let mut start_entries = start_frames(&thread, 60, "persistent");
        let mut turn = start_entries.split_off(start_entries.len() - 3);
        let Entry::ExpectOutbound { frame, .. } = &mut turn[0] else {
            panic!("expected a start after the final catalog page");
        };
        frame["params"]["clientUserMessageId"] = json!("retry:prev:persist:key:run");
        entries.extend(start_entries);
        // The fake withholds the startup answer until a separate read after
        // the catalog. An early turn/start would violate this request order.
        entries.push(marker(1));
        entries.push(expect(
            json!({"id":902,"method":"thread/items/read","params":{
            "threadId":thread,"turnId":"prior","itemIds":["barrier"]}}),
        ));
        entries.push(emit(answer));
        entries.push(emit(json!({"id":902,"result":{"data":[]}})));
        if allowed {
            entries.extend(turn);
            entries.push(turn_completed(&thread, "turn-60", "completed"));
        }
        let mut h = start(
            &synthetic("cold-resume-goal", entries),
            RuntimeMode::ApprovalRequired,
            Some(&thread),
            |_| {},
        )
        .await;
        let settings = turn_settings(Some(true), "low");
        let (result, ()) = tokio::join!(
            h.session
                .start_turn(input("retry:prev:persist:key:run", "hi"), &settings),
            async {
                loop {
                    match tokio::time::timeout(Duration::from_secs(10), h.events.recv())
                        .await
                        .unwrap()
                        .unwrap()
                    {
                        EngineEvent::ProviderUsage { .. } => break,
                        EngineEvent::Exited { .. } => panic!("session ended before catalog"),
                        _ => {}
                    }
                }
                let item = EngineItemLocator {
                    turn_id: "prior".into(),
                    item_id: "barrier".into(),
                };
                assert!(matches!(
                    h.session.read_item(&item).await,
                    Err(goat2_engine_api::EngineError::Unavailable(_))
                ));
            }
        );
        if allowed {
            assert_eq!(accepted(result), "turn-60");
            until(&mut h, is_finished).await;
        } else {
            assert!(
                matches!(&result,TurnStartResult::Declined{reason} if reason.contains("goal")),
                "{result:?}"
            );
        }
        h.session.shutdown().await;
        let events = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
        assert!(
            matches!(events.last(), Some(EngineEvent::Exited {reason}) if reason == "shut down by GOAT")
        );
    }
}

#[tokio::test]
async fn unreadable_goal_blocks_pause_but_allows_normal_start_and_stop() {
    let (mut entries, thread) = cold_session();
    entries.push(emit(
        json!({"id":901,"result":{"goal":{"objective":"","status":"active"}}}),
    ));
    entries.extend(start_frames(&thread, 60, "persistent"));
    entries.extend(turn_interrupt(90, &thread, "turn-60"));
    entries.push(turn_completed(&thread, "turn-60", "interrupted"));
    let mut h = start(
        &synthetic("cold-pause-unknown", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        |_| {},
    )
    .await;
    let turn = accepted(send(&h, Some(true), "low").await);
    assert!(matches!(
        h.session.pause_persistence(&turn).await,
        Err(goat2_engine_api::EngineError::NotAllowed(_))
    ));
    h.session.interrupt(&turn).await.unwrap();
    until(&mut h, is_finished).await;
    finish(h).await;
}
