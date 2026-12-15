//! Soft-delete snapshot copies of a thread folder (`copy_thread_dir_held`).

use std::path::Path;

use goat2_contracts::{LogEvent, ThreadId};
use serde_json::json;

use super::copy_thread_dir_held;
use crate::store::{ColdPolicy, LaneAStore, ThreadStore};

fn event(value: serde_json::Value) -> LogEvent {
    serde_json::from_value(value).unwrap()
}

fn run(n: usize) -> Vec<LogEvent> {
    let (run, input) = (format!("r{n}"), format!("i{n}"));
    let output: String = (0..200)
        .map(|i| format!("line {i} of output {n}\n"))
        .collect();
    vec![
        event(
            json!({"type": "input.accepted", "inputId": input, "from": {"kind": "user"},
            "mode": "followup", "text": "go", "clientRequestId": format!("cr-{n}")}),
        ),
        event(json!({"type": "run.started", "runId": run, "inputIds": [input], "generation": 1})),
        event(json!({"type": "item.completed", "runId": run, "item": {
            "id": format!("{run}-c"), "threadId": "t", "runId": run, "ordinal": 1,
            "status": "completed", "updatedAt": "2026-12-10T00:00:00Z",
            "type": "command_execution", "input": "ls", "output": output}})),
        event(json!({"type": "run.finished", "runId": run, "outcome": "completed"})),
    ]
}

fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            for (name, bytes) in files(&path) {
                let parent = path.file_name().unwrap().to_string_lossy();
                out.push((format!("{parent}/{name}"), bytes));
            }
        } else {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            out.push((name, std::fs::read(&path).unwrap()));
        }
    }
    out.sort();
    out
}

#[test]
fn a_cold_thread_copies_whole_under_its_lock_and_others_as_they_are() {
    let data = tempfile::tempdir().unwrap();
    let snap = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(data.path()).unwrap();
    let id = ThreadId::new("t");
    let created = serde_json::from_value(json!({
        "kind": "user", "title": "t", "followUpMode": "steer",
        "engine": {"providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "m"},
            "runtimeMode": "full-access", "cwd": "/w"}
    }))
    .unwrap();
    store.create(&id, created).unwrap();
    for n in 0..4 {
        store.append(&id, run(n)).unwrap();
    }
    let policy = ColdPolicy {
        min_idle: std::time::Duration::ZERO,
        archived_min_idle: std::time::Duration::ZERO,
        seal_min_log_bytes: 1024,
    };
    let cold = store.compact_cold_thread(&id, &policy).unwrap();
    assert!(cold.log_sealed && cold.blobs_packed == 4, "{cold:?}");

    copy_thread_dir_held(&store, &id, data.path(), snap.path()).unwrap();
    let copied = files(&snap.path().join("thread-files"));
    assert_eq!(copied, files(&data.path().join("threads/t")));
    assert!(copied.iter().any(|(name, _)| name == "blobs/.pack-v1.gpk"));
    assert!(copied.iter().any(|(name, _)| name.ends_with(".jsonl.zst")));

    // A folder the store does not hold (the gate refuses it) is still copied as it is.
    std::fs::create_dir_all(data.path().join("threads/stray")).unwrap();
    std::fs::write(data.path().join("threads/stray/goat.jsonl"), b"{}\n").unwrap();
    let stray_snap = tempfile::tempdir().unwrap();
    copy_thread_dir_held(
        &store,
        &ThreadId::new("stray"),
        data.path(),
        stray_snap.path(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(stray_snap.path().join("thread-files/goat.jsonl")).unwrap(),
        b"{}\n"
    );

    // No folder: nothing to copy.
    let none = tempfile::tempdir().unwrap();
    copy_thread_dir_held(&store, &ThreadId::new("gone"), data.path(), none.path()).unwrap();
    assert!(!none.path().join("thread-files").exists());
}
