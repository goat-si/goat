//! Settings > Storage > Compact storage over the authenticated UI socket of a live host: the host
//! advertises `storageCompact`, and `compact_storage` runs the cold-storage pass on the host's own
//! store (through every store wrapper the host puts around lane A's store).
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    DeliveredAs, DeliveryOutcome, EngineDriver, EngineRef, EngineTurnRef, InputAccepted,
    InputDelivered, InputId, InputMode, InputSource, LogEvent, RunAccepted, RunFinished, RunId,
    RunOutcome, RunStarted, ThreadId,
};
use goat2_host::{
    config::{EngineChoice, HostConfig},
    engine::fake::{FakeEngine, FakeScript},
};
use goat2_host_testkit as _;
use goat2_thread_store::{Store, StoreOptions};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use tokio_tungstenite::tungstenite::Message;

/// One finished run with four tool outputs of about 3 KB, which the store keeps as blob files.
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
            quoted_message: None,
            trigger: None,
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
    std::fs::read_dir(dir.join("threads/cold-one/blobs"))
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name().into_string().unwrap();
            name.ends_with(".txt") && !name.starts_with('.')
        })
        .count()
}

async fn answer(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    pick: impl Fn(&Value) -> bool,
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(60), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if pick(&v) {
                return v;
            }
        }
    }
}

#[tokio::test]
async fn compact_storage_is_advertised_and_packs_an_idle_thread_of_the_live_store() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("cold-one");
    {
        let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        let created = serde_json::from_value(json!({
            "kind": "user", "title": "cold", "followUpMode": "steer",
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "m"},
                "runtimeMode": "full-access", "cwd": "/work"
            }
        }))
        .unwrap();
        store.create_thread(Some(id.clone()), created).unwrap();
        for run in ["r1", "r2"] {
            store.append(&id, one_run(run)).unwrap();
        }
        store.close().unwrap();
    }
    assert_eq!(loose_blobs(dir.path()), 8);
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_host_status","subId":"storage"}).to_string(),
    ))
    .await
    .unwrap();
    let status = answer(&mut ws, |v| v["type"] == "host_status").await;
    assert_eq!(status["storageCompact"], true, "{status}");

    // The default week: the thread was written a moment ago, so it is not idle yet.
    ws.send(Message::text(
        json!({"type":"compact_storage","reqId":"week","clientRequestId":"week"}).to_string(),
    ))
    .await
    .unwrap();
    let week = answer(&mut ws, |v| v["reqId"] == "week").await;
    assert_eq!(week["ok"], true, "{week}");
    assert_eq!(
        week["value"]["storageCompaction"]["candidates"], 0,
        "{week}"
    );
    assert_eq!(loose_blobs(dir.path()), 8);

    // A dry run with no idle time counts it (beside any thread the host made itself) and changes
    // nothing.
    ws.send(Message::text(
        json!({"type":"compact_storage","reqId":"dry","clientRequestId":"dry","dryRun":true,"minIdleDays":0})
            .to_string(),
    ))
    .await
    .unwrap();
    let dry = answer(&mut ws, |v| v["reqId"] == "dry").await;
    let dry = &dry["value"]["storageCompaction"];
    assert_eq!(dry["dryRun"], true, "{dry}");
    let candidates = dry["candidates"].as_u64().unwrap();
    assert!(candidates >= 1, "{dry}");
    assert_eq!(dry["remaining"].as_u64(), Some(candidates), "{dry}");
    assert_eq!(loose_blobs(dir.path()), 8);

    // Build output of worktrees is a pass of its own: it answers with its report and leaves the
    // threads alone, also when it is no dry run.
    for (key, dry_run) in [("outputs-dry", true), ("outputs", false)] {
        ws.send(Message::text(
            json!({"type":"compact_storage","reqId":key,"clientRequestId":key,"dryRun":dry_run,"buildOutputs":true})
                .to_string(),
        ))
        .await
        .unwrap();
        let outputs = answer(&mut ws, |v| v["reqId"] == key).await;
        assert_eq!(outputs["ok"], true, "{outputs}");
        let totals = &outputs["value"]["storageCompaction"];
        assert_eq!(totals["dryRun"], dry_run, "{totals}");
        assert_eq!(totals["buildOutputs"]["removed"], 0, "{totals}");
        assert_eq!(totals["candidates"], 0, "{totals}");
        assert_eq!(loose_blobs(dir.path()), 8);
    }

    ws.send(Message::text(
        json!({"type":"compact_storage","reqId":"now","clientRequestId":"now","minIdleDays":0})
            .to_string(),
    ))
    .await
    .unwrap();
    let now = answer(&mut ws, |v| v["reqId"] == "now").await;
    assert_eq!(now["ok"], true, "{now}");
    let totals = &now["value"]["storageCompaction"];
    assert_eq!(totals["candidates"].as_u64(), Some(candidates), "{totals}");
    assert_eq!(
        totals["threadsCompacted"].as_u64(),
        Some(candidates),
        "{totals}"
    );
    assert_eq!(totals["threadsFailed"], 0, "{totals}");
    assert_eq!(totals["looseFilesRemoved"], 8, "{totals}");
    assert_eq!(totals["remaining"], 0, "{totals}");
    assert_eq!(loose_blobs(dir.path()), 0);
    // A second pass finds nothing left to do: the threads are cold at their heads.
    ws.send(Message::text(
        json!({"type":"compact_storage","reqId":"again","clientRequestId":"again","minIdleDays":0})
            .to_string(),
    ))
    .await
    .unwrap();
    let again = answer(&mut ws, |v| v["reqId"] == "again").await;
    assert_eq!(
        again["value"]["storageCompaction"]["candidates"], 0,
        "{again}"
    );
    running.shutdown().await;
}
