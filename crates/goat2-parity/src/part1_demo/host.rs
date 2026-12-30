use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use goat2_contracts::{
    card::ThreadKind,
    ids::ThreadId,
    log::InputMode,
    model::{ModelSelection, RuntimeMode},
    subscribe::ClientFrame,
};
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};

use super::fixtures::model_of;

pub(super) const WAIT: Duration = Duration::from_secs(60);

pub(super) struct HostEnv<'a> {
    pub(super) data: &'a Path,
    pub(super) fake: &'a Path,
    pub(super) transcript: &'a Path,
    pub(super) max_runs: Option<usize>,
    pub(super) hold: bool,
}

pub(super) struct Host {
    child: Child,
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    pub(super) spawned: Instant,
    pub(super) ready_ms: f64,
    /// Card frames: thread id to the latest card.
    pub(super) cards: BTreeMap<String, Value>,
    pub(super) bots: Vec<Value>,
    pub(super) first_card: Option<Instant>,
    pub(super) cards_caught_up: Option<Instant>,
    /// Thread logs by sequence.
    pub(super) logs: BTreeMap<String, BTreeMap<u64, Value>>,
    pub(super) results: BTreeMap<String, Value>,
    /// Every card status change seen, in order: (ms since spawn, thread, status).
    pub(super) status_trail: Vec<(f64, String, String)>,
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

pub(super) fn token() -> String {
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

pub(super) fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1e6).round() / 1e3
}

impl Host {
    pub(super) fn start(env: &HostEnv) -> Result<Host, String> {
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

    pub(super) fn send_frame(&mut self, frame: &ClientFrame) -> Result<(), String> {
        self.send(&serde_json::to_value(frame).map_err(|e| e.to_string())?)
    }

    pub(super) fn pump(&mut self, timeout: Duration, mut done: impl FnMut(&Self) -> bool) -> bool {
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

    pub(super) fn command(&mut self, req_id: &str, frame: &ClientFrame) -> Result<Value, String> {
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

    pub(super) fn subscribe(&mut self, thread: &str) -> Result<(), String> {
        self.send(&json!({"type": "subscribe_thread", "subId": format!("t:{thread}"), "threadId": thread, "after": null}))
    }

    pub(super) fn events(&self, thread: &str) -> Vec<Value> {
        self.logs
            .get(thread)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    pub(super) fn has(&self, thread: &str, pred: impl Fn(&Value) -> bool) -> bool {
        self.logs.get(thread).is_some_and(|m| m.values().any(&pred))
    }

    pub(super) fn count(&self, thread: &str, kind: &str) -> usize {
        self.logs
            .get(thread)
            .map_or(0, |m| m.values().filter(|l| l["type"] == kind).count())
    }

    pub(super) fn wait_for(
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
    pub(super) fn stop(mut self) -> Result<(), String> {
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
    pub(super) fn kill9(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn release(fake: &Path, n: u64) {
    let tmp = fake.join(".release.tmp");
    let _ = std::fs::write(&tmp, n.to_string());
    let _ = std::fs::rename(&tmp, fake.join("release"));
}

fn start_thread_frame(
    req: &str,
    kind: ThreadKind,
    title: String,
    bot: Option<&str>,
    model: &str,
    cwd: &Path,
    text: Option<String>,
) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: req.into(),
        client_request_id: req.into(),
        kind,
        title: Some(title),
        bot_id: bot.map(Into::into),
        parent: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: model.into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: Some(cwd.to_string_lossy().into_owned()),
        text,
        mode: None,
        side_chat_of: None,
        workspace_strategy: None,
        project_id: None,
        context_records: None,
    }
}

pub(super) fn user_start(
    i: &str,
    title: String,
    model: &str,
    ws: &Path,
    text: Option<String>,
) -> ClientFrame {
    start_thread_frame(i, ThreadKind::User, title, None, model, ws, text)
}

pub(super) fn start_thread(
    host: &mut Host,
    req: &str,
    kind: ThreadKind,
    bot: Option<&str>,
    model: &str,
    cwd: &Path,
    text: Option<&str>,
) -> Result<String, String> {
    let frame = start_thread_frame(
        req,
        kind,
        format!("part1 demo {req}"),
        bot,
        model,
        cwd,
        text.map(str::to_owned),
    );
    let v = host.command(req, &frame)?;
    v["threadId"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{req}: no threadId"))
}

pub(super) fn send_input(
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

pub(super) fn fake_reports(fake: &Path) -> Vec<Value> {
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

pub(super) fn mismatches(reports: &[Value]) -> Vec<String> {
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

pub(super) fn store_opens(data: &Path) -> Vec<Value> {
    std::fs::read_to_string(data.join("logs/stalls.ndjson"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["kind"] == "store_open")
        .collect()
}

pub(super) fn store_open_fields(open: &Value) -> &Value {
    if open["fields"].is_null() {
        open
    } else {
        &open["fields"]
    }
}

pub(super) fn running_queued(host: &Host, ids: &[String]) -> (usize, usize) {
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

pub(super) fn main_bot(host: &mut Host) -> Result<String, String> {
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

pub(super) fn start_main_bot(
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

pub(super) fn child_of(host: &Host, parent: &str) -> String {
    host.events(parent)
        .into_iter()
        .find(|l| l["type"] == "child.started")
        .and_then(|l| l["childThreadId"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(super) fn normalized_cards(host: &Host) -> BTreeMap<String, Value> {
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
