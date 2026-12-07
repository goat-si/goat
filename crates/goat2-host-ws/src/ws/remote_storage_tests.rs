use serde_json::{Value, json};

use super::*;

fn run(id: &str, number: u64, state: &str, checked: u64) -> Value {
    json!({
        "runId": id, "number": number, "state": state, "trigger": "manual",
        "startedAt": "2026-12-07T00:00:00.000Z", "checked": checked, "total": 4,
        "counts": {"removed": 0, "kept": 0, "failed": 0}
    })
}

fn report(id: &str) -> Value {
    json!({
        "runId": id, "trigger": "manual", "startedAt": "2026-12-07T00:00:00.000Z",
        "finishedAt": "2026-12-07T00:00:01.000Z", "entries": [],
        "counts": {"removed": 1, "kept": 0, "failed": 0}, "omittedCount": 0, "bytesFreed": 10
    })
}

fn labels(frames: &[HostFrame]) -> Vec<String> {
    frames
        .iter()
        .map(|frame| match frame {
            HostFrame::StorageCleanupReport { report, .. } => format!(
                "report {}",
                report
                    .as_ref()
                    .and_then(|r| r.run_id.as_ref())
                    .map_or("none", |id| id.0.as_str())
            ),
            HostFrame::StorageCleanupRun { run, .. } => {
                format!(
                    "run {} {} {}",
                    run.run_id.0,
                    run.state.as_str(),
                    run.checked
                )
            }
            other => panic!("unexpected frame {other:?}"),
        })
        .collect()
}

#[test]
fn first_snapshot_replays_report_then_every_kept_run_and_later_ones_send_only_changes() {
    let mut state = FeedState::default();
    // A subscriber with no run yet still gets the (absent) report, so its feed becomes ready.
    let (frames, running) = state
        .frames("s", json!({ "report": null, "runs": [] }), None)
        .unwrap();
    assert_eq!(labels(&frames), ["report none"]);
    assert!(!running);

    let (frames, running) = state
        .frames(
            "s",
            json!({ "report": null, "runs": [run("b", 2, "running", 0)] }),
            None,
        )
        .unwrap();
    assert_eq!(labels(&frames), ["run b running 0"]);
    assert!(running);

    // Same snapshot again: nothing new.
    let (frames, _) = state
        .frames(
            "s",
            json!({ "report": null, "runs": [run("b", 2, "running", 0)] }),
            None,
        )
        .unwrap();
    assert!(frames.is_empty());

    // Progress, then the end and its report in one read (and a run c that started before the
    // read): the report goes first, the end of b is not lost behind c.
    let (frames, _) = state
        .frames(
            "s",
            json!({ "report": null, "runs": [run("b", 2, "running", 2)] }),
            None,
        )
        .unwrap();
    assert_eq!(labels(&frames), ["run b running 2"]);
    let (frames, running) = state
        .frames(
            "s",
            json!({ "report": report("b"), "runs": [run("b", 2, "finished", 4), run("c", 3, "running", 0)] }), None)
        .unwrap();
    assert_eq!(
        labels(&frames),
        ["report b", "run b finished 4", "run c running 0"]
    );
    assert!(running);
}

#[test]
fn a_snapshot_that_does_not_decode_ends_the_feed() {
    let mut state = FeedState::default();
    for bad in [
        json!({ "report": null }),
        json!({ "report": null, "runs": [{"runId": 1}] }),
        json!({ "report": null, "runs": [], "extra": true }),
    ] {
        assert_eq!(state.frames("s", bad, None).err(), Some(FeedEnd::Invalid));
    }
}

#[test]
fn remembered_runs_stay_bounded() {
    let mut state = FeedState::default();
    for n in 1..=200u64 {
        let id = format!("r{n}");
        state
            .frames(
                "s",
                json!({ "report": null, "runs": [run(&id, n, "finished", 4)] }),
                None,
            )
            .unwrap();
    }
    assert!(state.runs.len() <= MAX_REMEMBERED_RUNS);
    assert!(state.runs.contains_key("r200"));
}

#[test]
fn a_target_that_restarted_between_reads_ends_the_feed() {
    // A run shown running that the next snapshot no longer has (the target forgot it).
    let mut state = FeedState::default();
    state
        .frames(
            "s",
            json!({ "report": null, "runs": [run("b", 2, "running", 1)] }),
            None,
        )
        .unwrap();
    assert_eq!(
        state
            .frames("s", json!({ "report": null, "runs": [] }), None)
            .err(),
        Some(FeedEnd::Restarted)
    );
    // Run numbers that went back (a restarted target numbers its runs from 1 again).
    let mut state = FeedState::default();
    state
        .frames(
            "s",
            json!({ "report": null, "runs": [run("c", 3, "finished", 4)] }),
            None,
        )
        .unwrap();
    assert_eq!(
        state
            .frames(
                "s",
                json!({ "report": null, "runs": [run("x", 1, "running", 0)] }),
                None
            )
            .err(),
        Some(FeedEnd::Restarted)
    );
}

#[test]
fn a_run_this_connection_started_that_the_target_no_longer_has_ends_the_feed() {
    // The run was accepted, then the target restarted before any read saw it: the next snapshot
    // (empty, from the restarted host) lacks it.
    let mut state = FeedState::default();
    state
        .frames("s", json!({ "report": null, "runs": [] }), None)
        .unwrap();
    assert_eq!(
        state
            .frames("s", json!({ "report": null, "runs": [] }), Some("r1"))
            .err(),
        Some(FeedEnd::Restarted)
    );
    // A restarted target that already numbered a run higher still lacks it.
    let mut state = FeedState::default();
    assert_eq!(
        state
            .frames(
                "s",
                json!({ "report": null, "runs": [run("x", 5, "running", 0)] }),
                Some("r1")
            )
            .err(),
        Some(FeedEnd::Restarted)
    );
    // While the target has it, the feed goes on.
    let mut state = FeedState::default();
    assert!(
        state
            .frames(
                "s",
                json!({ "report": null, "runs": [run("r1", 1, "running", 0)] }),
                Some("r1")
            )
            .is_ok()
    );
}
