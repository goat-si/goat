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
    ring_for_lines(&doorbell, &id, card, &lines[..2], false, |_| false);
    ring_for_lines(&doorbell, &id, card, &lines[2..], false, |_| false);
    rang.lock().unwrap().clone()
}

fn human() -> Value {
    json!({ "kind": "user" })
}

#[test]
fn a_persons_top_level_turn_rings_with_what_its_answer_says() {
    assert_eq!(
        turn(
            &card("user"),
            human(),
            "## Done\n**PR #12** is open and green."
        ),
        vec![(
            PushKind::TurnCompleted,
            Some("PR #12 is open and green.".to_owned())
        )]
    );
}

#[test]
fn what_an_engine_says_while_it_works_is_never_the_alert() {
    let said = |phase: &str, text: &str| {
        let mut event = answer("run_1", text);
        event["item"]["phase"] = json!(phase);
        event
    };
    let directive = "::browser-complete{title=\"Checked browser availability only\"}";
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let lines = [
        line(1, accepted("in_1", human())),
        line(2, started("run_1", &["in_1"])),
        line(3, said("final_answer", "The browser works.")),
        line(4, said("commentary", "Let me look at the browser first.")),
        line(5, said("partial_answer", "The bro")),
        line(6, answer("run_1", directive)),
        line(7, finished("run_1", "completed")),
    ];
    let id = ThreadId::new("thr_1");
    ring_for_lines(&doorbell, &id, &card("user"), &lines, false, |_| false);
    assert_eq!(
        *rang.lock().unwrap(),
        vec![(
            PushKind::TurnCompleted,
            Some("The browser works.".to_owned())
        )]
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
    );
    assert_eq!(
        *rang.lock().unwrap(),
        vec![(PushKind::NeedsYou, Some("**Merge** PR #12 now?".to_owned()))]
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
    ring_for_lines(&doorbell, &id, &top, &lines, false, |_| false);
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
        ring_for_lines(&doorbell, &id, &bot, &lines, false, |_| false);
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
    ring_for_lines(&doorbell, &id, &card("user"), &lines, true, |_| false);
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
    ring_for_lines(&doorbell, &id, &top, &first, false, |_| false);
    // The automated run ended quietly; the person's message it declined starts the next run.
    assert!(rang.lock().unwrap().is_empty());
    let second = [
        line(6, started("run_2", &["in_2"])),
        line(7, answer("run_2", "Answered your follow-up")),
        line(8, finished("run_2", "completed")),
    ];
    ring_for_lines(&doorbell, &id, &top, &second, false, |_| false);
    assert_eq!(
        *rang.lock().unwrap(),
        vec![(
            PushKind::TurnCompleted,
            Some("Answered your follow-up".to_owned())
        )]
    );
}

#[test]
fn a_queued_message_the_durable_queue_names_keeps_its_person() {
    // After a restart no input.accepted line is seen live; the host names the queue's sources before run.started.
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let id = ThreadId::new("thr_1");
    doorbell.wakes().note_input(
        &goat2_contracts::InputId::new("in_1"),
        &serde_json::from_value(human()).unwrap(),
    );
    let lines = [
        line(1, started("run_1", &["in_1"])),
        line(2, finished("run_1", "completed")),
    ];
    ring_for_lines(&doorbell, &id, &card("user"), &lines, false, |_| false);
    assert_eq!(*rang.lock().unwrap(), vec![(PushKind::TurnCompleted, None)]);
}

#[test]
fn a_stalled_worker_rings_once_per_notice() {
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let notice = json!({ "type": "user.notified", "runId": null, "kind": "notice", "text": "No progress for 20 minutes.",
        "source": "watchdog", "stall": { "threadId": "thr_w", "runId": "run_w", "lastActivityAt": "2026-12-12T10:00:00Z" } });
    let id = ThreadId::new("thr_1");
    let lines = [line(1, notice)];
    ring_for_lines(&doorbell, &id, &card("bot"), &lines, false, |_| false);
    assert_eq!(*rang.lock().unwrap(), vec![(PushKind::TurnFailed, None)]);
}

#[test]
fn a_routine_rings_when_it_fails_or_has_an_important_update() {
    let run = RunId::new("run_1");
    let rings = |card: &ThreadCard, result, important_updates| {
        let rang = Rang::default();
        let doorbell = Doorbell::recording_previews(rang.clone());
        for _ in 0..2 {
            // A second firing that shared the run does not ring again.
            let end = RoutineEnd {
                title: "Nightly check",
                run_id: Some(&run),
                result,
                important_updates,
            };
            ring_for_routine(&doorbell, card, end, 9);
        }
        rang.lock().unwrap().clone()
    };
    let (thread, bot) = (card("user"), card("bot"));
    let said = |kind, text: &str| vec![(kind, Some(text.to_owned()))];
    for important in [true, false] {
        assert_eq!(
            rings(&thread, Err("The disk is full."), important),
            said(PushKind::TurnFailed, "The disk is full.")
        );
    }
    assert_eq!(
        rings(&bot, Ok(Some("Done.\nTwo invoices are overdue.")), true),
        said(PushKind::BotReply, "Two invoices are overdue.")
    );
    assert_eq!(
        rings(&thread, Ok(None), true),
        vec![(PushKind::TurnCompleted, None)]
    );
    assert_eq!(
        rings(
            &bot,
            Ok(Some(
                "NO_REPLY\n<USER_REQUEST>internal</USER_REQUEST>\nThe report is ready."
            )),
            true
        ),
        said(PushKind::BotReply, "The report is ready.")
    );
    assert!(rings(&thread, Ok(Some("All good.")), false).is_empty());
    let mut archived = card("user");
    archived.archived_at = Some("2026-12-12T10:00:00Z".into());
    assert!(rings(&archived, Err("x failed"), true).is_empty());
}

#[test]
fn a_run_a_person_joined_and_a_routine_shares_rings_once() {
    let rang = Rang::default();
    let doorbell = Doorbell::recording_previews(rang.clone());
    let (id, top) = (ThreadId::new("thr_1"), card("user"));
    let lines = [
        line(1, accepted("in_1", human())),
        line(2, started("run_1", &["in_1"])),
        line(3, finished("run_1", "failed")),
    ];
    ring_for_lines(&doorbell, &id, &top, &lines, false, |_| false);
    let run = RunId::new("run_1");
    let end = RoutineEnd {
        title: "Nightly check",
        run_id: Some(&run),
        result: Err("failed"),
        important_updates: false,
    };
    ring_for_routine(&doorbell, &top, end, 3);
    assert_eq!(rang.lock().unwrap().len(), 1);
}

#[test]
fn silent_bot_notices_and_routines_never_ring() {
    let bot = card("bot");
    for text in [
        ":mark[NO_REPLY]{rank=1}",
        "NO_REPLY",
        " `HEARTBEAT_OK` ",
        "**NO_REPLY**",
    ] {
        let rang = Rang::default();
        let bell = Doorbell::recording_previews(rang.clone());
        let notice = line(
            1,
            json!({"type":"user.notified", "kind":"result", "runId":null, "text":text}),
        );
        ring_for_lines(&bell, &bot.id, &bot, &[notice], false, |_| false);
        ring_for_routine(
            &bell,
            &bot,
            RoutineEnd {
                title: "Check",
                run_id: None,
                result: Ok(Some(text)),
                important_updates: true,
            },
            2,
        );
        assert!(rang.lock().unwrap().is_empty(), "{text}");
    }
}
