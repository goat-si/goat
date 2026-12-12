//! #5518: a `run.accepted` line without an engine turn (`"engineTurnRef": null`, or no key at all,
//! as imported GOAT 1 history has it) reads like any other line. Before, a rebuild refused the
//! whole thread (`run.accepted line N does not decode: invalid type: null, expected struct
//! EngineTurnRef`) and `thread.read` answered that error.

mod common;

use common::*;
use goat2_thread_store::contract::*;

const AT: &str = "2026-12-12T00:00:00Z";

fn line(seq: u64, event: LogEvent) -> String {
    serde_json::to_string(&LogLine::new(seq, AT, event)).unwrap()
}

/// One finished engine-less run written by hand, its `run.accepted` carrying `turn_ref_field`
/// verbatim (`,"engineTurnRef":null`, or nothing).
fn engineless_run(start: u64, run: &str, input_id: &str, turn_ref_field: &str) -> String {
    let accepted = format!(
        r#"{{"v":1,"seq":{},"at":"{AT}","type":"run.accepted","runId":"{run}"{turn_ref_field}}}"#,
        start + 2
    );
    let lines = [
        line(start, input(input_id, "imported question")),
        line(
            start + 1,
            LogEvent::RunStarted(RunStarted {
                run_id: RunId::new(run),
                input_ids: vec![InputId::new(input_id)],
                generation: 1,
                engine_ref: None,
            }),
        ),
        accepted,
        line(
            start + 3,
            delivered(input_id, run, DeliveredAs::Turn, DeliveryOutcome::Accepted),
        ),
        line(
            start + 4,
            answer(run, &format!("{run}-a"), "imported answer"),
        ),
        line(start + 5, finished(run, RunOutcome::Completed)),
    ];
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn drop_caches(dir: &std::path::Path, id: &str) {
    for name in ["cards.sqlite", "cards.sqlite-wal", "cards.sqlite-shm"] {
        let _ = std::fs::remove_file(dir.join(name));
    }
    std::fs::remove_file(dir.join("threads").join(id).join("card.json")).unwrap();
}

#[test]
fn engineless_run_accepted_lines_read_after_a_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t-imported");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(id.clone()), created("imported", "/work"))
            .unwrap();
    }
    let mut raw = engineless_run(2, "r1", "i1", r#","engineTurnRef":null"#);
    raw.push_str(&engineless_run(8, "r2", "i2", ""));
    append_raw(dir.path(), id.as_str(), raw.as_bytes());
    drop_caches(dir.path(), id.as_str());

    let (store, report) = open(dir.path());
    assert!(report.unindexed.is_empty(), "{:?}", report.unindexed);
    assert!(report.corrupt.is_empty(), "{:?}", report.corrupt);
    let card = store.card(&id).unwrap().expect("the thread is indexed");
    assert_eq!(card.applied_seq, 13);
    assert_eq!(card.latest_run_outcome, Some(LatestRunOutcome::Completed));

    let page = store.read_page(&id, card.applied_seq + 1, 100).unwrap();
    let accepted: Vec<serde_json::Value> = page
        .lines
        .iter()
        .filter(|l| matches!(l.event, LogEvent::RunAccepted(_)))
        .map(|l| serde_json::to_value(l).unwrap())
        .collect();
    assert_eq!(accepted.len(), 2, "both runs read back");
    for line in &accepted {
        assert!(line.get("engineTurnRef").is_none(), "{line}");
    }
    let answers = page
        .lines
        .iter()
        .filter(|l| matches!(&l.event, LogEvent::ItemCompleted(_)))
        .count();
    assert_eq!(answers, 2);
}

#[test]
fn a_store_appends_an_engineless_run_accepted_and_reopens_it() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t-engineless");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(id.clone()), created("engineless", "/work"))
            .unwrap();
        let mut events = full_run("r1", "i1", "hello");
        for event in &mut events {
            if let LogEvent::RunAccepted(accepted) = event {
                *accepted = serde_json::from_value(serde_json::json!({"runId": "r1"})).unwrap();
            }
        }
        store.append(&id, events).unwrap();
    }
    drop_caches(dir.path(), id.as_str());
    let (store, report) = open(dir.path());
    assert!(report.unindexed.is_empty(), "{:?}", report.unindexed);
    let card = store.card(&id).unwrap().expect("indexed");
    assert_eq!(card.latest_run_outcome, Some(LatestRunOutcome::Completed));
    assert!(
        !log_text(dir.path(), id.as_str()).contains("engineTurnRef"),
        "an engine-less run.accepted is written without the key"
    );
}
