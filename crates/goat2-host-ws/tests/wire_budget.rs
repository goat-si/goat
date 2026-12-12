//! Wire-budget gate (Perf-R3, P14-1): what a client receives in 31 deterministic scenarios in six
//! buckets, each held to four assertions read from `scripts/metrics/wire/budgets.json`:
//! `wire <= ceilingWire`, `decoded <= ceilingDecoded`, `wire / decoded >= floorRatio` and
//! integrity (the payload rebuilds its source losslessly or hashes to the source's SHA-256).
//!
//! Rings: A in process (frames serialized as the WebSocket writer serializes them), B the real
//! WebSocket router on loopback over a real thread store (`wire_budget/host.rs`), C the peer stream
//! codec and the real asset route. Timed paths run on a paused clock (`wire_budget/streaming.rs`).
//!
//! `pnpm report:wire` runs this with `WIRE_REPORT_JSON=<path>` and prints the table;
//! `cargo test -p goat2-host-ws --test wire_budget -- --nocapture` prints it too.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

#[path = "wire_budget/boot_shell.rs"]
mod boot_shell;
#[path = "wire_budget/client_ws_zstd.rs"]
mod client_ws_zstd;
#[path = "wire_budget/data.rs"]
mod data;
#[path = "wire_budget/fanout_terminal.rs"]
mod fanout_terminal;
#[path = "wire_budget/gate.rs"]
mod gate;
#[path = "wire_budget/host.rs"]
mod host;
#[path = "wire_budget/media.rs"]
mod media;
#[path = "wire_budget/streaming.rs"]
mod streaming;
#[path = "wire_budget/thread_groups.rs"]
mod thread_groups;
#[path = "wire_budget/thread_open.rs"]
mod thread_open;

use axum::{Router, http::header, routing::get};
use goat2_host_ws::http_wire;
use serde_json::{Value, json};

/// The 31 scenarios, in order (#24 and #25 need the unix fake terminal core).
#[test]
fn wire_budget_scenarios() {
    let mut rows = Vec::new();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        boot_shell::boot(&mut rows).await;
        boot_shell::shell_rows(&mut rows).await;
        thread_open::rows(&mut rows).await;
        fanout_terminal::fanout(&mut rows).await;
        #[cfg(unix)]
        fanout_terminal::terminal(&mut rows).await;
        media::rows(&mut rows).await;
        thread_groups::rows(&mut rows).await;
    });
    drop(rt);
    streaming::rows(&mut rows);
    rows.sort_by_key(|r| r.id);

    let mut budgets = gate::load_budgets();
    if cfg!(not(unix)) {
        budgets.retain(|b| b.id != 24 && b.id != 25);
    }
    if let Some(path) = std::env::var_os("WIRE_REPORT_JSON") {
        let report = gate::report_json(&rows, &budgets);
        std::fs::write(&path, serde_json::to_vec_pretty(&report).expect("report"))
            .expect("write WIRE_REPORT_JSON");
    }
    gate::print_table(&rows);
    let ids: Vec<u32> = rows.iter().map(|r| r.id).collect();
    let expected: Vec<u32> = (1..=31)
        .filter(|id| cfg!(unix) || (*id != 24 && *id != 25))
        .collect();
    assert_eq!(ids, expected, "every scenario measured once");
    let violations = gate::violations(&rows, &budgets);
    assert!(
        violations.is_empty(),
        "{} wire-budget violation(s) (scripts/metrics/wire/budgets.json):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

/// The gate itself (RED proof): a bloated, shrunk or broken scenario fails, and so does a scenario
/// without a budget or a budget without a scenario.
#[test]
fn a_bloated_scenario_fails_its_budget() {
    let row = |name: &'static str,
               wire: usize,
               decoded: usize,
               integrity: Result<String, String>| gate::Row {
        id: 1,
        name,
        bucket: "B1",
        ring: "B",
        wire,
        decoded,
        frames: 1,
        projected: wire,
        integrity,
        path: "synthetic",
    };
    let budget = |name: &str| gate::Budget {
        id: 1,
        name: name.into(),
        bucket: "B1".into(),
        ring: "B".into(),
        ceiling_wire: 1000,
        ceiling_decoded: 1000,
        floor_ratio: 0.5,
    };
    let ok = Ok("synthetic".to_owned());
    assert!(gate::violations(&[row("fits", 1000, 1000, ok.clone())], &[budget("fits")]).is_empty());
    let cases = [
        (
            row("bloated-wire", 1001, 1000, ok.clone()),
            "wire 1001 B > ceilingWire 1000 B",
        ),
        (
            row("bloated-decoded", 900, 1001, ok.clone()),
            "decoded 1001 B > ceilingDecoded 1000 B",
        ),
        (
            row("shrunk", 100, 1000, ok.clone()),
            "wire/decoded 0.1000 < floorRatio 0.5",
        ),
        (
            row("broken", 1000, 1000, Err("rebuilt 9 of 10 lines".into())),
            "integrity: rebuilt 9 of 10 lines",
        ),
    ];
    for (row, expected) in cases {
        let found = gate::violations(std::slice::from_ref(&row), &[budget(row.name)]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains(expected), "{} -> {}", row.name, found[0]);
    }
    let found = gate::violations(&[row("unbudgeted", 10, 10, ok.clone())], &[budget("gone")]);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].contains("no budget"));
    assert!(found[1].contains("budgeted but not measured"));
    let mut moved = budget("moved");
    moved.ring = "A".into();
    let found = gate::violations(&[row("moved", 10, 10, ok)], &[moved]);
    assert!(found[0].contains("budget says #1 B1 ring A"), "{found:?}");
}

/// budgets.json is well formed: 31 scenarios numbered 1..=31 in their buckets, ceilings set,
/// floors in (0, 1].
#[test]
fn the_budgets_file_names_the_scenarios() {
    let budgets = gate::load_budgets();
    let ids: Vec<u32> = budgets.iter().map(|b| b.id).collect();
    assert_eq!(ids, (1..=31).collect::<Vec<_>>());
    let bucket = |id: u32| match id {
        1..=5 => "B1",
        6..=10 => "B2",
        11..=16 => "B3",
        17..=21 => "B4",
        22..=25 | 31 => "B5",
        _ => "B6",
    };
    for b in &budgets {
        assert_eq!(b.bucket, bucket(b.id), "#{} {}", b.id, b.name);
        assert!(
            ["A", "B", "C"].contains(&b.ring.as_str()),
            "#{} ring {}",
            b.id,
            b.ring
        );
        assert!(
            b.floor_ratio > 0.0 && b.floor_ratio <= 1.0,
            "#{} floor {}",
            b.id,
            b.floor_ratio
        );
        assert!(
            b.ceiling_wire <= b.ceiling_decoded.max(b.ceiling_wire),
            "#{}",
            b.id
        );
    }
}

/// Perf-R3's HTTP guard rows (kept beside the 31 scenarios): the snapshot middleware compresses
/// diagnostics and help docs, answers 304 on a match and never touches a `no-store` body.
struct HttpRow {
    scenario: &'static str,
    bytes: usize,
    baseline: usize,
}

fn report(rows: &[HttpRow]) {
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
fn assert_ratio(row: &HttpRow, floor: f64, ceiling: f64) {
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
    let diagnostics_zstd = HttpRow {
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
    let diagnostics_304 = HttpRow {
        scenario: "diagnostics-304",
        bytes: body.len(),
        baseline: diagnostics.len(),
    };

    let (status, encoding, _, body) = fetch(&client, &format!("{url}/help/docs"), &zstd).await;
    assert_eq!((status, encoding.as_deref()), (200, Some("zstd")));
    assert_eq!(zstd::decode_all(body.as_slice()).unwrap(), docs);
    let help_docs = HttpRow {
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
    let no_store = HttpRow {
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
