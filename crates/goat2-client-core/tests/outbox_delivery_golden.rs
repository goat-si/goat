//! Replays the shared outbox steps (`tests/fixtures/outbox-delivery.json`) through [OutboxDeliveryEngine], with
//! uncertain messages held for the person as in the apps. The same file runs through `packages/goat2-client/src/outbox.ts`
//! in `packages/goat2-client/src/outboxGolden.test.ts`.

use goat2_client_core::outbox_delivery::{
    OutboxDeliveryEngine, OutboxEnqueueRequest, OutboxEntryKind, OutboxEntryStatus, RetryPolicy,
};
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

const ENVIRONMENT: &str = "env-1";

/// The outbox of one paired host, its current socket and a clock that moves one second per step.
struct Phone {
    engine: OutboxDeliveryEngine,
    socket: u64,
    now_ms: u64,
}

impl Phone {
    fn new() -> Self {
        let mut engine = OutboxDeliveryEngine::new(RetryPolicy::default());
        engine.set_migration_cleanup_complete(true);
        engine.set_hold_uncertain_messages(true);
        Self {
            engine,
            socket: 1,
            now_ms: 1_000,
        }
    }

    fn is_uncertain(&self, id: &str) -> bool {
        self.engine
            .list_uncertain(Some(ENVIRONMENT), None)
            .iter()
            .any(|held| held.entry_id == id)
    }

    /// Runs one step and returns the ids it sent.
    fn step(&mut self, step: &Value) -> Vec<String> {
        self.now_ms += 1_000;
        let now = self.now_ms;
        let id = || text(step, "id");
        match text(step, "op") {
            "add" => {
                let request = OutboxEnqueueRequest {
                    entry_id: id().to_owned(),
                    client_request_id: id().to_owned(),
                    environment_id: ENVIRONMENT.to_owned(),
                    scope_id: text(step, "threadId").to_owned(),
                    kind: OutboxEntryKind::ThreadMessage,
                    payload_json: json!({ "text": id() }).to_string(),
                    attachment_paths: Vec::new(),
                    tombstone_epoch: None,
                };
                self.engine.enqueue(request, now).expect("enqueue");
            }
            "flush" => {
                let sent = self
                    .engine
                    .take_ready_for_dispatch(ENVIRONMENT, self.socket, now, 64)
                    .expect("dispatch");
                return sent
                    .into_iter()
                    .map(|entry| entry.client_request_id)
                    .collect();
            }
            // The answer and the log line both prove that the host has the message. One for a message that was
            // discarded before is taken without an error and changes nothing.
            "accepted" | "delivered" => {
                self.engine.ack_delivered(id(), now).expect("ack");
            }
            "refused" => {
                let error = text(step, "message").to_owned();
                self.engine
                    .record_permanent_failure(id(), self.socket, error, now)
                    .expect("refusal");
            }
            "disconnect" => {
                self.engine
                    .on_socket_disconnected(ENVIRONMENT, self.socket, now)
                    .expect("disconnect");
                self.socket += 1;
            }
            "restart" => {
                let (engine, _) = OutboxDeliveryEngine::from_snapshot(
                    self.engine.to_snapshot(),
                    RetryPolicy::default(),
                )
                .expect("restore");
                self.engine = engine;
                self.engine.set_hold_uncertain_messages(true);
                self.socket += 1;
            }
            "resend" => {
                let status = self.engine.get_entry(id()).map(|entry| entry.status);
                if self.is_uncertain(id()) {
                    self.engine.resend_uncertain(id(), now).expect("resend");
                } else if status == Some(OutboxEntryStatus::FailedPermanent) {
                    self.engine.retry_failed_entry(id(), now).expect("retry");
                }
            }
            "discard" => {
                self.engine.discard_uncertain(id(), now).expect("discard");
            }
            other => panic!("unknown step {other}"),
        }
        Vec::new()
    }

    fn entries(&self) -> Vec<[String; 2]> {
        self.engine
            .list_entries(Some(ENVIRONMENT), None)
            .into_iter()
            .map(|entry| {
                let status = match entry.status {
                    _ if self.is_uncertain(&entry.entry_id) => "unconfirmed",
                    OutboxEntryStatus::Queued | OutboxEntryStatus::RetryScheduled => "queued",
                    OutboxEntryStatus::InFlight => "sending",
                    OutboxEntryStatus::FailedPermanent => "failed",
                    OutboxEntryStatus::Delivered => "confirmed",
                };
                [entry.client_request_id, status.to_owned()]
            })
            .collect()
    }
}

fn replay_steps(input: &Value) -> Value {
    let mut phone = Phone::new();
    input["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|step| {
            let sent = phone.step(step);
            json!({ "sent": sent, "entries": phone.entries() })
        })
        .collect()
}

#[test]
fn rust_outbox_gives_the_answers_of_the_typescript_outbox() {
    golden::replay(
        include_str!("fixtures/outbox-delivery.json"),
        &[("steps", replay_steps)],
    );
}
