//! Process-isolated real-host observer for mesh-30 slice A1.
use super::real_gate::{Observation, evaluate};
use goat2_contracts::{CardCursor, ClientFrame, HostFrame, ThreadCard};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tungstenite::{Message, stream::MaybeTlsStream};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(mut cmd: Command, what: &str) -> Result<(Process, Value), String> {
    let mut child = Process(
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("start {what}: {e}"))?,
    );
    let stdout = child.0.stdout.take().ok_or("missing stdout")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
        let _ = tx.send(result);
    });
    let line = rx
        .recv_timeout(Duration::from_secs(60))
        .map_err(|_| format!("{what} did not print readiness within 60 s"))?
        .map_err(|e| e.to_string())?;
    let ready =
        serde_json::from_str(&line).map_err(|e| format!("{what} invalid ready line: {e}"))?;
    Ok((child, ready))
}

fn http(url: &str, token: Option<&str>) -> Result<Value, String> {
    let rest = url.strip_prefix("http://").ok_or("bad HTTP URL")?;
    let (authority, path) = rest.split_once('/').ok_or("missing HTTP path")?;
    let mut stream = TcpStream::connect(authority).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "GET /{path} HTTP/1.1\r\nHost: {authority}\r\n{auth}Connection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut bytes = String::new();
    stream
        .read_to_string(&mut bytes)
        .map_err(|e| e.to_string())?;
    let (headers, body) = bytes
        .split_once("\r\n\r\n")
        .ok_or("invalid HTTP response")?;
    if !headers.starts_with("HTTP/1.1 200 ") {
        return Err(format!(
            "HTTP request failed: {}",
            headers.lines().next().unwrap_or("")
        ));
    }
    if headers
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        let mut remaining = body.as_bytes();
        let mut decoded = Vec::new();
        loop {
            let end = remaining
                .windows(2)
                .position(|v| v == b"\r\n")
                .ok_or("bad chunk header")?;
            let size = std::str::from_utf8(&remaining[..end]).map_err(|e| e.to_string())?;
            let size = usize::from_str_radix(size.split(';').next().unwrap_or(""), 16)
                .map_err(|e| e.to_string())?;
            remaining = &remaining[end + 2..];
            if size == 0 {
                break;
            }
            if remaining.len() < size + 2 || &remaining[size..size + 2] != b"\r\n" {
                return Err("bad chunk body".into());
            }
            decoded.extend_from_slice(&remaining[..size]);
            remaining = &remaining[size + 2..];
        }
        serde_json::from_slice(&decoded).map_err(|e| format!("invalid HTTP JSON: {e}"))
    } else {
        serde_json::from_str(body).map_err(|e| format!("invalid HTTP JSON: {e}"))
    }
}

fn millis() -> u64 {
    super::metrics::now_ms() as u64
}

#[derive(Default)]
struct ChurnBarrier {
    cursor: Option<CardCursor>,
    cards: HashMap<String, ThreadCard>,
}

impl ChurnBarrier {
    fn caught_up(&mut self, cursor: CardCursor, sub_id: &str) -> bool {
        if self.cursor.is_some()
            || sub_id != "mesh-observer"
            || self.cards.values().filter(|c| c.machine.is_some()).count() != 10_000
        {
            return false;
        }
        if cursor.remotes.len() != 30
            || !self
                .cards
                .values()
                .filter_map(|c| c.machine.as_ref())
                .all(|m| cursor.remotes.iter().any(|r| r.node_id == m.node_id))
        {
            return false;
        }
        self.cursor = Some(cursor);
        true
    }

    fn changed(&mut self, card: &ThreadCard) -> bool {
        let key = card.id.to_string();
        let differs = self.cards.get(&key).is_some_and(|old| old != card);
        let newer =
            self.cursor
                .as_ref()
                .zip(card.machine.as_ref())
                .is_some_and(|(cursor, machine)| {
                    cursor
                        .remotes
                        .iter()
                        .find(|r| r.node_id == machine.node_id)
                        .is_some_and(|r| card.card_seq > r.card_seq)
                });
        self.cards.insert(key, card.clone());
        differs && newer
    }
}

pub fn run(work: &Path, out: &Path) -> Result<bool, String> {
    std::fs::create_dir_all(work.join("hc")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    crate::goat2_runner::drive::install_core_sentinel(work)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin = exe.parent().ok_or("missing executable dir")?;
    let mut remotes_cmd = Command::new(&exe);
    remotes_cmd.arg("remotes");
    let (_remotes, ready) = start(remotes_cmd, "remotes")?;
    let remotes = ready
        .get("remotes")
        .and_then(Value::as_array)
        .filter(|v| v.len() == 30)
        .ok_or("remotes ready line has no 30-machine list")?;
    let remote_file = work.join("remotes.json");
    std::fs::write(
        &remote_file,
        serde_json::to_vec(remotes).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let control = ready
        .get("controlUrl")
        .and_then(Value::as_str)
        .ok_or("remotes ready line has no control URL")?;
    let token = format!("mesh30-{}-{}", std::process::id(), millis());
    let mut host = Command::new(bin.join("goat2-host"));
    host.env("GOAT2_DATA_DIR", work.join("data"))
        .env("GOAT2_HOST_PORT", "0")
        .env("GOAT2_HOST_TOKEN", &token)
        .env("GOAT2_MESH_TEST", "1")
        .env("GOAT2_MESH_REMOTES", &remote_file)
        .envs(crate::goat2_runner::drive::terminal_isolation(work));
    let started = Instant::now();
    let (_host, ready) = start(host, "goat2-host")?;
    let ws_url = ready
        .get("wsUrl")
        .and_then(Value::as_str)
        .ok_or("host ready line has no wsUrl")?;
    let base = ws_url
        .strip_prefix("ws://")
        .ok_or("bad ws URL")?
        .split('/')
        .next()
        .ok_or("bad ws authority")?;
    let debug_url = format!("http://{base}/debug/mesh");
    let sync_started = Instant::now();
    loop {
        let value = http(&debug_url, Some(&token));
        if value
            .as_ref()
            .ok()
            .and_then(|v| v.get("machines"))
            .and_then(Value::as_array)
            .is_some_and(|m| {
                m.len() == 30
                    && m.iter()
                        .all(|v| v.get("synced").and_then(Value::as_bool) == Some(true))
            })
        {
            break;
        }
        if sync_started.elapsed() > Duration::from_secs(60) {
            return Err(format!("30 machines did not sync within 60s: {value:?}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let sync_ms = started.elapsed().as_millis();
    let (mut socket, _) =
        tungstenite::connect(format!("{ws_url}?token={token}")).map_err(|e| e.to_string())?;
    if let MaybeTlsStream::Plain(stream) = socket.get_mut() {
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|e| e.to_string())?;
    }
    socket
        .send(Message::text(
            serde_json::to_string(&ClientFrame::SubscribeCards {
                sub_id: "mesh-observer".into(),
                after: None,
                include_remote: Some(true),
            })
            .map_err(|e| e.to_string())?,
        ))
        .map_err(|e| e.to_string())?;
    let mut obs = Observation::default();
    let mut barrier = ChurnBarrier::default();
    let mut arrivals = Vec::new();
    let mut boot_deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if Instant::now() >= boot_deadline {
            if obs.churn_start_ms.is_none() {
                return Err(format!(
                    "observer did not reach caught_up with 10000 remote cards: {}",
                    obs.cards.len()
                ));
            }
            obs.churn_end_ms = Some(millis());
            break;
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                let at = millis();
                let frame: HostFrame =
                    serde_json::from_str(&text).map_err(|e| format!("invalid host frame: {e}"))?;
                obs.frames_seen += 1;
                arrivals.push(json!({"at": at, "frame": frame}));
                match frame {
                    HostFrame::CardChanged { card, .. } => {
                        if barrier.changed(&card) {
                            obs.churn_changes += 1;
                        }
                        obs.cards
                            .insert(card.id.to_string(), card.machine.map(|m| m.node_id));
                    }
                    HostFrame::CardRemoved { thread_id, .. } => {
                        barrier.cards.remove(&thread_id.to_string());
                        obs.cards.remove(&thread_id.to_string());
                    }
                    HostFrame::CardsCaughtUp { sub_id, cursor, .. } => {
                        let churn_opens = barrier.caught_up(cursor, &sub_id);
                        if churn_opens {
                            obs.churn_start_ms = Some(at);
                            boot_deadline = Instant::now() + Duration::from_secs(10);
                        }
                    }
                    HostFrame::CardsReset { .. } => obs.resets += 1,
                    HostFrame::Ping { at } => {
                        let pong = ClientFrame::Pong { at };
                        socket
                            .send(Message::text(
                                serde_json::to_string(&pong).map_err(|e| e.to_string())?,
                            ))
                            .map_err(|e| e.to_string())?;
                    }
                    _ => {}
                }
            }
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(format!("observer socket: {e}")),
            _ => {}
        }
    }
    let host_metrics = http(&debug_url, Some(&token))?;
    let remote_metrics = http(&format!("{control}/metrics"), None)?;
    let mut eval = evaluate(Some(&host_metrics), Some(&remote_metrics), &obs, millis());
    eval.numbers["syncMs"] = json!(sync_ms);
    for (name, value) in [
        ("host.json", &host_metrics),
        ("remotes.json", &remote_metrics),
        ("frames.json", &json!(arrivals)),
        (
            "RESULT.json",
            &serde_json::to_value(&eval).map_err(|e| e.to_string())?,
        ),
    ] {
        std::fs::write(
            out.join(name),
            serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    }
    let mut md = format!(
        "# mesh-30 observer RESULT\n\n{}\n\n",
        if eval.pass { "PASS" } else { "FAIL" }
    );
    for gate in &eval.gates {
        md.push_str(&format!(
            "- {}: {} — {}\n",
            gate.name,
            if gate.pass { "PASS" } else { "FAIL" },
            gate.detail
        ));
    }
    md.push_str(&format!("\nNumbers: `{}`\n", eval.numbers));
    std::fs::write(out.join("RESULT.md"), md).map_err(|e| e.to_string())?;
    Ok(eval.pass)
}

pub fn path(value: &str) -> PathBuf {
    PathBuf::from(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh30::world::{World, WorldConfig};
    use goat2_contracts::{Epoch, RemoteCardCursor};

    #[test]
    fn duplicate_snapshot_after_caught_up_is_not_churn() {
        let world = World::new(WorldConfig::default(), "2026-11-29T12:00:00.000Z");
        let mut barrier = ChurnBarrier::default();
        for card in world.cards() {
            assert!(!barrier.changed(card));
        }
        let mut cursor = CardCursor::local(Epoch::new("local"), 0);
        cursor.remotes = (1..=30)
            .map(|i| RemoteCardCursor {
                node_id: format!("mesh30-machine-{i:02}"),
                epoch: Epoch::new("remote"),
                card_seq: 10_000,
            })
            .collect();
        assert!(!barrier.caught_up(cursor.clone(), "other"));
        assert!(barrier.caught_up(cursor, "mesh-observer"));
        let card = world.card(0);
        assert!(!barrier.changed(card));
        let mut changed = card.clone();
        changed.card_seq = 10_001;
        changed.title.push_str(" changed");
        assert!(barrier.changed(&changed));
        assert!(!barrier.changed(&changed));
    }
}
