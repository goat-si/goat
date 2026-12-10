//! Steer settlement, idle reconciliation and turn usage (`opencode-admission.test.ts`).

use serde_json::{Value, json};

use super::*;

impl Harness {
    async fn status_event(&self, kind: &str) {
        self.send(
            "session.status",
            json!({"sessionID": self.engine_ref(), "status": {"type": kind}}),
        )
        .await;
    }

    /// A busy turn with one accepted, unread steer.
    async fn steered(&self) -> String {
        let turn = self.turn("hold").await;
        self.busy().await;
        assert_eq!(
            self.session
                .steer(&turn, input_id("steer", "unread-steer"))
                .await,
            SteerResult::Accepted
        );
        self.settle().await;
        turn
    }

    fn usages(&self) -> Vec<Value> {
        self.sink
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Ev::Usage { usage, .. } => Some(serde_json::to_value(usage).unwrap()),
                _ => None,
            })
            .collect()
    }

    async fn step(&self, id: &str, message: &str, input: i64) {
        let session = self.engine_ref();
        self.send("message.part.updated", json!({"sessionID": session, "part": {"id": id, "sessionID": session, "messageID": message, "type": "step-finish", "reason": "stop", "cost": 0, "tokens": {"input": input, "output": 8, "reasoning": 2, "cache": {"read": 3, "write": 4}}}})).await;
    }

    async fn assistant(&self, id: &str, parent: &str) {
        let session = self.engine_ref();
        self.send("message.updated", json!({"sessionID": session, "info": {"id": id, "sessionID": session, "role": "assistant", "parentID": parent, "time": {}}})).await;
    }
}

#[tokio::test]
async fn busy_supersedes_an_in_flight_idle_reconciliation_for_an_accepted_steer() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    let prompt = h.fake.hold_prompt();
    let status = h.fake.hold_status(false);
    let steering = h.spawn_steer(&turn, "steer", "unread-steer");
    prompt.reached().await;
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    prompt.release();
    assert_eq!(steering.await.unwrap(), SteerResult::Accepted);
    status.reached().await;
    h.status_event("busy").await;
    status.release();
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    h.shutdown().await;
}

#[tokio::test]
async fn a_queued_busy_event_overtakes_an_idle_snapshot_during_steer_reconciliation() {
    let h = start().await;
    h.steered().await;
    h.fake.set_status(&h.engine_ref(), "idle");
    let status = h.fake.hold_status(true);
    h.fake
        .push("session.idle", json!({"sessionID": h.engine_ref()}));
    status.reached().await;
    h.fake.set_status(&h.engine_ref(), "busy");
    h.status_event("busy").await;
    status.release();
    h.settle().await;
    assert_eq!(
        h.sink.count(|event| is_finished(event) || is_steer(event)),
        0
    );
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    h.shutdown().await;
}

#[tokio::test]
async fn an_older_idle_status_answer_cannot_overtake_a_newer_reconciliation() {
    let h = start().await;
    h.steered().await;
    h.fake.set_status(&h.engine_ref(), "idle");
    let first = h.fake.hold_status(true);
    h.idle().await;
    first.reached().await;
    h.fake.set_status(&h.engine_ref(), "busy");
    let second = h.fake.hold_status(true);
    h.status_event("idle").await;
    second.reached().await;
    first.release();
    h.settle().await;
    assert_eq!(
        h.sink.count(|event| is_finished(event) || is_steer(event)),
        0
    );
    second.release();
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    h.shutdown().await;
}

#[tokio::test]
async fn a_newer_idle_reconciliation_finishes_while_the_superseded_read_is_stalled() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    let prompt = h.fake.hold_prompt();
    h.fake.set_status(&h.engine_ref(), "idle");
    let first = h.fake.hold_status(true);
    let steering = h.spawn_steer(&turn, "steer", "unread-steer");
    prompt.reached().await;
    h.idle().await;
    prompt.release();
    assert_eq!(steering.await.unwrap(), SteerResult::Accepted);
    first.reached().await;
    let second = h.fake.hold_status(true);
    h.idle().await;
    second.reached().await;
    second.release();
    h.sink.finished().await;
    let settled = h.sink.position(is_steer).unwrap();
    assert!(settled < h.sink.position(is_finished).unwrap());
    first.release();
    h.shutdown().await;
}

#[tokio::test]
async fn steer_message_reconciliation_keeps_the_reader_available_for_newer_activity() {
    let h = start().await;
    h.steered().await;
    let message = h.last_prompt_id();
    h.fake.set_status(&h.engine_ref(), "idle");
    let status = h.fake.hold_status(true);
    let session = h.engine_ref();
    h.fake.push("session.idle", json!({"sessionID": session}));
    status.reached().await;
    h.fake.push("message.updated", json!({"sessionID": session, "info": {"id": message, "sessionID": session, "role": "user", "time": {}}}));
    h.fake.set_status(&session, "busy");
    h.status_event("busy").await;
    status.release();
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    h.fake.set_status(&session, "idle");
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    h.shutdown().await;
}

#[tokio::test]
async fn accepted_steers_settle_before_the_turn_finishes_read_or_cancelled() {
    for read in [true, false] {
        let h = start().await;
        let turn = h.turn("hold").await;
        h.busy().await;
        let mut inputs = input_id("steer-a", "unread-steer");
        inputs.extend(input_id("steer-b", ""));
        assert_eq!(h.session.steer(&turn, inputs).await, SteerResult::Accepted);
        if read {
            let message = h.last_prompt_id();
            let session = h.engine_ref();
            h.send("message.updated", json!({"sessionID": session, "info": {"id": message, "sessionID": session, "role": "user", "time": {"created": 1}}})).await;
        }
        h.session.interrupt(&turn).await.unwrap();
        h.sink.finished().await;
        let settled = h.sink.position(is_steer).unwrap();
        assert!(settled < h.sink.position(is_finished).unwrap());
        let Ev::Steer { inputs, status, .. } = h.sink.events()[settled].clone() else {
            unreachable!()
        };
        assert_eq!(inputs, [InputId::new("steer-a"), InputId::new("steer-b")]);
        assert_eq!(matches!(status, SteerStatus::Completed), read, "{status:?}");
        assert_eq!(h.sink.count(is_steer), 1);
        h.shutdown().await;
    }
}

#[tokio::test]
async fn an_unread_accepted_steer_is_cancelled_when_the_turn_idles_normally() {
    let h = start().await;
    h.steered().await;
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    let settled = h
        .sink
        .position(|event| {
            matches!(
                event,
                Ev::Steer {
                    status: SteerStatus::Cancelled { .. },
                    ..
                }
            )
        })
        .unwrap();
    assert!(settled < h.sink.position(is_finished).unwrap());
    h.shutdown().await;
}

#[tokio::test]
async fn an_idle_before_a_steer_reply_is_reconciled_after_acceptance() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    let gate = h.fake.hold_prompt();
    let steering = h.spawn_steer(&turn, "steer-early-idle", "unread-steer");
    gate.reached().await;
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    gate.release();
    assert_eq!(steering.await.unwrap(), SteerResult::Accepted);
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    let settled = h
        .sink
        .position(|event| {
            matches!(
                event,
                Ev::Steer {
                    status: SteerStatus::Cancelled { .. },
                    ..
                }
            )
        })
        .unwrap();
    assert!(settled < h.sink.position(is_finished).unwrap());
    h.shutdown().await;
}

#[tokio::test]
async fn a_steer_is_declined_while_the_turn_is_not_steerable() {
    let h = start().await;
    let gate = h.fake.hold_prompt();
    let starting = h.spawn_turn("hold");
    gate.reached().await;
    assert!(matches!(
        h.session.steer("unknown-turn", input("x")).await,
        SteerResult::Declined { .. }
    ));
    gate.release();
    let TurnStartResult::Accepted { turn_id } = starting.await.unwrap() else {
        panic!("not admitted")
    };
    h.busy().await;
    assert!(matches!(
        h.session.steer(&turn_id, input("")).await,
        SteerResult::Declined { .. }
    ));
    assert_eq!(
        h.session
            .steer(&turn_id, input_id("r", "reject-prompt"))
            .await,
        SteerResult::Declined {
            reason: "OpenCode declined steering".into()
        }
    );
    // A declined steer restored the previous admission: the turn still ends normally.
    h.fake.set_status(&h.engine_ref(), "idle");
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    h.shutdown().await;
}

#[tokio::test]
async fn turn_usage_is_the_last_owned_step_and_ignores_malformed_or_foreign_usage() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.settle().await;
    let prompt = h.last_prompt_id();
    h.step("owned-step", "assistant-owned", 7).await;
    h.assistant("assistant-owned", &prompt).await;
    h.assistant("assistant-other", "foreign").await;
    h.step("other-step", "assistant-other", 100).await;
    h.step("bad-step", "assistant-owned", -1).await;
    h.idle().await;
    h.sink.finished().await;
    assert_eq!(
        h.usages(),
        [
            json!({"usedTokens": 22, "inputTokens": 14, "cachedInputTokens": 3, "outputTokens": 8, "reasoningOutputTokens": 2})
        ]
    );
    let usage = h
        .sink
        .position(|event| matches!(event, Ev::Usage { turn: Some(owner), .. } if *owner == turn))
        .unwrap();
    assert!(usage < h.sink.position(is_finished).unwrap());
    h.shutdown().await;
}

#[tokio::test]
async fn compaction_emits_one_completed_item_before_the_turn_ends() {
    let h = start().await;
    h.turn("hold").await;
    h.settle().await;
    let session = h.engine_ref();
    h.send("session.compacted", json!({"sessionID": session}))
        .await;
    h.send("session.compacted", json!({"sessionID": session}))
        .await;
    h.idle().await;
    h.sink.finished().await;
    let items = h.sink.items("compaction");
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(
        (
            item["status"].as_str(),
            item["driver"].as_str(),
            item["summary"].as_str()
        ),
        (
            Some("completed"),
            Some("opencode"),
            Some("Context compacted")
        )
    );
    assert_eq!(item["nativeItemRef"]["strength"], "weak");
    assert!(item.get("beforeTokenCount").is_none() && item.get("afterTokenCount").is_none());
    let compaction = h
        .sink
        .position(|event| matches!(event, Ev::Item { item, .. } if item["type"] == "compaction"));
    assert!(compaction < h.sink.position(is_finished));
    h.shutdown().await;
}

#[tokio::test]
async fn usage_follows_native_step_order_ownership_and_compaction() {
    for scenario in ["delayed-owner", "unresolved-owner", "compaction"] {
        let h = start().await;
        h.turn("hold").await;
        h.settle().await;
        let prompt = h.last_prompt_id();
        if scenario != "delayed-owner" {
            h.assistant("old", &prompt).await;
        }
        h.step("step-old", "old", 10).await;
        if scenario == "compaction" {
            h.send("session.compacted", json!({"sessionID": h.engine_ref()}))
                .await;
        } else {
            if scenario == "delayed-owner" {
                h.assistant("new", &prompt).await;
            }
            h.step("step-new", "new", 20).await;
            if scenario == "delayed-owner" {
                h.assistant("old", &prompt).await;
            }
        }
        h.idle().await;
        h.sink.finished().await;
        let usages = h.usages();
        if scenario == "delayed-owner" {
            assert_eq!(usages.len(), 1);
            assert_eq!(usages[0]["inputTokens"], 27, "{scenario}");
        } else {
            assert!(usages.is_empty(), "{scenario}: {usages:?}");
        }
        h.shutdown().await;
    }
}

#[tokio::test]
async fn a_later_compaction_voids_intervening_and_replayed_usage() {
    for replay in [false, true] {
        let h = start().await;
        h.turn("hold").await;
        h.settle().await;
        let prompt = h.last_prompt_id();
        let session = h.engine_ref();
        h.send("session.compacted", json!({"sessionID": session}))
            .await;
        if !replay {
            h.assistant("assistant", &prompt).await;
        }
        h.step("step", "assistant", 20).await;
        h.send("session.compacted", json!({"sessionID": session}))
            .await;
        if replay {
            h.step("step", "assistant", 20).await;
            h.assistant("assistant", &prompt).await;
        }
        h.idle().await;
        h.sink.finished().await;
        assert!(h.usages().is_empty(), "replay={replay}");
        assert_eq!(h.sink.items("compaction").len(), 1);
        h.shutdown().await;
    }
}

#[tokio::test]
async fn context_usage_carries_the_model_input_limit_from_the_catalog() {
    let fake = Fake::start().await;
    fake.set_model_limits(json!({"input": 1000, "context": 2000}));
    let h = start_with(&fake, params()).await;
    h.turn("hello").await;
    h.sink.finished().await;
    assert_eq!(h.usages()[0]["maxTokens"], 1000);
    h.shutdown().await;
}

#[tokio::test]
async fn a_steer_is_declined_after_native_completion_while_the_catalog_is_read() {
    let h = start().await;
    let gate = h.fake.hold_provider();
    let turn = h.turn("hello").await;
    gate.reached().await;
    assert!(matches!(
        h.session
            .steer(&turn, input_id("late", "unread-steer"))
            .await,
        SteerResult::Declined { .. }
    ));
    assert_eq!(h.fake.count("prompt"), 1);
    gate.release();
    h.shutdown().await;
}

#[tokio::test]
async fn native_activity_during_a_usage_lookup_voids_the_previous_idle() {
    let h = start().await;
    let gate = h.fake.hold_provider();
    h.turn("hello").await;
    gate.reached().await;
    h.status_event("busy").await;
    gate.release();
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    h.shutdown().await;
}

#[tokio::test]
async fn an_old_catalog_lookup_cannot_settle_a_later_idle() {
    let h = start().await;
    let first = h.fake.hold_provider();
    h.turn("hello").await;
    first.reached().await;
    h.status_event("busy").await;
    let second = h.fake.hold_provider();
    h.idle().await;
    second.reached().await;
    first.release();
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    second.release();
    h.sink.finished().await;
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn an_interrupt_during_a_usage_lookup_never_finishes_done() {
    let h = start().await;
    let gate = h.fake.hold_provider();
    let abort = h.fake.hold_abort(&h.engine_ref());
    let turn = h.turn("hello").await;
    gate.reached().await;
    let stopping = h.spawn_interrupt(&turn);
    abort.reached().await;
    abort.release();
    stopping.await.unwrap().unwrap();
    gate.release();
    assert_eq!(h.sink.finished().await, TurnOutcome::Interrupted);
    h.shutdown().await;
}

#[tokio::test]
async fn a_provider_failure_is_not_delayed_by_a_stalled_catalog() {
    let h = start().await;
    let gate = h.fake.hold_provider();
    h.turn("hello").await;
    gate.reached().await;
    h.send("session.error", json!({"sessionID": h.engine_ref(), "error": {"name": "UnknownError", "data": {"message": "synthetic"}}})).await;
    assert!(failed(&h.sink.finished().await));
    let count = h.sink.events().len();
    gate.release();
    h.settle().await;
    assert_eq!(h.sink.events().len(), count);
    h.shutdown().await;
}
