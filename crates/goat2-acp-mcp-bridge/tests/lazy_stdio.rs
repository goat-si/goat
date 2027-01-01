// discipline-allow: test-bloat-ratio Only the binary test exercises oversized replies across both pipes and idle reclaim.
//! lazy-stdio end to end: the real binary (proxy and reaper) in front of a fake stdio MCP server
//! (tests/fixtures/fake_mcp_server.py). Every deadline is armed only after the server proved it started (its pid
//! file or an answered call), per AGENTS.md "Tests with a fake child and a short deadline".
#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::mpsc,
    time::{Instant, timeout},
};

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/fake_mcp_server.py"
);
const WAIT: Duration = Duration::from_secs(20);
const PROTOCOL: &str = "2025-06-18";

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::UnboundedReceiver<Value>,
    seen: Vec<Value>,
}

struct Opts<'a> {
    idle_ms: u64,
    cache: &'a Path,
    grandchild: bool,
}

impl<'a> Opts<'a> {
    fn new(idle_ms: u64, cache: &'a Path) -> Self {
        Self {
            idle_ms,
            cache,
            grandchild: false,
        }
    }
}

fn spawn(dir: &Path, opts: Opts<'_>) -> Session {
    spawn_with(dir, opts, &[])
}

/// Runs the proxy with --short-lists.
const SHORT_LISTS: (&str, &str) = ("FAKE_MCP_SHORT", "1");

/// Generous start deadline (a loaded machine starts python slowly); the silent-server test shortens it.
fn start_timeout_ms(extra: &[(&str, &str)]) -> &'static str {
    if extra.iter().any(|(k, _)| *k == "FAKE_MCP_SILENT") {
        "1000"
    } else {
        "15000"
    }
}

fn spawn_with(dir: &Path, opts: Opts<'_>, extra: &[(&str, &str)]) -> Session {
    spawn_server(dir, opts, extra, FAKE)
}

fn spawn_server(dir: &Path, opts: Opts<'_>, extra: &[(&str, &str)], script: &str) -> Session {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-acp-mcp-bridge"));
    cmd.arg("lazy-stdio")
        .arg("--idle-ms")
        .arg(opts.idle_ms.to_string())
        .arg("--cache")
        .arg(opts.cache)
        .arg("--grace-ms")
        .arg("500")
        .arg("--backoff-ms")
        .arg("100")
        .arg("--start-timeout-ms")
        .arg(start_timeout_ms(extra))
        .args(extra.contains(&SHORT_LISTS).then_some("--short-lists"))
        .arg("--")
        .arg("python3")
        .arg(script)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("FAKE_MCP_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    if opts.grandchild {
        cmd.env("FAKE_MCP_GRANDCHILD", "1");
    }
    for (key, value) in extra {
        cmd.env(key, value);
    }
    let mut child = cmd.spawn().expect("spawn lazy-stdio");
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let value: Value = serde_json::from_str(&line).expect("proxy wrote JSON");
            if tx.send(value).is_err() {
                return;
            }
        }
    });
    Session {
        child,
        stdin,
        rx,
        seen: Vec::new(),
    }
}

impl Session {
    async fn send(&mut self, msg: Value) {
        let mut line = serde_json::to_vec(&msg).unwrap();
        line.push(b'\n');
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(&line).await.unwrap();
        stdin.flush().await.unwrap();
    }

    async fn oversized(&mut self, fields: &str) {
        let line = format!(
            "{{\"jsonrpc\":\"2.0\",{fields}:{{\"blob\":\"{}\"}}}}\n",
            "x".repeat(16 * 1024 * 1024 + 1024)
        );
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(line.as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
    }

    async fn next_matching(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        if let Some(pos) = self.seen.iter().position(&pred) {
            return self.seen.remove(pos);
        }
        let deadline = Instant::now() + WAIT;
        loop {
            let msg = timeout(deadline - Instant::now(), self.rx.recv())
                .await
                .expect("proxy answered in time")
                .expect("proxy output open");
            if pred(&msg) {
                return msg;
            }
            self.seen.push(msg);
        }
    }

    async fn response(&mut self, id: Value) -> Value {
        self.next_matching(|m| m.get("id") == Some(&id) && m.get("method").is_none())
            .await
    }

    async fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        self.response(json!(id)).await
    }

    async fn handshake(&mut self) -> Value {
        self.handshake_as("t").await
    }

    async fn handshake_as(&mut self, client: &str) -> Value {
        let init = self
            .request(
                0,
                "initialize",
                json!({"protocolVersion": PROTOCOL, "capabilities": {"roots": {}}, "clientInfo": {"name": client, "version": "1"}}),
            )
            .await;
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        init
    }

    async fn call(&mut self, id: i64, tool: &str, args: Value) -> Value {
        self.request(id, "tools/call", json!({"name": tool, "arguments": args}))
            .await
    }

    async fn close(mut self) {
        drop(self.stdin.take());
        let status = timeout(WAIT, self.child.wait())
            .await
            .expect("proxy exits after stdin closes")
            .unwrap();
        assert!(status.success(), "{status:?}");
    }
}

fn text_of(resp: &Value) -> String {
    resp.pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a result: {resp}"))
        .to_owned()
}

fn starts(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("starts"))
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

fn read_pid(dir: &Path, name: &str) -> i32 {
    std::fs::read_to_string(dir.join(name))
        .unwrap_or_else(|_| panic!("{name} written"))
        .trim()
        .parse()
        .unwrap()
}

async fn wait_for_file(path: PathBuf) {
    let deadline = Instant::now() + WAIT;
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        // discipline-allow: test-fixed-sleep bounded poll for a file the child writes
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Running and not a zombie.
fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    if unsafe { libc::kill(pid, 0) } != 0 {
        return false;
    }
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => {
            stat.rsplit_once(')')
                .and_then(|(_, rest)| rest.trim_start().chars().next())
                != Some('Z')
        }
        Err(_) => !cfg!(target_os = "linux"),
    }
}

async fn wait_gone(pid: i32, what: &str) {
    let deadline = Instant::now() + WAIT;
    while alive(pid) {
        // discipline-allow: test-wall-clock bounded wait for the process to exit
        assert!(Instant::now() < deadline, "{what} {pid} still running");
        // discipline-allow: test-fixed-sleep bounded poll interval while waiting for exit
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// One eager session so the cache holds initialize and tools/list.
async fn warm(dir: &Path, cache: &Path) {
    let mut s = spawn(
        dir,
        Opts {
            idle_ms: 60_000,
            cache,
            grandchild: false,
        },
    );
    s.handshake().await;
    let tools = s.request(1, "tools/list", json!({})).await;
    assert_eq!(tools["result"]["tools"][0]["name"], "echo");
    s.close().await;
    assert!(cache.exists(), "cache written");
}

#[tokio::test]
async fn cold_cache_starts_on_initialize_and_writes_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache").join("server.json");
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: false,
        },
    );
    let init = s.handshake().await;
    assert_eq!(init["result"]["protocolVersion"], PROTOCOL);
    assert_eq!(
        starts(dir.path()),
        1,
        "no cache: the handshake starts the server"
    );
    s.request(1, "tools/list", json!({})).await;
    s.close().await;
    let record: Value = serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(record["initializeParams"]["protocolVersion"], PROTOCOL);
    assert_eq!(record["toolsList"]["tools"][0]["name"], "echo");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&cache).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[tokio::test]
async fn warm_cache_answers_handshake_and_tool_list_without_starting_then_starts_on_first_call() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let before = starts(dir.path());
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: false,
        },
    );
    let init = s.handshake().await;
    assert_eq!(init["result"]["serverInfo"]["name"], "fake");
    let tools = s.request(1, "tools/list", json!({})).await;
    assert_eq!(tools["result"]["tools"][0]["name"], "echo");
    let ping = s.request(2, "ping", json!({})).await;
    assert_eq!(ping["result"], json!({}));
    assert_eq!(
        starts(dir.path()),
        before,
        "answered from the cache, nothing started"
    );
    let echo = s.call(3, "echo", json!({})).await;
    assert!(text_of(&echo).starts_with("pid "));
    assert_eq!(
        starts(dir.path()),
        before + 1,
        "the first call started the server once"
    );
    s.close().await;
}

#[tokio::test]
async fn idle_server_is_stopped_and_reaped_then_restarts_on_the_next_call() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 300,
            cache: &cache,
            grandchild: true,
        },
    );
    s.handshake().await;
    let first = text_of(&s.call(1, "echo", json!({})).await);
    let pid = read_pid(dir.path(), "pid");
    wait_for_file(dir.path().join("grandchild")).await;
    let grandchild = read_pid(dir.path(), "grandchild");
    assert_eq!(first, format!("pid {pid}"));
    wait_gone(pid, "idle server").await;
    wait_gone(grandchild, "idle server's child").await;
    let second = text_of(&s.call(2, "echo", json!({})).await);
    let new_pid = read_pid(dir.path(), "pid");
    assert_ne!(new_pid, pid);
    assert_eq!(second, format!("pid {new_pid}"));
    s.close().await;
    wait_gone(new_pid, "server after session end").await;
}

#[tokio::test]
async fn an_in_flight_call_outlives_the_idle_window() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 200,
            cache: &cache,
            grandchild: false,
        },
    );
    s.handshake().await;
    let before = starts(dir.path());
    let slow = s.call(1, "sleep", json!({"ms": 1500})).await;
    let pid = read_pid(dir.path(), "pid");
    assert_eq!(text_of(&slow), format!("slept pid {pid}"));
    assert_eq!(starts(dir.path()), before + 1, "never stopped mid-call");
    s.close().await;
}

#[tokio::test]
async fn concurrent_calls_while_stopped_start_the_server_once() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let before = starts(dir.path());
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: false,
        },
    );
    s.handshake().await;
    let mut batch = Vec::new();
    for id in 100..120 {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "echo", "arguments": {}}});
        batch.extend(serde_json::to_vec(&msg).unwrap());
        batch.push(b'\n');
    }
    let stdin = s.stdin.as_mut().unwrap();
    stdin.write_all(&batch).await.unwrap();
    stdin.flush().await.unwrap();
    for id in 100..120 {
        let resp = s.response(json!(id)).await;
        assert!(text_of(&resp).starts_with("pid "), "{resp}");
    }
    assert_eq!(starts(dir.path()), before + 1, "twenty calls, one start");
    s.close().await;
}

#[tokio::test]
async fn a_crash_fails_the_open_call_and_a_later_call_starts_the_server_again() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: false,
        },
    );
    s.handshake().await;
    let crashed = s.call(1, "crash", json!({})).await;
    let message = crashed["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(message.contains("stopped unexpectedly"), "{crashed}");
    let before = starts(dir.path());
    let deadline = Instant::now() + WAIT;
    let mut id = 2;
    loop {
        let resp = s.call(id, "echo", json!({})).await;
        if resp.get("result").is_some() {
            break;
        }
        assert!(
            resp["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("retries"),
            "{resp}"
        );
        // discipline-allow: test-wall-clock bounded wait for the backoff to pass
        assert!(Instant::now() < deadline, "never recovered");
        id += 1;
        // discipline-allow: test-fixed-sleep poll interval between retries during backoff
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(starts(dir.path()), before + 1);
    s.close().await;
}

#[tokio::test]
async fn five_crashes_in_window_quarantines_stdio_server_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: false,
        },
    );
    s.handshake().await;

    let mut id = 1;
    // Trigger 5 crashes inside the default 10-minute rolling window.
    for crash_num in 1..=5 {
        let deadline = Instant::now() + WAIT;
        loop {
            let resp = s.call(id, "crash", json!({})).await;
            id += 1;
            let msg = resp["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if msg.contains("GOAT starts it again") {
                break;
            }
            assert!(
                msg.contains("retries"),
                "crash #{crash_num}: expected backoff or crash error, got {resp}"
            );
            // discipline-allow: test-wall-clock bounded wait for backoff between crashes
            assert!(
                Instant::now() < deadline,
                "crash #{crash_num}: backoff never cleared"
            );
            // discipline-allow: test-fixed-sleep poll interval between crash retries during backoff
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    let starts_at_quarantine = starts(dir.path());
    // 6th call MUST immediately fail closed with McpServerQuarantined and NOT spawn another process.
    let quarantined = s.call(id, "echo", json!({})).await;
    let q_msg = quarantined["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        q_msg.contains("McpServerQuarantined"),
        "expected McpServerQuarantined fail-closed error, got {quarantined}"
    );
    assert_eq!(
        starts(dir.path()),
        starts_at_quarantine,
        "quarantined server must not spawn another child process"
    );
    s.close().await;

    // A brand-new proxy session for the same server launch (same cache path) MUST remain quarantined!
    let mut s2 = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: false,
        },
    );
    s2.handshake().await;
    let still_quarantined = s2.call(1, "echo", json!({})).await;
    assert!(
        still_quarantined["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("McpServerQuarantined"),
        "new session must preserve persisted quarantine, got {still_quarantined}"
    );
    assert_eq!(starts(dir.path()), starts_at_quarantine);
    s2.close().await;
}

#[tokio::test]
async fn server_requests_round_trip_with_their_original_id() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: false,
        },
    );
    s.handshake().await;
    s.send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "ask", "arguments": {}}}))
        .await;
    let ask = s
        .next_matching(|m| m.get("method").and_then(Value::as_str) == Some("roots/list"))
        .await;
    let id = ask["id"].clone();
    assert!(
        id.as_str().is_some_and(|v| v.starts_with("goat-lazy:")),
        "{ask}"
    );
    s.send(json!({"jsonrpc": "2.0", "id": id, "result": {"roots": [{"uri": "file:///w"}]}}))
        .await;
    let resp = s.response(json!(1)).await;
    assert!(text_of(&resp).contains("file:///w"), "{resp}");
    s.close().await;
}

#[tokio::test]
async fn client_eof_stops_the_server_and_its_children() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: true,
        },
    );
    s.handshake().await;
    s.call(1, "echo", json!({})).await;
    wait_for_file(dir.path().join("grandchild")).await;
    let (pid, grandchild) = (
        read_pid(dir.path(), "pid"),
        read_pid(dir.path(), "grandchild"),
    );
    s.close().await;
    wait_gone(pid, "server").await;
    wait_gone(grandchild, "server's child").await;
}

#[tokio::test]
async fn a_killed_proxy_leaves_no_server_behind() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    let mut s = spawn(
        dir.path(),
        Opts {
            idle_ms: 60_000,
            cache: &cache,
            grandchild: true,
        },
    );
    s.handshake().await;
    s.call(1, "echo", json!({})).await;
    wait_for_file(dir.path().join("grandchild")).await;
    let (pid, grandchild) = (
        read_pid(dir.path(), "pid"),
        read_pid(dir.path(), "grandchild"),
    );
    let proxy = s.child.id().unwrap() as i32;
    // SAFETY: SIGKILL to the proxy this test started.
    unsafe { libc::kill(proxy, libc::SIGKILL) };
    let _ = s.child.wait().await;
    wait_gone(pid, "server of a killed proxy").await;
    wait_gone(grandchild, "child of a killed proxy's server").await;
}

#[test]
fn the_reaper_refuses_to_run_outside_a_server_group() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_goat2-acp-mcp-bridge"))
        .args(["lazy-reaper", "--grace-ms", "10"])
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[tokio::test]
async fn another_client_misses_the_cache_and_starts_the_server_for_its_own_handshake() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let before = starts(dir.path());
    let mut s = spawn(dir.path(), Opts::new(60_000, &cache));
    s.handshake_as("other-client").await;
    assert_eq!(
        starts(dir.path()),
        before + 1,
        "different initialize params: no cached answer"
    );
    s.close().await;
}

#[tokio::test]
async fn a_server_whose_capabilities_changed_fails_the_session_explicitly() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    warm(dir.path(), &cache).await;
    let mut s = spawn_with(
        dir.path(),
        Opts::new(60_000, &cache),
        &[("FAKE_MCP_CAPS", "alt")],
    );
    s.handshake().await;
    let resp = s.call(1, "echo", json!({})).await;
    let message = resp["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("changed its protocol version or capabilities"),
        "{resp}"
    );
    let again = s.call(2, "echo", json!({})).await;
    assert!(
        again.get("error").is_some(),
        "the session stays refused: {again}"
    );
    assert!(
        !cache.exists(),
        "the stale record is gone, so the next session starts eagerly"
    );
    s.close().await;
}

#[tokio::test]
async fn a_server_that_never_answers_initialize_fails_the_handshake() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    let mut s = spawn_with(
        dir.path(),
        Opts::new(60_000, &cache),
        &[("FAKE_MCP_SILENT", "1")],
    );
    let init = s
        .request(0, "initialize", json!({"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}))
        .await;
    let message = init["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("did not answer initialize"), "{init}");
    // The server may not have written its pid yet when the deadline fell; when it did, it must be gone.
    if dir.path().join("pid").exists() {
        wait_gone(read_pid(dir.path(), "pid"), "silent server").await;
    }
    s.close().await;
}

#[tokio::test]
async fn request_ids_in_the_proxy_namespace_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    let mut s = spawn(dir.path(), Opts::new(60_000, &cache));
    s.handshake().await;
    s.send(json!({"jsonrpc": "2.0", "id": "goat-lazy-proxy:init:2", "method": "tools/list", "params": {}}))
        .await;
    let resp = s.response(json!("goat-lazy-proxy:init:2")).await;
    assert_eq!(resp["error"]["code"], -32600, "{resp}");
    s.close().await;
}

fn described(answer: &Value) -> Value {
    let text = answer["result"]["content"][0]["text"].as_str();
    serde_json::from_str(text.unwrap_or_else(|| panic!("{answer}"))).unwrap()
}

#[tokio::test]
async fn many_tools_are_listed_short_and_described_in_full_without_starting_the_server_again() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let many = [("FAKE_MCP_MANY", "20"), SHORT_LISTS];
    let short = || Opts::new(60_000, &cache);

    let mut first = spawn_with(dir.path(), short(), &many);
    first.handshake().await;
    let live = first.request(1, "tools/list", json!({})).await;
    let tools = live["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 21);
    assert_eq!(tools[20]["name"], "goat_describe_tools");
    assert!(!live.to_string().contains(&"d".repeat(200)));
    let answer = first
        .call(2, "goat_describe_tools", json!({"names": ["tool_05"]}))
        .await;
    let full = described(&answer);
    assert_eq!(full["tools"][0]["name"], "tool_05");
    assert_eq!(
        full["tools"][0]["inputSchema"]["properties"]["id"]["description"],
        "d".repeat(200)
    );
    let unchanged = first.call(3, "tool_05", json!({"id": "x"})).await;
    assert_eq!(
        unchanged["error"]["message"], "unknown tool",
        "other calls go to the server"
    );
    first.close().await;

    let mut second = spawn_with(dir.path(), short(), &many);
    second.handshake().await;
    let cached = second.request(1, "tools/list", json!({})).await;
    assert_eq!(cached["result"], live["result"]);
    let answer = second
        .call(2, "goat_describe_tools", json!({"query": "thing 7"}))
        .await;
    assert_eq!(described(&answer)["tools"][0]["name"], "tool_07");
    second.close().await;
    let starts = std::fs::read_to_string(dir.path().join("starts")).unwrap();
    assert_eq!(
        starts.lines().count(),
        1,
        "the cache answered the second session"
    );
}

#[tokio::test]
async fn describe_reads_every_page_of_a_paged_list() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let env = [("FAKE_MCP_MANY", "9"), ("FAKE_MCP_PAGE", "4"), SHORT_LISTS];
    let mut session = spawn_with(dir.path(), Opts::new(60_000, &cache), &env);
    session.handshake().await;
    let page = session.request(1, "tools/list", json!({})).await;
    assert_eq!(page["result"]["tools"].as_array().unwrap().len(), 5);
    assert_eq!(page["result"]["nextCursor"], "4");
    let last = session
        .request(2, "tools/list", json!({"cursor": "8"}))
        .await;
    assert_eq!(last["result"]["tools"].as_array().unwrap().len(), 1);
    assert!(!last.to_string().contains(&"d".repeat(200)));
    let answer = session
        .call(
            3,
            "goat_describe_tools",
            json!({"names": ["tool_08", "tool_00"]}),
        )
        .await;
    let full = described(&answer);
    assert_eq!(full["tools"][0]["name"], "tool_08");
    assert_eq!(full["tools"][1]["name"], "tool_00");
    session.close().await;
}

#[tokio::test]
async fn without_the_flag_a_long_list_passes_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let mut session = spawn_with(
        dir.path(),
        Opts::new(60_000, &cache),
        &[("FAKE_MCP_MANY", "20")],
    );
    session.handshake().await;
    let list = session.request(1, "tools/list", json!({})).await;
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 20);
    assert!(list.to_string().contains(&"d".repeat(200)));
    session.close().await;
}

/// Tools of the preflight tests: the strict one, one that takes anything, one with a schema no model can use.
const CHECKED_TOOLS: &str = r#"[
    {"name": "args", "inputSchema": {"type": "object", "properties": {"threadId": {"type": "string"}, "text": {"type": "string"}}, "required": ["threadId", "text"], "additionalProperties": false}},
    {"name": "echo", "inputSchema": {"type": "object"}},
    {"name": "broken", "inputSchema": {"type": "object", "properties": {"a": {}}, "required": ["a", "ghost"]}}
]"#;

#[tokio::test]
async fn a_call_with_wrong_arguments_is_refused_before_the_server_starts() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    let extra = [("FAKE_MCP_TOOLS", CHECKED_TOOLS)];
    let mut s = spawn_with(dir.path(), Opts::new(60_000, &cache), &extra);
    s.handshake().await;
    s.request(1, "tools/list", json!({})).await;
    s.close().await;
    let before = starts(dir.path());

    let mut s = spawn_with(dir.path(), Opts::new(60_000, &cache), &extra);
    s.handshake().await;
    s.request(1, "tools/list", json!({})).await;
    let missing = s.call(2, "args", json!({"text": "hi"})).await;
    assert_eq!(missing["error"]["code"], -32602, "{missing}");
    assert_eq!(missing["error"]["data"]["missing"], json!(["threadId"]));
    assert_eq!(missing["error"]["data"]["nothingSent"], true);
    let unknown = s
        .call(
            3,
            "args",
            json!({"threadId": "t", "text": "hi", "Thread_ID": "t"}),
        )
        .await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");
    assert_eq!(
        unknown["error"]["data"]["unknown"],
        json!([{"name": "Thread_ID", "didYouMean": "threadId"}])
    );
    assert_eq!(starts(dir.path()), before, "nothing was started for them");

    let sent = s
        .call(
            4,
            "args",
            json!({"threadId": "t", "text": "hi", "toolSummary": "says hi"}),
        )
        .await;
    let got: Value = serde_json::from_str(&text_of(&sent)).unwrap();
    assert_eq!(got, json!({"threadId": "t", "text": "hi"}));
    assert_eq!(starts(dir.path()), before + 1);
    s.close().await;
}

#[tokio::test]
async fn a_tool_with_an_impossible_schema_is_left_out_and_the_others_work() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("server.json");
    let extra = [("FAKE_MCP_TOOLS", CHECKED_TOOLS)];
    // From the server, then from the cache.
    for round in 0..2 {
        let mut s = spawn_with(dir.path(), Opts::new(60_000, &cache), &extra);
        s.handshake().await;
        let list = s.request(1, "tools/list", json!({})).await;
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["args", "echo"], "round {round}");
        assert!(text_of(&s.call(2, "echo", json!({})).await).starts_with("pid "));
        let broken = s.call(3, "broken", json!({"a": 1})).await;
        assert_eq!(broken["error"]["data"]["reason"], "tool_quarantined");
        s.close().await;
    }
}

async fn oversized_session(dir: &Path, idle_ms: u64) -> (Session, i32) {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/oversized_mcp_server.py"
    );
    let cache = dir.join("server.json");
    let mut s = spawn_server(dir, Opts::new(idle_ms, &cache), &[], script);
    s.handshake().await;
    (s, read_pid(dir, "pid"))
}

#[tokio::test]
async fn oversized_unrecoverable_client_request_and_response_close_the_session() {
    for response in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, pid) = oversized_session(dir.path(), 60_000).await;
        if response {
            let params = json!({"name":"ask_big_reply","arguments":{"long":true}});
            s.send(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params}))
                .await;
            let ask = s.next_matching(|m| m["method"] == "roots/list").await;
            assert!(ask["id"].to_string().len() > 1024);
            s.oversized(&format!(r#""id":{},"result""#, ask["id"]))
                .await;
        } else {
            let id = "x".repeat(1025);
            s.oversized(&format!(r#""id":"{id}","method":"ping","params""#))
                .await;
        }
        let status = timeout(WAIT, s.child.wait()).await.unwrap().unwrap();
        assert_eq!(status.code(), Some(1));
        wait_gone(pid, "server after unidentifiable client frame").await;
    }
}

#[tokio::test]
async fn oversized_child_frames_with_long_ids_fail_the_waiting_call() {
    for (tool, id) in [
        ("ask_big_reply", json!(1)),
        ("huge_id_first", json!("x".repeat(1025))),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, pid) = oversized_session(dir.path(), 60_000).await;
        let params = json!({"name":tool,"arguments":{"huge":true}});
        s.send(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":params}))
            .await;
        assert_eq!(s.response(id).await["error"]["code"], -32603);
        wait_gone(pid, "server after unidentifiable child frame").await;
        s.close().await;
    }
}

#[tokio::test]
async fn oversized_child_and_client_lines_do_not_wedge_inflight_or_idle_reclaim() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, pid) = oversized_session(dir.path(), 300).await;
    s.request(1, "tools/list", json!({})).await;

    let huge1 = s.call(10, "huge_id_first", json!({})).await;
    assert_eq!(huge1["error"]["code"], -32603, "{huge1}");
    let message = huge1["error"]["message"].as_str().unwrap();
    assert!(message.contains("16 MiB"), "{huge1}");

    let huge2 = s.call(11, "huge_id_last", json!({})).await;
    assert_eq!(huge2["error"]["code"], -32603, "{huge2}");

    // Server was not wedged or killed by identifiable oversized responses.
    let ok = s.call(12, "echo", json!({})).await;
    assert_eq!(text_of(&ok), format!("pid {pid}"));

    // Oversized client request gets an immediate -32600 error with its matching id.
    s.oversized(r#""\u0069d":13,"meth\u006fd":"tools/call","params""#)
        .await;
    let client_too_big = s.response(json!(13)).await;
    assert_eq!(client_too_big["error"]["code"], -32600, "{client_too_big}");

    // Oversized client response to a server-to-client request clears server_pending and notifies server.
    s.send(json!({"jsonrpc": "2.0", "id": 14, "method": "tools/call", "params": {"name": "ask_big_reply", "arguments": {}}}))
        .await;
    let ask = s.next_matching(|m| m["method"] == "roots/list").await;
    let ask_id = ask["id"].as_str().expect("rewritten server id");
    s.oversized(r#""meth\u006fd":"notifications/message","params""#)
        .await;
    s.oversized(&format!(r#""i\u0064":{},"result""#, json!(ask_id)))
        .await;
    let ask_done = s.response(json!(14)).await;
    assert_eq!(text_of(&ask_done), "client_err", "{ask_done}");

    assert!(s.seen.is_empty(), "unexpected reply to notification");
    wait_gone(pid, "idle server after oversized messages").await;

    // A batch has no single recoverable id.
    let batch_err = s.call(20, "huge_batch", json!({})).await;
    assert_eq!(batch_err["error"]["code"], -32603, "{batch_err}");
    let pid2 = read_pid(dir.path(), "pid");
    wait_gone(pid2, "server stopped after unidentifiable oversized line").await;

    s.close().await;
}
