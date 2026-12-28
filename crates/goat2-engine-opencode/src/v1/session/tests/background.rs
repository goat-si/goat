//! Native work GOAT did not start: held background prompts, deferred user turns,
//! continuations, out-of-turn requests and detached children (`opencode-admission.test.ts` and
//! the detached-child scenarios of `opencode-admission-lifecycle.test.ts`).

use goat2_contracts::RequestOutcome;
use goat2_engine_api::RequestAnswer;
use serde_json::{Value, json};

use super::*;

impl Harness {
    /// A prompt from another client: its user message.
    async fn user_message(&self, id: &str) {
        let session = self.engine_ref();
        self.send("message.updated", json!({"sessionID": session, "info": {"id": id, "sessionID": session, "role": "user", "time": {}}})).await;
    }

    /// A foreign prompt that went busy: the session offers it; the offer key.
    async fn offer(&self, id: &str) -> String {
        self.user_message(id).await;
        self.busy().await;
        self.offers().last().cloned().expect("no offer")
    }

    fn offers(&self) -> Vec<String> {
        self.sink
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Ev::Offer { key } => Some(key),
                _ => None,
            })
            .collect()
    }

    fn exits(&self) -> usize {
        self.sink.count(|event| matches!(event, Ev::Exited { .. }))
    }

    async fn continuation(&self, key: &str) -> TurnStartResult {
        self.session
            .start_continuation(key, Vec::new(), settings())
            .await
    }

    /// A completed background `task` part naming `child`.
    async fn task(&self, id: &str, child: &str, output: &str) {
        let session = self.engine_ref();
        self.send("message.part.updated", json!({"sessionID": session, "part": {"id": id, "sessionID": session, "messageID": "assistant", "type": "tool", "tool": "task", "callID": format!("{id}-call"), "state": {"status": "completed", "input": {"prompt": "research"}, "output": output, "title": "Child", "metadata": {"sessionId": child, "background": true}, "time": {"start": 1, "end": 2}}}})).await;
    }

    async fn child_created(&self, child: &str) {
        self.send("session.created", json!({"sessionID": child, "info": {"id": child, "parentID": self.engine_ref(), "permission": []}})).await;
    }

    fn task_item(&self, turn: &str, id: &str) -> Vec<Value> {
        self.sink
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Ev::Item { turn: owner, item } if owner == turn && item["id"] == id => Some(item),
                _ => None,
            })
            .collect()
    }
}

#[tokio::test]
async fn a_background_prompt_is_offered_held_and_replayed_once() {
    let h = start().await;
    let session = h.engine_ref();
    let key = h.offer("background-prompt").await;
    h.send("permission.asked", json!({"id": "background-permission", "sessionID": session, "permission": "bash", "patterns": ["*"], "metadata": {}, "always": []})).await;
    assert!(h.sink.events().iter().any(
        |event| matches!(event, Ev::SessionOpened { key, .. } if key == "background-permission")
    ));
    h.session
        .answer_request(
            "background-permission",
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    h.send("message.updated", json!({"sessionID": session, "info": {"id": "background-answer", "sessionID": session, "role": "assistant", "parentID": "background-prompt", "time": {}}})).await;
    h.send("message.part.updated", json!({"sessionID": session, "part": {"id": "background-part", "sessionID": session, "messageID": "background-answer", "type": "text", "text": "hello"}})).await;
    h.idle().await;
    assert_eq!(h.sink.count(|event| matches!(event, Ev::Text { .. })), 0);
    assert!(matches!(
        h.continuation(&key).await,
        TurnStartResult::Accepted { .. }
    ));
    h.sink.finished().await;
    h.settle().await;
    assert_eq!(h.sink.outcomes(), vec![TurnOutcome::Done]);
    assert_eq!(h.sink.text(), "hello");
    assert!(matches!(
        h.continuation(&key).await,
        TurnStartResult::Declined { .. }
    ));
    assert_eq!(h.exits(), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn out_of_turn_requests_are_opened_answered_and_closed() {
    let h = start().await;
    let session = h.engine_ref();
    h.send("permission.asked", json!({"id": "outside-permission", "sessionID": session, "permission": "edit", "patterns": ["*"], "metadata": {}, "always": []})).await;
    h.send("question.asked", json!({"id": "outside-question", "sessionID": session, "questions": [{"header": "Color", "question": "Choose", "options": [{"label": "Blue", "description": "Color"}]}]})).await;
    let opened: Vec<(String, Option<Value>)> = h
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Ev::SessionOpened { key, item, .. } => Some((key, item)),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>(),
        ["outside-permission", "outside-question"]
    );
    let approval = opened[0].1.clone().unwrap();
    assert_eq!(approval["requestKind"], "file-change");
    assert_eq!(approval["prompt"], "OpenCode edit approval");
    assert_eq!(approval["providerTurnId"], Value::Null);
    let question = opened[1].1.clone().unwrap();
    assert_eq!(question["type"], "user_input_request");
    assert_eq!(question["questions"][0]["question"], "Choose");
    assert_eq!(question["providerTurnId"], Value::Null);
    h.session
        .answer_request(
            "outside-permission",
            RequestAnswer {
                outcome: RequestOutcome::AcceptForSession,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    h.session
        .answer_request(
            "outside-question",
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("Blue".into()),
                answers: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(h.fake.calls_of("permission.reply")[0]["reply"], "always");
    assert_eq!(
        h.fake.calls_of("question.reply")[0]["answers"],
        json!([["Blue"]])
    );
    let closed: Vec<String> = h
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Ev::Closed { key } => Some(key),
            _ => None,
        })
        .collect();
    assert_eq!(closed, ["outside-permission", "outside-question"]);
    assert_eq!(h.exits(), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn a_user_turn_takes_held_work_before_native_idle() {
    let h = start().await;
    let key = h.offer("background").await;
    h.fake.set_status(&h.engine_ref(), "busy");
    assert!(matches!(
        h.start_turn("hold").await,
        TurnStartResult::Accepted { .. }
    ));
    h.settle().await;
    assert_eq!(h.fake.count("prompt"), 0);
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    h.eventually(|h| h.fake.count("prompt") == 1).await;
    assert!(h.sink.events().contains(&Ev::Withdrawn { key }));
    assert_eq!(h.exits(), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn a_rejected_user_prompt_preserves_the_held_continuation() {
    let h = start().await;
    let key = h.offer("background").await;
    h.idle().await;
    assert!(matches!(
        h.start_turn("reject-prompt").await,
        TurnStartResult::Declined { .. }
    ));
    assert_eq!(h.offers().iter().filter(|offer| **offer == key).count(), 2);
    assert!(matches!(
        h.continuation(&key).await,
        TurnStartResult::Accepted { .. }
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn shutdown_releases_a_user_turn_waiting_for_held_work() {
    let h = start().await;
    h.offer("background").await;
    assert!(matches!(
        h.start_turn("hold").await,
        TurnStartResult::Accepted { .. }
    ));
    h.shutdown().await;
    assert_eq!(h.fake.count("prompt"), 0);
    assert_eq!(h.sink.outcomes(), vec![TurnOutcome::Interrupted]);
    assert_eq!(
        h.sink.count(|event| matches!(event, Ev::Withdrawn { .. })),
        1
    );
}

#[tokio::test]
async fn interrupt_cancels_a_deferred_prompt_and_never_sends_it() {
    let h = start().await;
    h.offer("background").await;
    let turn = h.turn("hold").await;
    assert!(matches!(
        h.session.steer(&turn, input_id("s", "steer")).await,
        SteerResult::Declined { .. }
    ));
    h.session.interrupt(&turn).await.unwrap();
    assert_eq!(h.sink.finished().await, TurnOutcome::Interrupted);
    h.settle().await;
    assert_eq!(h.fake.count("prompt"), 0);
    assert_eq!(h.sink.count(is_finished), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn a_deferred_turn_answers_a_background_question_before_its_prompt() {
    let h = start().await;
    h.offer("background").await;
    let turn = h.turn("hold").await;
    h.send("question.asked", json!({"id": "deferred-question", "sessionID": h.engine_ref(), "questions": [{"header": "Color", "question": "Choose", "options": []}]})).await;
    h.eventually(|h| h.sink.events().iter().any(|event| matches!(event, Ev::Opened { key, turn: owner, .. } if key == "deferred-question" && *owner == turn))).await;
    assert_eq!(h.fake.count("prompt"), 0);
    h.session
        .answer_request(
            "deferred-question",
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("Blue".into()),
                answers: None,
            },
        )
        .await
        .unwrap();
    h.idle().await;
    h.eventually(|h| h.fake.count("prompt") == 1).await;
    h.shutdown().await;
}

#[tokio::test]
async fn a_deferred_prompt_rejection_fails_the_accepted_turn() {
    let h = start().await;
    h.offer("background").await;
    assert!(matches!(
        h.start_turn("reject-prompt").await,
        TurnStartResult::Accepted { .. }
    ));
    h.idle().await;
    assert!(failed(&h.sink.finished().await));
    assert_eq!(h.sink.count(is_finished), 1);
    assert_eq!(h.fake.count("prompt"), 1);
    // A definite rejection leaves the session usable.
    assert!(matches!(
        h.start_turn("hold").await,
        TurnStartResult::Accepted { .. }
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn a_turn_taking_a_background_prompt_before_busy_is_accepted_without_blocking() {
    let h = start().await;
    h.user_message("background").await;
    assert!(matches!(
        h.start_turn("hold").await,
        TurnStartResult::Accepted { .. }
    ));
    h.busy().await;
    h.send("question.asked", json!({"id": "q-pre-offer", "sessionID": h.engine_ref(), "questions": [{"header": "Q", "question": "Confirm?", "options": []}]})).await;
    h.eventually(|h| {
        h.sink
            .events()
            .iter()
            .any(|event| matches!(event, Ev::Opened { key, .. } if key == "q-pre-offer"))
    })
    .await;
    assert_eq!(h.fake.count("prompt"), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn a_deferred_prompt_waits_through_a_later_buffered_busy_cycle() {
    let h = start().await;
    h.offer("first").await;
    h.idle().await;
    h.user_message("second").await;
    h.busy().await;
    assert!(matches!(
        h.start_turn("hold").await,
        TurnStartResult::Accepted { .. }
    ));
    h.settle().await;
    assert_eq!(h.fake.count("prompt"), 0);
    h.idle().await;
    h.eventually(|h| h.fake.count("prompt") == 1).await;
    h.shutdown().await;
}

#[tokio::test]
async fn an_uncertain_deferred_prompt_fences_later_turns() {
    let h = start().await;
    h.offer("background").await;
    assert!(matches!(
        h.start_turn("fail-prompt").await,
        TurnStartResult::Accepted { .. }
    ));
    h.idle().await;
    assert!(failed(&h.sink.finished().await));
    assert_eq!(
        h.start_turn("hold").await,
        TurnStartResult::Declined {
            reason: "OpenCode admission requires session recovery".into()
        }
    );
    h.shutdown().await;
}

#[tokio::test]
async fn deleting_the_native_session_withdraws_a_held_continuation() {
    let h = start().await;
    let key = h.offer("background").await;
    h.send("session.deleted", json!({"info": {"id": h.engine_ref()}}))
        .await;
    assert!(
        h.sink
            .events()
            .contains(&Ev::Withdrawn { key: key.clone() })
    );
    assert!(matches!(
        h.continuation(&key).await,
        TurnStartResult::Declined { .. }
    ));
    assert_eq!(
        h.sink.events().last(),
        Some(&Ev::Exited {
            reason: "OpenCode native session was deleted".into()
        })
    );
    assert_eq!(h.exits(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn background_context_overflow_before_busy_keeps_the_offer() {
    let h = start().await;
    h.user_message("background").await;
    h.send(
        "session.error",
        json!({"sessionID": h.engine_ref(), "error": {"name": "ContextOverflowError", "data": {}}}),
    )
    .await;
    h.busy().await;
    assert_eq!(h.offers().len(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn a_later_background_execution_is_offered_after_a_replayed_idle() {
    let h = start().await;
    let first = h.offer("first").await;
    h.idle().await;
    h.user_message("second").await;
    h.busy().await;
    assert!(matches!(
        h.continuation(&first).await,
        TurnStartResult::Accepted { .. }
    ));
    h.eventually(|h| h.offers().len() >= 2).await;
    h.settle().await;
    let offers = h.offers();
    assert_eq!(offers.len(), 2, "{:?}", h.sink.events());
    assert_ne!(offers[0], offers[1]);
    h.shutdown().await;
}

#[tokio::test]
async fn a_held_continuation_is_withdrawn_when_the_session_closes() {
    let h = start().await;
    let key = h.offer("external-prompt").await;
    h.shutdown().await;
    assert!(h.sink.events().contains(&Ev::Withdrawn { key }));
    assert_eq!(h.exits(), 0);
}

#[tokio::test]
async fn a_continuation_only_takes_its_own_offer_and_input() {
    let h = start().await;
    let key = h.offer("background").await;
    assert!(matches!(
        h.continuation("other-key").await,
        TurnStartResult::Declined { .. }
    ));
    let unexpected = h
        .session
        .start_continuation(&key, input("not the offer text"), settings())
        .await;
    assert_eq!(
        unexpected,
        TurnStartResult::Declined {
            reason: "OpenCode continuation received an unexpected input".into()
        }
    );
    let mode = settings_for("test/model", RuntimeMode::ApprovalRequired);
    assert!(matches!(
        h.session.start_continuation(&key, Vec::new(), mode).await,
        TurnStartResult::Declined { .. }
    ));
    let offered = input("OpenCode background work");
    assert!(matches!(
        h.session
            .start_continuation(&key, offered, settings())
            .await,
        TurnStartResult::Accepted { .. }
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn a_detached_child_stays_running_until_its_session_ends() {
    let h = start().await;
    let gate = h.fake.hold_prompt();
    let starting = h.spawn_turn("hold");
    gate.reached().await;
    h.child_created("child-1").await;
    h.task("task-1", "child-1", "").await;
    gate.release();
    assert!(matches!(
        starting.await.unwrap(),
        TurnStartResult::Accepted { .. }
    ));
    h.send("session.idle", json!({"sessionID": "child-1"}))
        .await;
    h.eventually(|h| h.sink.count(|event| matches!(event, Ev::Subagent { .. })) == 2)
        .await;
    let states: Vec<TurnItemStatus> = h
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Ev::Subagent { id, status, .. } if id == "task-1" => Some(status),
            _ => None,
        })
        .collect();
    assert_eq!(states, [TurnItemStatus::Running, TurnItemStatus::Completed]);
    h.shutdown().await;
}

impl Harness {
    /// A foreground `task` part in `status`, naming its child once it has one.
    async fn foreground(&self, id: &str, status: &str, child: Option<&str>) {
        let session = self.engine_ref();
        let mut state = json!({"status": status, "input": {"description": "Look", "prompt": "research"}, "time": {"start": 1}});
        if let Some(child) = child {
            state["metadata"] = json!({"sessionId": child});
        }
        match status {
            "completed" => {
                state["output"] = json!(
                    "<task id=\"c\" state=\"completed\">\n<task_result>\nfound it\n</task_result>\n</task>"
                );
            }
            "error" => state["error"] = json!("Task cancelled"),
            _ => {}
        }
        self.send("message.part.updated", json!({"sessionID": session, "part": {"id": id, "sessionID": session, "messageID": "assistant", "type": "tool", "tool": "task", "callID": format!("{id}-call"), "state": state}})).await;
    }

    /// Every subagent report as `(id, status)`.
    fn subagents(&self) -> Vec<(String, TurnItemStatus)> {
        self.sink
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Ev::Subagent { id, status, .. } => Some((id, status)),
                _ => None,
            })
            .collect()
    }

    /// End the turn the prompt "hold" keeps open.
    async fn end_turn(&self) {
        self.fake.set_status(&self.engine_ref(), "idle");
        self.idle().await;
        self.eventually(|h| h.sink.count(is_finished) == 1).await;
    }

    fn pending(&self) -> bool {
        self.session.has_pending_background_work()
    }
}

/// The host counts a subagent as live from its first running report until a terminal report or
/// item with the same id. The child session is named only after the first report, so an id
/// taken from it would leave the first one running for good.
#[tokio::test]
async fn a_task_keeps_one_subagent_id_from_pending_to_its_end() {
    for (end, status) in [
        ("completed", TurnItemStatus::Completed),
        ("error", TurnItemStatus::Failed),
    ] {
        let h = start().await;
        let turn = h.turn("hold").await;
        h.settle().await;
        h.foreground("task-1", "pending", None).await;
        h.foreground("task-1", "running", None).await;
        h.child_created("child-1").await;
        h.foreground("task-1", "running", Some("child-1")).await;
        h.foreground("task-1", end, Some("child-1")).await;
        let reports = h.subagents();
        assert!(reports.iter().all(|(id, _)| id == "task-1"), "{reports:?}");
        assert_eq!(reports.last().map(|(_, last)| last), Some(&status));
        let items = h.task_item(&turn, "task-1");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["subagentId"], "task-1");
        let result = if end == "error" {
            "Task cancelled"
        } else {
            "found it"
        };
        assert_eq!(items[0]["result"], result);
        assert!(!h.pending());
        h.shutdown().await;
    }
}

#[tokio::test]
async fn two_background_tasks_of_one_child_both_settle_when_it_ends() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.settle().await;
    h.child_created("child-1").await;
    h.task("task-1", "child-1", "").await;
    h.task("task-2", "child-1", "").await;
    h.end_turn().await;
    assert!(h.pending());
    h.send("session.idle", json!({"sessionID": "child-1"}))
        .await;
    for id in ["task-1", "task-2"] {
        let items = h.task_item(&turn, id);
        assert_eq!(items.len(), 1, "{id}");
        assert_eq!(items[0]["subagentId"], id);
    }
    assert!(!h.pending());
    h.shutdown().await;
}

/// A task moved to the background as its child finishes: the child's end comes before the part
/// that says so, and no second end follows.
#[tokio::test]
async fn a_child_that_ends_before_its_task_is_known_to_be_in_the_background_settles_it() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.settle().await;
    h.child_created("child-1").await;
    h.foreground("task-1", "running", Some("child-1")).await;
    h.send("session.idle", json!({"sessionID": "child-1"}))
        .await;
    // The part may be written again in between.
    h.foreground("task-1", "running", Some("child-1")).await;
    h.task("task-1", "child-1", "").await;
    let items = h.task_item(&turn, "task-1");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["status"], "completed");
    assert_eq!(
        h.subagents().last(),
        Some(&("task-1".to_owned(), TurnItemStatus::Completed))
    );
    assert!(!h.pending());
    // A second call to the same child: its earlier end says nothing about this run, nor does an end
    // it worked on after.
    h.foreground("task-2", "running", Some("child-1")).await;
    h.task("task-2", "child-1", "").await;
    assert!(h.pending());
    h.send("session.idle", json!({"sessionID": "child-1"}))
        .await;
    h.foreground("task-3", "running", Some("child-1")).await;
    h.send("session.idle", json!({"sessionID": "child-1"}))
        .await;
    h.send(
        "session.status",
        json!({"sessionID": "child-1", "status": {"type": "busy"}}),
    )
    .await;
    h.task("task-3", "child-1", "").await;
    h.end_turn().await;
    assert!(h.pending(), "the child works again");
    h.send("session.idle", json!({"sessionID": "child-1"}))
        .await;
    for id in ["task-2", "task-3"] {
        let items = h.task_item(&turn, id);
        assert_eq!(items.len(), 1, "{id}");
    }
    assert!(!h.pending());
    h.shutdown().await;
}

/// OpenCode writes old parts again (it marks their output compacted). That must not start a
/// settled background task over: its child never ends a second time.
#[tokio::test]
async fn an_old_background_task_written_again_does_not_run_again() {
    let h = start().await;
    h.turn("hold").await;
    h.settle().await;
    h.child_created("child-1").await;
    h.task("task-1", "child-1", "").await;
    h.end_turn().await;
    h.send("session.idle", json!({"sessionID": "child-1"}))
        .await;
    assert!(!h.pending());
    h.turn("hold").await;
    h.settle().await;
    let before = h.subagents();
    h.task("task-1", "child-1", "").await;
    // A task of an earlier GOAT process, which this session never saw run.
    let session = h.engine_ref();
    h.send("message.part.updated", json!({"sessionID": session, "part": {"id": "older", "sessionID": session, "messageID": "old", "type": "tool", "tool": "task", "callID": "c", "state": {"status": "completed", "input": {}, "output": "", "title": "Old", "metadata": {"sessionId": "child-0", "background": true}, "time": {"start": 1, "end": 2, "compacted": 3}}}})).await;
    assert_eq!(h.subagents(), before);
    assert!(!h.pending());
    h.shutdown().await;
}

#[tokio::test]
async fn held_work_open_requests_and_running_children_keep_the_server_alive() {
    let h = start().await;
    assert!(!h.pending());
    // A detached child.
    h.turn("hold").await;
    h.settle().await;
    h.child_created("child-1").await;
    h.task("task-1", "child-1", "").await;
    h.end_turn().await;
    assert!(h.pending());
    h.send("session.idle", json!({"sessionID": "child-1"}))
        .await;
    assert!(!h.pending());
    // A request outside a turn.
    h.send("permission.asked", json!({"id": "ask", "sessionID": h.engine_ref(), "permission": "bash", "patterns": ["*"], "metadata": {}, "always": []})).await;
    assert!(h.pending());
    h.send(
        "permission.replied",
        json!({"sessionID": h.engine_ref(), "requestID": "ask", "reply": "once"}),
    )
    .await;
    assert!(!h.pending());
    // A held wake.
    let key = h.offer("background").await;
    assert!(h.pending());
    h.idle().await;
    assert!(h.pending());
    assert!(matches!(
        h.continuation(&key).await,
        TurnStartResult::Accepted { .. }
    ));
    h.eventually(|h| h.sink.count(is_finished) == 2).await;
    assert!(!h.pending());
    h.shutdown().await;
}

#[tokio::test]
async fn a_detached_childs_late_result_belongs_to_its_finished_parent_turn() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.settle().await;
    h.child_created("late-child").await;
    h.send("message.updated", json!({"sessionID": h.engine_ref(), "info": {"id": "assistant", "sessionID": h.engine_ref(), "role": "assistant", "time": {}}})).await;
    h.task("late-task", "late-child", "result").await;
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    h.eventually(|h| h.sink.count(is_finished) == 1).await;
    let terminal = h
        .sink
        .position(|event| matches!(event, Ev::Finished { turn: owner, .. } if *owner == turn))
        .unwrap();
    h.send("session.idle", json!({"sessionID": "late-child"}))
        .await;
    let completed = h.sink.position(|event| matches!(event, Ev::Item { turn: owner, item } if *owner == turn && item["id"] == "late-task")).unwrap();
    assert!(completed > terminal);
    let item = &h.task_item(&turn, "late-task")[0];
    assert_eq!(
        (item["type"].as_str(), item["status"].as_str()),
        (Some("subagent"), Some("completed"))
    );
    assert_eq!(h.sink.count(is_finished), 1);
    assert_eq!(h.exits(), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn a_deleted_detached_child_is_interrupted_on_its_original_turn() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.settle().await;
    h.child_created("removed-child").await;
    h.task("removed-task", "removed-child", "").await;
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    h.settle().await;
    h.send("session.deleted", json!({"info": {"id": "removed-child"}}))
        .await;
    assert_eq!(
        h.task_item(&turn, "removed-task")[0]["status"],
        "interrupted"
    );
    assert_eq!(h.sink.count(is_finished), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn a_child_deletion_cannot_overtake_its_buffered_spawn() {
    let h = start().await;
    let gate = h.fake.hold_prompt();
    let starting = h.spawn_turn("hold");
    gate.reached().await;
    h.child_created("queued-child").await;
    h.task("queued-task", "queued-child", "").await;
    h.send("session.deleted", json!({"info": {"id": "queued-child"}}))
        .await;
    gate.release();
    let TurnStartResult::Accepted { turn_id } = starting.await.unwrap() else {
        panic!("not admitted")
    };
    h.eventually(|h| !h.task_item(&turn_id, "queued-task").is_empty())
        .await;
    assert_eq!(
        h.task_item(&turn_id, "queued-task")[0]["status"],
        "interrupted"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_held_wake_keeps_the_deletion_of_a_child_named_only_by_its_task() {
    let h = start().await;
    let key = h.offer("background").await;
    h.task("held-task", "held-child", "").await;
    h.send("session.deleted", json!({"info": {"id": "held-child"}}))
        .await;
    let TurnStartResult::Accepted { turn_id } = h.continuation(&key).await else {
        panic!("not admitted")
    };
    h.eventually(|h| !h.task_item(&turn_id, "held-task").is_empty())
        .await;
    assert_eq!(
        h.task_item(&turn_id, "held-task")[0]["status"],
        "interrupted"
    );
    assert_eq!(h.exits(), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn a_buffered_child_deletion_before_the_offer_survives_replay() {
    let h = start().await;
    h.user_message("background").await;
    h.task("preoffer-task", "preoffer-child", "").await;
    h.send("session.deleted", json!({"info": {"id": "preoffer-child"}}))
        .await;
    h.busy().await;
    let key = h.offers().pop().expect("no offer");
    let TurnStartResult::Accepted { turn_id } = h.continuation(&key).await else {
        panic!("not admitted")
    };
    h.eventually(|h| !h.task_item(&turn_id, "preoffer-task").is_empty())
        .await;
    assert_eq!(
        h.task_item(&turn_id, "preoffer-task")[0]["status"],
        "interrupted"
    );
    assert_eq!(h.exits(), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn a_buffered_childs_busy_status_cannot_offer_the_root_continuation() {
    let h = start().await;
    h.user_message("background").await;
    h.task("task", "child", "").await;
    h.send(
        "session.status",
        json!({"sessionID": "child", "status": {"type": "busy"}}),
    )
    .await;
    assert_eq!(h.offers().len(), 0);
    h.busy().await;
    assert_eq!(h.offers().len(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn a_held_wake_keeps_a_detached_childs_terminal_when_a_user_turn_takes_it() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.settle().await;
    h.child_created("late-child").await;
    h.task("late-task", "late-child", "result").await;
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 1);
    h.offer("background").await;
    h.send("session.idle", json!({"sessionID": "late-child"}))
        .await;
    h.idle().await;
    assert!(matches!(
        h.start_turn("hold").await,
        TurnStartResult::Accepted { .. }
    ));
    h.eventually(|h| !h.task_item(&turn, "late-task").is_empty())
        .await;
    h.settle().await;
    assert_eq!(h.task_item(&turn, "late-task").len(), 1);
    h.shutdown().await;
}

/// Stopping one background subagent stops it and what it started, not its sibling or the turn.
#[tokio::test]
async fn one_subagent_is_stopped_with_what_it_started_and_nothing_else() {
    let h = start().await;
    let turn = h.start_turn("hold").await;
    assert!(matches!(turn, TurnStartResult::Accepted { .. }), "{turn:?}");
    for child in ["one", "two"] {
        h.child_created(child).await;
        h.fake.set_status(child, "busy");
        h.task(&format!("task-{child}"), child, "started").await;
    }
    h.fake.set_children("one", &["nested"]);
    h.session.stop_subagent("task-one").await.unwrap();
    let stopped: Vec<Value> = (h.fake.calls_of("abort").iter())
        .map(|call| call["sessionID"].clone())
        .collect();
    assert_eq!(stopped, ["one", "nested"]);
    h.settle().await;
    assert!(h.sink.outcomes().is_empty(), "the turn goes on");
    let ended = h.session.stop_subagent("task-one").await;
    let unknown = h.session.stop_subagent("nobody").await;
    for answer in [ended, unknown] {
        assert!(
            matches!(answer, Err(goat2_engine_api::EngineError::Unavailable(_))),
            "{answer:?}"
        );
    }
    h.fake.fail_abort("two");
    let failed = h.session.stop_subagent("task-two").await;
    assert!(
        matches!(failed, Err(goat2_engine_api::EngineError::Transport(_))),
        "{failed:?}"
    );
    h.shutdown().await;
}
