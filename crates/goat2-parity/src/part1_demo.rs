//! Part 1 demo (PRD part1/index.md "완료 조건"): the seven done criteria, run headless against a
//! real goat2-host with the fake codex replaying v1 recordings. One command:
//! `goat2-parity-part1-demo --v1-root <v1 export> --out docs/part1-demo`. Writes RESULT.md and one
//! evidence file per criterion. No model calls.
use crate::fake_codex::claim_count;
use goat2_contracts::{
    card::ThreadKind,
    ids::ThreadId,
    log::InputMode,
    model::{ModelSelection, RuntimeMode},
    subscribe::ClientFrame,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    io::{BufRead, BufReader},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};

const WAIT: Duration = Duration::from_secs(60);

// ---------- fixtures: compositions of v1 recordings ----------

fn read_lines(path: &Path) -> Result<Vec<Value>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| e.to_string()))
        .collect()
}

/// The recording's app-server sessions (records between runtime_exit records), header excluded.
fn sessions(lines: &[Value]) -> Vec<Vec<Value>> {
    let mut out = vec![Vec::new()];
    for line in lines.iter().skip(1) {
        if line["type"] == "runtime_exit" {
            out.push(Vec::new());
        } else {
            out.last_mut().unwrap().push(line.clone());
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// A copy of a session with every native id (thread, turn, item uuids) replaced by a copy-specific
/// one, except the ids in keep; the same old id maps to the same new id within the copy.
fn remap(session: &[Value], copy: u32, keep: &HashSet<String>) -> Vec<Value> {
    fn walk(v: &mut Value, copy: u32, keep: &HashSet<String>) {
        match v {
            Value::String(s) if is_uuid(s) && !keep.contains(s.as_str()) => {
                *s = format!("{:08x}{}", 0xd0a0_0000u32 + copy, &s[8..]);
            }
            Value::Array(items) => items.iter_mut().for_each(|x| walk(x, copy, keep)),
            Value::Object(map) => map.values_mut().for_each(|x| walk(x, copy, keep)),
            _ => {}
        }
    }
    session
        .iter()
        .map(|r| {
            let mut r = r.clone();
            walk(&mut r, copy, keep);
            r
        })
        .collect()
}

/// The native thread a session starts or resumes (the id in the thread/start or thread/resume
/// response).
fn native_thread(session: &[Value]) -> Option<String> {
    let open = session.iter().find(|r| {
        r["type"] == "expect_outbound"
            && matches!(
                r["frame"]["method"].as_str(),
                Some("thread/start" | "thread/resume")
            )
    })?;
    let id = &open["frame"]["id"];
    session
        .iter()
        .find(|r| {
            r["type"] == "emit_inbound"
                && r["frame"].get("method").is_none()
                && &r["frame"]["id"] == id
        })
        .and_then(|r| {
            r["frame"]["result"]["thread"]["id"]
                .as_str()
                .map(str::to_owned)
        })
}

fn turn_text(session: &[Value]) -> Vec<String> {
    session
        .iter()
        .filter(|r| {
            r["type"] == "expect_outbound"
                && matches!(
                    r["frame"]["method"].as_str(),
                    Some("turn/start" | "turn/steer")
                )
        })
        .map(|r| {
            r["frame"]["params"]["input"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|i| i["text"].as_str())
                        .collect::<String>()
                })
                .unwrap_or_default()
        })
        .collect()
}

fn write_transcript(
    path: &Path,
    header: &Value,
    sessions: &[Vec<Value>],
    workspace: &Path,
) -> Result<(), String> {
    let mut out = String::new();
    out.push_str(&header.to_string());
    out.push('\n');
    for s in sessions {
        for r in s {
            out.push_str(&r.to_string());
            out.push('\n');
        }
        out.push_str(&json!({"type": "runtime_exit", "status": "success"}).to_string());
        out.push('\n');
    }
    let bytes =
        crate::goat2_runner::materialize_transcript(out.as_bytes(), &workspace.to_string_lossy())?;
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

/// The first turn of a session: from its turn/start request to the end.
fn split_first_turn(session: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let at = session
        .iter()
        .position(|r| r["type"] == "expect_outbound" && r["frame"]["method"] == "turn/start")
        .unwrap_or(session.len());
    (session[..at].to_vec(), session[at..].to_vec())
}

/// Mark a turn's turn/start text as written by the host: the fake checks that it contains each
/// of these strings instead of comparing it whole, and reports the text it got.
fn host_text(turn: &mut [Value], contains: &[&str]) {
    assert!(
        !contains.is_empty(),
        "a host-written text needs an expected part"
    );
    for r in turn.iter_mut() {
        if r["type"] == "expect_outbound" && r["frame"]["method"] == "turn/start" {
            r["hostTextContains"] = json!(contains);
        }
    }
}

/// Replace a session's recorded answer: the item texts equal to it, and the streamed deltas (the
/// first carries the new answer, the rest are emptied).
fn set_answer(session: &mut [Value], from: &str, to: &str) {
    replace_str(session, from, to);
    let mut first = true;
    for r in session.iter_mut() {
        if r["type"] == "emit_inbound" && r["frame"]["method"] == "item/agentMessage/delta" {
            r["frame"]["params"]["delta"] = json!(if first { to } else { "" });
            first = false;
        }
    }
}

/// Insert a goat_mcp_call record right after the turn's turn/started notification.
fn with_mcp_call(turn: &[Value], name: &str, arguments: Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut done = false;
    for r in turn {
        out.push(r.clone());
        if !done && r["type"] == "emit_inbound" && r["frame"]["method"] == "turn/started" {
            out.push(json!({"type": "goat_mcp_call", "name": name, "arguments": arguments}));
            done = true;
        }
    }
    out
}

// ---------- the host and its WebSocket ----------

struct HostEnv<'a> {
    data: &'a Path,
    fake: &'a Path,
    transcript: &'a Path,
    max_runs: Option<usize>,
    hold: bool,
}

struct Host {
    child: Child,
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    spawned: Instant,
    ready_ms: f64,
    /// Card frames: thread id to the latest card.
    cards: BTreeMap<String, Value>,
    bots: Vec<Value>,
    first_card: Option<Instant>,
    cards_caught_up: Option<Instant>,
    /// Thread logs by sequence.
    logs: BTreeMap<String, BTreeMap<u64, Value>>,
    results: BTreeMap<String, Value>,
    /// Every card status change seen, in order: (ms since spawn, thread, status).
    status_trail: Vec<(f64, String, String)>,
    pages: u64,
}

fn sibling(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let direct = dir.join(name);
    if direct.is_file() {
        direct
    } else {
        dir.parent().map(|p| p.join(name)).unwrap_or(direct)
    }
}

fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    format!("{:016x}{:08x}", h.finish(), std::process::id())
}

fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1e6).round() / 1e3
}

impl Host {
    fn start(env: &HostEnv) -> Result<Host, String> {
        let host_bin = std::env::var_os("GOAT2_HOST_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| sibling("goat2-host"));
        let fake = std::env::var_os("GOAT2_PARITY_FAKE_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| sibling("goat2-parity-fake-codex"));
        for p in [&host_bin, &fake] {
            if !p.is_file() {
                return Err(format!(
                    "{} not found (build the workspace first)",
                    p.display()
                ));
            }
        }
        std::fs::create_dir_all(env.fake).map_err(|e| e.to_string())?;
        let token = token();
        let stderr = std::fs::File::options()
            .create(true)
            .append(true)
            .open(env.fake.join("host.stderr"))
            .map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&host_bin);
        crate::goat2_runner::drive::scrub_inherited_host_env(&mut cmd);
        // The host's default working folder is HOME (main bot, threads without a cwd); a demo home
        // keeps the user's real home out of the cards and the evidence.
        let home = env.data.parent().unwrap_or(env.data).join("home");
        std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        cmd.env("HOME", &home)
            .env("GOAT2_DATA_DIR", env.data)
            .env("GOAT2_HOST_PORT", "0")
            .env("GOAT2_HOST_TOKEN", &token)
            .env("GOAT2_ENGINE", "codex")
            .env("GOAT2_CODEX_BIN", &fake)
            .env("GOAT2_PARITY_FAKE_TRANSCRIPT", env.transcript)
            .env("GOAT2_PARITY_FAKE_DIR", env.fake)
            .env("GOAT2_PARITY_FAKE_HOLD", if env.hold { "1" } else { "0" })
            .env("NO_COLOR", "1")
            .env_remove("GOAT2_MAX_RUNS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr);
        if let Some(n) = env.max_runs {
            cmd.env("GOAT2_MAX_RUNS", n.to_string());
        }
        let spawned = Instant::now();
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map_err(|e| format!("spawn goat2-host: {e}"))?;
        let mut line = String::new();
        BufReader::new(child.stdout.take().ok_or("no host stdout")?)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        let ready_ms = ms(spawned.elapsed());
        let ready: Value = serde_json::from_str(line.trim())
            .map_err(|e| format!("host ready line {line:?}: {e}"))?;
        let url = ready["wsUrl"].as_str().ok_or("ready line has no wsUrl")?;
        let (ws, _) =
            tungstenite::connect(format!("{url}?token={token}")).map_err(|e| e.to_string())?;
        if let MaybeTlsStream::Plain(s) = ws.get_ref() {
            s.set_read_timeout(Some(Duration::from_millis(50)))
                .map_err(|e| e.to_string())?;
        }
        let mut host = Host {
            child,
            ws,
            spawned,
            ready_ms,
            cards: BTreeMap::new(),
            bots: Vec::new(),
            first_card: None,
            cards_caught_up: None,
            logs: BTreeMap::new(),
            results: BTreeMap::new(),
            status_trail: Vec::new(),
            pages: 0,
        };
        host.send(&json!({"type": "subscribe_cards", "subId": "cards", "after": null}))?;
        Ok(host)
    }
    fn send(&mut self, frame: &Value) -> Result<(), String> {
        self.ws
            .send(Message::text(frame.to_string()))
            .map_err(|e| e.to_string())
    }
    fn send_frame(&mut self, frame: &ClientFrame) -> Result<(), String> {
        self.send(&serde_json::to_value(frame).map_err(|e| e.to_string())?)
    }
    fn pump(&mut self, timeout: Duration, mut done: impl FnMut(&Self) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if done(self) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            match self.ws.read() {
                Ok(Message::Text(t)) => self.frame(t.as_str()),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return done(self),
            }
        }
    }
    fn frame(&mut self, text: &str) {
        let Ok(f) = serde_json::from_str::<Value>(text) else {
            return;
        };
        match f["type"].as_str() {
            Some("card_changed") => {
                self.first_card.get_or_insert_with(Instant::now);
                let card = f["card"].clone();
                let id = card["id"].as_str().unwrap_or("").to_owned();
                let status = card["status"].as_str().unwrap_or("").to_owned();
                if self.cards.get(&id).map(|c| c["status"].clone())
                    != Some(Value::String(status.clone()))
                {
                    self.status_trail
                        .push((ms(self.spawned.elapsed()), id.clone(), status));
                }
                self.cards.insert(id, card);
            }
            Some("cards_caught_up") => {
                self.first_card.get_or_insert_with(Instant::now);
                self.cards_caught_up.get_or_insert_with(Instant::now);
            }
            Some("bot_changed") => self.bots.push(f["bot"].clone()),
            Some("thread_event") => {
                let thread = f["threadId"].as_str().unwrap_or("").to_owned();
                self.line(&thread, &f["line"]);
            }
            Some("thread_caught_up") => {
                let thread = f["threadId"].as_str().unwrap_or("").to_owned();
                if let Some(seq) = f["cursor"]["seq"].as_u64() {
                    self.pages += 1;
                    let _ = self.send(&json!({"type": "read_page", "reqId": format!("page-{}", self.pages), "threadId": thread, "before": seq + 1, "limit": 500}));
                }
            }
            Some("page") => {
                let thread = f["threadId"].as_str().unwrap_or("").to_owned();
                for l in f["lines"].as_array().into_iter().flatten() {
                    self.line(&thread, l);
                }
            }
            Some("command_result") => {
                if let Some(id) = f["reqId"].as_str() {
                    self.results.insert(id.to_owned(), f.clone());
                }
            }
            _ => {}
        }
    }
    fn line(&mut self, thread: &str, line: &Value) {
        if let Some(seq) = line["seq"].as_u64() {
            self.logs
                .entry(thread.to_owned())
                .or_default()
                .insert(seq, line.clone());
        }
    }
    fn command(&mut self, req_id: &str, frame: &ClientFrame) -> Result<Value, String> {
        self.send_frame(frame)?;
        if !self.pump(WAIT, |h| h.results.contains_key(req_id)) {
            return Err(format!("no command_result for {req_id}"));
        }
        let r = self.results[req_id].clone();
        if r["ok"] != true {
            return Err(format!("{req_id} refused: {}", r["error"]));
        }
        Ok(r["value"].clone())
    }
    fn subscribe(&mut self, thread: &str) -> Result<(), String> {
        self.send(&json!({"type": "subscribe_thread", "subId": format!("t:{thread}"), "threadId": thread, "after": null}))
    }
    fn events(&self, thread: &str) -> Vec<Value> {
        self.logs
            .get(thread)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }
    fn has(&self, thread: &str, pred: impl Fn(&Value) -> bool) -> bool {
        self.logs.get(thread).is_some_and(|m| m.values().any(&pred))
    }
    fn count(&self, thread: &str, kind: &str) -> usize {
        self.logs
            .get(thread)
            .map_or(0, |m| m.values().filter(|l| l["type"] == kind).count())
    }
    fn wait_for(
        &mut self,
        what: &str,
        thread: &str,
        pred: impl Fn(&Value) -> bool,
    ) -> Result<(), String> {
        if self.pump(WAIT, |h| h.has(thread, &pred)) {
            Ok(())
        } else {
            Err(format!("timed out waiting for {what} on {thread}"))
        }
    }
    /// Close stdin (the host exits when its parent goes away) and wait for it.
    fn stop(mut self) -> Result<(), String> {
        let _ = self.ws.close(None);
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        Err("host did not exit within 20 s of stdin closing".into())
    }
    /// SIGKILL: the host gets no chance to settle anything.
    fn kill9(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn release(fake: &Path, n: u64) {
    let tmp = fake.join(".release.tmp");
    let _ = std::fs::write(&tmp, n.to_string());
    let _ = std::fs::rename(&tmp, fake.join("release"));
}

fn start_thread(
    host: &mut Host,
    req: &str,
    kind: ThreadKind,
    bot: Option<&str>,
    model: &str,
    cwd: &Path,
    text: Option<&str>,
) -> Result<String, String> {
    let frame = ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: req.into(),
        client_request_id: req.into(),
        kind,
        title: Some(format!("part1 demo {req}")),
        bot_id: bot.map(Into::into),
        parent: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: model.into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: Some(cwd.to_string_lossy().into_owned()),
        text: text.map(str::to_owned),
        mode: None,
        side_chat_of: None,
        workspace_strategy: None,
        project_id: None,
        context_records: None,
    };
    let v = host.command(req, &frame)?;
    v["threadId"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{req}: no threadId"))
}

fn send_input(
    host: &mut Host,
    req: &str,
    thread: &str,
    text: &str,
    mode: InputMode,
) -> Result<Value, String> {
    host.command(
        req,
        &ClientFrame::SendInput {
            machine: None,
            req_id: req.into(),
            client_request_id: req.into(),
            thread_id: ThreadId::from(thread),
            text: text.into(),
            mode,
            attachments: None,
            workspace_strategy: None,
            context_records: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
}

fn fake_reports(fake: &Path) -> Vec<Value> {
    let mut out: Vec<(String, Value)> = std::fs::read_dir(fake)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name.starts_with("report-") && name.ends_with(".json")).then(|| {
                (
                    name,
                    std::fs::read(e.path())
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok())
                        .unwrap_or(Value::Null),
                )
            })
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter()
        .map(|(name, mut v)| {
            v["file"] = name.into();
            v
        })
        .collect()
}

fn mismatches(reports: &[Value]) -> Vec<String> {
    reports
        .iter()
        .flat_map(|r| {
            r["mismatches"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(move |m| format!("{}: {}", r["file"], m.as_str().unwrap_or("")))
        })
        .collect()
}

fn store_opens(data: &Path) -> Vec<Value> {
    std::fs::read_to_string(data.join("logs/stalls.ndjson"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["kind"] == "store_open")
        .collect()
}

/// A log line reduced to what the evidence needs.
fn brief(line: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for k in [
        "seq",
        "type",
        "inputId",
        "runId",
        "mode",
        "outcome",
        "reason",
        "as",
        "status",
        "childThreadId",
        "inputIds",
    ] {
        if let Some(v) = line.get(k) {
            out.insert(k.into(), v.clone());
        }
    }
    if let Some(from) = line.get("from") {
        out.insert("from".into(), from.clone());
    }
    if let Some(text) = line.get("text").and_then(Value::as_str) {
        out.insert(
            "text".into(),
            text.chars().take(160).collect::<String>().into(),
        );
    }
    if line["type"] == "item.completed" {
        out.insert("item".into(), json!({"type": line["item"]["type"], "text": line["item"]["text"].as_str().map(|t| t.chars().take(120).collect::<String>())}));
    }
    Value::Object(out)
}

pub struct Criterion {
    pub n: u8,
    pub title: &'static str,
    pub pass: bool,
    pub summary: String,
    pub evidence: Value,
}

struct Ctx {
    root: PathBuf,
    scenarios: PathBuf,
    v1_root: Option<PathBuf>,
}

impl Ctx {
    fn dir(&self, name: &str) -> Result<(PathBuf, PathBuf, PathBuf), String> {
        let base = self.root.join(name);
        let _ = std::fs::remove_dir_all(&base);
        let (data, fake, ws) = (base.join("data"), base.join("fake"), base.join("workspace"));
        for d in [&data, &fake, &ws] {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        Ok((data, fake, ws))
    }
    fn recording(&self, scenario: &str) -> Result<(Vec<Value>, Vec<String>), String> {
        let dir = self.scenarios.join(scenario);
        let sc: Value = serde_json::from_slice(
            &std::fs::read(dir.join("scenario.json")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let path = sc["streams"]["codex"]["transcript"]
            .as_str()
            .ok_or("no transcript")?;
        let texts = sc["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["do"] == "send")
            .filter_map(|s| s["text"].as_str().map(str::to_owned))
            .collect();
        Ok((read_lines(&dir.join(path))?, texts))
    }
}

fn model_of(header: &Value) -> String {
    header["metadata"]["model"]
        .as_str()
        .unwrap_or("gpt-5.4")
        .to_owned()
}

fn replace_str(session: &mut [Value], from: &str, to: &str) {
    fn walk(v: &mut Value, from: &str, to: &str) {
        match v {
            Value::String(s) if s == from => *s = to.to_owned(),
            Value::Array(items) => items.iter_mut().for_each(|x| walk(x, from, to)),
            Value::Object(map) => map.values_mut().for_each(|x| walk(x, from, to)),
            _ => {}
        }
    }
    session.iter_mut().for_each(|r| walk(r, from, to));
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() {
        return f64::NAN;
    }
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    }
}

// ---------- which goat.jsonl files a start reads (file access times) ----------

/// The access time logs are set to before a start; a log read after that has a later one. Older
/// than every log's modification time, so a read updates it on volumes that update access times
/// only when they are older than the modification (relatime).
const AGED_SECS: u64 = 1_000_000_000;

fn set_aged(path: &Path) -> Result<(), String> {
    let aged = std::time::UNIX_EPOCH + Duration::from_secs(AGED_SECS);
    std::fs::File::open(path)
        .and_then(|f| f.set_times(std::fs::FileTimes::new().set_accessed(aged)))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn was_read(path: &Path) -> Result<bool, String> {
    let t = std::fs::metadata(path)
        .and_then(|m| m.accessed())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(t > std::time::UNIX_EPOCH + Duration::from_secs(AGED_SECS + 86_400))
}

fn thread_logs(data: &Path) -> Vec<PathBuf> {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(data.join("threads"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("goat.jsonl"))
        .filter(|p| p.is_file())
        .collect();
    logs.sort();
    logs
}

/// Age every thread log's access time; returns how many logs there are.
fn age_logs(data: &Path) -> Result<usize, String> {
    let logs = thread_logs(data);
    for l in &logs {
        set_aged(l)?;
    }
    Ok(logs.len())
}

/// The threads whose goat.jsonl was read since age_logs.
fn logs_read(data: &Path) -> Result<Vec<String>, String> {
    let mut read = Vec::new();
    for l in thread_logs(data) {
        if was_read(&l)? {
            read.push(
                l.parent()
                    .and_then(Path::file_name)
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
        }
    }
    Ok(read)
}

/// Whether this volume records reads in access times: age a probe file, read it, look.
fn access_times_work(dir: &Path) -> Result<bool, String> {
    let probe = dir.join("atime-probe");
    std::fs::write(&probe, b"probe").map_err(|e| e.to_string())?;
    set_aged(&probe)?;
    let before = was_read(&probe)?;
    std::fs::read(&probe).map_err(|e| e.to_string())?;
    let after = was_read(&probe)?;
    let _ = std::fs::remove_file(&probe);
    Ok(!before && after)
}

fn running_queued(host: &Host, ids: &[String]) -> (usize, usize) {
    let st = |id: &String| {
        host.cards
            .get(id)
            .and_then(|c| c["status"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    (
        ids.iter().filter(|i| st(i) == "running").count(),
        ids.iter().filter(|i| st(i) == "queued").count(),
    )
}

fn user_start(i: &str, title: String, model: &str, ws: &Path, text: Option<String>) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: i.into(),
        client_request_id: i.into(),
        kind: ThreadKind::User,
        title: Some(title),
        bot_id: None,
        parent: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: model.into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: Some(ws.to_string_lossy().into_owned()),
        text,
        mode: None,
        side_chat_of: None,
        workspace_strategy: None,
        project_id: None,
        context_records: None,
    }
}

/// Criterion 1 thresholds. "Near equal": the 1,000-thread median time to the first cards frame is
/// within NEAR_EQUAL_MS of the 10-thread one (100 ms, the usual limit for a response to feel
/// instant). "Reads only cards": no start reads more goat.jsonl files than the host's fixed bound
/// for rebuilding send de-duplication from recent threads (crates/goat2-host/src/core/commands.rs
/// rebuild_dedupe, 50), so what a start reads does not grow with the number of threads.
const NEAR_EQUAL_MS: f64 = 100.0;
const STARTUP_LOG_BOUND: u64 = 50;
/// Runs left open by the crash in criterion 1's second case (owner: reads may grow by these only).
const OPEN_RUNS: usize = 5;
/// Clean-shutdown restarts per thread count in criterion 1, taken in alternating pairs.
const RESTART_PAIRS: usize = 7;

/// One start of the host: every goat.jsonl aged first; once the first cards arrive, file access
/// times tell which logs the start read (the host settles and rebuilds before its ready line).
fn measure_start(env: &HostEnv, fixture_ids: &HashSet<&str>) -> Result<Value, String> {
    let logs = age_logs(env.data)?;
    let mut host = Host::start(env)?;
    if !host.pump(WAIT, |h| h.cards_caught_up.is_some()) {
        return Err(format!("{}: no cards_caught_up", env.data.display()));
    }
    let read = logs_read(env.data)?;
    let start = json!({
        "readyMs": host.ready_ms,
        "logs": logs,
        "logsRead": read.len(),
        "logsReadSample": read.iter().take(5).collect::<Vec<_>>(),
        "firstCardsFrameMs": ms(host.first_card.unwrap() - host.spawned),
        "cardsCaughtUpMs": ms(host.cards_caught_up.unwrap() - host.spawned),
        "cards": host.cards.len(),
        "createdThreadCards": host.cards.keys().filter(|id| fixture_ids.contains(id.as_str())).count(),
    });
    host.stop()?;
    let open = store_opens(env.data).last().cloned().unwrap_or(Value::Null);
    let report = if open["fields"].is_null() {
        open.clone()
    } else {
        open["fields"].clone()
    };
    Ok(
        json!({"start": start, "storeOpen": {"threads": report["threads"], "logsOpened": report["logsOpened"], "settled": report["settled"].as_array().map_or(0, Vec::len), "settledRuns": report["settled"], "index": report["index"], "timings": report["timings"]}}),
    )
}

fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    for e in std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))? {
        let e = e.map_err(|e| e.to_string())?;
        let to = dst.join(e.file_name());
        if e.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), &to).map_err(|err| format!("{}: {err}", to.display()))?;
        }
    }
    Ok(())
}

/// The machine and its load, for the absolute numbers (they do not gate).
fn machine() -> Value {
    let run = |cmd: &str, args: &[&str]| {
        crate::locked::output(Command::new(cmd).args(args))
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpus": std::thread::available_parallelism().map(|n| n.get()).ok(),
        "model": run("sysctl", &["-n", "hw.model"]),
        "loadAverage": run("sysctl", &["-n", "vm.loadavg"]).or_else(|| std::fs::read_to_string("/proc/loadavg").ok().map(|s| s.trim().to_owned())),
    })
}

fn median_of(samples: &[Value], key: &str) -> f64 {
    median(
        samples
            .iter()
            .map(|s| s["start"][key].as_f64().unwrap_or(f64::NAN))
            .collect(),
    )
}

fn most_read(samples: &[Value]) -> u64 {
    samples
        .iter()
        .map(|s| s["start"]["logsRead"].as_u64().unwrap_or(u64::MAX))
        .max()
        .unwrap_or(u64::MAX)
}

/// Criterion 1: Startup reads only cards: time to the first cards frame with 1,000 threads vs 10, five
/// restarts each after a clean shutdown, and five starts of the 1,000 threads after a SIGKILL that
/// left 5 runs open. Which goat.jsonl files each start reads is measured from file access times
/// (every log aged before the start; read ones have a newer time once the first cards arrive; the
/// host settles and rebuilds before its ready line). The store's own startup report
/// (logs/stalls.ndjson store_open logsOpened) is recorded too, but it counts only the store's open.
fn c1(ctx: &Ctx) -> Result<Criterion, String> {
    if !access_times_work(&ctx.root)? {
        return Err("this volume does not record reads in file access times, so the goat.jsonl files a start reads cannot be measured".into());
    }
    let machine_before = machine();
    let (simple, _) = ctx.recording("simple_turn")?;
    let model = model_of(&simple[0]);
    let mut evidence = serde_json::Map::new();
    let mut first = BTreeMap::new();
    let mut reads = BTreeMap::new();
    let mut ok = true;
    // Create both data sets first, then restart them alternately (10, 1,000, 10, 1,000, ...), so a
    // change in machine load hits both sides alike; "near equal" is the median of the paired
    // differences (review r3: back-to-back sets let a load swing decide the comparison).
    struct Set {
        n: usize,
        data: PathBuf,
        fake: PathBuf,
        ws: PathBuf,
        tp: PathBuf,
        refused: usize,
        ids: Vec<String>,
        create_ms: f64,
    }
    let mut sets = Vec::new();
    for n in [10usize, 1000] {
        let (data, fake, ws) = ctx.dir(&format!("c1-{n}"))?;
        let tp = fake.join("transcript.ndjson");
        write_transcript(&tp, &simple[0], &sessions(&simple), &ws)?;
        let env = HostEnv {
            data: &data,
            fake: &fake,
            transcript: &tp,
            max_runs: None,
            hold: false,
        };
        let mut host = Host::start(&env)?;
        let created = Instant::now();
        for chunk in (0..n).collect::<Vec<_>>().chunks(100) {
            for i in chunk {
                host.send_frame(&user_start(
                    &format!("c1-{i}"),
                    format!("startup thread {i}"),
                    &model,
                    &ws,
                    None,
                ))?;
            }
            let want: Vec<String> = chunk.iter().map(|i| format!("c1-{i}")).collect();
            if !host.pump(WAIT, |h| want.iter().all(|r| h.results.contains_key(r))) {
                return Err(format!("creating {n} threads timed out"));
            }
        }
        let refused = host.results.values().filter(|r| r["ok"] != true).count();
        let ids: Vec<String> = (0..n)
            .filter_map(|i| {
                host.results[&format!("c1-{i}")]["value"]["threadId"]
                    .as_str()
                    .map(str::to_owned)
            })
            .collect();
        let create_ms = ms(created.elapsed());
        // A clean shutdown: stdin closes and the host exits by itself.
        host.stop()?;
        sets.push(Set {
            n,
            data,
            fake,
            ws,
            tp,
            refused,
            ids,
            create_ms,
        });
    }
    let mut samples: Vec<Vec<Value>> = vec![Vec::new(), Vec::new()];
    for _ in 0..RESTART_PAIRS {
        for (k, s) in sets.iter().enumerate() {
            let env = HostEnv {
                data: &s.data,
                fake: &s.fake,
                transcript: &s.tp,
                max_runs: None,
                hold: false,
            };
            let fixture_ids = s.ids.iter().map(String::as_str).collect();
            samples[k].push(measure_start(&env, &fixture_ids)?);
        }
    }
    let paired: Vec<f64> = samples[0]
        .iter()
        .zip(&samples[1])
        .map(|(small, large)| {
            large["start"]["firstCardsFrameMs"]
                .as_f64()
                .unwrap_or(f64::NAN)
                - small["start"]["firstCardsFrameMs"]
                    .as_f64()
                    .unwrap_or(f64::NAN)
        })
        .collect();
    let paired_median = median(paired.clone());
    for (s, samples) in sets.iter().zip(&samples) {
        let n = s.n;
        let all_cards = samples
            .iter()
            .all(|x| x["start"]["createdThreadCards"].as_u64() == Some(n as u64));
        let store_card_only = samples
            .iter()
            .all(|x| x["storeOpen"]["logsOpened"].as_u64() == Some(0));
        ok &= s.refused == 0 && all_cards && s.ids.len() == n;
        reads.insert(n, most_read(samples));
        first.insert(n, median_of(samples, "firstCardsFrameMs"));
        evidence.insert(format!("threads{n}"), json!({"shutdown": "clean", "created": n, "refused": s.refused, "createMs": s.create_ms, "restarts": samples, "medianReadyMs": median_of(samples, "readyMs"), "medianFirstCardsFrameMs": first[&n], "medianCardsCaughtUpMs": median_of(samples, "cardsCaughtUpMs"), "medianStoreOpenTotalMs": median(samples.iter().map(|x| x["storeOpen"]["timings"]["totalMs"].as_f64().unwrap_or(f64::NAN)).collect()), "everyCardRead": all_cards, "storeOpenOpenedNoLog": store_card_only, "mostLogsReadAtOneStart": reads[&n]}));
    }
    evidence.insert("pairedFirstCardsDifferenceMs".into(), json!({"order": "10 then 1,000 threads, alternately", "differences": paired, "median": paired_median}));
    let big_set = sets.pop().ok_or("no 1,000-thread data")?;
    let big = Some((big_set.data, big_set.ws, big_set.ids));
    // The second case: the same 1,000 threads, 5 of them with a run open when the host is killed
    // (SIGKILL, no settling). Each of 5 starts runs on a fresh copy of that crashed data dir, so
    // every start finds the 5 open runs.
    let (big_data, big_ws, ids) = big.ok_or("no 1,000-thread data")?;
    let (cdata, cfake, _) = ctx.dir("c1-crash")?;
    std::fs::remove_dir_all(&cdata).map_err(|e| e.to_string())?;
    copy_tree(&big_data, &cdata)?;
    let base = sessions(&simple).remove(0);
    let prompt = turn_text(&base).remove(0);
    let copies: Vec<Vec<Value>> = (1..=OPEN_RUNS as u32)
        .map(|c| remap(&base, 50 + c, &HashSet::new()))
        .collect();
    let ctp = cfake.join("transcript.ndjson");
    write_transcript(&ctp, &simple[0], &copies, &big_ws)?;
    let crash_env = HostEnv {
        data: &cdata,
        fake: &cfake,
        transcript: &ctp,
        // No fixed cap: the host admits runs while its pressure is not critical (goat2 8389a75,
        // GOAT2_MAX_RUNS is 1..=4 now, so it cannot hold 5 open runs).
        max_runs: None,
        hold: true,
    };
    let mut host = Host::start(&crash_env)?;
    let targets: Vec<String> = ids.iter().take(OPEN_RUNS).cloned().collect();
    for (k, t) in targets.iter().enumerate() {
        send_input(
            &mut host,
            &format!("c1-open-{k}"),
            t,
            &prompt,
            InputMode::Followup,
        )?;
        host.subscribe(t)?;
    }
    if !host.pump(WAIT, |h| {
        targets
            .iter()
            .all(|t| h.has(t, |l| l["type"] == "run.accepted"))
    }) {
        return Err("the 5 runs to leave open did not start (the host queues new runs while its pressure is critical; see the host_status frame)".into());
    }
    host.kill9();
    release(&cfake, u64::MAX);
    std::thread::sleep(Duration::from_millis(500));
    let fixture_ids = ids.iter().map(String::as_str).collect();
    let mut crash = Vec::new();
    for k in 0..5 {
        let sdir = ctx.root.join(format!("c1-crash-start-{k}"));
        let (sdata, sfake) = (sdir.join("data"), sdir.join("fake"));
        copy_tree(&cdata, &sdata)?;
        std::fs::create_dir_all(&sfake).map_err(|e| e.to_string())?;
        let env = HostEnv {
            data: &sdata,
            fake: &sfake,
            transcript: &ctp,
            max_runs: None,
            hold: false,
        };
        crash.push(measure_start(&env, &fixture_ids)?);
    }
    let crash_read = most_read(&crash);
    let crash_settled = crash.iter().all(|s| {
        let settled = s["storeOpen"]["settledRuns"].as_array();
        s["start"]["createdThreadCards"].as_u64() == Some(1000)
            && settled.is_some_and(|runs| {
                runs.len() == OPEN_RUNS
                    && targets.iter().all(|id| {
                        runs.iter()
                            .any(|r| r["threadId"] == *id && r["outcome"] == "interrupted")
                    })
            })
    });
    let crash_ok = crash_settled && crash_read <= STARTUP_LOG_BOUND + OPEN_RUNS as u64;
    evidence.insert("threads1000OpenRuns5".into(), json!({"shutdown": "SIGKILL with 5 runs open", "openRunThreads": targets, "restarts": crash, "mostLogsReadAtOneStart": crash_read, "medianFirstCardsFrameMs": median_of(&crash, "firstCardsFrameMs"), "everyStartSettledTheOpenRuns": crash_settled, "withinReadLimit": crash_read <= STARTUP_LOG_BOUND + OPEN_RUNS as u64}));
    let (a, b) = (first[&10], first[&1000]);
    let near = paired_median <= NEAR_EQUAL_MS;
    let read_1000 = reads[&1000];
    let card_only = read_1000 <= STARTUP_LOG_BOUND;
    evidence.insert("machine".into(), json!({"before": machine_before, "after": machine(), "note": "absolute times are reported, not gated"}));
    evidence.insert("rule".into(), json!(format!("pass (owner-approved): after a clean shutdown, every restart shows every created thread's card and no start with 1,000 threads reads more than {STARTUP_LOG_BOUND} goat.jsonl files (file access times; the host's fixed bound for rebuilding send de-duplication, crates/goat2-host/src/core/commands.rs rebuild_dedupe); after a SIGKILL with {OPEN_RUNS} of the 1,000 threads mid-run, every start settles those {OPEN_RUNS} runs and reads at most {STARTUP_LOG_BOUND} + {OPEN_RUNS} logs (reads grow only with threads that need settling); and, over {RESTART_PAIRS} alternating restart pairs (10 then 1,000 threads), the median of the paired differences in time from spawning the host to its first cards frame is within {NEAR_EQUAL_MS} ms")));
    evidence.insert("note".into(), json!("store_open logsOpened counts only the store's own open; the access times also count what goat2-host's start reads to settle runs and child results (crates/goat2-host/src/core/settle.rs) and to rebuild send de-duplication (commands.rs rebuild_dedupe)."));
    Ok(Criterion {
        n: 1,
        title: "Startup reads only cards; 1,000 threads start about as fast as 10",
        pass: ok && near && card_only && crash_ok,
        summary: format!(
            "spawn to first cards frame after a clean shutdown ({RESTART_PAIRS} alternating restart pairs): median 10 threads {a:.1} ms, 1,000 threads {b:.1} ms, median paired difference +{paired_median:.1} ms (limit +{NEAR_EQUAL_MS} ms); goat.jsonl files read at start (most of any start): 10 threads {}, 1,000 threads {read_1000} (limit {STARTUP_LOG_BOUND}), 1,000 threads after a SIGKILL with {OPEN_RUNS} runs open {crash_read} (limit {}; all {OPEN_RUNS} open runs settled at every start: {crash_settled}); machine {} {} cpus, load {}",
            reads[&10],
            STARTUP_LOG_BOUND + OPEN_RUNS as u64,
            machine_before["model"]
                .as_str()
                .unwrap_or(std::env::consts::ARCH),
            machine_before["cpus"],
            machine_before["loadAverage"].as_str().unwrap_or("?"),
        ),
        evidence: Value::Object(evidence),
    })
}

/// Criterion 2: Three threads sent at once with a run cap of 2 (GOAT2_MAX_RUNS=2): two run, one waits, as
/// the cards stream shows. The fake holds each turn open until released.
fn c2(ctx: &Ctx) -> Result<Criterion, String> {
    let (simple, _) = ctx.recording("simple_turn")?;
    let base = sessions(&simple).remove(0);
    let prompt = turn_text(&base).remove(0);
    let (data, fake, ws) = ctx.dir("c2")?;
    let tp = fake.join("transcript.ndjson");
    let copies: Vec<Vec<Value>> = (1..=3).map(|c| remap(&base, c, &HashSet::new())).collect();
    write_transcript(&tp, &simple[0], &copies, &ws)?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: Some(2),
        hold: true,
    };
    let mut host = Host::start(&env)?;
    let model = model_of(&simple[0]);
    for i in 0..3 {
        host.send_frame(&user_start(
            &format!("c2-{i}"),
            format!("cap thread {i}"),
            &model,
            &ws,
            Some(prompt.clone()),
        ))?;
    }
    if !host.pump(WAIT, |h| {
        (0..3).all(|i| h.results.contains_key(&format!("c2-{i}")))
    }) {
        return Err("start_thread results timed out".into());
    }
    let ids: Vec<String> = (0..3)
        .map(|i| {
            host.results[&format!("c2-{i}")]["value"]["threadId"]
                .as_str()
                .unwrap_or("")
                .to_owned()
        })
        .collect();
    for id in &ids {
        host.subscribe(id)?;
    }
    let seen = host.pump(WAIT, |h| running_queued(h, &ids) == (2, 1));
    let snapshot: BTreeMap<String, Value> = ids
        .iter()
        .map(|i| {
            (
                i.clone(),
                host.cards
                    .get(i)
                    .map(|c| json!({"status": c["status"], "appliedSeq": c["appliedSeq"], "cardSeq": c["cardSeq"]}))
                    .unwrap_or(Value::Null),
            )
        })
        .collect();
    // The log as the host streamed it at that moment (input.accepted / run.started per thread).
    let logs_then: BTreeMap<String, Vec<Value>> = ids
        .iter()
        .map(|i| (i.clone(), host.events(i).iter().map(brief).collect()))
        .collect();
    let _ = host.pump(Duration::from_millis(500), |_| false);
    let still = running_queued(&host, &ids) == (2, 1);
    release(&fake, u64::MAX);
    let done = host.pump(WAIT, |h| {
        ids.iter().all(|i| h.count(i, "run.finished") == 1)
            && ids
                .iter()
                .all(|i| h.cards.get(i).is_some_and(|c| c["status"] == "idle"))
    });
    let mut current: BTreeMap<String, String> = BTreeMap::new();
    let mut max_running = 0;
    for (_, id, st) in &host.status_trail {
        if ids.contains(id) {
            current.insert(id.clone(), st.clone());
            max_running = max_running.max(current.values().filter(|s| *s == "running").count());
        }
    }
    let completed = ids.iter().all(|i| {
        host.has(i, |l| {
            l["type"] == "run.finished" && l["outcome"] == "completed"
        })
    });
    let trail: Vec<Value> = host
        .status_trail
        .iter()
        .filter(|(_, id, _)| ids.contains(id))
        .map(|(t, id, st)| json!({"ms": t, "thread": id, "status": st}))
        .collect();
    host.stop()?;
    let reports = fake_reports(&fake);
    let mm = mismatches(&reports);
    let pass = seen && still && done && completed && max_running == 2 && mm.is_empty();
    Ok(Criterion {
        n: 2,
        title: "Three threads at once with cap 2: two Running, one Waiting",
        pass,
        summary: format!(
            "cards stream: {} (2 running + 1 waiting, status queued){}; most running at once {max_running}; all 3 then finished completed: {completed}",
            if seen { "seen" } else { "NOT seen" },
            if still { ", held 500 ms" } else { "" }
        ),
        evidence: json!({"cap": 2, "snapshotWhenTwoRunOneWaits": snapshot, "streamedLogAtSnapshot": logs_then, "heldAfter500ms": still, "maxRunningAtOnce": max_running, "allCompleted": completed, "statusTrail": trail, "fakeMismatches": mm, "fakeReports": reports}),
    })
}

/// Criterion 3: A message into a running thread, sent with the card's followUpMode as the composer does:
/// a person steers, a bot requests followup but is effectively steered, and an explicit
/// followup on a non-bot starts a second run.
fn c3(ctx: &Ctx) -> Result<Criterion, String> {
    let (steer_rec, steer_texts) = ctx.recording("live_steer_applied")?;
    let (queue_rec, queue_texts) = ctx.recording("followup_queued_in_order")?;
    let person = sessions(&steer_rec).remove(0);
    let mut bot = remap(&sessions(&steer_rec).remove(0), 40, &HashSet::new());
    // The bot fast tier decorates its first human input; compare the entire engine input.
    let hint = "[Quick message: if this conversation already answers it, reply now with one goat_send_to_user {kind: \"result\"} and no other tool calls.]";
    for record in &mut bot {
        if record["type"] == "expect_outbound" && record["frame"]["method"] == "turn/start" {
            record["frame"]["params"]["input"][0]["text"] =
                json!(format!("{hint}\n\n{}", steer_texts[0]));
        }
    }
    let queued = remap(&sessions(&queue_rec).remove(0), 41, &HashSet::new());
    let (data, fake, ws) = ctx.dir("c3")?;
    let tp = fake.join("transcript.ndjson");
    write_transcript(&tp, &steer_rec[0], &[person, bot, queued], &ws)?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: None,
        hold: true,
    };
    let mut host = Host::start(&env)?;
    let p = start_thread(
        &mut host,
        "c3-person",
        ThreadKind::User,
        None,
        &model_of(&steer_rec[0]),
        &ws,
        Some(&steer_texts[0]),
    )?;
    host.subscribe(&p)?;
    host.wait_for("run.accepted", &p, |l| l["type"] == "run.accepted")?;
    if !host.pump(WAIT, |h| {
        h.cards
            .get(&p)
            .is_some_and(|c| c["followUpMode"] == "steer")
    }) {
        return Err("person's steer card did not arrive".into());
    }
    let person_mode = host.cards[&p]["followUpMode"].clone();
    let sent = send_input(
        &mut host,
        "c3-person-2",
        &p,
        &steer_texts[1],
        InputMode::Steer,
    )?;
    let input = sent["inputId"].as_str().unwrap_or("").to_owned();
    host.wait_for("input.delivered", &p, |l| {
        l["type"] == "input.delivered" && l["inputId"] == input.as_str()
    })?;
    release(&fake, 1);
    host.wait_for("run.finished", &p, |l| l["type"] == "run.finished")?;
    let person_delivery = host
        .events(&p)
        .into_iter()
        .find(|l| l["type"] == "input.delivered" && l["inputId"] == input.as_str())
        .unwrap_or(Value::Null);
    let person_runs = host.count(&p, "run.started");
    let bot_id = main_bot(&mut host)?;
    let b = start_thread(
        &mut host,
        "c3-bot",
        ThreadKind::Bot,
        Some(&bot_id),
        &model_of(&steer_rec[0]),
        &ws,
        Some(&steer_texts[0]),
    )?;
    host.subscribe(&b)?;
    host.wait_for("run.accepted", &b, |l| l["type"] == "run.accepted")?;
    if !host.pump(WAIT, |h| {
        h.cards
            .get(&b)
            .is_some_and(|c| c["followUpMode"] == "followup")
    }) {
        return Err("bot's followup card did not arrive".into());
    }
    let bot_mode = host.cards[&b]["followUpMode"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let sent = send_input(
        &mut host,
        "c3-bot-2",
        &b,
        &steer_texts[1],
        InputMode::Followup,
    )?;
    let bot_input = sent["inputId"].as_str().unwrap_or("").to_owned();
    host.wait_for("bot input.delivered", &b, |l| {
        l["type"] == "input.delivered" && l["inputId"] == bot_input.as_str()
    })?;
    let bot_accepted = host
        .events(&b)
        .into_iter()
        .find(|l| l["type"] == "input.accepted" && l["inputId"] == bot_input.as_str())
        .unwrap_or(Value::Null);
    let bot_delivery = host
        .events(&b)
        .into_iter()
        .find(|l| l["type"] == "input.delivered" && l["inputId"] == bot_input.as_str())
        .unwrap_or(Value::Null);
    release(&fake, 2);
    host.wait_for("bot run.finished", &b, |l| l["type"] == "run.finished")?;

    let q = start_thread(
        &mut host,
        "c3-queued",
        ThreadKind::User,
        None,
        &model_of(&queue_rec[0]),
        &ws,
        Some(&queue_texts[0]),
    )?;
    host.subscribe(&q)?;
    host.wait_for("queued run.accepted", &q, |l| l["type"] == "run.accepted")?;
    let sent = send_input(
        &mut host,
        "c3-queued-2",
        &q,
        &queue_texts[1],
        InputMode::Followup,
    )?;
    let queued_input = sent["inputId"].as_str().unwrap_or("").to_owned();
    host.wait_for("queued input.accepted", &q, |l| {
        l["type"] == "input.accepted" && l["inputId"] == queued_input.as_str()
    })?;
    release(&fake, 4);
    if !host.pump(WAIT, |h| h.count(&q, "run.finished") == 2) {
        return Err("queued thread: second run did not finish".into());
    }
    let queued_runs: Vec<Value> = host
        .events(&q)
        .into_iter()
        .filter(|l| l["type"] == "run.started")
        .collect();
    let second_takes_it = queued_runs
        .get(1)
        .is_some_and(|r| r["inputIds"] == json!([queued_input]));
    let person_log: Vec<Value> = host.events(&p).iter().map(brief).collect();
    let bot_log: Vec<Value> = host.events(&b).iter().map(brief).collect();
    let queue_log: Vec<Value> = host.events(&q).iter().map(brief).collect();
    let bot_runs = host.count(&b, "run.started");
    let bot_completed = host.has(&b, |l| {
        l["type"] == "run.finished" && l["outcome"] == "completed"
    });
    let queue_completed = host
        .events(&q)
        .iter()
        .filter(|l| l["type"] == "run.finished" && l["outcome"] == "completed")
        .count()
        == 2;
    host.stop()?;
    let reports = fake_reports(&fake);
    let mm = mismatches(&reports);
    let consumed = reports.len() == 3
        && reports.iter().all(|r| {
            r["significantTotal"]
                .as_u64()
                .is_some_and(|n| n > 0 && r["significantConsumed"].as_u64() == Some(n))
        });
    let person_ok = person_mode == "steer"
        && person_delivery["as"] == "steer"
        && person_delivery["outcome"] == "accepted"
        && person_runs == 1;
    let bot_ok = bot_mode == "followup"
        && bot_accepted["mode"] == "steer"
        && bot_delivery["as"] == "steer"
        && bot_delivery["outcome"] == "accepted"
        && bot_runs == 1
        && bot_completed;
    Ok(Criterion {
        n: 3,
        title: "Running thread input: person steer, bot followup overridden to steer, explicit user followup queued",
        pass: person_ok
            && bot_ok
            && second_takes_it
            && queue_completed
            && mm.is_empty()
            && consumed,
        summary: format!(
            "person default {person_mode}: accepted steer in {person_runs} run; bot default {bot_mode}, requested followup, recorded mode {}, effective {} ({}), {bot_runs} completed run: {bot_completed}; user explicit followup starts second run: {second_takes_it}, both completed: {queue_completed}",
            bot_accepted["mode"], bot_delivery["as"], bot_delivery["outcome"]
        ),
        evidence: json!({"person": {"thread": p, "followUpMode": person_mode, "delivery": person_delivery, "runs": person_runs, "log": person_log}, "bot": {"thread": b, "botId": bot_id, "followUpMode": bot_mode, "requestedMode": "followup", "recordedInput": brief(&bot_accepted), "delivery": bot_delivery, "runs": bot_runs, "completed": bot_completed, "log": bot_log}, "queuedUser": {"thread": q, "requestedMode": "followup", "secondRunInputs": queued_runs.get(1).map(|r| r["inputIds"].clone()), "bothCompleted": queue_completed, "log": queue_log}, "fakeMismatches": mm, "fakeConsumed": consumed, "fakeReports": reports}),
    })
}

const TASK_NOTE: &str = "worker task: the v1 simple_turn prompt, so the worker replays that recording; its recorded answer is replaced with WORKER_RESULT so the result that reaches the bot cannot be confused with the task title";

/// The worker's answer in criteria 4 and 5 (the simple_turn answer, renamed): it must reach the
/// bot's wake input and the engine prompt of the bot's next turn.
const WORKER_RESULT: &str = "part1 demo worker result 7f3a: fixture simple ok";
/// The simple_turn recording's answer.
const RECORDED_ANSWER: &str = "fixture simple ok";

struct ChildWake {
    parent_session: Vec<Value>,
    worker: Vec<Value>,
    parent_native: String,
    header: Value,
    prompt: String,
}

fn child_wake_fixture(ctx: &Ctx, second_parent_turn: bool) -> Result<ChildWake, String> {
    let (simple, _) = ctx.recording("simple_turn")?;
    let base = sessions(&simple).remove(0);
    let prompt = turn_text(&base).remove(0);
    let parent = remap(&base, 10, &HashSet::new());
    let parent_native = native_thread(&parent).ok_or("no native thread")?;
    let (pre, mut turn) = split_first_turn(&parent);
    host_text(
        &mut turn,
        &[
            "## Standing instructions",
            "You are GOAT Bot's working session",
            "## Current message",
            &prompt,
        ],
    );
    let call = json!({"path": "thread.start", "args": {"task": prompt, "mode": "async", "clientRequestId": "part1-demo-worker"}});
    let mut parent_session = pre;
    parent_session.extend(with_mcp_call(&turn, "goat_call", call));
    if second_parent_turn {
        let keep: HashSet<String> = [parent_native.clone()].into();
        let mut turn2 = remap(&turn, 11, &keep);
        host_text(&mut turn2, &[WORKER_RESULT, "finished: completed"]);
        parent_session.extend(turn2);
    }
    let mut worker = remap(&base, 20, &HashSet::new());
    set_answer(&mut worker, RECORDED_ANSWER, WORKER_RESULT);
    host_text(
        &mut worker,
        &[
            &prompt,
            "This work came in through GOAT",
            "Leave the bot's notes unchanged",
            "thread.report_result",
        ],
    );
    Ok(ChildWake {
        parent_session,
        worker,
        parent_native,
        header: simple[0].clone(),
        prompt,
    })
}

/// The texts the host sent for turns marked host-written, over all fake processes.
fn host_texts(reports: &[Value]) -> Vec<String> {
    reports
        .iter()
        .flat_map(|r| r["hostTexts"].as_array().cloned().unwrap_or_default())
        .filter_map(|t| t.as_str().map(str::to_owned))
        .collect()
}

fn report_texts(reports: &[Value], file: &str) -> Vec<String> {
    reports
        .iter()
        .filter(|r| r["file"] == file)
        .flat_map(|r| host_texts(std::slice::from_ref(r)))
        .collect()
}

fn initial_prompts_ok(
    parent: &[String],
    worker: &[String],
    prompt: &str,
    parent_id: &str,
    child_id: &str,
) -> bool {
    let Some(p) = parent.first() else {
        return false;
    };
    let Some(w) = worker.first() else {
        return false;
    };
    let headings = [
        "## Standing instructions",
        "## Standing notes",
        "## Journal",
        "## Recent conversation",
        "## Open work",
        "## Current message",
    ];
    let ordered_sections = p.lines().filter(|line| headings.contains(line));
    ordered_sections.eq(headings) && p.contains("You are GOAT Bot's working session")
        && p.ends_with(&format!("## Current message\n{prompt}"))
        && w.contains(&format!("[GOAT: the agent in GOAT thread \"{parent_id}\" sent this message, not the user.]\n\n{prompt}\n\n---\nThis work came in through GOAT from GOAT as worker thread {child_id}."))
        && w.contains("Leave the bot's notes unchanged")
        && w.contains("thread.report_result")
        && w.contains("Personal data rule: read browser memory or history")
}

/// A wake carries the result when the stored wake input has it and the one host-written engine
/// prompt of the run is exactly that input.
fn wake_reaches_engine(wake_text: &str, sent: &[String], must: &[&str]) -> bool {
    !wake_text.is_empty()
        && must.iter().all(|m| wake_text.contains(m))
        && sent.len() == 1
        && sent[0] == wake_text
}

fn main_bot(host: &mut Host) -> Result<String, String> {
    if !host.pump(WAIT, |h| h.bots.iter().any(|b| b["role"] == "main")) {
        return Err("no main bot on the cards stream".into());
    }
    Ok(host
        .bots
        .iter()
        .find(|b| b["role"] == "main")
        .and_then(|b| b["botId"].as_str())
        .unwrap_or("")
        .to_owned())
}

fn start_main_bot(
    host: &mut Host,
    header: &Value,
    prompt: &str,
) -> Result<(String, String), String> {
    let bot = main_bot(host)?;
    let profile = host
        .bots
        .iter()
        .find(|b| b["botId"] == bot)
        .ok_or("missing main bot")?;
    let parent = profile["sessionThreadId"]
        .as_str()
        .ok_or("main bot has no sessionThreadId")?
        .to_owned();
    host.command(
        "configure-main",
        &ClientFrame::UpdateBot {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            runtime_mode: None,
            machine: None,
            req_id: "configure-main".into(),
            client_request_id: "configure-main".into(),
            bot_id: bot.clone().into(),
            name: None,
            purpose: None,
            face: None,
            default_model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: model_of(header),
                options: None,
            }),
            instructions: None,
            exclude_shared_memory: None,
            final_confirm: None,
            capabilities: None,
            approved_fallbacks: None,
            tools: None,
            connectors: None,
            expected_pool_owner: None,
        },
    )?;
    host.subscribe(&parent)?;
    send_input(host, "main-input", &parent, prompt, InputMode::Followup)?;
    Ok((bot, parent))
}

fn child_of(host: &Host, parent: &str) -> String {
    host.events(parent)
        .into_iter()
        .find(|l| l["type"] == "child.started")
        .and_then(|l| l["childThreadId"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Criterion 4: The main bot's turn calls MCP thread.start (the fake Codex calls the host's MCP endpoint
/// with the bearer GOAT gave it); the worker finishes; its result wakes the bot into a new run
/// that answers. Returns criterion 6's data dir.
fn c4(ctx: &Ctx) -> Result<(Criterion, PathBuf, PathBuf, PathBuf), String> {
    let fx = child_wake_fixture(ctx, true)?;
    let (data, fake, ws) = ctx.dir("c4")?;
    let tp = fake.join("transcript.ndjson");
    write_transcript(
        &tp,
        &fx.header,
        &[fx.parent_session.clone(), fx.worker.clone()],
        &ws,
    )?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: None,
        hold: false,
    };
    let mut host = Host::start(&env)?;
    let (bot, parent) = start_main_bot(&mut host, &fx.header, &fx.prompt)?;
    host.wait_for("child.started", &parent, |l| l["type"] == "child.started")?;
    let child = child_of(&host, &parent);
    host.subscribe(&child)?;
    if !host.pump(WAIT, |h| h.count(&parent, "run.finished") == 2) {
        return Err("the parent did not finish a second run after the child result".into());
    }
    let plog = host.events(&parent);
    let reported = plog
        .iter()
        .find(|l| l["type"] == "child.reported")
        .cloned()
        .unwrap_or(Value::Null);
    let wake = plog
        .iter()
        .find(|l| l["type"] == "input.accepted" && l["from"]["kind"] == "child")
        .cloned()
        .unwrap_or(Value::Null);
    let runs: Vec<&Value> = plog.iter().filter(|l| l["type"] == "run.started").collect();
    let woken = runs.get(1).is_some_and(|r| {
        r["inputIds"]
            .as_array()
            .is_some_and(|a| a.contains(&wake["inputId"]))
    });
    let run2 = runs
        .get(1)
        .and_then(|r| r["runId"].as_str())
        .unwrap_or("")
        .to_owned();
    let answered = plog.iter().any(|l| {
        l["type"] == "item.completed"
            && l["runId"] == run2.as_str()
            && l["item"]["type"] == "assistant_message"
    });
    let child_done = host.has(&child, |l| {
        l["type"] == "run.finished" && l["outcome"] == "completed"
    });
    let logs = json!({"parent": plog.iter().map(brief).collect::<Vec<_>>(), "worker": host.events(&child).iter().map(brief).collect::<Vec<_>>()});
    host.stop()?;
    let reports = fake_reports(&fake);
    let mm = mismatches(&reports);
    let mcp: Vec<Value> = reports
        .iter()
        .flat_map(|r| r["mcpCalls"].as_array().cloned().unwrap_or_default())
        .collect();
    let wake_text = wake["text"].as_str().unwrap_or("").to_owned();
    let parent_texts = report_texts(&reports, "report-0.json");
    let worker_texts = report_texts(&reports, "report-1.json");
    let prompts_ok = initial_prompts_ok(&parent_texts, &worker_texts, &fx.prompt, &parent, &child);
    let sent = parent_texts.iter().skip(1).cloned().collect::<Vec<_>>();
    let must = [WORKER_RESULT, "finished: completed"];
    let result_delivered =
        reported["summary"] == WORKER_RESULT && wake_reaches_engine(&wake_text, &sent, &must);
    let pass = !child.is_empty()
        && prompts_ok
        && child_done
        && reported["status"] == "completed"
        && result_delivered
        && woken
        && answered
        && mcp.len() == 1
        && mm.is_empty();
    Ok((
        Criterion {
            n: 4,
            title: "Main bot starts a worker with MCP thread.start; the worker's result wakes the bot, which answers",
            pass,
            summary: format!(
                "bot turn called MCP goat_call thread.start on the host ({} call ok); worker finished {}; its answer reached the bot's wake input and run 2's engine prompt word for word: {result_delivered}; bot woke into run 2: {woken}, answered in run 2: {answered}",
                mcp.len(),
                reported["status"].as_str().unwrap_or("?")
            ),
            evidence: json!({"parentThread": parent, "botId": bot, "workerThread": child, "expectedAuthoredText": fx.prompt, "parentInitialPrompt": parent_texts.first(), "workerInitialPrompt": worker_texts.first(), "promptsOk": prompts_ok, "parentNative": fx.parent_native, "note": TASK_NOTE, "workerResult": WORKER_RESULT, "mcpCalls": mcp, "childReported": reported, "wakeInputText": wake_text, "engineReceivedWake": sent, "resultDelivered": result_delivered, "wakeInput": brief(&wake), "logs": logs, "fakeMismatches": mm}),
        },
        data,
        fake,
        tp,
    ))
}

/// Criterion 5: kill -9 while the worker's turn runs (fake holds its completion): after the restart the
/// worker's run is interrupted, nothing is re-sent to its engine, and the bot, waiting on it,
/// wakes with the host's interrupted_by_restart result in a resumed engine session.
fn c5(ctx: &Ctx) -> Result<Criterion, String> {
    let fx = child_wake_fixture(ctx, false)?;
    let (resume_rec, _) = ctx.recording("restart_idle_resume")?;
    let resume = sessions(&resume_rec).remove(1);
    let recorded = native_thread(&resume).ok_or("resume session has no thread")?;
    let keep: HashSet<String> = [recorded.clone()].into();
    let mut resume = remap(&resume, 30, &keep);
    replace_str(&mut resume, &recorded, &fx.parent_native);
    host_text(&mut resume, &["finished: interrupted_by_restart"]);
    let (data, fake, ws) = ctx.dir("c5")?;
    let tp = fake.join("transcript.ndjson");
    write_transcript(
        &tp,
        &fx.header,
        &[fx.parent_session.clone(), fx.worker.clone(), resume],
        &ws,
    )?;
    let claims = claim_count(&tp)?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: None,
        hold: true,
    };
    release(&fake, 1);
    let mut host = Host::start(&env)?;
    let (bot, parent) = start_main_bot(&mut host, &fx.header, &fx.prompt)?;
    host.wait_for("child.started", &parent, |l| l["type"] == "child.started")?;
    let child = child_of(&host, &parent);
    host.subscribe(&child)?;
    host.wait_for("worker run.accepted", &child, |l| {
        l["type"] == "run.accepted"
    })?;
    host.wait_for("parent run.finished", &parent, |l| {
        l["type"] == "run.finished"
    })?;
    let _ = host.pump(Duration::from_millis(300), |_| false);
    if host.has(&child, |l| l["type"] == "run.finished") {
        return Err("the worker finished before the kill (completion hold failed)".into());
    }
    let requests = |fake: &Path| {
        fake_reports(fake)
            .iter()
            .find(|r| r["file"] == "report-1.json")
            .and_then(|r| r["outboundChecked"].as_u64())
            .unwrap_or(0)
    };
    let before = requests(&fake);
    host.kill9();
    std::thread::sleep(Duration::from_millis(1000));
    release(&fake, u64::MAX);
    let mut host = Host::start(&env)?;
    host.subscribe(&parent)?;
    host.subscribe(&child)?;
    let woke = host.pump(WAIT, |h| h.count(&parent, "run.finished") == 2);
    let _ = host.pump(Duration::from_millis(1500), |_| false);
    let plog = host.events(&parent);
    let clog = host.events(&child);
    let interrupted = clog
        .iter()
        .any(|l| l["type"] == "run.finished" && l["outcome"] == "interrupted");
    let child_runs = clog.iter().filter(|l| l["type"] == "run.started").count();
    let reported = plog
        .iter()
        .find(|l| l["type"] == "child.reported")
        .cloned()
        .unwrap_or(Value::Null);
    let wake = plog
        .iter()
        .find(|l| l["type"] == "input.accepted" && l["from"]["kind"] == "child")
        .cloned()
        .unwrap_or(Value::Null);
    let wake_text = wake["text"].as_str().unwrap_or("").to_owned();
    let opens = store_opens(&data);
    host.stop()?;
    let after = requests(&fake);
    let extra_session = fake.join(format!("report-{claims}.json")).exists();
    let reports = fake_reports(&fake);
    let mm = mismatches(&reports);
    let parent_texts = report_texts(&reports, "report-0.json");
    let worker_texts = report_texts(&reports, "report-1.json");
    let prompts_ok = initial_prompts_ok(&parent_texts, &worker_texts, &fx.prompt, &parent, &child);
    let sent = report_texts(&reports, "report-2.json");
    let wake_delivered =
        wake_reaches_engine(&wake_text, &sent, &["finished: interrupted_by_restart"]);
    let not_resent = child_runs == 1 && after == before && !extra_session;
    let pass = prompts_ok
        && interrupted
        && not_resent
        && reported["status"] == "interrupted_by_restart"
        && wake_delivered
        && woke
        && mm.is_empty();
    Ok(Criterion {
        n: 5,
        title: "kill -9 mid-run: the run is interrupted, nothing is re-sent, the waiting bot wakes with 'interrupted by restart'",
        pass,
        summary: format!(
            "after SIGKILL and restart the worker's run ended interrupted: {interrupted}; worker runs {child_runs}, worker engine requests {before} before and {after} after (no re-send, watched 1.5 s after the wake); bot got child.reported {} and woke into a new run: {woke}; its resumed engine session received that wake word for word: {wake_delivered}",
            reported["status"].as_str().unwrap_or("?")
        ),
        evidence: json!({"parentThread": parent, "botId": bot, "workerThread": child, "expectedAuthoredText": fx.prompt, "parentInitialPrompt": parent_texts.first(), "workerInitialPrompt": worker_texts.first(), "promptsOk": prompts_ok, "storeOpenAfterRestart": opens.last(), "childReported": reported, "wakeInputText": wake_text, "engineReceivedWake": sent, "wakeDelivered": wake_delivered, "noResendWatchMs": 1500, "workerRunsStarted": child_runs, "workerEngineRequestsBeforeKill": before, "workerEngineRequestsAfter": after, "extraEngineSession": extra_session, "logs": {"parent": plog.iter().map(brief).collect::<Vec<_>>(), "worker": clog.iter().map(brief).collect::<Vec<_>>()}, "fakeMismatches": mm}),
    })
}

fn normalized_cards(host: &Host) -> BTreeMap<String, Value> {
    host.cards
        .iter()
        .map(|(id, c)| {
            let mut c = c.clone();
            if let Some(o) = c.as_object_mut() {
                o.remove("cardSeq");
                o.remove("epoch");
            }
            (id.clone(), c)
        })
        .collect()
}

/// Criterion 6: On criterion 4's data dir: cards before, delete cards.sqlite (+ WAL/SHM), restart; the
/// store reports a rebuilt index and the cards are the same (cardSeq and epoch excluded).
fn c6(data: &Path, fake: &Path, tp: &Path) -> Result<Criterion, String> {
    let env = HostEnv {
        data,
        fake,
        transcript: tp,
        max_runs: None,
        hold: false,
    };
    let mut host = Host::start(&env)?;
    if !host.pump(WAIT, |h| h.cards_caught_up.is_some()) {
        return Err("no cards before deleting the index".into());
    }
    let before = normalized_cards(&host);
    host.stop()?;
    let folders = std::fs::read_dir(data.join("threads"))
        .map(|d| d.count())
        .unwrap_or(0);
    let mut removed = Vec::new();
    for f in ["cards.sqlite", "cards.sqlite-wal", "cards.sqlite-shm"] {
        if std::fs::remove_file(data.join(f)).is_ok() {
            removed.push(f);
        }
    }
    let mut host = Host::start(&env)?;
    if !host.pump(WAIT, |h| h.cards_caught_up.is_some()) {
        return Err("no cards after the rebuild".into());
    }
    let after = normalized_cards(&host);
    host.stop()?;
    let open = store_opens(data).last().cloned().unwrap_or(Value::Null);
    let index = if open["fields"].is_null() {
        open["index"].clone()
    } else {
        open["fields"]["index"].clone()
    };
    let rebuilt = index.to_string().to_lowercase().contains("rebuilt");
    let keys: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let differ: Vec<String> = keys
        .into_iter()
        .filter(|k| before.get(*k) != after.get(*k))
        .cloned()
        .collect();
    let pass =
        removed.contains(&"cards.sqlite") && rebuilt && differ.is_empty() && !before.is_empty();
    Ok(Criterion {
        n: 6,
        title: "Delete cards.sqlite; the restart rebuilds the index from the thread folders with the same cards",
        pass,
        summary: format!(
            "{folders} thread folders; removed {removed:?}; store_open index {index}; {} cards before, {} after, {} differ",
            before.len(),
            after.len(),
            differ.len()
        ),
        evidence: json!({"threadFolders": folders, "removed": removed, "storeOpen": open, "cardsBefore": before, "cardsAfter": after, "differing": differ}),
    })
}

fn folder_bytes(dir: &Path) -> (u64, BTreeMap<String, u64>) {
    let mut files = BTreeMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Ok(m) = e.metadata()
            && m.is_file()
        {
            files.insert(e.file_name().to_string_lossy().into_owned(), m.len());
        }
    }
    let counted = files.get("goat.jsonl").copied().unwrap_or(0)
        + files.get("card.json").copied().unwrap_or(0);
    (counted, files)
}

/// Wait until card.json has applied every log line seen (card writes are batched).
fn wait_card_flushed(host: &mut Host, folder: &Path, thread: &str) -> bool {
    let card_seq = |p: &Path| {
        std::fs::read(p.join("card.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["card"]["appliedSeq"].as_u64())
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let _ = host.pump(Duration::from_millis(200), |_| false);
        let last = host.logs.get(thread).and_then(|m| m.keys().last().copied());
        if last.is_some() && card_seq(folder) == last {
            return true;
        }
    }
    false
}

/// Criterion 7: Bytes stored per turn for the same two-turn v1 recording. GOAT 2: the thread folder's
/// goat.jsonl + card.json after each turn (turn 1 includes creating the folder). GOAT 1: the
/// recording through v1 OrchestratorV2 on a file database, replayed with 0, 1 and 2 turns,
/// statev2.sqlite + WAL after a TRUNCATE checkpoint (turn 1 includes creating the thread).
/// GOAT 1 here is v1's orchestration and persistence layer driven by its own replay harness, not
/// a full v1 server (no web socket clients, projections served to a UI, or provider processes).
fn c7(ctx: &Ctx) -> Result<Criterion, String> {
    let scen = ctx
        .scenarios
        .parent()
        .ok_or("no crate dir")?
        .join("part1-demo/bytes_multi_turn");
    let rec = read_lines(&scen.join("transcripts/codex.ndjson"))?;
    let texts = turn_text(&sessions(&rec)[0]);
    let (data, fake, ws) = ctx.dir("c7")?;
    let tp = fake.join("transcript.ndjson");
    write_transcript(&tp, &rec[0], &sessions(&rec), &ws)?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: None,
        hold: false,
    };
    let mut host = Host::start(&env)?;
    let t = start_thread(
        &mut host,
        "c7",
        ThreadKind::User,
        None,
        &model_of(&rec[0]),
        &ws,
        Some(&texts[0]),
    )?;
    host.subscribe(&t)?;
    host.wait_for("run.finished", &t, |l| l["type"] == "run.finished")?;
    let folder = data.join("threads").join(&t);
    let flushed1 = wait_card_flushed(&mut host, &folder, &t);
    let (b1, files1) = folder_bytes(&folder);
    send_input(&mut host, "c7-2", &t, &texts[1], InputMode::Followup)?;
    if !host.pump(WAIT, |h| h.count(&t, "run.finished") == 2) {
        return Err("second turn did not finish".into());
    }
    let flushed2 = wait_card_flushed(&mut host, &folder, &t);
    let (b2, files2) = folder_bytes(&folder);
    let lines = host.logs.get(&t).map_or(0, |m| m.len());
    host.stop()?;
    let mm = mismatches(&fake_reports(&fake));
    let goat2 = [b1 as f64, b2 as f64 - b1 as f64];
    let mut v1 = Value::Null;
    let mut v1_turns: Option<[f64; 2]> = None;
    if let Some(root) = &ctx.v1_root {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("v1-runner/run-v1.sh");
        let mut sizes = Vec::new();
        let mut s = Vec::new();
        for n in 0..=2 {
            let out = ctx.root.join(format!("c7-v1-bytes-{n}.json"));
            let trace = ctx.root.join(format!("c7-v1-trace-{n}.json"));
            let log = std::fs::File::create(ctx.root.join(format!("c7-v1-{n}.log")))
                .map_err(|e| e.to_string())?;
            let status = crate::locked::status(
                Command::new("sh")
                    .arg(&script)
                    .arg("--v1-root")
                    .arg(root)
                    .arg("--scenario")
                    .arg(&scen)
                    .arg("--out")
                    .arg(&trace)
                    .env("GOAT2_PARITY_MEASURE_BYTES", &out)
                    .env("GOAT2_PARITY_MEASURE_SENDS", n.to_string())
                    .stdout(Stdio::null())
                    .stderr(log),
            )
            .map_err(|e| e.to_string())?;
            let read_json = |p: &Path| -> Value {
                std::fs::read(p)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or(Value::Null)
            };
            let m = read_json(&out);
            if !status.success() {
                return Err(format!("v1 measurement with {n} turns failed ({status})"));
            }
            let bytes = v1_size(&m, &read_json(&trace), n)
                .map_err(|e| format!("v1 measurement with {n} turns: {e}"))?;
            s.push(bytes as f64);
            sizes.push(m);
        }
        v1_turns = Some([s[1] - s[0], s[2] - s[1]]);
        v1 = json!({"measurements": sizes, "perTurnBytes": [s[1] - s[0], s[2] - s[1]], "what": V1_MEASURED, "note": "page-granular (4096-byte pages); turn 1 includes creating the thread; each measurement counts only after its replay trace is complete (one accepted input and one finished run per replayed turn) and its WAL checkpoint was not busy"});
    }
    let g2m = median(goat2.to_vec());
    let (pass, summary) = match v1_turns {
        Some(v) => {
            let v1m = median(v.to_vec());
            (
                flushed1 && flushed2 && mm.is_empty() && g2m > 0.0,
                format!(
                    "median bytes per turn: GOAT 1 {v1m:.0} (statev2.sqlite + WAL after checkpoint, from v1's orchestration and persistence layer in its replay harness, not a full v1 server; turns {:.0}, {:.0}), GOAT 2 {g2m:.0} (goat.jsonl + card.json from the real host; turns {:.0}, {:.0}); GOAT 1 / GOAT 2 = {:.1}x",
                    v[0],
                    v[1],
                    goat2[0],
                    goat2[1],
                    v1m / g2m
                ),
            )
        }
        None => (
            false,
            format!("GOAT 2 median {g2m:.0} bytes per turn; GOAT 1 NOT RUN (no --v1-root)"),
        ),
    };
    Ok(Criterion {
        n: 7,
        title: "Bytes stored per turn, same conversation on GOAT 1 and GOAT 2",
        pass,
        summary,
        evidence: json!({"recording": "apps/server/src/orchestration-v2/testkit/fixtures/multi_turn/codex_transcript.ndjson (v1 916b5ccc), two user turns", "goat2": {"thread": t, "perTurnBytes": goat2, "afterTurn1": files1, "afterTurn2": files2, "logLines": lines, "cardFlushed": [flushed1, flushed2], "counted": "goat.jsonl + card.json; turn 1 includes creating the thread folder"}, "goat1": v1, "fakeMismatches": mm}),
    })
}

const V1_MEASURED: &str = "GOAT 1 = v1 OrchestratorV2 with its SQLite persistence (statev2.sqlite on a file), driven by v1's provider replay harness (crates/goat2-parity/v1-runner, GOAT2_PARITY_MEASURE_BYTES); not a full v1 server";

/// One v1 byte measurement counts only when its replay passed: the trace is complete with one
/// accepted input and one finished (done) run per replayed turn, the size file names that many
/// turns and real sizes, and the TRUNCATE checkpoint was not busy (so the database file holds
/// every committed page). Returns database + WAL bytes.
fn v1_size(m: &Value, trace: &Value, turns: usize) -> Result<u64, String> {
    if m["sends"].as_u64() != Some(turns as u64) {
        return Err(format!("size file names {} turns", m["sends"]));
    }
    let db = m["dbBytes"]
        .as_u64()
        .filter(|b| *b > 0)
        .ok_or("no database size")?;
    let wal = m["walBytes"].as_u64().ok_or("no WAL size")?;
    if m["checkpoint"]["busy"].as_u64() != Some(0) {
        return Err(format!(
            "WAL checkpoint busy or missing: {}",
            m["checkpoint"]
        ));
    }
    if trace["outcome"]["outcome"] != "ok" || trace["incomplete"] != false {
        return Err(format!(
            "replay trace not complete: outcome {}, incomplete {}",
            trace["outcome"], trace["incomplete"]
        ));
    }
    let events = trace["events"]
        .as_array()
        .ok_or("replay trace has no events")?;
    let count = |pred: &dyn Fn(&Value) -> bool| events.iter().filter(|e| pred(e)).count();
    let accepted = count(&|e| e["kind"] == "input.accepted");
    let done = count(&|e| e["kind"] == "run.finished" && e["status"] == "done");
    if accepted != turns || done != turns {
        return Err(format!(
            "replay trace has {accepted} accepted inputs and {done} finished runs for {turns} turns"
        ));
    }
    Ok(db + wal)
}

fn head_commit() -> String {
    crate::locked::output(Command::new("git").args([
        "describe",
        "--always",
        "--dirty",
        "--abbrev=12",
    ]))
    .ok()
    .filter(|o| o.status.success())
    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    .unwrap_or_else(|| "unknown (not run from a git checkout)".into())
}

/// The mark a work directory this run created carries; cleanup removes only marked directories.
const OWNER_MARK: &str = ".goat2-part1-demo-owned";

/// A new directory this run owns, under base (default: the lane scratch folder). It is created with
/// create_dir, so an existing path is refused and cleanup can never remove anything this run did
/// not make (review r1: --work used to take an existing directory and delete it afterwards).
fn owned_work_root(base: Option<PathBuf>) -> Result<PathBuf, String> {
    let base = base.unwrap_or_else(default_work_base);
    std::fs::create_dir_all(&base).map_err(|e| format!("work base {}: {e}", base.display()))?;
    // Scratch is overwritten, not accumulated (AGENTS.md "Worktrees, disk and caches"): work dirs
    // an earlier run left (--keep-work, a crash) are removed first, only the ones this demo marked.
    for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // A dir whose run is still alive (another demo or a reviewer using the same base) is
        // left alone (review r4).
        if name.starts_with("goat2-part1-demo-") && !owner_alive(&e.path()) {
            remove_owned(&e.path());
        }
    }
    let root = base.join(format!(
        "goat2-part1-demo-{}-{}",
        std::process::id(),
        token()
    ));
    std::fs::create_dir(&root).map_err(|e| format!("work dir {}: {e}", root.display()))?;
    std::fs::write(root.join(OWNER_MARK), std::process::id().to_string())
        .map_err(|e| e.to_string())?;
    Ok(root)
}

/// The default work base: the lane's scratch folder (AGENTS.md: build and run output lives in fixed
/// folders, never in /tmp), else the system temp dir when HOME is unset.
fn default_work_base() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".cache/goat2/scratch/goat2_parity/part1-demo"))
        .unwrap_or_else(std::env::temp_dir)
}

/// Whether the run that made a marked work dir is still alive: the mark holds its PID.
fn owner_alive(root: &Path) -> bool {
    let Some(pid) = std::fs::read_to_string(root.join(OWNER_MARK))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    else {
        return false;
    };
    pid == std::process::id()
        || crate::locked::status(
            Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(Stdio::null()),
        )
        .is_ok_and(|s| s.success())
}

/// Remove a work directory, only if owned_work_root made it.
fn remove_owned(root: &Path) -> bool {
    root.join(OWNER_MARK).is_file() && std::fs::remove_dir_all(root).is_ok()
}

/// Process entry: --out DIR [--v1-root DIR] [--work BASE] [--only N] [--keep-work]. The work
/// directory is a new child of BASE.
pub fn main_with_args(args: &[String]) -> Result<bool, String> {
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let out = PathBuf::from(value("--out").unwrap_or_else(|| "docs/part1-demo".into()));
    // Arguments are checked before the work dir exists, so a refused run leaves nothing behind.
    let only: Option<u8> = match value("--only") {
        None => None,
        Some(v) => match v.parse::<u8>() {
            Ok(n @ 1..=7) => Some(n),
            _ => return Err(format!("--only takes a criterion number 1 to 7, got {v:?}")),
        },
    };
    let work = owned_work_root(value("--work").map(PathBuf::from))?;
    let ctx = Ctx {
        root: work.clone(),
        scenarios: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios"),
        v1_root: value("--v1-root").map(PathBuf::from),
    };
    // Read before any output is written, so a clean checkout is not reported dirty by our own files.
    let tree = head_commit();
    let started = Instant::now();
    let keep = args.iter().any(|a| a == "--keep-work");
    if keep {
        eprintln!("work directory: {}", work.display());
    }
    let fail = |n: u8, title: &'static str, e: String| Criterion {
        n,
        title,
        pass: false,
        summary: format!("error: {e}"),
        evidence: json!({"error": e}),
    };
    // --only N runs one criterion (diagnostics; 6 needs 4 and runs with it). RESULT.md is written
    // only by a full run.
    let want = |n: u8| only.is_none_or(|o| o == n || (o == 6 && n == 4));
    let mut results = Vec::new();
    if want(1) {
        results.push(c1(&ctx).unwrap_or_else(|e| {
            fail(
                1,
                "Startup reads only cards; 1,000 threads start about as fast as 10",
                e,
            )
        }));
    }
    if want(2) {
        results.push(c2(&ctx).unwrap_or_else(|e| {
            fail(
                2,
                "Three threads at once with cap 2: two Running, one Waiting",
                e,
            )
        }));
    }
    if want(3) {
        results.push(c3(&ctx).unwrap_or_else(|e| {
            fail(
                3,
                "Extra message into a running thread follows the fixed default",
                e,
            )
        }));
    }
    let mut c6_input = None;
    if want(4) {
        match c4(&ctx) {
            Ok((c, data, fake, tp)) => {
                results.push(c);
                c6_input = Some((data, fake, tp))
            }
            Err(e) => results.push(fail(
                4,
                "Main bot starts a worker with MCP thread.start; the result wakes the bot",
                e,
            )),
        }
    }
    if want(5) {
        results.push(c5(&ctx).unwrap_or_else(|e| {
            fail(
                5,
                "kill -9 mid-run: interrupted, nothing re-sent, the waiting bot wakes",
                e,
            )
        }));
    }
    if want(6) {
        results.push(match c6_input {
            Some((d, f, t)) => c6(&d, &f, &t).unwrap_or_else(|e| {
                fail(
                    6,
                    "Delete cards.sqlite; the index is rebuilt with the same cards",
                    e,
                )
            }),
            None => fail(
                6,
                "Delete cards.sqlite; the index is rebuilt with the same cards",
                "needs criterion 4's data dir".into(),
            ),
        });
    }
    if want(7) {
        results.push(c7(&ctx).unwrap_or_else(|e| {
            fail(
                7,
                "Bytes stored per turn, same conversation on GOAT 1 and GOAT 2",
                e,
            )
        }));
    }
    if only.is_some() {
        for c in &results {
            println!(
                "{} {} {}: {}
{}",
                c.n,
                if c.pass { "PASS" } else { "FAIL" },
                c.title,
                c.summary,
                serde_json::to_string_pretty(&c.evidence).unwrap_or_default()
            );
        }
        if !keep {
            remove_owned(&work);
        }
        return Ok(results.iter().all(|c| c.pass));
    }
    results.sort_by_key(|c| c.n);
    let evidence_dir = out.join("evidence");
    std::fs::create_dir_all(&evidence_dir).map_err(|e| e.to_string())?;
    // The work dir sits under the user's temp dir (on macOS a per-user folder name); evidence names
    // it <work> so nothing machine- or user-specific lands in the repository.
    let work_names: Vec<String> = [Some(work.clone()), work.canonicalize().ok()]
        .into_iter()
        .flatten()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let scrub = |text: String| {
        work_names
            .iter()
            .fold(text, |t, w| t.replace(w.as_str(), "<work>"))
    };
    for c in results.iter_mut() {
        c.summary = scrub(std::mem::take(&mut c.summary));
    }
    for c in &results {
        std::fs::write(
            evidence_dir.join(format!("c{}.json", c.n)),
            scrub(serde_json::to_string_pretty(&c.evidence).unwrap_or_default()) + "\n",
        )
        .map_err(|e| e.to_string())?;
    }
    let all = results.iter().all(|c| c.pass);
    let mut md = String::new();
    md.push_str("# Part 1 demo result\n\n");
    md.push_str(&format!("**{}**: {} of 7 done criteria (PRD part1/index.md \"완료 조건\") pass against a real goat2-host.\n\n", if all { "PASS" } else { "FAIL" }, results.iter().filter(|c| c.pass).count()));
    md.push_str(&format!("Run: `scripts/part1-demo.sh --v1-root <v1 export>` (builds `goat2-host` and the parity binaries, then runs this demo) at `{}`, {:.0} s. The host is the real `goat2-host` binary with lane B's Codex driver; the Codex app-server is `goat2-parity-fake-codex` replaying GOAT v1 recordings (no model calls). Evidence per criterion: `evidence/c<N>.json` next to this file.\n\n", tree, started.elapsed().as_secs_f64()));
    md.push_str("| # | Criterion | Result | Numbers | Evidence |\n|---|---|---|---|---|\n");
    for c in &results {
        md.push_str(&format!(
            "| {} | {} | {} | {} | [c{}.json](evidence/c{}.json) |\n",
            c.n,
            c.title,
            if c.pass { "PASS" } else { "FAIL" },
            c.summary.replace('|', "/"),
            c.n,
            c.n
        ));
    }
    md.push_str("\nHow each criterion is measured: the doc comment of its function in `crates/goat2-parity/src/part1_demo.rs`. ");
    md.push_str("Recordings (GOAT v1 916b5ccc, as parity scenario / v1 fixture): `simple_turn` / `simple` (criteria 1, 2, 4, 5), `live_steer_applied` / `message_steering` and `followup_queued_in_order` / `queued_turn` (3), `restart_idle_resume` / `provider_thread_resume` (5, the bot's resumed session), `part1-demo/bytes_multi_turn` / `multi_turn` (7), composed per criterion with fresh native ids. ");
    md.push_str("In conditions 4 and 5, the replay checks the recorded task text within the registered bot and worker briefs, including the sender and worker IDs. The subsequent wake prompt must equal the stored wake input and contain the worker answer or restart status. ");
    md.push_str("In criteria 4 and 5 the agent's tool call is the fake Codex calling the host's MCP endpoint with the URL and bearer token GOAT passed it in thread/start. ");
    md.push_str(&format!("Criterion 1 counts the goat.jsonl files each start reads from file access times; its limits are +{NEAR_EQUAL_MS} ms and {STARTUP_LOG_BOUND} logs. Criterion 7's GOAT 1 side is v1's orchestration and persistence layer in its replay harness, not a full v1 server.\n"));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    std::fs::write(out.join("RESULT.md"), md).map_err(|e| e.to_string())?;
    if !keep {
        remove_owned(&work);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple() -> Vec<Value> {
        read_lines(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("scenarios/simple_turn/transcripts/codex.ndjson"),
        )
        .unwrap()
    }

    #[test]
    fn remap_gives_each_copy_its_own_native_ids_and_keeps_named_ones() {
        let base = sessions(&simple()).remove(0);
        let original = native_thread(&base).unwrap();
        let a = remap(&base, 1, &HashSet::new());
        let b = remap(&base, 2, &HashSet::new());
        let (ta, tb) = (native_thread(&a).unwrap(), native_thread(&b).unwrap());
        assert!(ta != original && tb != original && ta != tb);
        assert_eq!(turn_text(&a), turn_text(&base), "texts are not ids");
        let kept = remap(&base, 3, &[original.clone()].into());
        assert_eq!(native_thread(&kept).unwrap(), original);
    }

    #[test]
    fn the_mcp_call_comes_right_after_turn_started_and_host_text_marks_turn_start() {
        let base = sessions(&simple()).remove(0);
        let (_, turn) = split_first_turn(&base);
        assert_eq!(turn[0]["frame"]["method"], "turn/start");
        let with = with_mcp_call(&turn, "goat_call", json!({"path": "thread.start"}));
        let at = with
            .iter()
            .position(|r| r["type"] == "goat_mcp_call")
            .unwrap();
        assert_eq!(with[at - 1]["frame"]["method"], "turn/started");
        assert_eq!(with.len(), turn.len() + 1);
        let mut marked = turn.clone();
        host_text(&mut marked, &["x"]);
        assert_eq!(marked[0]["hostTextContains"], json!(["x"]));
        assert!(
            marked[1..]
                .iter()
                .all(|r| r.get("hostTextContains").is_none())
        );
    }

    /// Review r1: --work used to take an existing directory and remove it recursively.
    #[test]
    fn the_work_dir_is_a_new_child_and_cleanup_spares_the_base() {
        let base = std::env::temp_dir().join(format!(
            "goat2-part1-demo-base-{}-{}",
            std::process::id(),
            token()
        ));
        std::fs::create_dir_all(base.join("keep")).unwrap();
        std::fs::write(base.join("keep/user.txt"), "mine").unwrap();
        // An unmarked directory with the demo's name prefix is not ours either.
        std::fs::create_dir_all(base.join("goat2-part1-demo-not-mine")).unwrap();
        let root = owned_work_root(Some(base.clone())).unwrap();
        assert_eq!(root.parent(), Some(base.as_path()));
        std::fs::create_dir_all(root.join("c1-10/data")).unwrap();
        assert!(!remove_owned(&base), "the base has no owner mark");
        assert!(!remove_owned(&base.join("keep")));
        // A run that is still alive keeps its work dir (here: this test process owns it).
        let live = owned_work_root(Some(base.clone())).unwrap();
        assert!(root.exists() && live.exists(), "a live run's dir stays");
        // The next run removes the work dir an earlier, finished run left (scratch is overwritten),
        // and only it: mark root as made by a process that has exited.
        let mut done = Command::new("true").spawn().unwrap();
        let dead = done.id();
        done.wait().unwrap();
        std::fs::write(root.join(OWNER_MARK), dead.to_string()).unwrap();
        let other = owned_work_root(Some(base.clone())).unwrap();
        assert_ne!(root, other);
        assert!(!root.exists() && other.exists() && live.exists());
        assert!(base.join("goat2-part1-demo-not-mine").exists());
        assert_eq!(
            std::fs::read_to_string(base.join("keep/user.txt")).unwrap(),
            "mine"
        );
        assert!(remove_owned(&other));
        assert!(!other.exists());
        assert!(remove_owned(&live));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn initial_briefs_reject_surrogates_and_changed_authored_text() {
        let prompt = "synthetic task";
        let p = "## Standing instructions\nYou are GOAT Bot's working session\n## Standing notes\n(none)\n## Journal\n(none)\n## Recent conversation\n(none)\n## Open work\n(none)\n## Current message\nsynthetic task".to_owned();
        let w = "[GOAT: the agent in GOAT thread \"parent\" sent this message, not the user.]\n\nsynthetic task\n\n---\nThis work came in through GOAT from GOAT as worker thread child.\nLeave the bot's notes unchanged\nthread.report_result\nPersonal data rule: read browser memory or history".to_owned();
        assert!(initial_prompts_ok(
            std::slice::from_ref(&p),
            std::slice::from_ref(&w),
            prompt,
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            &[prompt.into()],
            std::slice::from_ref(&w),
            prompt,
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            std::slice::from_ref(&p),
            std::slice::from_ref(&w),
            "different",
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            std::slice::from_ref(&p),
            &[w.replace("thread.report_result", "missing")],
            prompt,
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            std::slice::from_ref(&p),
            &[w.replace("Personal data rule:", "missing:")],
            prompt,
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            &[p],
            &[w],
            prompt,
            "other-parent",
            "child"
        ));
    }

    /// Review r1: a wrong worker result (or wake text) must fail criteria 4 and 5.
    #[test]
    fn a_wake_counts_only_with_the_result_in_the_stored_input_and_the_engine_prompt() {
        let must = [WORKER_RESULT, "finished: completed"];
        let good = format!("[child thread t \"task\" finished: completed]\n{WORKER_RESULT}");
        assert!(wake_reaches_engine(
            &good,
            std::slice::from_ref(&good),
            &must
        ));
        let mutated = "[child thread t \"task\" finished: completed]\nMUTATED WRONG RESULT";
        assert!(!wake_reaches_engine(mutated, &[mutated.to_owned()], &must));
        assert!(
            !wake_reaches_engine(&good, &[mutated.to_owned()], &must),
            "engine got another text"
        );
        assert!(
            !wake_reaches_engine(&good, &[], &must),
            "engine got nothing"
        );
        assert!(!wake_reaches_engine(
            &good,
            &[good.clone(), good.clone()],
            &must
        ));
        assert!(!wake_reaches_engine("", &[String::new()], &must));
    }

    #[test]
    fn the_worker_answer_is_replaced_in_items_and_deltas() {
        let mut worker = sessions(&simple()).remove(0);
        set_answer(&mut worker, RECORDED_ANSWER, WORKER_RESULT);
        let text = serde_json::to_string(&worker).unwrap();
        assert!(!text.contains(&format!("\"{RECORDED_ANSWER}\"")));
        let deltas: String = worker
            .iter()
            .filter(|r| r["frame"]["method"] == "item/agentMessage/delta")
            .filter_map(|r| r["frame"]["params"]["delta"].as_str())
            .collect();
        assert_eq!(deltas, WORKER_RESULT);
        assert!(text.contains(WORKER_RESULT));
        assert_eq!(
            turn_text(&worker),
            turn_text(&sessions(&simple())[0]),
            "the prompt stays"
        );
    }

    /// Review r1: an invalid v1 measurement must not become a zero.
    #[test]
    fn a_v1_measurement_counts_only_when_complete_and_checkpointed() {
        let size = json!({"sends": 1, "dbBytes": 4096, "walBytes": 0, "checkpoint": {"busy": 0, "log": 0, "checkpointed": 0}});
        let trace = json!({"outcome": {"outcome": "ok"}, "incomplete": false, "events": [
            {"kind": "input.accepted"}, {"kind": "run.started"}, {"kind": "run.finished", "status": "done"}]});
        assert_eq!(v1_size(&size, &trace, 1), Ok(4096));
        let mut no_db = size.clone();
        no_db.as_object_mut().unwrap().remove("dbBytes");
        assert!(v1_size(&no_db, &trace, 1).is_err());
        let mut no_wal = size.clone();
        no_wal.as_object_mut().unwrap().remove("walBytes");
        assert!(v1_size(&no_wal, &trace, 1).is_err());
        let mut busy = size.clone();
        busy["checkpoint"]["busy"] = json!(1);
        assert!(v1_size(&busy, &trace, 1).is_err());
        let mut no_cp = size.clone();
        no_cp["checkpoint"] = Value::Null;
        assert!(v1_size(&no_cp, &trace, 1).is_err());
        assert!(v1_size(&size, &trace, 2).is_err(), "turn count");
        let mut incomplete = trace.clone();
        incomplete["incomplete"] = json!(true);
        assert!(v1_size(&size, &incomplete, 1).is_err());
        let mut failed = trace.clone();
        failed["events"][2]["status"] = json!("failed");
        assert!(v1_size(&size, &failed, 1).is_err());
        assert!(v1_size(&size, &Value::Null, 1).is_err());
    }

    #[test]
    fn access_times_show_which_logs_were_read() {
        let dir = std::env::temp_dir().join(format!("goat2-part1-demo-atime-{}", token()));
        for t in ["a", "b"] {
            std::fs::create_dir_all(dir.join("threads").join(t)).unwrap();
            std::fs::write(dir.join("threads").join(t).join("goat.jsonl"), "{}\n").unwrap();
        }
        if !access_times_work(&dir).unwrap() {
            std::fs::remove_dir_all(&dir).unwrap();
            eprintln!("access times not recorded on this volume; skipped");
            return;
        }
        assert_eq!(age_logs(&dir).unwrap(), 2);
        assert!(logs_read(&dir).unwrap().is_empty());
        std::fs::read(dir.join("threads/b/goat.jsonl")).unwrap();
        assert_eq!(logs_read(&dir).unwrap(), ["b"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_composed_transcript_has_one_claim_per_session() {
        let rec = simple();
        let base = sessions(&rec).remove(0);
        let dir =
            std::env::temp_dir().join(format!("goat2-part1-demo-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.ndjson");
        let copies: Vec<Vec<Value>> = (1..=3).map(|c| remap(&base, c, &HashSet::new())).collect();
        write_transcript(&path, &rec[0], &copies, &dir).unwrap();
        let claims = claim_count(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(claims.unwrap(), 3);
    }
}
