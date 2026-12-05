use super::*;
use goat2_contracts::{
    ContentStreamKind, ItemId, PlanId, PlanStep, PlanStepStatus, RuntimeMode, TurnItemBody,
};
use goat2_host::api::{CommandReply, ThreadLive};
use goat2_host::engine::{EngineEvent, fake::assistant_item};
use serde_json::{Value, json};

async fn command(t: &T, mut frame: Value, key: &str) -> CommandReply {
    frame["clientRequestId"] = json!(key);
    frame["reqId"] = json!(key);
    t.host.command(serde_json::from_value(frame).unwrap()).await
}

async fn start_side(t: &T, parent: &ThreadId, key: &str) -> CommandReply {
    command(
        t,
        json!({"type": "start_thread", "kind": "user", "sideChatOf": parent}),
        key,
    )
    .await
}

async fn line(rx: &mut tokio::sync::broadcast::Receiver<ThreadLive>, tag: &str) {
    tokio::time::timeout(WAIT, async {
        loop {
            if let ThreadLive::Line(line) = rx.recv().await.unwrap()
                && line.event.type_tag() == tag
            {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {tag}"));
}

#[tokio::test]
async fn side_chat_start_inherits_engine_settings_and_has_no_child_edge() {
    let t = setup(manual()).await;
    let main = command(
        &t,
        json!({
            "type": "start_thread", "kind": "user", "title": "Main work",
            "modelSelection": {"instanceId": "codex-other", "model": "main-model", "options": [{"id":"reasoningEffort","value":"high"}]},
            "runtimeMode": "approval-required", "cwd": "/tmp/main"
        }),
        "main",
    )
    .await
    .unwrap()
    .thread_id
    .unwrap();
    let side = start_side(&t, &main, "side")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let store = t.host.store();
    let parent_card = store.card(&main).unwrap();
    let side_card = store.card(&side).unwrap();
    assert_eq!(side_card.engine, parent_card.engine);
    assert_eq!(side_card.title, "Side chat: Main work");
    assert_eq!(side_card.side_chat_of.as_ref(), Some(&main));
    assert!(side_card.parent.is_none());
    assert_eq!(parent_card.children.total, 0);
    assert_eq!(count(&t, &main, "child.started"), 0);
    assert!(matches!(
        &events(&t, &side)[0],
        LogEvent::ThreadCreated(created) if created.side_chat_of.as_ref() == Some(&main)
    ));

    let custom = command(
        &t,
        json!({
            "type": "start_thread", "kind": "user", "sideChatOf": main,
            "modelSelection": {"instanceId": "codex", "model": "side-model"},
            "runtimeMode": "full-access", "cwd": "/tmp/side"
        }),
        "override",
    )
    .await
    .unwrap()
    .thread_id
    .unwrap();
    let config = store.card(&custom).unwrap().engine;
    assert_eq!(config.provider_instance_id.as_str(), "codex");
    assert_eq!(config.model_selection.model, "side-model");
    assert_eq!(config.runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(config.cwd, "/tmp/side");

    assert_eq!(
        start_side(&t, &side, "nested").await.unwrap_err().reason,
        "not_allowed"
    );
    assert_eq!(
        start_side(&t, &ThreadId::new("missing"), "missing")
            .await
            .unwrap_err()
            .reason,
        "thread_not_found"
    );
    assert_eq!(
        command(
            &t,
            json!({"type":"start_thread", "kind":"worker", "parent":main, "sideChatOf":main}),
            "mixed"
        )
        .await
        .unwrap_err()
        .reason,
        "not_allowed"
    );
    assert_eq!(
        command(
            &t,
            json!({"type":"start_thread", "kind":"user"}),
            "no-model"
        )
        .await
        .unwrap_err()
        .reason,
        "invalid_request"
    );
}

#[tokio::test]
async fn archive_cascades_to_side_chats_only() {
    let t = setup(manual()).await;
    let main = start_user_thread(&t, "main", None).await;
    let unrelated = start_user_thread(&t, "unrelated", None).await;
    let side = start_side(&t, &main, "side")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let archived_side = start_side(&t, &main, "old-side")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let archive = |id: &ThreadId, archived| json!({"type":"archive_thread", "threadId": id, "archived": archived});
    command(&t, archive(&archived_side, true), "archive-side")
        .await
        .unwrap();
    let store = t.host.store();
    let independently_archived = store.card(&archived_side).unwrap().archived_at.unwrap();
    command(&t, archive(&main, true), "archive-main")
        .await
        .unwrap();
    let archived_at = store.card(&main).unwrap().archived_at;
    assert!(archived_at.is_some());
    assert_eq!(store.card(&side).unwrap().archived_at, archived_at);
    assert!(store.card(&unrelated).unwrap().archived_at.is_none());
    command(&t, archive(&main, false), "unarchive-main")
        .await
        .unwrap();
    assert!(store.card(&main).unwrap().archived_at.is_none());
    assert!(store.card(&side).unwrap().archived_at.is_none());
    assert_eq!(
        store.card(&archived_side).unwrap().archived_at,
        Some(independently_archived)
    );
}

#[tokio::test]
async fn repeated_parent_archive_preserves_a_manually_reopened_side_chat() {
    let t = setup(manual()).await;
    let main = start_user_thread(&t, "main", None).await;
    let side = start_side(&t, &main, "side")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let archive = |id: &ThreadId, archived| json!({"type":"archive_thread", "threadId": id, "archived": archived});
    command(&t, archive(&main, true), "archive-main")
        .await
        .unwrap();
    command(&t, archive(&side, false), "reopen-side")
        .await
        .unwrap();
    command(&t, archive(&main, true), "archive-main-again")
        .await
        .unwrap();

    assert!(t.host.store().card(&side).unwrap().archived_at.is_none());
    assert_eq!(count(&t, &main, "thread.changed"), 1);

    command(&t, archive(&main, false), "reopen-main")
        .await
        .unwrap();
    command(&t, archive(&main, false), "reopen-main-again")
        .await
        .unwrap();
    assert_eq!(count(&t, &main, "thread.changed"), 2);
    command(&t, archive(&main, true), "archive-main-after-reopen")
        .await
        .unwrap();
    assert!(t.host.store().card(&side).unwrap().archived_at.is_some());
}

#[tokio::test]
async fn retrying_a_parent_archive_finishes_a_cascade_that_failed_partway() {
    let t = setup(manual()).await;
    let main = start_user_thread(&t, "main", None).await;
    let stamped = start_side(&t, &main, "side-a")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let open = start_side(&t, &main, "side-b")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    // What a failed attempt leaves behind: one side chat carries its cascade stamp, the parent
    // (archived last) is still open.
    t.host
        .store()
        .append(
            &stamped,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    archived_at: Some(Some("2026-11-29T00:00:00.123456789Z".into())),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let archive =
        |archived| json!({"type":"archive_thread", "threadId": main, "archived": archived});
    command(&t, archive(true), "archive-retry").await.unwrap();
    let card = |id: &ThreadId| t.host.store().card(id).unwrap().archived_at;
    assert!(card(&main).is_some());
    assert_eq!(card(&stamped), card(&main));
    assert_eq!(card(&open), card(&main));
    command(&t, archive(false), "unarchive").await.unwrap();
    assert!(card(&stamped).is_none() && card(&open).is_none());
}

#[tokio::test]
async fn side_chat_creation_requires_an_unarchived_parent() {
    let t = setup(manual()).await;
    let main = start_user_thread(&t, "main", None).await;
    let archive =
        |archived| json!({"type":"archive_thread", "threadId": main, "archived": archived});
    command(&t, archive(true), "archive-main").await.unwrap();
    let error = start_side(&t, &main, "side-while-archived")
        .await
        .unwrap_err();
    assert_eq!(error.reason, "not_allowed");
    assert!(
        !t.host
            .store()
            .cards()
            .iter()
            .any(|card| card.side_chat_of.as_ref() == Some(&main))
    );

    command(&t, archive(false), "reopen-main").await.unwrap();
    let side = start_side(&t, &main, "side-after-reopen")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(t.host.store().card(&side).unwrap().archived_at.is_none());
}

/// P3-T: a refusal that depends on the thread's saved state stays cached: after the main thread
/// is reopened, a repeat with the refused clientRequestId gets the same refusal back and opens no
/// side chat.
#[tokio::test]
async fn a_side_chat_start_refused_for_an_archived_parent_is_replayed_for_its_id() {
    let t = setup(manual()).await;
    let main = start_user_thread(&t, "main", None).await;
    let archive =
        |archived| json!({"type":"archive_thread", "threadId": main, "archived": archived});
    command(&t, archive(true), "archive-main").await.unwrap();
    let refused = start_side(&t, &main, "side").await.unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    command(&t, archive(false), "reopen-main").await.unwrap();

    assert_eq!(start_side(&t, &main, "side").await.unwrap_err(), refused);
    assert!(
        !t.host
            .store()
            .cards()
            .iter()
            .any(|card| card.side_chat_of.as_ref() == Some(&main))
    );
}

#[tokio::test]
async fn an_acp_parents_thoughts_are_not_its_answer_in_progress() {
    // Review P3-T: the ACP engine streamed agent_thought_chunk as assistant text, so a side chat
    // quoted the parent's reasoning as "(still writing)". The events come from the ACP engine's
    // own projector.
    let t = setup(manual()).await;
    let main = start_user_thread(&t, "main", None).await;
    let side = start_side(&t, &main, "side")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let (mut main_log, _) = t.host.watch_thread(&main);
    let (mut side_log, _) = t.host.watch_thread(&side);
    send(
        &t,
        &main,
        "main-start",
        "Initial request",
        InputMode::Followup,
    )
    .await;
    line(&mut main_log, "input.delivered").await;

    let turn_id = t.fake.active_turn(&main).unwrap();
    let mut projector = goat2_engine_acp::items::TurnProjector::new(
        main.clone(),
        "acpRegistry",
        "s1",
        turn_id.clone(),
        0,
    );
    let mut events = Vec::new();
    projector.apply(
        &json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "PRIVATE THOUGHT"}}),
        &mut events,
    );
    for event in events {
        assert!(t.fake.emit(&main, event));
    }
    // A later item: once its line is published the actor has taken the thought's delta.
    assert!(t.fake.emit(
        &main,
        EngineEvent::ItemCompleted {
            turn_id: turn_id.clone(),
            item: Box::new(assistant_item(&main, &ItemId::new("marker"), &turn_id, "")),
            locator: None
        }
    ));
    line(&mut main_log, "item.completed").await;

    send(
        &t,
        &side,
        "side-start",
        "What is it doing?",
        InputMode::Followup,
    )
    .await;
    line(&mut side_log, "input.delivered").await;
    let first = t
        .fake
        .calls()
        .into_iter()
        .find_map(|call| match call {
            FakeCall::Turn {
                thread_id, texts, ..
            } if thread_id == side => Some(texts),
            _ => None,
        })
        .unwrap();
    assert!(
        first[0].contains("Status: running a turn right now"),
        "{}",
        first[0]
    );
    assert!(!first[0].contains("PRIVATE THOUGHT"), "{}", first[0]);
    assert!(!first[0].contains("(still writing)"), "{}", first[0]);
}

#[tokio::test]
async fn side_conversation_reads_live_messages_but_logs_the_typed_input() {
    let t = setup(manual()).await;
    let main = start_user_thread(&t, "main", None).await;
    let side = start_side(&t, &main, "side")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let (mut main_log, _) = t.host.watch_thread(&main);
    let (mut side_log, _) = t.host.watch_thread(&side);
    send(
        &t,
        &main,
        "main-start",
        "Initial request",
        InputMode::Followup,
    )
    .await;
    line(&mut main_log, "input.delivered").await;

    let turn_id = t.fake.active_turn(&main).unwrap();
    // The parent's answer in progress (v1 SideChatParentContext.ts:95 "(still writing)"); sent
    // before the plan item so the actor has taken it when the plan's line is published.
    assert!(t.fake.content_delta(
        &main,
        ItemId::new("streaming"),
        ContentStreamKind::AssistantText,
        "  UNFINISHED ANSWER",
    ));
    assert!(t.fake.content_delta(
        &main,
        ItemId::new("reasoning"),
        ContentStreamKind::ReasoningText,
        "PRIVATE REASONING",
    ));
    let mut plan = assistant_item(&main, &ItemId::new("plan-item"), &turn_id, "");
    plan.body = TurnItemBody::TodoList {
        plan_id: PlanId::new("plan"),
        steps: vec![
            PlanStep {
                id: "one".into(),
                text: "Read the code".into(),
                status: PlanStepStatus::Completed,
                duration_anchor_at: None,
                duration_ms: None,
            },
            PlanStep {
                id: "two".into(),
                text: "Run the checks".into(),
                status: PlanStepStatus::Running,
                duration_anchor_at: None,
                duration_ms: None,
            },
        ],
        explanation: None,
    };
    assert!(t.fake.emit(
        &main,
        EngineEvent::ItemCompleted {
            turn_id: turn_id.clone(),
            item: Box::new(plan),
            locator: None
        }
    ));
    line(&mut main_log, "item.completed").await;
    let pending = send(
        &t,
        &main,
        "main-pending",
        "UNDELIVERED QUESTION",
        InputMode::Followup,
    )
    .await;

    send(
        &t,
        &side,
        "side-start",
        "What is it doing?",
        InputMode::Followup,
    )
    .await;
    line(&mut side_log, "input.delivered").await;
    let first = t
        .fake
        .calls()
        .into_iter()
        .find_map(|call| match call {
            FakeCall::Turn {
                thread_id, texts, ..
            } if thread_id == side => Some(texts),
            _ => None,
        })
        .unwrap();
    assert!(
        first[0]
            .starts_with("<side_chat>\nThis is a side chat opened beside the user's main thread.")
    );
    assert!(first[0].contains("</side_chat>\n\n<parent_thread>\n"));
    assert!(first[0].contains("Status: running a turn right now"));
    assert!(first[0].contains("] Initial request"));
    assert!(first[0].contains("Task list (1/2 done):\n- [x] Read the code\n- [>] Run the checks"));
    assert!(first[0].contains(" (still writing)] UNFINISHED ANSWER\n"));
    assert!(first[0].find("] Initial request").unwrap() < first[0].find("UNFINISHED").unwrap());
    assert!(!first[0].contains("PRIVATE REASONING"));
    assert!(!first[0].contains("UNDELIVERED QUESTION"));
    assert!(first[0].ends_with("</parent_thread>\n\nWhat is it doing?"));

    command(
        &t,
        json!({"type":"edit_queued", "threadId":main, "inputId":pending.input_id.unwrap(), "text":"Edited follow-up"}),
        "edit-main-pending",
    )
    .await
    .unwrap();
    assert!(
        t.fake
            .finish_turn(&main, "The main thread finished its first turn.")
    );
    line(&mut main_log, "run.finished").await;
    line(&mut main_log, "input.delivered").await;
    // Make the new parent state visible through the same dispatch path, this time as a steer.
    let side_turn = t.fake.active_turn(&side).unwrap();
    send(&t, &side, "side-steer", "What changed?", InputMode::Steer).await;
    send(
        &t,
        &side,
        "side-slash-steer",
        "  /compact",
        InputMode::Steer,
    )
    .await;
    let steers: Vec<_> = t
        .fake
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            FakeCall::Steer {
                thread_id,
                input_ids,
                texts,
                ..
            } if thread_id == side => Some((input_ids, texts)),
            _ => None,
        })
        .collect();
    assert!(steers[0].1[0].contains("The main thread finished its first turn."));
    // The unfinished item ended with its run: it is no longer shown as being written, and its
    // text so far stays as a finished message (the host stores it as an interrupted item, gap G12).
    assert!(steers[0].1[0].contains("] UNFINISHED ANSWER\n"));
    assert!(!steers[0].1[0].contains("(still writing)"));
    assert!(steers[0].1[0].contains("] Edited follow-up"));
    assert!(!steers[0].1[0].contains("UNDELIVERED QUESTION"));
    assert!(steers[0].1[0].ends_with("</parent_thread>\n\nWhat changed?"));
    assert_eq!(steers[1].1, vec!["  /compact"]);

    let steered_ids: Vec<_> = steers
        .iter()
        .flat_map(|(ids, _)| ids.iter().cloned().map(goat2_contracts::InputId::new))
        .collect();
    t.fake.emit(
        &side,
        EngineEvent::SteerUpdated {
            turn_id: side_turn,
            input_ids: steered_ids,
            status: goat2_host::engine::SteerStatus::Completed,
        },
    );
    assert!(t.fake.finish_turn(&side, "Side answer"));
    line(&mut side_log, "run.finished").await;
    send(&t, &side, "side-slash-turn", "/help", InputMode::Followup).await;
    line(&mut side_log, "run.accepted").await;
    assert!(t.fake.calls().iter().any(
        |call| matches!(call, FakeCall::Turn { thread_id, texts, .. }
        if thread_id == &side && texts == &["/help"])
    ));

    let expected = vec!["What is it doing?", "What changed?", "  /compact", "/help"];
    let messages: Vec<_> = events(&t, &side)
        .into_iter()
        .filter_map(|event| match event {
            LogEvent::InputAccepted(input) => Some(input.text),
            _ => None,
        })
        .collect();
    assert_eq!(messages, expected);
    let raw = std::fs::read_to_string(
        t._dir
            .as_ref()
            .unwrap()
            .path()
            .join("threads")
            .join(side.as_str())
            .join("goat.jsonl"),
    )
    .unwrap();
    assert!(!raw.contains("<side_chat>"));
    assert!(!raw.contains("<parent_thread>"));
    assert_eq!(count(&t, &main, "child.reported"), 0);
}

/// An ACP agent relaunched on its resumed session numbers its turns from 1 again, so the parent's
/// answer in progress can reuse the id of an answer an earlier run completed: the side chat
/// still quotes it as being written (owner P1, duplicate item ids across runs).
#[tokio::test]
async fn a_live_answer_reusing_an_earlier_runs_item_id_is_still_quoted() {
    let t = setup(manual()).await;
    let main = start_user_thread(&t, "main", None).await;
    let side = start_side(&t, &main, "side")
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let (mut main_log, _) = t.host.watch_thread(&main);
    let (mut side_log, _) = t.host.watch_thread(&side);
    let reused = ItemId::new("acp-turn-s1-1:assistant:1");

    send(&t, &main, "main-1", "First request", InputMode::Followup).await;
    line(&mut main_log, "input.delivered").await;
    let turn_id = t.fake.active_turn(&main).unwrap();
    assert!(t.fake.emit(
        &main,
        EngineEvent::ItemCompleted {
            turn_id: turn_id.clone(),
            item: Box::new(assistant_item(&main, &reused, &turn_id, "FIRST ANSWER")),
            locator: None
        }
    ));
    assert!(t.fake.emit(
        &main,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: goat2_host::engine::TurnOutcome::Done
        }
    ));
    line(&mut main_log, "run.finished").await;

    send(&t, &main, "main-2", "Second request", InputMode::Followup).await;
    line(&mut main_log, "input.delivered").await;
    let turn_id = t.fake.active_turn(&main).unwrap();
    assert!(t.fake.content_delta(
        &main,
        reused.clone(),
        ContentStreamKind::AssistantText,
        "SECOND ANSWER",
    ));
    // A later item: once its line is published the actor has taken the delta.
    assert!(t.fake.emit(
        &main,
        EngineEvent::ItemCompleted {
            turn_id: turn_id.clone(),
            item: Box::new(assistant_item(&main, &ItemId::new("marker"), &turn_id, "")),
            locator: None
        }
    ));
    line(&mut main_log, "item.completed").await;

    send(
        &t,
        &side,
        "side-start",
        "What is it doing?",
        InputMode::Followup,
    )
    .await;
    line(&mut side_log, "input.delivered").await;
    let first = t
        .fake
        .calls()
        .into_iter()
        .find_map(|call| match call {
            FakeCall::Turn {
                thread_id, texts, ..
            } if thread_id == side => Some(texts),
            _ => None,
        })
        .unwrap();
    assert!(first[0].contains("] FIRST ANSWER\n"), "{}", first[0]);
    assert!(
        first[0].contains(" (still writing)] SECOND ANSWER\n"),
        "{}",
        first[0]
    );
}
