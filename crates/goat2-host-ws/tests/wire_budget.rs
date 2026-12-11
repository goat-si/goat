//! Wire-budget regression harness (Perf-R3). Each scenario measures the bytes a client receives and
//! holds them inside a floor and a ceiling: a change that sends more (compression lost, folding
//! broken) fails, and so does one that sends suspiciously less (content dropped, a guard bypassed).
//! Everything runs in process: the real `http_wire::snapshot` middleware on a loopback server, the
//! real thread store and `fold_settled_turns`, and frames serialized as the WebSocket writer
//! serializes them (`serde_json::to_string` of the `HostFrame`).
//!
//! `cargo test -p goat2-host-ws --test wire_budget -- --nocapture` prints the table.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::BTreeMap;

use axum::{Router, http::header, routing::get};
use goat2_contracts::{HostFrame, LogEvent, LogLine, ThreadCursor, ThreadId};
use goat2_host_store::{LaneAStore, ThreadStore};
use goat2_host_ws::{http_wire, ws};
use serde_json::{Value, json};

struct Row {
    scenario: &'static str,
    bytes: usize,
    baseline: usize,
}

fn report(rows: &[Row]) {
    eprintln!("| scenario | baseline bytes | wire bytes | saved |");
    eprintln!("|---|---:|---:|---:|");
    for row in rows {
        let saved = 100.0 * (1.0 - row.bytes as f64 / row.baseline.max(1) as f64);
        eprintln!(
            "| {} | {} | {} | {saved:.1}% |",
            row.scenario, row.baseline, row.bytes
        );
    }
}

/// `measured / baseline` must lie in `floor..=ceiling`.
fn assert_ratio(row: &Row, floor: f64, ceiling: f64) {
    let ratio = row.bytes as f64 / row.baseline as f64;
    assert!(
        (floor..=ceiling).contains(&ratio),
        "{}: {} of {} bytes is {ratio:.3}, outside {floor}..={ceiling}",
        row.scenario,
        row.bytes,
        row.baseline
    );
}

async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, task)
}

/// Status, `Content-Encoding`, `ETag` and body bytes of one GET.
async fn fetch(
    client: &reqwest::Client,
    url: &str,
    headers: &[(&str, &str)],
) -> (u16, Option<String>, Option<String>, Vec<u8>) {
    let mut req = client.get(url);
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let res = req.send().await.unwrap();
    let text = |name: &str| {
        res.headers()
            .get(name)
            .map(|v| v.to_str().unwrap().to_owned())
    };
    let (encoding, etag) = (text("content-encoding"), text("etag"));
    let status = res.status().as_u16();
    (status, encoding, etag, res.bytes().await.unwrap().to_vec())
}

/// A diagnostics snapshot as `/diagnostics` builds it: the real collector over a data dir with
/// 100 recent host log entries (the route's default `logLimit`) and the fixture pressure state.
async fn diagnostics_body(dir: &std::path::Path) -> Vec<u8> {
    use goat2_host_diagnostics::{HostDiagnostics, HostDiagnosticsOptions, host_log::HostLogLevel};
    let diagnostics = HostDiagnostics::open(dir.to_path_buf(), "wire-budget".into()).unwrap();
    for n in 0..100 {
        diagnostics.host_log().record(
            if n % 7 == 0 { HostLogLevel::Warn } else { HostLogLevel::Info },
            ["engine", "mesh", "store", "scheduler"][n % 4],
            format!("run {n} finished: 3 items, 1 checkpoint, flushed in {} ms", 4 + n % 9),
            Some(json!({"threadId": format!("thr_{:04}", n % 13), "runId": format!("run_{n}"), "elapsedMs": 1200 + n * 37})),
        );
    }
    let fixture: Value = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/host_frame/host_status.json"
    ))
    .unwrap();
    let snapshot = diagnostics
        .collect_snapshot(
            HostDiagnosticsOptions {
                include_logs: true,
                log_limit: 100,
                ..HostDiagnosticsOptions::default()
            },
            serde_json::from_value(fixture["pressure"].clone()).ok(),
            serde_json::from_value(fixture["disk"].clone()).ok(),
            serde_json::from_value(fixture["admission"].clone()).ok(),
            None,
        )
        .await;
    serde_json::to_vec(&snapshot).unwrap()
}

#[tokio::test]
async fn http_snapshot_budgets() {
    let dir = tempfile::tempdir().unwrap();
    let diagnostics = diagnostics_body(dir.path()).await;
    let docs =
        serde_json::to_vec(&json!({"docs": goat2_host_ports::mcp::docs::USER_GUIDE_DOCS})).unwrap();
    let secret =
        serde_json::to_vec(&json!({"script": "const token = '[REDACTED]';\n".repeat(150)}))
            .unwrap();
    let json_body = |body: Vec<u8>| {
        move || {
            let body = body.clone();
            async move { ([(header::CONTENT_TYPE, "application/json")], body) }
        }
    };
    let secret_body = secret.clone();
    let app = Router::new()
        .route("/diagnostics", get(json_body(diagnostics.clone())))
        .route("/help/docs", get(json_body(docs.clone())))
        .route(
            "/secret",
            get(move || {
                let body = secret_body.clone();
                async move {
                    (
                        [
                            (header::CONTENT_TYPE, "application/json"),
                            (header::CACHE_CONTROL, "no-store"),
                        ],
                        body,
                    )
                }
            }),
        )
        .layer(axum::middleware::from_fn(http_wire::snapshot));
    let (url, task) = serve(app).await;
    let client = reqwest::Client::new();
    let zstd = [("accept-encoding", "zstd")];

    let (status, encoding, etag, body) = fetch(&client, &format!("{url}/diagnostics"), &zstd).await;
    assert_eq!((status, encoding.as_deref()), (200, Some("zstd")));
    assert_eq!(zstd::decode_all(body.as_slice()).unwrap(), diagnostics);
    let diagnostics_zstd = Row {
        scenario: "diagnostics-zstd",
        bytes: body.len(),
        baseline: diagnostics.len(),
    };
    let etag = etag.expect("weak ETag");
    let (status, _, _, body) = fetch(
        &client,
        &format!("{url}/diagnostics"),
        &[
            ("accept-encoding", "zstd"),
            ("if-none-match", etag.as_str()),
        ],
    )
    .await;
    assert_eq!(status, 304);
    let diagnostics_304 = Row {
        scenario: "diagnostics-304",
        bytes: body.len(),
        baseline: diagnostics.len(),
    };

    let (status, encoding, _, body) = fetch(&client, &format!("{url}/help/docs"), &zstd).await;
    assert_eq!((status, encoding.as_deref()), (200, Some("zstd")));
    assert_eq!(zstd::decode_all(body.as_slice()).unwrap(), docs);
    let help_docs = Row {
        scenario: "help-docs-zstd",
        bytes: body.len(),
        baseline: docs.len(),
    };

    let (status, encoding, etag, body) = fetch(
        &client,
        &format!("{url}/secret"),
        &[("accept-encoding", "zstd"), ("if-none-match", "*")],
    )
    .await;
    assert_eq!((status, encoding, etag), (200, None, None));
    assert_eq!(body, secret);
    let no_store = Row {
        scenario: "no-store-never-compressed",
        bytes: body.len(),
        baseline: secret.len(),
    };
    task.abort();

    let rows = [diagnostics_zstd, diagnostics_304, help_docs, no_store];
    report(&rows);
    // Sizes the inputs must keep for the ratios to mean anything.
    assert!(diagnostics.len() > 16 * 1024, "{}", diagnostics.len());
    assert!(docs.len() > 4 * 1024, "{}", docs.len());
    // Measured 2026-12-11: diagnostics 0.102, help docs 0.450.
    assert_ratio(&rows[0], 0.04, 0.25);
    assert_eq!(rows[1].bytes, 0);
    assert_ratio(&rows[2], 0.30, 0.60);
    assert_ratio(&rows[3], 1.0, 1.0);
}

fn item(run: &str, id: &str, body: Value) -> LogEvent {
    let mut value = json!({
        "id": id, "threadId": "wire", "runId": run, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 0,
        "status": "completed", "title": null, "startedAt": "2026-12-11T10:00:01Z",
        "completedAt": "2026-12-11T10:00:02Z", "updatedAt": "2026-12-11T10:00:02Z",
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
        run_id: run.into(),
        item: serde_json::from_value(value).unwrap(),
        engine_locator: None,
        blob: None,
    }))
}

/// One tool-heavy turn as an agent writes it: the prompt, then six rounds of reasoning, three shell
/// commands (their output goes to blobs, as the store seals it), a tool call and a progress note,
/// then a file change and a Markdown answer.
fn tool_heavy_turn(n: usize) -> Vec<LogEvent> {
    let run = format!("run_{n:02}");
    let input = format!("in_{n:02}");
    let mut events = vec![
        serde_json::from_value(json!({
            "type": "input.accepted", "inputId": input, "from": {"kind": "user"}, "mode": "followup",
            "text": format!("Turn {n}: find why the replay sends every tool line and make it cheaper for phones."),
            "clientRequestId": format!("c_{n}"),
        }))
        .unwrap(),
        LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: run.as_str().into(),
            input_ids: vec![input.as_str().into()],
            generation: 1,
            engine_ref: None,
        }),
    ];
    for round in 0..6 {
        events.push(item(&run, &format!("{run}_r{round}"), json!({"type": "reasoning", "streaming": false,
            "text": "**Tracing the replay path**\n\nThe fresh tail scan reads backwards page by page and keeps whole turns; the cost is in item lines, not in checkpoints. ".repeat(2)})));
        for cmd in 0..3 {
            events.push(item(&run, &format!("{run}_c{round}_{cmd}"), json!({"type": "command_execution",
                "input": format!("rg -n 'fn (do_replay|scan_fresh_tail|replay_once)' crates/goat2-host-ws/src/ws --context {cmd}"),
                "commandActions": [{"type": "search", "command": "rg", "query": "fn do_replay", "path": "crates/goat2-host-ws/src/ws"}],
                "output": format!("crates/goat2-host-ws/src/ws/replay.rs:{}:pub(super) async fn do_replay(\n", 600 + cmd).repeat(40),
                "exitCode": 0})));
        }
        events.push(item(&run, &format!("{run}_t{round}"), json!({"type": "dynamic_tool", "toolName": "goat_call",
            "input": {"path": "thread.read", "args": {"threadId": format!("thr_{round}"), "limit": 50, "before": 1200 + round}}})));
        events.push(item(&run, &format!("{run}_n{round}"), json!({"type": "assistant_message", "messageId": format!("{run}_n{round}"), "streaming": false,
            "text": "The scan keeps whole turns; next I check how many of these lines a phone needs."})));
    }
    events.push(item(&run, &format!("{run}_f"), json!({"type": "file_change", "fileName": "crates/goat2-host-ws/src/ws/replay.rs",
        "additions": 12, "deletions": 2, "diffStr": "` -540,6 +540,12 `\n+    let (lines, folded) = if budget.fold_settled {\n+        fold_settled_turns(lines)\n+    } else {\n+        (lines, Vec::new())\n+    };\n"})));
    events.push(item(&run, &format!("{run}_a"), json!({"type": "assistant_message", "messageId": format!("{run}_a"), "streaming": false, "phase": "final_answer",
        "text": format!("## Turn {n}\n\nFresh replays now fold settled turns when the client asks.\n\n- The latest turn is always whole.\n- Each folded turn has a digest with its seq range.\n- `read_page` expands a digest.\n\nTests: `cargo test -p goat2-host-ws` passed.")})));
    events.push(LogEvent::RunFinished(goat2_contracts::RunFinished {
        stopped_by: None,
        run_id: run.as_str().into(),
        outcome: goat2_contracts::RunOutcome::Completed,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    }));
    events
}

fn frame_bytes(frame: &HostFrame) -> usize {
    serde_json::to_string(frame).unwrap().len()
}

fn event_frame(id: &ThreadId, line: &LogLine) -> HostFrame {
    HostFrame::ThreadEvent {
        machine: None,
        sub_id: "s".into(),
        thread_id: id.clone(),
        line: Box::new(line.clone()),
    }
}

fn caught_up(
    id: &ThreadId,
    cursor: ThreadCursor,
    folded: Vec<goat2_contracts::FoldedTurnDigest>,
) -> HostFrame {
    HostFrame::ThreadCaughtUp {
        machine: None,
        sub_id: "s".into(),
        thread_id: id.clone(),
        cursor,
        inherited_history: None,
        native_agents: Vec::new(),
        native_agents_truncated: 0,
        native_agents_from: None,
        replay_rule: 2,
        card: None,
        fold: None,
        folded_turns: folded,
    }
}

#[test]
fn thread_replay_budgets() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::from("wire");
    let created: LogLine = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/log_line/thread_created.json"
    ))
    .unwrap();
    let LogEvent::ThreadCreated(created) = created.event else {
        unreachable!()
    };
    store.create(&id, *created).unwrap();
    for n in 1..=10 {
        store.append(&id, tool_heavy_turn(n)).unwrap();
    }
    let last = store.last_seq(&id).unwrap();
    // The whole log, as a fresh replay of a ten-turn thread sends it (ten turns, under 1 MiB).
    let (lines, more, _) = store.read_page_sized(&id, last + 1, 500).unwrap();
    assert!(
        !more && lines.len() as u64 == last,
        "{} lines of {last}",
        lines.len()
    );
    let total: usize = lines.iter().map(|(_, b)| b).sum();
    assert!(total < goat2_contracts::limits::REPLAY_MAX_BYTES, "{total}");
    let cursor = ThreadCursor {
        epoch: store.thread_epoch(&id).unwrap(),
        seq: last,
    };

    let unfolded = lines
        .iter()
        .map(|(l, _)| frame_bytes(&event_frame(&id, l)))
        .sum::<usize>()
        + frame_bytes(&caught_up(&id, cursor.clone(), Vec::new()));
    let (kept, digests) = ws::fold_settled_turns(lines.clone());
    let folded = kept
        .iter()
        .map(|(l, _)| frame_bytes(&event_frame(&id, l)))
        .sum::<usize>()
        + frame_bytes(&caught_up(&id, cursor.clone(), digests.clone()));

    // Nine settled turns fold; the latest turn (and its checkpoint) goes out line for line.
    assert_eq!(digests.len(), 9);
    let latest_start = lines
        .iter()
        .rposition(|(l, _)| matches!(l.event, LogEvent::RunStarted(_)))
        .unwrap();
    assert!(
        kept.ends_with(&lines[latest_start..]),
        "latest turn untouched"
    );
    for digest in &digests {
        assert_eq!(
            digest.omitted_items, 36,
            "6 x (reasoning + 3 commands + tool + note)"
        );
    }

    // Lossless: kept lines plus `read_page` over each digest's range rebuild the log exactly.
    let mut rebuilt: BTreeMap<u64, LogLine> = kept.into_iter().map(|(l, _)| (l.seq, l)).collect();
    for digest in &digests {
        let mut before = digest.to_seq + 1;
        while before > digest.from_seq {
            let limit = (before - digest.from_seq).min(500) as usize;
            let (page, _) = store.read_page(&id, before, limit).unwrap();
            before = page.first().unwrap().seq;
            rebuilt.extend(page.into_iter().map(|l| (l.seq, l)));
        }
    }
    let original: Vec<LogLine> = lines.iter().map(|(l, _)| l.clone()).collect();
    assert_eq!(rebuilt.into_values().collect::<Vec<_>>(), original);

    let row = Row {
        scenario: "thread-10-turn-tool-heavy-folded",
        bytes: folded,
        baseline: unfolded,
    };
    report(&[
        Row {
            scenario: "thread-10-turn-tool-heavy-unfolded",
            bytes: unfolded,
            baseline: unfolded,
        },
        Row {
            scenario: "thread-10-turn-tool-heavy-folded",
            bytes: folded,
            baseline: unfolded,
        },
    ]);
    // At least 60% less on the wire, and not so much less that the kept lines went missing
    // (measured 2026-12-11: 0.213 of 306666 bytes).
    assert_ratio(&row, 0.12, 0.40);
    assert!((200 * 1024..=450 * 1024).contains(&unfolded), "{unfolded}");
}

/// The live text path coalesces deltas per item for `WsOptions::coalesce` or up to
/// `coalesce_bytes` (ws/streams.rs). Modelled here with the shipped defaults and the real
/// `text_append` frame: 600 five-byte deltas, one every 10 ms (a fast model), against one frame
/// per delta.
#[test]
fn live_text_delta_budget() {
    let options = ws::WsOptions::default();
    let every_ms = options.coalesce.as_millis() as u64;
    let id = ThreadId::from("wire");
    let frame = |offset: u64, text: String| {
        frame_bytes(&HostFrame::TextAppend {
            machine: None,
            sub_id: "s".into(),
            thread_id: id.clone(),
            item_id: "item_answer".into(),
            offset,
            stream_kind: None,
            text,
            replace: false,
        })
    };
    let deltas: Vec<(u64, String)> = (0..600u64)
        .map(|n| (n * 10, format!("w{:03} ", n % 1000)))
        .collect();
    let per_delta: usize = {
        let mut offset = 0;
        deltas
            .iter()
            .map(|(_, text)| {
                let bytes = frame(offset, text.clone());
                offset += text.encode_utf16().count() as u64;
                bytes
            })
            .sum()
    };
    let mut coalesced = 0;
    let (mut offset, mut pending, mut window_end) = (0u64, String::new(), None::<u64>);
    for (at, text) in &deltas {
        if window_end.is_some_and(|end| *at >= end) || pending.len() >= options.coalesce_bytes {
            coalesced += frame(offset, std::mem::take(&mut pending));
            offset = deltas
                .iter()
                .take_while(|(t, _)| t < at)
                .map(|(_, s)| s.encode_utf16().count() as u64)
                .sum();
            window_end = None;
        }
        window_end.get_or_insert(at + every_ms);
        pending.push_str(text);
    }
    coalesced += frame(offset, pending);
    let row = Row {
        scenario: "live-text-delta-coalesced",
        bytes: coalesced,
        baseline: per_delta,
    };
    report(&[row]);
    let row = Row {
        scenario: "live-text-delta-coalesced",
        bytes: coalesced,
        baseline: per_delta,
    };
    // Measured 2026-12-11: 0.365.
    assert_ratio(&row, 0.25, 0.55);
}
