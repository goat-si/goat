//! Real helper stdio round trip and cancel notification tests.

use super::tests::*;
use super::*;
use goat2_contracts::screen_relay::{ScreenRelaySelector, ScreenRelayUrl, ScreenTabTarget};
use std::fs;
use tempfile::TempDir;

#[tokio::test]
async fn real_browser_helper_stdio_protocol_round_trip() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let dist_entry = repo_root.join("apps/browser-helper/dist/main.js");
    let src_entry = repo_root.join("apps/browser-helper/src/main.ts");
    let entry = if dist_entry.is_file() {
        dist_entry
    } else {
        src_entry
    };
    if !entry.is_file() {
        return;
    }
    let Some(node) = resolve_node_program(None, std::env::var_os("PATH").as_deref()) else {
        return;
    };
    let cfg = BrowserHelperConfig {
        program: node,
        args: vec![entry.into_os_string()],
        run_as_node: false,
        executable_path: None,
        chrome_headless_shell_dir: None,
        max_tabs_per_thread: Some(4),
        max_tabs_total: Some(8),
        idle_timeout_ms: Some(60_000),
        init_timeout: Duration::from_secs(15),
    };
    let client = BrowserHelperClient::new(cfg.clone());
    let readiness = client.probe(Instant::now() + Duration::from_secs(15)).await;
    if readiness != BrowserHelperReadiness::Ready {
        client.shutdown().await;
        return;
    }

    // Start a minimal local HTTP server so Chromium loads a deterministic local page.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let body = "<!doctype html><html><head><title>Rust Helper E2E</title></head><body><h1>Hello Headless</h1><button id=\"go\" onclick=\"document.querySelector('h1').textContent='Clicked!'\">Press Me</button></body></html>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        for _ in 0..8 {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let resp = response.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    let thread_key = ScreenRelayThreadKey::new("goat2-local:rust-e2e").unwrap();
    let url = ScreenRelayUrl::new(format!("http://127.0.0.1:{}/", addr.port())).unwrap();
    let opened = client
        .send(
            &thread_key,
            ScreenTabRequest::Open { url },
            Instant::now() + Duration::from_secs(20),
        )
        .await;
    let TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(tab_ref),
        ..
    }) = opened
    else {
        client.shutdown().await;
        server_task.abort();
        panic!("expected real open ok, got {opened:?}");
    };
    assert_eq!(tab_ref.thread_id.as_str(), thread_key.as_str());

    let observed = client
        .send(
            &thread_key,
            ScreenTabRequest::Observe {
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
                tab_ref: tab_ref.clone(),
                limits: None,
            },
            Instant::now() + Duration::from_secs(10),
        )
        .await;
    let TabSend::Answered(ScreenTabOutcome::Ok {
        value: Some(obs_val),
        ..
    }) = observed
    else {
        client.shutdown().await;
        server_task.abort();
        panic!("expected real observe ok, got {observed:?}");
    };
    assert_eq!(obs_val.as_value()["title"], "Rust Helper E2E");

    let clicked = client
        .send(
            &thread_key,
            ScreenTabRequest::Click {
                checked: None,
                timeout_ms: None,
                tab_ref: tab_ref.clone(),
                target: ScreenTabTarget::Selector {
                    selector: ScreenRelaySelector::new("#go").unwrap(),
                },
                button: None,
                count: None,
                modifiers: None,
            },
            Instant::now() + Duration::from_secs(10),
        )
        .await;
    assert!(
        matches!(clicked, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
        "expected real click ok, got {clicked:?}"
    );

    let read_page = client
        .send(
            &thread_key,
            ScreenTabRequest::ReadPage {
                format: None,
                offset: None,
                revision: None,
                max_bytes: None,
                settle_ms: None,
                timeout_ms: None,
                scope: None,
                tab_ref: tab_ref.clone(),
                max_chars: Some(2000),
            },
            Instant::now() + Duration::from_secs(10),
        )
        .await;
    let TabSend::Answered(ScreenTabOutcome::Ok {
        value: Some(page_val),
        ..
    }) = read_page
    else {
        client.shutdown().await;
        server_task.abort();
        panic!("expected real read_page ok, got {read_page:?}");
    };
    assert!(
        page_val.as_value()["text"]
            .as_str()
            .is_some_and(|t| t.contains("Clicked!")),
        "expected Clicked! in read_page: {:?}",
        page_val.as_value()
    );

    let closed = client
        .send(
            &thread_key,
            ScreenTabRequest::Close { tab_ref },
            Instant::now() + Duration::from_secs(10),
        )
        .await;
    assert!(matches!(
        closed,
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));

    client.shutdown().await;
    server_task.abort();
}

const CANCEL_OBSERVING_MOCK_SCRIPT: &str = r#"
const fs = require("fs");
const readline = require("readline");

const logPath = process.argv[2];
const receivedMarker = process.argv[3];
const cancelMarker = process.argv[4];
const EPOCH = "0123456789abcdef0123456789abcdef";

function send(msg) {
  process.stdout.write(JSON.stringify(msg) + "\n");
}

function appendLog(line) {
  fs.appendFileSync(logPath, line + "\n");
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  appendLog(line);
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({
      id: req.id,
      result: { protocol: 1, epoch: EPOCH, browserAvailable: true },
    });
    return;
  }
  if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: true } });
    return;
  }
  if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
    return;
  }
  if (req.method === "tab_request") {
    // Signal test harness that tab_request arrived, then stay silent (blocked op).
    fs.writeFileSync(receivedMarker, JSON.stringify({ wireId: req.id, requestId: req.params.requestId }));
    return;
  }
  if (req.method === "cancel") {
    fs.writeFileSync(cancelMarker, line);
    return;
  }
});
"#;

async fn wait_for_file(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.is_file() {
            return true;
        }
        // discipline-allow: test-fixed-sleep bounded poll until the file appears or the caller's timeout passes (moved unchanged from browser_helper.rs)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    path.is_file()
}

#[tokio::test]
async fn dropping_in_flight_send_future_sends_cancel_notification_after_tab_request() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "cancel_drop.js", CANCEL_OBSERVING_MOCK_SCRIPT);
    let log_path = dir.path().join("frames.jsonl");
    let received_marker = dir.path().join("received.json");
    let cancel_marker = dir.path().join("cancel.json");
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(log_path.clone().into_os_string());
    cfg.args.push(received_marker.clone().into_os_string());
    cfg.args.push(cancel_marker.clone().into_os_string());

    let client = Arc::new(BrowserHelperClient::new(cfg));
    // Prove child spawned & initialized before testing cancel timing.
    assert_eq!(
        client.probe(Instant::now() + Duration::from_secs(10)).await,
        BrowserHelperReadiness::Ready
    );

    let thread_key = ScreenRelayThreadKey::new("env:cancel-drop").unwrap();
    let client_for_task = client.clone();
    let task = tokio::spawn(async move {
        client_for_task
            .send(
                &thread_key,
                open_req("https://slow.example.test/"),
                Instant::now() + Duration::from_secs(15),
            )
            .await
    });

    // Wait until the helper child proves it received the tab_request frame.
    assert!(
        wait_for_file(&received_marker, Duration::from_secs(10)).await,
        "helper child never received tab_request"
    );
    let received: Value =
        serde_json::from_str(&fs::read_to_string(&received_marker).unwrap()).unwrap();
    let expected_wire_id = received["wireId"].as_u64().expect("wireId");
    let expected_request_id = received["requestId"]
        .as_str()
        .expect("requestId")
        .to_owned();

    // Simulate Supervisor::cancel dropping the in-flight cell future.
    task.abort();
    let _ = task.await;

    assert!(
        wait_for_file(&cancel_marker, Duration::from_secs(2)).await,
        "dropping in-flight BrowserHelperClient::send future must emit cancel notification"
    );

    let log_text = fs::read_to_string(&log_path).unwrap();
    let frames: Vec<Value> = log_text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let tab_req_idx = frames
        .iter()
        .position(|f| {
            f.get("method").and_then(Value::as_str) == Some("tab_request")
                && f.get("id").and_then(Value::as_u64) == Some(expected_wire_id)
        })
        .expect("tab_request frame in log");
    let cancel_idx = frames
        .iter()
        .position(|f| f.get("method").and_then(Value::as_str) == Some("cancel"))
        .expect("cancel frame in log");
    assert!(
        cancel_idx > tab_req_idx,
        "cancel notification must be written strictly AFTER tab_request"
    );
    let cancel_frame = &frames[cancel_idx];
    assert!(
        cancel_frame.get("id").is_none(),
        "cancel must be an id-less notification, got {cancel_frame}"
    );
    assert_eq!(cancel_frame["params"]["wireId"], json!(expected_wire_id));
    assert_eq!(
        cancel_frame["params"]["requestId"],
        json!(expected_request_id)
    );

    // Generation remains healthy after cancel notification.
    assert_eq!(
        client.probe(Instant::now() + Duration::from_secs(5)).await,
        BrowserHelperReadiness::Ready
    );
    client.shutdown().await;
}

#[tokio::test]
async fn timing_out_written_tab_request_sends_cancel_notification_and_returns_no_answer() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "cancel_timeout.js", CANCEL_OBSERVING_MOCK_SCRIPT);
    let log_path = dir.path().join("frames.jsonl");
    let received_marker = dir.path().join("received.json");
    let cancel_marker = dir.path().join("cancel.json");
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(log_path.clone().into_os_string());
    cfg.args.push(received_marker.clone().into_os_string());
    cfg.args.push(cancel_marker.clone().into_os_string());

    let client = BrowserHelperClient::new(cfg);
    // Prove child spawned & initialized before arming the request deadline.
    assert_eq!(
        client.probe(Instant::now() + Duration::from_secs(10)).await,
        BrowserHelperReadiness::Ready
    );

    let thread_key = ScreenRelayThreadKey::new("env:cancel-timeout").unwrap();
    let outcome = client
        .send(
            &thread_key,
            open_req("https://timeout.example.test/"),
            Instant::now() + Duration::from_millis(500),
        )
        .await;
    assert!(
        matches!(outcome, TabSend::NoAnswer),
        "timed-out written tab_request must return TabSend::NoAnswer, got {outcome:?}"
    );

    assert!(
        wait_for_file(&received_marker, Duration::from_secs(5)).await,
        "helper child never received tab_request"
    );
    assert!(
        wait_for_file(&cancel_marker, Duration::from_secs(2)).await,
        "timing out written tab_request must emit cancel notification"
    );

    let received: Value =
        serde_json::from_str(&fs::read_to_string(&received_marker).unwrap()).unwrap();
    let cancel_frame: Value =
        serde_json::from_str(&fs::read_to_string(&cancel_marker).unwrap()).unwrap();
    assert!(cancel_frame.get("id").is_none());
    assert_eq!(cancel_frame["method"], "cancel");
    assert_eq!(cancel_frame["params"]["wireId"], received["wireId"]);
    assert_eq!(cancel_frame["params"]["requestId"], received["requestId"]);

    client.shutdown().await;
}

#[tokio::test]
async fn dropping_request_before_writer_writes_sends_neither_tab_request_nor_cancel() {
    use tokio::io::{AsyncBufReadExt as _, BufReader};

    let (writer, receiver) = mpsc::channel(MAX_PENDING + 4);
    let (cancel_writer, cancel_rx) = mpsc::unbounded_channel();
    let (status, _) = watch::channel(GenStatus::Ready);
    let (stop, _) = watch::channel(false);
    let (reader_done, _) = watch::channel(false);
    let generation = Arc::new(Generation {
        owner: Weak::new(),
        gen_seq: 1,
        epoch: OnceLock::new(),
        next_wire_id: AtomicU64::new(1),
        next_req_seq: AtomicU64::new(1),
        pending: Mutex::new(HashMap::new()),
        writer,
        cancel_writer,
        status,
        stop,
        reader_done,
        retired: AtomicBool::new(false),
        closing: AtomicBool::new(false),
        blocked_hosts: AtomicBool::new(false),
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let req_id =
        ScreenRelayRequestId::new("0123456789abcdef0123456789abcdef.host0000000000000001-1:1")
            .unwrap();
    let thread_key = ScreenRelayThreadKey::new("env:pre-write-drop").unwrap();

    // Enqueue tab_request while writer_task is NOT yet polling receiver, then drop the future.
    {
        let fut = generation.call_payload(
            OutboundPayload::TabRequest {
                request_id: req_id,
                thread_key,
                request: Box::new(open_req("https://never-sent.example.test/")),
                allowed_upload_roots: Vec::new(),
                browser_policy: goat2_contracts::screen_relay::ScreenBrowserPolicy {
                    generation: 0,
                    agent_access: true,
                    blocked_browser_hosts: Vec::new(),
                },
            },
            deadline,
            false,
        );
        tokio::pin!(fut);
        // Poll once: `self.writer.send(frame)` succeeds immediately into the buffered channel,
        // and the future parks on `&mut rx` before writer_task ever runs.
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        assert!(
            matches!(fut.as_mut().poll(&mut cx), std::task::Poll::Pending),
            "call_payload should park awaiting reply"
        );
        // Dropping `fut` here runs PendingGuard::drop while `written == false`.
    }

    // Enqueue a sentinel probe frame so we know deterministically when writer_task has drained
    // both the dropped tab_request slot and any queued cancel notices.
    let sentinel_task = {
        let gen_clone = generation.clone();
        tokio::spawn(async move {
            gen_clone
                .call_payload(
                    OutboundPayload::Raw {
                        method: "probe",
                        params: json!({}),
                    },
                    deadline,
                    false,
                )
                .await
        })
    };

    let (stdin_writer, stdin_reader) = tokio::io::duplex(64 * 1024);
    let writer_handle = tokio::spawn(writer_task(
        generation.clone(),
        stdin_writer,
        receiver,
        cancel_rx,
    ));

    let mut lines = BufReader::new(stdin_reader).lines();
    let first_line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .expect("writer timed out")
        .expect("read error")
        .expect("expected sentinel line");
    let parsed: Value = serde_json::from_str(&first_line).unwrap();
    assert_eq!(
        parsed["method"], "probe",
        "expected ONLY the sentinel probe frame; dropped pre-write tab_request must emit neither tab_request nor cancel, got: {parsed}"
    );

    generation.retire();
    let _ = writer_handle.await;
    sentinel_task.abort();
    let _ = sentinel_task.await;
}
