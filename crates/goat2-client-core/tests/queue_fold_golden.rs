//! Replays the shared thread logs (`tests/fixtures/queue-fold.json`) through [ThreadControlFoldProjector]. The same
//! file runs through `packages/goat2-client/src/queueFold.ts` in `packages/goat2-client/src/queueFoldGolden.test.ts`.

use goat2_client_core::thread_control::{ProjectedQueuedInput, ThreadControlFoldProjector};
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;

fn ids(inputs: &[ProjectedQueuedInput]) -> String {
    let ids: Vec<&str> = inputs.iter().map(|input| input.input_id.as_str()).collect();
    ids.join(",")
}

/// What a client shows of the fold, on one line.
fn shown(projector: &ThreadControlFoldProjector) -> String {
    let fold = projector.snapshot();
    let resends: Vec<String> = fold
        .open_resend_items
        .iter()
        .map(|item| format!("{}[{}]", item.request_id, ids(&item.held_inputs)))
        .collect();
    let requests: Vec<&str> = fold
        .all_open_requests
        .iter()
        .map(|request| request.request_id.as_str())
        .collect();
    format!(
        "run={} engine={} last={} queued={} starting={} pending={} steered={} resend={} requests={}",
        fold.active_run_id.unwrap_or_default(),
        fold.active_run_reached_engine,
        fold.last_run_outcome.unwrap_or_default(),
        ids(&fold.visible_queued_inputs),
        ids(&fold.starting_inputs),
        ids(&fold.pending_steers),
        ids(&fold.steered_inputs),
        resends.join(","),
        requests.join(","),
    )
}

fn replay_lines(input: &Value) -> Value {
    let mut projector = ThreadControlFoldProjector::new();
    if !input["fold"].is_null() {
        projector
            .apply_checkpoint_fold_json(&input["fold"].to_string(), None)
            .expect("fold");
    }
    let mut answers = vec![shown(&projector)];
    for line in input["lines"].as_array().expect("lines") {
        projector.apply_event_json(&line.to_string()).expect("line");
        answers.push(shown(&projector));
    }
    json!(answers)
}

#[test]
fn rust_fold_gives_the_answers_of_the_typescript_fold() {
    golden::replay(
        include_str!("fixtures/queue-fold.json"),
        &[("chosen", replay_lines), ("random", replay_lines)],
    );
}
