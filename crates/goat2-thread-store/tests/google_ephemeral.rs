//! Raw Google Workspace tool outputs never reach the disk, and the thread keeps working after a
//! restart without them. Synthetic data in a temporary folder only.

mod common;

use std::path::Path;

use common::*;
use goat2_thread_store::contract::*;
use serde_json::json;

const CANARY: &str = "SYNTHETIC-CANARY-lunch-with-nobody";

fn tool(run: &str, id: &str, name: &str) -> LogEvent {
    item(
        run,
        id,
        json!({
            "type": "dynamic_tool", "toolName": name, "input": {"q": CANARY},
            "output": {"content": [{"type": "text", "text": CANARY.repeat(4000)}]},
            "toolSummary": CANARY, "outputMeta": {"isError": false, "messageId": CANARY}
        }),
    )
}

/// Files under `dir` that hold the canary. The open store holds `store.lock` exclusively, so
/// Windows refuses to read it (os error 33). It is checked to be empty instead.
fn files_with_canary(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_with_canary(&path));
        } else if path.file_name().is_some_and(|name| name == "store.lock") {
            assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        } else if std::fs::read(&path)
            .unwrap()
            .windows(CANARY.len())
            .any(|w| w == CANARY.as_bytes())
        {
            found.push(path.display().to_string());
        }
    }
    found
}

#[test]
fn a_google_output_never_reaches_the_disk_and_the_thread_continues_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("b", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![
                    input("i1", "find my lunch"),
                    started("r1", &["i1"]),
                    accepted("r1"),
                    tool("r1", "call-1", "gmail_goat.search_messages"),
                    tool("r1", "call-2", "mcp__google-calendar_goat__list_events"),
                    answer("r1", "a1", "You have lunch at noon."),
                    finished("r1", RunOutcome::Completed),
                ],
            )
            .unwrap();
        assert_eq!(files_with_canary(dir.path()), Vec::<String>::new());
    }
    let (store, _) = open(dir.path());
    let lines = store.read_after(&t, 0).unwrap();
    let sources: Vec<_> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::ItemCompleted(done) => Some((done, google_connector_sources(&done.item))),
            _ => None,
        })
        .filter(|(_, sources)| !sources.is_empty())
        .inspect(|(done, _)| assert!(done.blob.is_none()))
        .map(|(_, sources)| sources[0])
        .collect();
    assert_eq!(sources, ["gmail", "google-calendar"]);
    let out = store
        .append(&t, full_run("r2", "i2", "and tomorrow?"))
        .unwrap();
    assert_eq!(out.card.applied_seq, out.lines.last().unwrap().seq);
    let (replayed, _) = replay(dir.path(), "t");
    assert_eq!(replayed.applied_seq, out.card.applied_seq);
    assert_eq!(files_with_canary(dir.path()), Vec::<String>::new());
}

#[test]
fn another_connectors_output_is_still_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    let out = store
        .append(
            &t,
            vec![
                input("i1", "x"),
                started("r1", &["i1"]),
                accepted("r1"),
                tool("r1", "call-1", "github_goat.search"),
            ],
        )
        .unwrap();
    let LogEvent::ItemCompleted(done) = &out.lines.last().unwrap().event else {
        panic!("the tool row is the last line")
    };
    let blob = done.blob.as_ref().expect("the output is kept in a blob");
    let kept = String::from_utf8(store.read_blob(&t, blob).unwrap()).unwrap();
    assert!(kept.contains(CANARY));
}
