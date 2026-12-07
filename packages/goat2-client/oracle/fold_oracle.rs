// Canonical oracle for the client queue fold: replays seeded traces through crates/goat2-thread-store/src/fold.rs
// (the host's own fold) and prints the Fold after every line. Driven by oracle/run.sh, never built by the workspace.
//
// stdin: one JSON object per line, {"seed": n, "lines": [LogLine, ...]} (no checkpoint lines: the store never restores
// from them). stdout: one JSON object per trace, {"seed": n, "folds": [Fold, ...]}, or {"seed": n, "error": "..."}.
use std::io::{BufRead, Write};

use goat2_contracts::{Fold, LogLine, ThreadCard};

fn main() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("GOAT2_REPO"),
        "/crates/goat2-contracts/tests/fixtures/card_file/example.json"
    )))
    .expect("card fixture");
    let card0: ThreadCard = serde_json::from_value(fixture["card"].clone()).expect("card");
    let empty: Fold = serde_json::from_value(serde_json::json!({
        "activeRunId": null, "activeRunInputIds": [], "activeRunReachedEngine": false, "queuedInputs": [],
        "heldInputs": [], "openRequests": [], "runningChildIds": [], "lastRunOutcome": null,
        "counters": {"inputs": 0, "runs": 0, "items": 0}
    }))
    .expect("empty fold");
    let stdin = std::io::stdin();
    let mut out = std::io::BufWriter::new(std::io::stdout());
    for row in stdin.lock().lines() {
        let row = row.expect("stdin");
        if row.trim().is_empty() {
            continue;
        }
        let trace: serde_json::Value = serde_json::from_str(&row).expect("trace json");
        let seed = trace["seed"].clone();
        let mut card = card0.clone();
        let mut fold = empty.clone();
        let mut folds = Vec::new();
        let mut error = None;
        for (i, raw) in trace["lines"].as_array().expect("lines").iter().enumerate() {
            match serde_json::from_value::<LogLine>(raw.clone()) {
                Ok(line) => {
                    goat2_thread_store::fold::apply(&mut card, &mut fold, &line);
                    folds.push(serde_json::to_value(&fold).expect("fold json"));
                }
                Err(e) => {
                    error = Some(format!("line {i}: {e}"));
                    break;
                }
            }
        }
        let result = match error {
            Some(e) => serde_json::json!({"seed": seed, "error": e}),
            None => serde_json::json!({"seed": seed, "folds": folds}),
        };
        writeln!(out, "{result}").expect("stdout");
    }
}
