//! Streaming and role reconciliation, interrupts across native descendants, and child policies
//! (`opencode-admission-lifecycle.test.ts`).

use serde_json::json;

use super::*;

impl Harness {
    async fn part(&self, id: &str, message: &str, kind: &str, text: &str) {
        let session = self.engine_ref();
        self.send("message.part.updated", json!({"sessionID": session, "time": 1, "part": {"id": id, "sessionID": session, "messageID": message, "type": kind, "text": text}})).await;
    }

    async fn delta(&self, part: &str, message: &str, delta: &str) {
        self.send("message.part.delta", json!({"sessionID": self.engine_ref(), "messageID": message, "partID": part, "field": "text", "delta": delta})).await;
    }

    async fn role(&self, id: &str, role: &str, completed: bool) {
        let session = self.engine_ref();
        let time = if completed {
            json!({"completed": 2})
        } else {
            json!({"created": 1})
        };
        self.send("message.updated", json!({"sessionID": session, "info": {"id": id, "sessionID": session, "role": role, "time": time}})).await;
    }

    fn history_part(&self, text: &str) -> serde_json::Value {
        json!([{"info": {"id": "assistant-early", "role": "assistant"}, "parts": [{"id": "part-early", "sessionID": self.engine_ref(), "messageID": "assistant-early", "type": "text", "text": text}]}])
    }

    /// An early `delta`, then the part's snapshot `text` and its assistant role, all while the
    /// turn's prompt is held; the turn is admitted afterwards. The turn id.
    async fn early_delta_turn(&self, delta: &str, text: &str) -> String {
        let gate = self.fake.hold_prompt();
        let starting = self.spawn_turn("hold");
        gate.reached().await;
        self.delta("part-early", "assistant-early", delta).await;
        self.part("part-early", "assistant-early", "text", text)
            .await;
        self.role("assistant-early", "assistant", false).await;
        gate.release();
        match starting.await.unwrap() {
            TurnStartResult::Accepted { turn_id } => turn_id,
            other => panic!("not admitted: {other:?}"),
        }
    }

    fn aborted(&self) -> Vec<String> {
        self.fake
            .calls_of("abort")
            .iter()
            .map(|args| args["sessionID"].as_str().unwrap_or("").to_owned())
            .collect()
    }
}

#[tokio::test]
async fn reasoning_streams_on_its_item_only_once_the_assistant_role_is_known() {
    let h = start().await;
    h.turn("hold").await;
    h.settle().await;
    h.part("r", "assistant", "reasoning", "Think").await;
    assert_eq!(h.sink.count(|event| matches!(event, Ev::Content { .. })), 0);
    h.role("assistant", "assistant", false).await;
    h.delta("r", "assistant", " more").await;
    h.role("assistant", "assistant", true).await;
    h.idle().await;
    h.sink.finished().await;
    let deltas: Vec<(String, ContentStreamKind, String)> = h
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Ev::Content {
                item, kind, text, ..
            } => Some((item, kind, text)),
            _ => None,
        })
        .collect();
    assert!(
        deltas
            .iter()
            .all(|(item, kind, _)| item == "r" && *kind == ContentStreamKind::ReasoningText)
    );
    assert_eq!(
        deltas
            .iter()
            .map(|(_, _, text)| text.as_str())
            .collect::<String>(),
        "Think more"
    );
    let last = h.sink.position(|event| matches!(event, Ev::Content { .. }));
    let completed = h.sink.position(|event| matches!(event, Ev::Item { item, .. } if item["id"] == "r" && item["type"] == "reasoning"));
    assert!(completed > last);
    assert_eq!(h.sink.items("reasoning")[0]["text"], "Think more");
    h.shutdown().await;
}

#[tokio::test]
async fn a_user_part_arriving_before_its_role_never_becomes_assistant_output() {
    let h = start().await;
    let gate = h.fake.hold_prompt();
    let starting = h.spawn_turn("hold");
    gate.reached().await;
    h.part("user-part", "user-message", "text", "private user input")
        .await;
    h.role("user-message", "user", false).await;
    gate.release();
    let TurnStartResult::Accepted { turn_id } = starting.await.unwrap() else {
        panic!("not admitted")
    };
    h.session.interrupt(&turn_id).await.unwrap();
    h.sink.finished().await;
    assert!(!format!("{:?}", h.sink.events()).contains("private user input"));
    h.shutdown().await;
}

#[tokio::test]
async fn an_assistant_part_is_recovered_from_history_or_fails_visibly() {
    for recover in [true, false] {
        let fake = Fake::start().await;
        let history = if recover {
            json!([{"info": {"id": "assistant-late", "role": "assistant"}}])
        } else {
            json!([])
        };
        fake.set_history(history);
        let h = start_with(&fake, params()).await;
        h.turn("hold").await;
        h.busy().await;
        h.part("late-part", "assistant-late", "text", "Recovered")
            .await;
        h.idle().await;
        let outcome = h.sink.finished().await;
        if recover {
            assert_eq!(outcome, TurnOutcome::Done);
        } else {
            assert_eq!(
                outcome,
                TurnOutcome::Failed {
                    reason: "OpenCode message role could not be determined".into()
                }
            );
        }
        let recovered = h
            .sink
            .items("assistant_message")
            .iter()
            .any(|item| item["text"] == "Recovered");
        assert_eq!(recovered, recover);
        h.settle().await;
        assert_eq!(h.sink.count(is_finished), 1);
        h.shutdown().await;
    }
}

#[tokio::test]
async fn a_text_delta_before_its_part_survives_until_the_role_is_known() {
    let fake = Fake::start().await;
    let h = start_with(&fake, params()).await;
    fake.set_history(h.history_part("Hello world"));
    let turn = h.early_delta_turn(" world", "Hello").await;
    h.session.interrupt(&turn).await.unwrap();
    h.sink.finished().await;
    assert_eq!(h.sink.text(), "Hello world");
    assert!(
        h.sink
            .items("assistant_message")
            .iter()
            .any(|item| item["text"] == "Hello world")
    );
    h.shutdown().await;
}

#[tokio::test]
async fn an_early_delta_inside_a_later_snapshot_is_not_duplicated() {
    let fake = Fake::start().await;
    let h = start_with(&fake, params()).await;
    fake.set_history(h.history_part("Hello world!"));
    let turn = h.early_delta_turn(" world", "Hello world!").await;
    h.session.interrupt(&turn).await.unwrap();
    h.sink.finished().await;
    assert_eq!(h.sink.text(), "Hello world!");
    assert!(
        h.sink
            .items("assistant_message")
            .iter()
            .any(|item| item["text"] == "Hello world!")
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_repeated_early_delta_is_recovered_from_native_history() {
    let fake = Fake::start().await;
    let h = start_with(&fake, params()).await;
    fake.set_history(h.history_part("cat dog cat"));
    h.early_delta_turn("cat", "cat dog ").await;
    h.busy().await;
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    assert_eq!(h.sink.text(), "cat dog cat");
    assert!(
        h.sink
            .items("assistant_message")
            .iter()
            .any(|item| item["text"] == "cat dog cat")
    );
    h.shutdown().await;
}

#[tokio::test]
async fn an_ambiguous_early_delta_fails_visibly_without_native_history() {
    let h = start().await;
    h.early_delta_turn("cat", "cat dog ").await;
    h.busy().await;
    h.idle().await;
    assert!(failed(&h.sink.finished().await));
    assert_eq!(h.sink.count(|event| matches!(event, Ev::Text { .. })), 0);
    assert!(h.sink.items("assistant_message").is_empty());
    h.shutdown().await;
}

#[tokio::test]
async fn shutdown_fails_a_turn_whose_text_cannot_be_reconciled() {
    let h = start().await;
    h.early_delta_turn("cat", "cat dog ").await;
    h.settle().await;
    h.shutdown().await;
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode message could not be reconciled during shutdown".into()
        }]
    );
}

#[tokio::test]
async fn a_failed_history_reconciliation_waits_for_descendant_cleanup() {
    let h = start().await;
    h.fake.set_children(&h.engine_ref(), &["child-1"]);
    let history = h.fake.hold_history();
    let child = h.fake.hold_abort("child-1");
    let turn = h.early_delta_turn("cat", "cat dog ").await;
    h.busy().await;
    h.idle().await;
    history.reached().await;
    let stopping = h.spawn_interrupt(&turn);
    child.reached().await;
    history.fail();
    history.finished().await;
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    child.release();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        h.sink.finished().await,
        TurnOutcome::Failed {
            reason: "OpenCode message role could not be determined".into()
        }
    );
    h.shutdown().await;
}

#[tokio::test]
async fn interrupt_stops_native_descendants_before_reporting_completion() {
    let h = start().await;
    let session = h.engine_ref();
    h.fake.set_children(&session, &["child-1"]);
    h.fake.set_children("child-1", &["grandchild-1"]);
    let child = h.fake.hold_abort("child-1");
    let turn = h.turn("hold").await;
    h.settle().await;
    let stopping = h.spawn_interrupt(&turn);
    child.reached().await;
    h.idle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    child.release();
    stopping.await.unwrap().unwrap();
    assert_eq!(h.sink.finished().await, TurnOutcome::Interrupted);
    assert_eq!(h.aborted(), [session.as_str(), "child-1", "grandchild-1"]);
    h.shutdown().await;
}

#[tokio::test]
async fn a_descendant_abort_failure_fails_the_session_instead_of_claiming_interruption() {
    let h = start().await;
    h.fake.set_children(&h.engine_ref(), &["child-1"]);
    h.fake.fail_abort("child-1");
    let turn = h.turn("hold").await;
    let error = h.session.interrupt(&turn).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "engine transport failed: OpenCode interrupt failed"
    );
    let exits: Vec<Ev> = h
        .sink
        .events()
        .into_iter()
        .filter(|event| matches!(event, Ev::Exited { .. }))
        .collect();
    assert_eq!(
        exits,
        [Ev::Exited {
            reason: "OpenCode interrupt could not be confirmed".into()
        }]
    );
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode interrupt could not be confirmed".into()
        }]
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_provider_failure_during_descendant_stop_stays_failed() {
    let h = start().await;
    h.fake.set_children(&h.engine_ref(), &["child-1"]);
    let child = h.fake.hold_abort("child-1");
    let turn = h.turn("hold").await;
    h.busy().await;
    let stopping = h.spawn_interrupt(&turn);
    child.reached().await;
    h.send("session.error", json!({"sessionID": h.engine_ref(), "error": {"name": "UnknownError", "data": {"message": "synthetic"}}})).await;
    h.idle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    child.release();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        h.sink.finished().await,
        TurnOutcome::Failed {
            reason: "OpenCode turn failed".into()
        }
    );
    h.shutdown().await;
}

#[tokio::test]
async fn native_children_keep_their_restrictions_under_the_parent_policy() {
    let fake = Fake::start().await;
    let h = start_with(
        &fake,
        StartParams {
            settings: settings_for("test/model", RuntimeMode::ApprovalRequired),
            ..params()
        },
    )
    .await;
    h.send("session.created", json!({"sessionID": "child-1", "info": {"id": "child-1", "parentID": h.engine_ref(), "permission": [{"permission": "bash", "pattern": "*", "action": "allow"}, {"permission": "edit", "pattern": "/private/*", "action": "deny"}]}})).await;
    let update = &fake.updates_of("child-1")[0];
    let rules = update["permission"].as_array().unwrap();
    assert!(
        rules
            .iter()
            .any(|rule| rule["permission"] == "read" && rule["action"] == "allow")
    );
    assert!(
        !rules
            .iter()
            .any(|rule| rule["permission"] == "bash" && rule["action"] == "allow")
    );
    assert_eq!(
        rules.last().unwrap(),
        &json!({"permission": "edit", "pattern": "/private/*", "action": "deny"})
    );
    assert_eq!(update["metadata"]["goatSubagentDeny"], false);
    // A second notice of the same child does not rewrite its policy.
    h.send("session.updated", json!({"sessionID": "child-1", "info": {"id": "child-1", "parentID": h.engine_ref(), "permission": []}})).await;
    assert_eq!(fake.updates_of("child-1").len(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn a_child_policy_that_cannot_be_read_breaks_the_session() {
    let h = start().await;
    h.send("session.created", json!({"sessionID": "child-1", "info": {"id": "child-1", "parentID": h.engine_ref(), "permission": [{"permission": "bash"}]}})).await;
    assert_eq!(
        h.sink.events(),
        vec![Ev::Exited {
            reason: "OpenCode could not apply the child session policy".into()
        }]
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_malformed_bus_event_ends_the_session() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.settle().await;
    // A bus event that is not an object with properties is a stream failure.
    h.fake.push("ignored", json!(null));
    h.sink
        .wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Exited { .. }))
        })
        .await;
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode event stream failed".into()
        }]
    );
    assert!(matches!(
        h.session.steer(&turn, input("late")).await,
        SteerResult::Declined { .. }
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn an_ended_event_stream_ends_the_session() {
    let h = start().await;
    h.turn("hold").await;
    h.settle().await;
    h.fake.end_events();
    h.sink
        .wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Exited { .. }))
        })
        .await;
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode event stream ended".into()
        }]
    );
    assert_eq!(
        h.sink.events().last(),
        Some(&Ev::Exited {
            reason: "OpenCode event stream ended".into()
        })
    );
    h.shutdown().await;
}

/// Review R2 P1: OpenCode 1.x replays nothing after a dropped stream, so an approval or idle sent
/// in the gap would be lost. A stream that fails mid-turn breaks the session (the turn fails, the
/// host is told once) instead of reconnecting silently; the next start resumes and reconciles.
#[tokio::test]
async fn a_stream_that_fails_mid_turn_breaks_the_session() {
    let h = start().await;
    let turn = h.turn("hello").await;
    h.fake.fail_events();
    let outcome = h.sink.finished().await;
    assert_eq!(
        outcome,
        TurnOutcome::Failed {
            reason: "OpenCode event stream failed".into()
        },
        "turn {turn}"
    );
    h.sink
        .wait(|events| {
            events.iter().any(|event| {
                matches!(event, Ev::Exited { reason } if reason == "OpenCode event stream failed")
            })
        })
        .await;
    assert_eq!(
        h.fake.count("subscribe"),
        1,
        "subscribed once, no silent resubscription"
    );
    h.shutdown().await;
}

/// Review R1 P1-2: a session whose first event subscription fails is never handed out (a turn
/// accepted without a live stream could lose its terminal and approval events); the start fails,
/// creates no OpenCode session and leaves the server to the caller to close.
#[tokio::test]
async fn a_failed_first_event_subscription_fails_the_start() {
    let fake = Fake::start().await;
    fake.refuse_events();
    let Err((error, _sink, _server)) = try_start(&fake, params(), "", false).await else {
        panic!("the start must fail without a live event stream");
    };
    assert!(matches!(error, EngineError::StartFailed(_)), "{error:?}");
    assert_eq!(fake.count("create"), 0, "no OpenCode session was created");
}
