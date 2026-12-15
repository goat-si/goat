use goat2_contracts::{
    DeliveredAs, DeliveryOutcome, EngineDriver, EngineRef, EngineTurnRef, InputAccepted,
    InputDelivered, InputId, InputMode, InputSource, LogEvent, RunAccepted, RunFinished, RunId,
    RunOutcome, RunStarted, ThreadId,
};
use goat2_thread_store::StoreOptions;

use super::*;
use crate::cli::args::{CliCommand, DoctorCommand, parse};

fn parsed(args: &[&str]) -> Result<CliCommand, String> {
    parse(args.iter().map(|a| a.to_string()))
        .map(|p| p.command)
        .map_err(|e| format!("{}: {}", e.code, e.message))
}

#[test]
fn doctor_storage_parses() {
    let storage = |dry_run, days| Ok(CliCommand::Doctor(DoctorCommand::Storage { dry_run, days }));
    assert_eq!(parsed(&["doctor", "--storage"]), storage(false, None));
    assert_eq!(
        parsed(&["doctor", "--storage", "--dry-run"]),
        storage(true, None)
    );
    assert_eq!(
        parsed(&["doctor", "--days", "30", "--storage"]),
        storage(false, Some(30))
    );
    assert_eq!(
        parsed(&["--json", "doctor", "--storage", "--days=0", "--dry-run"]),
        storage(true, Some(0))
    );
    assert_eq!(
        parsed(&["doctor", "--reindex-threads"]),
        Ok(CliCommand::Doctor(DoctorCommand::ReindexThreads))
    );
    for bad in [
        &["doctor", "--dry-run"][..],
        &["doctor", "--days", "3"],
        &["doctor", "--storage", "--days"],
        &["doctor", "--storage", "--days", "-1"],
        &["doctor", "--storage", "--days", "3651"],
        &["doctor", "--storage", "--days=x"],
        &["doctor", "--storage", "--storage"],
        &["doctor", "--storage", "--dry-run", "--dry-run"],
        &["doctor", "--storage", "--days", "2", "--days", "3"],
        &["doctor", "--storage", "--reindex-threads"],
        &["doctor", "--storage", "--yes"],
    ] {
        let err = parsed(bad).unwrap_err();
        assert!(err.starts_with("invalid_arguments"), "{bad:?}: {err}");
    }
}

fn created() -> goat2_contracts::ThreadCreated {
    serde_json::from_value(json!({
        "kind": "user", "title": "cold", "followUpMode": "steer",
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "m"},
            "runtimeMode": "full-access", "cwd": "/work"
        }
    }))
    .unwrap()
}

/// One finished run with four tool outputs of about 3 KB (blob files).
fn one_run(run: &str) -> Vec<LogEvent> {
    let input_id = format!("i-{run}");
    let mut events = vec![
        LogEvent::InputAccepted(InputAccepted {
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            input_id: InputId::new(&input_id),
            from: InputSource::User,
            mode: InputMode::Followup,
            text: "go".into(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            client_request_id: format!("cr-{run}"),
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
        }),
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(run),
            input_ids: vec![InputId::new(&input_id)],
            generation: 1,
            engine_ref: Some(EngineRef {
                driver: EngineDriver::Codex,
                id: "codex-thread-1".into(),
            }),
        }),
        LogEvent::RunAccepted(RunAccepted {
            run_id: RunId::new(run),
            engine_turn_ref: Some(EngineTurnRef {
                driver: EngineDriver::Codex,
                id: format!("turn-{run}"),
            }),
            actual_execution: None,
        }),
        LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::new(&input_id),
            run_id: RunId::new(run),
            delivered_as: DeliveredAs::Turn,
            outcome: DeliveryOutcome::Accepted,
        }),
    ];
    for k in 0..4 {
        let id = format!("{run}-c{k}");
        let output: String = (0..120).map(|i| format!("case_{i}_{id} ok\n")).collect();
        events.push(LogEvent::ItemCompleted(
            serde_json::from_value(json!({
                "runId": run,
                "item": {
                    "id": id, "threadId": "t", "runId": run, "providerThreadId": null,
                    "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
                    "ordinal": 1, "status": "completed", "title": null, "startedAt": null,
                    "completedAt": "2026-11-28T10:00:00Z", "updatedAt": "2026-11-28T10:00:00Z",
                    "type": "command_execution", "input": "cargo test", "output": output
                },
                "engineLocator": {"turnId": "turn-1", "itemId": id}
            }))
            .unwrap(),
        ));
    }
    events.push(LogEvent::RunFinished(RunFinished {
        stopped_by: None,
        run_id: RunId::new(run),
        outcome: RunOutcome::Completed,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    }));
    events
}

fn loose_blobs(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("threads/t/blobs"))
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name().into_string().unwrap();
            name.ends_with(".txt") && !name.starts_with('.')
        })
        .count()
}

#[tokio::test]
async fn doctor_storage_compacts_idle_threads_offline_and_reports_totals() {
    let dir = tempfile::tempdir().unwrap();
    let missing = execute(dir.path(), false, None).await;
    assert!(
        matches!(&missing, CliOutcome::Error { code, .. } if code == "no_threads"),
        "{missing:?}"
    );
    let id = ThreadId::new("t");
    {
        let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        store.create_thread(Some(id.clone()), created()).unwrap();
        for run in ["r1", "r2", "r3"] {
            store.append(&id, one_run(run)).unwrap();
        }
        store.close().unwrap();
    }
    assert_eq!(loose_blobs(dir.path()), 12);

    // The default seven days: the thread changed a moment ago, so nothing is idle.
    let CliOutcome::Applied(none) = execute(dir.path(), false, None).await else {
        panic!("default pass failed");
    };
    assert_eq!(
        (none["candidates"].as_u64(), none["minIdleDays"].as_u64()),
        (Some(0), Some(7))
    );
    assert_eq!(none["route"], "offline");

    // A dry run with --days 0 counts the thread and changes nothing.
    let CliOutcome::Applied(dry) = execute(dir.path(), true, Some(0)).await else {
        panic!("dry run failed");
    };
    assert_eq!(
        (dry["dryRun"].as_bool(), dry["candidates"].as_u64()),
        (Some(true), Some(1))
    );
    assert_eq!(loose_blobs(dir.path()), 12);
    let human = render_human(&dry).unwrap();
    assert_eq!(
        human,
        "Dry run: 1 thread is idle for 0+ days and can be compacted."
    );

    let CliOutcome::Applied(done) = execute(dir.path(), false, Some(0)).await else {
        panic!("pass failed");
    };
    assert_eq!(done["threadsCompacted"], 1, "{done}");
    assert_eq!(done["looseFilesRemoved"], 12, "{done}");
    assert_eq!(done["remaining"], 0, "{done}");
    assert_eq!(loose_blobs(dir.path()), 0);
    let human = render_human(&done).unwrap();
    assert!(
        human.starts_with("Compacted 1 of 1 thread idle for 0+ days.\nHistory: "),
        "{human}"
    );
    assert!(human.contains("12 files"), "{human}");

    // Every tool output still reads back, from the pack.
    let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    let head = store.card(&id).unwrap().unwrap().applied_seq;
    let page = store.read_page(&id, head + 1, 512).unwrap();
    assert!(!page.has_more);
    let mut read = 0;
    for line in page.lines {
        if let LogEvent::ItemCompleted(item) = line.event
            && let Some(blob) = item.blob
        {
            assert!(!store.read_blob(&id, &blob).unwrap().is_empty());
            read += 1;
        }
    }
    assert_eq!(read, 12);

    // A held folder is not opened here: the pass goes to the host, and there is none to ask.
    let held = execute(dir.path(), false, Some(0)).await;
    assert!(matches!(held, CliOutcome::Error { .. }), "{held:?}");
    assert_eq!(loose_blobs(dir.path()), 0);
    store.close().unwrap();
}

#[test]
fn host_passes_merge_into_one_report() {
    let first = StorageCompaction {
        candidates: 30,
        threads_compacted: 20,
        remaining: 10,
        log_bytes_before: 100,
        log_bytes_after: 40,
        loose_files_removed: 7,
        ..StorageCompaction::default()
    };
    let second = StorageCompaction {
        candidates: 10,
        threads_compacted: 9,
        threads_failed: 1,
        remaining: 0,
        log_bytes_before: 50,
        log_bytes_after: 20,
        loose_files_removed: 3,
        ..StorageCompaction::default()
    };
    let merged = merge(first, second);
    assert_eq!(
        (
            merged.candidates,
            merged.threads_compacted,
            merged.threads_failed,
            merged.remaining
        ),
        (30, 29, 1, 0)
    );
    assert_eq!((merged.log_bytes_before, merged.log_bytes_after), (150, 60));
    assert_eq!(merged.loose_files_removed, 10);
    let value = report(&merged, Some(14), "running_host");
    let human = render_human(&value).unwrap();
    assert_eq!(
        human,
        "Compacted 29 of 30 threads idle for 14+ days.\n\
         History: 150 B -> 60 B. Tool output: 10 files (0 B) packed; packs now hold 0 B.\n\
         Left as they were: 0 skipped, 1 failed (the host log names them)."
    );
}
