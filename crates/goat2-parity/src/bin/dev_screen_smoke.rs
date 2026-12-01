//! Dev smoke for the screen tab relay (P3-S, owner 2026-12-01): against a running GOAT 2 Dev app,
//! a Codex thread runs one screen cell that opens a tab, reads its title and closes it.
//!
//! goat2-parity-dev-screen-smoke --data-dir <Dev data dir> --model <Codex model> [--cwd <dir>] [--timeout-s 240]
//!
//! --model is required: the host has no default model for a new thread and refuses start_thread
//! without a modelSelection (first mac-studio run, 2026-12-01).
//!
//! It reads <data dir>/host.json (port and UI token), checks host_status (screenRelay and
//! screenRelayReady: the Dev app's desktop must be attached), serves a local page whose title is a
//! random nonce, starts a Codex thread asking for exactly one screen_run cell, and passes when the
//! thread shows a completed screen_cell item, the page was fetched by the tab, and the nonce (the
//! page title, which appears nowhere else) shows up in the thread afterwards. Exit 0 = pass,
//! 1 = fail, 2 = not ready (relay off or no desktop attached). Uses the model: costs one short turn.
use goat2_contracts::subscribe::ClientFrame;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn send(ws: &mut Socket, frame: &Value) -> Result<(), String> {
    ws.send(Message::Text(frame.to_string().into()))
        .map_err(|e| format!("send: {e}"))
}

/// The next JSON frame, or None when the read timed out.
fn next(ws: &mut Socket) -> Result<Option<Value>, String> {
    match ws.read() {
        Ok(Message::Text(text)) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("frame: {e}")),
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(e))
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(format!("read: {e}")),
    }
}

/// Reads frames until want() picks one or the deadline passes; answers pings on the way.
fn until(
    ws: &mut Socket,
    deadline: Instant,
    mut want: impl FnMut(&Value) -> bool,
) -> Result<Value, String> {
    while Instant::now() < deadline {
        let Some(frame) = next(ws)? else { continue };
        if frame["type"] == "ping" {
            send(ws, &json!({"type":"pong","at":frame["at"]}))?;
            continue;
        }
        if want(&frame) {
            return Ok(frame);
        }
    }
    Err("timed out".into())
}

/// Every object in a frame whose "type" is screen_cell (an item body).
fn screen_cells(value: &Value, out: &mut Vec<Value>) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("screen_cell") {
                out.push(value.clone());
            }
            map.values().for_each(|v| screen_cells(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| screen_cells(v, out)),
        _ => {}
    }
}

/// A one-page server: every GET answers a page titled with the nonce; counts the fetches.
fn serve(nonce: &str) -> Result<(u16, Arc<AtomicUsize>), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("page server: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let fetched = Arc::new(AtomicUsize::new(0));
    let count = fetched.clone();
    let body = format!(
        "<!doctype html><html><head><title>{nonce}</title></head><body><h1>GOAT screen smoke</h1></body></html>"
    );
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut request = [0u8; 2048];
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let read = stream.read(&mut request).unwrap_or(0);
            if request[..read].starts_with(b"GET / ") {
                count.fetch_add(1, Ordering::SeqCst);
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    Ok((port, fetched))
}

/// The start_thread command: a person's thread on Codex in full access with the prompt.
fn start_frame(req: &str, prompt: &str, model: &str, cwd: Option<&str>) -> Value {
    let mut start = json!({"type":"start_thread","reqId":req,"clientRequestId":req,"kind":"user",
        "title":"Dev smoke: screen tab","runtimeMode":"full-access","text":prompt,
        "modelSelection":{"instanceId":"codex","model":model}});
    if let Some(cwd) = cwd {
        start["cwd"] = json!(cwd);
    }
    start
}

fn run() -> Result<bool, (i32, String)> {
    let args: Vec<String> = std::env::args().collect();
    let fail = |e: String| (1, e);
    let Some(model) = arg(&args, "--model").filter(|m| !m.trim().is_empty()) else {
        return Err(fail(
            "usage: goat2-parity-dev-screen-smoke --data-dir <Dev data dir> --model <Codex model> [--cwd <dir>] [--timeout-s 240] (--model is required: the host has no default model for a new thread)".into(),
        ));
    };
    let data_dir =
        arg(&args, "--data-dir").ok_or((1, "--data-dir <Dev data dir> is required".to_owned()))?;
    let timeout = Duration::from_secs(
        arg(&args, "--timeout-s")
            .and_then(|s| s.parse().ok())
            .unwrap_or(240),
    );
    let host: Value = serde_json::from_str(
        &std::fs::read_to_string(std::path::Path::new(&data_dir).join("host.json"))
            .map_err(|e| fail(format!("host.json: {e}")))?,
    )
    .map_err(|e| fail(format!("host.json: {e}")))?;
    let (Some(port), Some(token)) = (host["port"].as_u64(), host["token"].as_str()) else {
        return Err(fail("host.json has no port or token".into()));
    };
    let (mut ws, _) = tungstenite::connect(format!("ws://127.0.0.1:{port}/ws?token={token}"))
        .map_err(|e| fail(format!("connect: {e}")))?;
    if let MaybeTlsStream::Plain(stream) = ws.get_ref() {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    }
    let deadline = Instant::now() + timeout;

    // 1. Ready? The Dev app's desktop adapter must be attached to the relay.
    send(
        &mut ws,
        &json!({"type":"subscribe_host_status","subId":"smoke-status"}),
    )
    .map_err(fail)?;
    let status = until(&mut ws, Instant::now() + Duration::from_secs(15), |f| {
        f["type"] == "host_status" && f["subId"] == "smoke-status"
    })
    .map_err(|e| fail(format!("host_status: {e}")))?;
    if status["screenRelay"] != true {
        return Err((2, "not ready: this host does not serve the screen relay (GOAT2_SCREEN_RELAY=0, or not macOS); nothing was started".into()));
    }
    if status["screenRelayReady"] != true {
        return Err((2, "not ready: no GOAT desktop is attached to this host's screen relay (is the Dev app open?); nothing was started".into()));
    }
    println!("ready: host_status screenRelay and screenRelayReady are true");

    // 2. A page whose title appears nowhere else.
    let nonce = format!("goat-smoke-{:016x}", {
        use std::hash::{BuildHasher, Hasher};
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        hasher.finish()
    });
    let (page_port, fetched) = serve(&nonce).map_err(fail)?;
    let url = format!("http://127.0.0.1:{page_port}/");

    // 3. A Codex thread asked for exactly one cell.
    let prompt = format!(
        "This is an automated GOAT smoke test. Call the screen_run tool exactly once with exactly this code, then answer with only the string it returned and nothing else:\n\nconst t = await screen.openTab({{url: '{url}'}});\nconst o = await t.observe();\nawait t.close();\nreturn o.title;"
    );
    let req = format!("smoke-{nonce}");
    let start = start_frame(
        &req,
        &prompt,
        &model,
        arg(&args, "--cwd")
            .or_else(|| std::env::var("HOME").ok())
            .as_deref(),
    );
    serde_json::from_value::<ClientFrame>(start.clone())
        .map_err(|e| fail(format!("start_thread frame: {e}")))?;
    send(&mut ws, &start).map_err(fail)?;
    let started = until(&mut ws, Instant::now() + Duration::from_secs(30), |f| {
        f["type"] == "command_result" && f["reqId"] == req.as_str()
    })
    .map_err(|e| fail(format!("start_thread: {e}")))?;
    let thread = started["value"]["threadId"]
        .as_str()
        .ok_or_else(|| fail(format!("start_thread refused: {}", started["error"])))?
        .to_owned();
    println!("thread {thread} started; waiting for its screen cell");
    send(
        &mut ws,
        &json!({"type":"subscribe_thread","subId":"smoke-thread","threadId":thread,"after":null}),
    )
    .map_err(fail)?;

    // 4. A completed screen cell, then the nonce in the thread.
    let mut cell: Option<Value> = None;
    let mut titled = false;
    while Instant::now() < deadline && !(cell.is_some() && titled) {
        let Some(frame) = next(&mut ws).map_err(fail)? else {
            continue;
        };
        if frame["type"] == "ping" {
            send(&mut ws, &json!({"type":"pong","at":frame["at"]})).map_err(fail)?;
            continue;
        }
        let mut cells = Vec::new();
        screen_cells(&frame, &mut cells);
        for found in cells {
            if found["cellStatus"].is_string() {
                println!(
                    "screen cell: status {} action {}",
                    found["cellStatus"], found["action"]
                );
                if found["cellStatus"] == "completed" {
                    cell = Some(found);
                } else if cell.is_none() && found["cellStatus"] != "running" {
                    return Err(fail(format!(
                        "the screen cell ended {}",
                        found["cellStatus"]
                    )));
                }
            }
        }
        if cell.is_some() && frame.to_string().contains(&nonce) {
            titled = true;
        }
    }
    let pages = fetched.load(Ordering::SeqCst);
    println!("page fetched by the tab: {pages} time(s)");
    match (cell.is_some(), pages > 0, titled) {
        (true, true, true) => {
            println!(
                "PASS: the cell opened the tab, read its title ({nonce}) and the thread reported it"
            );
            Ok(true)
        }
        (has_cell, loaded, read) => Err(fail(format!(
            "FAIL: completed screen cell {has_cell}, page fetched {loaded}, title in the thread {read} (thread {thread})"
        ))),
    }
}

fn main() {
    match run() {
        Ok(_) => {}
        Err((code, message)) => {
            eprintln!("{message}");
            std::process::exit(code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_frame_is_a_valid_client_frame() {
        for cwd in [None, Some("/tmp")] {
            let frame = start_frame("smoke-1", "prompt", "gpt-test", cwd);
            assert_eq!(frame["modelSelection"]["model"], "gpt-test");
            assert!(
                serde_json::from_value::<ClientFrame>(frame).is_ok(),
                "{cwd:?}"
            );
        }
    }

    #[test]
    fn screen_cells_are_found_anywhere_in_a_frame() {
        let frame = json!({"type":"thread_event","event":{"item":{"body":{"type":"screen_cell","cellStatus":"completed"}}}});
        let mut found = Vec::new();
        screen_cells(&frame, &mut found);
        assert_eq!(found.len(), 1);
    }
}
