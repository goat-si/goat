use goat2_parity::fake_codex::{MCP_CALL, Replay, take_completion};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{self, BufRead, Read, Write},
    net::TcpStream,
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

fn is_turn_completed(frame: &Value) -> bool {
    frame.get("method").and_then(Value::as_str) == Some("turn/completed")
}

/// GOAT's MCP endpoint as the driver passes it to Codex in thread/start or thread/resume
/// (config "mcp_servers.goat": url + Authorization header).
fn goat_mcp(frame: &Value) -> Option<(String, String)> {
    let server = frame.pointer("/params/config")?.get("mcp_servers.goat")?;
    let url = server.get("url")?.as_str()?.to_owned();
    let auth = server
        .pointer("/http_headers/Authorization")?
        .as_str()?
        .to_owned();
    Some((url, auth))
}

/// Decode an HTTP/1.1 chunked body.
fn dechunk(mut body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let end = body
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("bad chunk")?;
        let size = usize::from_str_radix(
            std::str::from_utf8(&body[..end])
                .map_err(|e| e.to_string())?
                .split(';')
                .next()
                .unwrap_or("")
                .trim(),
            16,
        )
        .map_err(|e| e.to_string())?;
        body = &body[end + 2..];
        if size == 0 {
            return Ok(out);
        }
        out.extend_from_slice(body.get(..size).ok_or("short chunk")?);
        body = body.get(size + 2..).ok_or("short chunk")?;
    }
}

/// One tools/call to GOAT's MCP endpoint, as an agent's tool call. Ok carries the host's
/// structured answer; a refused call, an error status or a transport failure is Err.
fn call_goat_mcp(
    endpoint: &(String, String),
    name: &str,
    arguments: &Value,
) -> Result<String, String> {
    let (url, auth) = endpoint;
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("unsupported MCP url {url}"))?;
    let (authority, path) = rest
        .split_once('/')
        .map_or((rest, "/".to_owned()), |(a, p)| (a, format!("/{p}")));
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}).to_string();
    let mut stream = TcpStream::connect(authority).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(70)))
        .map_err(|e| e.to_string())?;
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("no HTTP header end")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let status = head.split_whitespace().nth(1).unwrap_or("").to_owned();
    let mut payload = raw[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        payload = dechunk(&payload)?;
    }
    if status != "200" {
        return Err(format!(
            "HTTP {status}: {}",
            String::from_utf8_lossy(&payload)
        ));
    }
    let answer: Value = serde_json::from_slice(&payload)
        .map_err(|e| format!("{e}: {}", String::from_utf8_lossy(&payload)))?;
    let content = &answer["result"]["structuredContent"];
    let summary = format!(
        "{name} {}: {content}",
        arguments.get("path").and_then(Value::as_str).unwrap_or("")
    );
    if answer.get("error").is_some()
        || answer["result"]["isError"] == true
        || content["status"] != "ok"
    {
        return Err(format!(
            "{summary} {}",
            answer.get("error").cloned().unwrap_or(Value::Null)
        ));
    }
    Ok(summary)
}

/// The host also runs this binary for title generation (goat2-engine-codex text_generation.rs:
/// `codex ... mcp list --json`, then `codex exec ... --output-schema <f> --output-last-message
/// <f> -`). Those calls are answered here without touching the recording's claims, so a title
/// job can never take the app-server session a scenario's turn replays (lane D, after ac5d421).
/// Each call appends one line to `$GOAT2_PARITY_FAKE_DIR/exec-calls.jsonl`. `Ok(true)` = answered.
fn side_command(args: &[String]) -> Result<bool, Box<dyn std::error::Error>> {
    let log = |kind: &str| -> Result<(), Box<dyn std::error::Error>> {
        if let Some(dir) = std::env::var_os("GOAT2_PARITY_FAKE_DIR") {
            let dir = PathBuf::from(dir);
            std::fs::create_dir_all(&dir)?;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("exec-calls.jsonl"))?;
            writeln!(file, "{}", json!({"kind": kind, "args": args}))?;
        }
        Ok(())
    };
    if args.ends_with(&["mcp".into(), "list".into(), "--json".into()]) {
        log("mcp list")?;
        // No MCP servers configured.
        println!("[]");
        return Ok(true);
    }
    // `codex exec` only (lane D review): an app-server launch never carries both.
    let Some(at) = args
        .iter()
        .position(|a| a == "--output-last-message")
        .filter(|_| args.iter().any(|a| a == "exec"))
    else {
        return Ok(false);
    };
    let out = args
        .get(at + 1)
        .ok_or("--output-last-message without a path")?;
    // The prompt comes on stdin; read it to the end as codex does.
    let mut prompt = String::new();
    io::stdin().read_to_string(&mut prompt)?;
    log("exec")?;
    // A schema-valid title answer (title_prompt.rs output_schema: title, needsRefinement).
    std::fs::write(
        out,
        json!({"title": "Parity title", "needsRefinement": false}).to_string(),
    )?;
    Ok(true)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if side_command(&args)? {
        return Ok(());
    }
    let transcript = PathBuf::from(
        std::env::var_os("GOAT2_PARITY_FAKE_TRANSCRIPT")
            .ok_or("missing GOAT2_PARITY_FAKE_TRANSCRIPT")?,
    );
    let dir = PathBuf::from(
        std::env::var_os("GOAT2_PARITY_FAKE_DIR").ok_or("missing GOAT2_PARITY_FAKE_DIR")?,
    );
    // The runner holds each turn open until its scenario waits for a run to end, so commands
    // meant for a running turn (queue edits, cancels, steers) reach it while it runs, as in v1.
    let hold = std::env::var_os("GOAT2_PARITY_FAKE_HOLD").is_some_and(|v| v == "1");
    let mut replay = Replay::open(&transcript, &dir)?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut stdout = io::stdout().lock();
    let mut pending: VecDeque<Value> = VecDeque::new();
    let mut endpoint: Option<(String, String)> = None;
    loop {
        // Emit what the hold allows, in recorded order; an MCP marker is a call to make.
        while let Some(front) = pending.front() {
            if let Some(call) = front.get(MCP_CALL) {
                let name = call["name"].as_str().unwrap_or("").to_owned();
                let outcome = match &endpoint {
                    Some(endpoint) => call_goat_mcp(endpoint, &name, &call["arguments"]),
                    None => Err("no GOAT MCP endpoint in thread/start or thread/resume".into()),
                };
                replay.note_mcp_call(outcome)?;
                pending.pop_front();
                continue;
            }
            if is_turn_completed(front) && !take_completion(&dir, hold)? {
                break;
            }
            serde_json::to_writer(&mut stdout, front)?;
            writeln!(stdout)?;
            pending.pop_front();
        }
        stdout.flush()?;
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => {
                let frame: Value = serde_json::from_str(&line)?;
                if let Some(found) = goat_mcp(&frame) {
                    endpoint = Some(found);
                }
                pending.extend(replay.handle(&frame)?);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_the_goat_mcp_endpoint_from_thread_start() {
        let frame = json!({"id": 2, "method": "thread/start", "params": {"config": {"mcp_servers.goat": {"url": "http://127.0.0.1:9/mcp", "http_headers": {"Authorization": "Bearer t"}}}}});
        assert_eq!(
            goat_mcp(&frame),
            Some(("http://127.0.0.1:9/mcp".into(), "Bearer t".into()))
        );
        assert_eq!(
            goat_mcp(&json!({"method": "turn/start", "params": {}})),
            None
        );
    }
    #[test]
    fn decodes_chunked_bodies() {
        assert_eq!(
            dechunk(b"4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n").unwrap(),
            b"{\"a\":1}"
        );
        assert!(dechunk(b"zz\r\n").is_err());
    }
}
