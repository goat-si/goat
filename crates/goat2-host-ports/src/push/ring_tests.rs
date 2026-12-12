use super::*;
use crate::push::doorbell::RecordedPreviews;
use goat2_contracts::{BotWorkKind, ItemId, LaunchLineage, ParentRef};
use serde_json::{Value, json};

type Rang = RecordedPreviews;

fn card(kind: &str) -> ThreadCard {
    serde_json::from_value(json!({
        "appliedSeq": 1,
        "botId": if kind == "bot" { json!("main") } else { Value::Null },
        "cardSeq": 1,
        "children": { "running": 0, "total": 0 },
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "example" },
            "runtimeMode": "auto",
            "cwd": "example"
        },
        "engineRef": null,
        "epoch": "example",
        "followUpMode": "steer",
        "id": "thr_1",
        "kind": kind,
        "needsYou": null,
        "parent": null,
        "projectId": null,
        "status": "idle",
        "title": "Fix the build",
        "updatedAt": "2026-12-12T10:00:00Z",
        "latestAnswerExcerpt": "",
        "archivedAt": null
    }))
    .expect("card")
}

fn line(seq: u64, event: Value) -> LogLine {
    let mut line = json!({ "at": "2026-12-12T10:00:00Z", "seq": seq, "v": 1 });
    line.as_object_mut()
        .unwrap()
        .extend(event.as_object().unwrap().clone());
    serde_json::from_value(line).expect("log line")
}

fn accepted(input: &str, from: Value) -> Value {
    json!({ "type": "input.accepted", "inputId": input, "from": from, "mode": "followup",
            "text": "please", "clientRequestId": input })
}

fn started(run: &str, inputs: &[&str]) -> Value {
    json!({ "type": "run.started", "runId": run, "inputIds": inputs, "generation": 1, "engineRef": null })
}

fn answer(run: &str, text: &str) -> Value {
    json!({ "type": "item.completed", "runId": run, "engineLocator": null, "item": {
        "completedAt": null, "id": "item_1", "messageId": "msg_1", "nativeItemRef": null, "ordinal": 1,
        "parentItemId": null, "providerThreadId": null, "providerTurnId": null, "runId": run, "startedAt": null,
        "status": "completed", "streaming": false, "text": text, "threadId": "thr_1", "title": null,
        "type": "assistant_message", "updatedAt": "2026-12-12T10:00:00Z" } })
}

fn finished(run: &str, outcome: &str) -> Value {
    json!({ "type": "run.finished", "runId": run, "outcome": outcome })
}

/// One person's turn on the card's thread, woken by from, answered with reply.
fn turn(card: &ThreadCard, from: Value, reply: &str) -> Vec<(PushKind, Option<String>)> {
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let id = ThreadId::new("thr_1");
    let lines = [
        line(1, accepted("in_1", from)),
        line(2, started("run_1", &["in_1"])),
        line(3, answer("run_1", reply)),
        line(4, finished("run_1", "completed")),
    ];
    // The person's message and the run's end usually arrive in separate appends.
    ring_for_lines(
        &doorbell,
        &id,
        card,
        &lines[..2],
        false,
        |_| false,
        |_| Wake::Automated,
    );
    ring_for_lines(
        &doorbell,
        &id,
        card,
        &lines[2..],
        false,
        |_| false,
        |_| Wake::Automated,
    );
    rang.lock().unwrap().clone()
}

fn human() -> Value {
    json!({ "kind": "user" })
}

#[test]
fn a_persons_top_level_turn_rings_with_the_first_line_of_its_answer() {
    assert_eq!(
        turn(
            &card("user"),
            human(),
            "## Done\n**PR #12** is open and green."
        ),
        vec![(PushKind::TurnCompleted, Some("Done".to_owned()))]
    );
}

#[test]
fn a_launched_thread_a_child_and_a_bots_coding_task_end_quietly() {
    let mut launched = card("user");
    launched.launched_by = Some(
        serde_json::from_value::<LaunchLineage>(json!({ "kind": "launch", "threadId": "thr_lead",
            "environmentId": null, "environmentLabel": null, "threadTitle": null }))
        .unwrap(),
    );
    assert!(turn(&launched, human(), "done").is_empty());
    let mut child = card("user");
    child.parent = Some(ParentRef::new(
        ThreadId::new("thr_lead"),
        ItemId::new("item_lead"),
    ));
    assert!(turn(&child, human(), "done").is_empty());
    let mut coding = card("user");
    coding.bot_work_kind = Some(BotWorkKind::Coding);
    assert!(turn(&coding, human(), "done").is_empty());
    assert!(turn(&card("worker"), human(), "done").is_empty());
}

#[test]
fn a_turn_no_person_started_ends_quietly_but_its_ask_still_rings() {
    let top = card("user");
    // A pull request watch, a schedule, a remote report or an agent's message: all system inputs.
    assert!(turn(&top, json!({ "kind": "system" }), "PR checks passed").is_empty());
    assert!(
        turn(
            &top,
            json!({ "kind": "child", "threadId": "thr_child" }),
            "child done"
        )
        .is_empty()
    );
    // A run this host never saw start (a goal continuation or a restart) is not a person's.
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let id = ThreadId::new("thr_1");
    let ask = json!({ "type": "request.opened", "itemId": null, "kind": "decision", "requestId": "req_1",
        "runId": "run_9", "summary": "**Merge** PR #12 now?" });
    ring_for_lines(
        &doorbell,
        &id,
        &top,
        &[line(1, finished("run_9", "failed")), line(2, ask)],
        false,
        |_| false,
        |_| Wake::Automated,
    );
    assert_eq!(
        *rang.lock().unwrap(),
        vec![(PushKind::NeedsYou, Some("Merge PR #12 now?".to_owned()))]
    );
}

#[test]
fn a_persons_steer_into_an_automated_run_makes_it_ring() {
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let id = ThreadId::new("thr_1");
    let top = card("user");
    let delivered = json!({ "type": "input.delivered", "inputId": "in_2", "runId": "run_1", "as": "steer",
        "outcome": "accepted" });
    let failure = json!({ "type": "run.finished", "runId": "run_1", "outcome": "failed",
        "reason": "Model overloaded.\nRetry later" });
    let lines = [
        line(1, accepted("in_1", json!({ "kind": "system" }))),
        line(2, started("run_1", &["in_1"])),
        line(3, accepted("in_2", human())),
        line(4, delivered),
        line(5, failure),
    ];
    ring_for_lines(
        &doorbell,
        &id,
        &top,
        &lines,
        false,
        |_| false,
        |_| Wake::Automated,
    );
    assert_eq!(
        *rang.lock().unwrap(),
        vec![(PushKind::TurnFailed, Some("Model overloaded.".to_owned()))]
    );
}

#[test]
fn a_bot_answers_a_person_or_a_childs_report_but_not_its_own_scheduled_wake() {
    let bot = card("bot");
    let reply = |run: &str| json!({ "type": "user.notified", "runId": run, "kind": "result", "text": "Your PR is **open**." });
    for (from, rings) in [
        (human(), true),
        (json!({ "kind": "child", "threadId": "thr_child" }), true),
        (json!({ "kind": "system" }), false),
    ] {
        let rang = Rang::default();
        let doorbell = Doorbell::recording_previews(rang.clone());
        let id = ThreadId::new("thr_1");
        let lines = [
            line(1, accepted("in_1", from)),
            line(2, started("run_1", &["in_1"])),
            line(3, finished("run_1", "completed")),
            // The bot's owed answer lands after its run ended.
            line(4, reply("run_1")),
        ];
        ring_for_lines(
            &doorbell,
            &id,
            &bot,
            &lines,
            false,
            |_| false,
            |_| Wake::Automated,
        );
        let expected = if rings {
            vec![(PushKind::BotReply, Some("Your PR is open.".to_owned()))]
        } else {
            Vec::new()
        };
        assert_eq!(*rang.lock().unwrap(), expected);
    }
}

#[test]
fn quiet_threads_stay_quiet() {
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let id = ThreadId::new("thr_1");
    let lines = [
        line(1, accepted("in_1", human())),
        line(2, started("run_1", &["in_1"])),
        line(3, finished("run_1", "completed")),
    ];
    ring_for_lines(
        &doorbell,
        &id,
        &card("user"),
        &lines,
        true,
        |_| false,
        |_| Wake::Automated,
    );
    assert!(rang.lock().unwrap().is_empty());
}

#[test]
fn a_declined_steer_waits_for_the_run_that_takes_it() {
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let id = ThreadId::new("thr_1");
    let top = card("user");
    let declined = json!({ "type": "input.delivered", "inputId": "in_2", "runId": "run_1", "as": "steer",
        "outcome": "declined" });
    let first = [
        line(1, accepted("in_1", json!({ "kind": "system" }))),
        line(2, started("run_1", &["in_1"])),
        line(3, accepted("in_2", human())),
        line(4, declined),
        line(5, finished("run_1", "completed")),
    ];
    ring_for_lines(
        &doorbell,
        &id,
        &top,
        &first,
        false,
        |_| false,
        |_| Wake::Automated,
    );
    // The automated run ended quietly; the person's message it declined starts the next run.
    assert!(rang.lock().unwrap().is_empty());
    let second = [
        line(6, started("run_2", &["in_2"])),
        line(7, answer("run_2", "Answered your follow-up")),
        line(8, finished("run_2", "completed")),
    ];
    ring_for_lines(
        &doorbell,
        &id,
        &top,
        &second,
        false,
        |_| false,
        |_| Wake::Automated,
    );
    assert_eq!(
        *rang.lock().unwrap(),
        vec![(
            PushKind::TurnCompleted,
            Some("Answered your follow-up".to_owned())
        )]
    );
}

#[test]
fn a_queued_message_from_before_a_restart_is_recalled_only_when_unseen() {
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let id = ThreadId::new("thr_1");
    let top = card("user");
    let asked = std::cell::RefCell::new(Vec::new());
    let recall = |inputs: &[goat2_contracts::InputId]| {
        asked
            .borrow_mut()
            .extend(inputs.iter().map(|i| i.as_str().to_owned()));
        Wake::Human
    };
    // in_1 was accepted before the host restarted (no live line); in_2 this host saw.
    let lines = [
        line(1, accepted("in_2", json!({ "kind": "system" }))),
        line(2, started("run_1", &["in_1", "in_2"])),
        line(3, finished("run_1", "completed")),
    ];
    ring_for_lines(&doorbell, &id, &top, &lines, false, |_| false, recall);
    assert_eq!(*asked.borrow(), vec!["in_1".to_owned()]);
    assert_eq!(*rang.lock().unwrap(), vec![(PushKind::TurnCompleted, None)]);
}

#[test]
fn recall_reads_the_inputs_source_back_from_the_log() {
    use crate::push::wake::recall_wake;
    use crate::store::{LaneAStore, ThreadStore};
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thr_recall");
    store
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "Recall".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card("user").engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
            },
        )
        .unwrap();
    let event = |value: Value| serde_json::from_value::<LogEvent>(value).unwrap();
    store
        .append(&id, vec![event(accepted("in_person", human()))])
        .unwrap();
    // Enough later lines that the message sits on an earlier page.
    for index in 0..300 {
        store
            .append(
                &id,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        title: Some(format!("title {index}")),
                        ..Default::default()
                    },
                ))],
            )
            .unwrap();
    }
    store
        .append(
            &id,
            vec![event(accepted("in_system", json!({ "kind": "system" })))],
        )
        .unwrap();
    let ids = |list: &[&str]| {
        list.iter()
            .map(|i| goat2_contracts::InputId::new(*i))
            .collect::<Vec<_>>()
    };
    assert_eq!(recall_wake(&store, &id, &ids(&["in_person"])), Wake::Human);
    assert_eq!(
        recall_wake(&store, &id, &ids(&["in_system"])),
        Wake::Automated
    );
    assert_eq!(
        recall_wake(&store, &id, &ids(&["in_missing"])),
        Wake::Automated
    );
}
