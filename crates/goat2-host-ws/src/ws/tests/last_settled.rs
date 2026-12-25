//! lastSettledTurnId of thread_caught_up is the store's at the replay cursor, whatever the replay leaves out.

use super::replay_gap::{make_sized_item, read_replay};
use super::*;

fn event(value: Value) -> LogEvent {
    serde_json::from_value(value).unwrap()
}

/// One finished run with one answer of the given size.
fn turn(run: &str, bytes: usize) -> Vec<LogEvent> {
    let input = format!("in-{run}");
    vec![
        event(
            json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"}, "mode": "followup",
            "text": "x", "attachments": [], "clientRequestId": format!("cr-{run}"), "startsRun": true}),
        ),
        event(
            json!({"type": "run.started", "runId": run, "inputIds": [input], "generation": 1, "engineRef": null}),
        ),
        make_sized_item(run, &format!("msg-{run}"), "x".repeat(bytes)),
        event(json!({"type": "run.finished", "runId": run, "outcome": "completed"})),
    ]
}

fn switched(head: Option<&str>, previous: &str, before: Option<&str>) -> LogEvent {
    let mut value = json!({"type": "branch.switched", "activeHeadRunId": head, "previousHeadRunId": previous,
        "executionMode": if head.is_some() { "context_carryover" } else { "fresh_root" }});
    if let Some(before) = before {
        value["rewoundBeforeRunId"] = json!(before);
    }
    event(value)
}

#[tokio::test]
async fn a_replay_that_leaves_newer_runs_out_still_names_the_newest() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    // The active branch alone fills the replay's lines, and the newest run is no direct neighbour of it, so the
    // replay leaves that run out.
    let mut active = turn("active", 10);
    let end = active.pop().unwrap();
    active.extend((0..1_300).map(|n| make_sized_item("active", &format!("i{n}"), "x".into())));
    active.push(end);
    host.store.append(&id, active).unwrap();
    host.store
        .append(&id, vec![switched(None, "active", Some("active"))])
        .unwrap();
    host.store.append(&id, turn("beside", 10)).unwrap();
    // Room the active branch leaves goes to the ends of other runs. It leaves less than one of its own lines, and how
    // much less varies with the clock: the store writes a line's time without trailing zeros. An end longer than those
    // lines never fits.
    let mut newest = turn("newest", 10);
    newest.pop();
    newest.push(event(
        json!({"type": "run.finished", "runId": "newest", "outcome": "completed",
        "reason": "x".repeat(2_000)}),
    ));
    host.store.append(&id, newest).unwrap();
    host.store
        .append(&id, vec![switched(Some("active"), "newest", None)])
        .unwrap();
    for compact in [false, true] {
        let mut ws = connect(&url).await;
        let frames = read_replay(
            &mut ws,
            json!({"type": "subscribe_thread", "subId": "s", "threadId": "t", "compactWindow": compact}),
        )
        .await;
        // The replay left out both the newest run's answer and its end.
        assert!(!frames.iter().any(|frame| {
            let line = &frame["line"];
            line["runId"] == "newest"
                && ["item.completed", "run.finished"].contains(&line["type"].as_str().unwrap())
        }));
        assert!(
            frames
                .iter()
                .any(|frame| frame["line"]["runId"] == "active")
        );
        let done = frames.last().unwrap();
        assert_eq!(done["lastSettledTurnId"], "newest", "compact={compact}");
    }
}

#[tokio::test]
async fn a_replay_with_a_gap_and_a_compact_one_name_it() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = host.store.thread_epoch(&id).unwrap();
    let after = host.store.last_seq(&id).unwrap();
    host.store.append(&id, turn("done", 10)).unwrap();
    let running = ["input.accepted", "run.started"];
    let next: Vec<LogEvent> = (turn("running", 10).into_iter())
        .filter(|event| {
            running.contains(
                &serde_json::to_value(event).unwrap()["type"]
                    .as_str()
                    .unwrap(),
            )
        })
        .collect();
    host.store.append(&id, next).unwrap();
    let items = (0..24).map(|n| make_sized_item("running", &format!("i{n}"), "x".repeat(420)));
    host.store.append(&id, items.collect()).unwrap();
    let base = json!({"type": "subscribe_thread", "subId": "s", "threadId": "t"});
    for (gap, extra) in [
        (
            true,
            json!({"after": {"epoch": epoch, "seq": after}, "maxBytes": 4096, "allowReplayGap": true}),
        ),
        (false, json!({"compactWindow": true})),
        (false, json!({"after": {"epoch": epoch, "seq": after}})),
    ] {
        let mut subscribe = base.clone();
        for (key, value) in extra.as_object().unwrap() {
            subscribe[key] = value.clone();
        }
        let mut ws = connect(&url).await;
        let frames = read_replay(&mut ws, subscribe).await;
        let done = frames.last().unwrap();
        assert_eq!(done.get("replayGap").is_some(), gap, "{done}");
        assert_eq!(done["lastSettledTurnId"], "done", "{done}");
    }
}
