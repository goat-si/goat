use super::{
    StepContext, command_for_step, materialize_transcript, terminal_frame, terminal_refusal,
};
use crate::{
    goat2_map::{AliasMap, alias_stamps},
    scenario::{
        AutoSettleAfter, AwaitCond, Engine, HostStop, LoadedScenario, SendMode, Step, step_id,
        terminal_step,
    },
    trace::{ObservedEvent, ObservedTrace, Outcome, StreamReport, TerminalRefusal, TraceEvent},
};
use goat2_contracts::{
    ParsedLine,
    ids::{InputId, RequestId, ThreadId},
    log::{LogEvent, RunOutcome},
    subscribe::ClientFrame,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};

const STEP_TIMEOUT: Duration = Duration::from_secs(60);
/// The MCP bridge program an ACP session is told about (never run by the replay agent).
const ACP_BRIDGE: &str = "goat2-acp-mcp-bridge";
/// How long a host gets to stop by itself after its stdin closes (restart_host `clean`).
const CLEAN_STOP: Duration = Duration::from_secs(10);
/// How long the host must stay silent before the runner counts it as done (after a restart
/// and at the end of a run).
const QUIET: Duration = Duration::from_millis(800);
/// The host answers a refused terminal frame at once; this only bounds a missing answer.
const TERMINAL_REPLY: Duration = Duration::from_secs(10);
/// After a terminal frame's first reply, how long a second reply to it is waited for.
const TERMINAL_SETTLE: Duration = Duration::from_millis(300);

/// A position in the host's global card order: (host generation, cardSeq). Every append
/// changes its thread's card, and `cardSeq` orders card changes across threads, so a log
/// line is placed at the first card change that folded it.
type Key = (u64, u64);
const END: Key = (u64::MAX, u64::MAX);

/// What the runner saw, in arrival order.
enum Seen {
    /// A log line by its per-thread sequence.
    Line {
        thread: ThreadId,
        seq: u64,
        text: String,
    },
    /// A refused command: `input` set for a send (input.refused), otherwise command.refused.
    /// `after` is the thread's latest line when the refusal arrived (none for a thread the
    /// host never created).
    Refused {
        thread: String,
        after: Option<u64>,
        key: Key,
        input: Option<String>,
        command: String,
        code: String,
    },
    /// The runner restarted the host, after the thread's latest line before it.
    Restarted {
        thread: ThreadId,
        after: u64,
        key: Key,
    },
    /// A host reply to a terminal step (terminal.refused), after the thread's latest line.
    Terminal {
        thread: String,
        after: Option<u64>,
        key: Key,
        step: String,
        code: TerminalRefusal,
        terminal: Option<String>,
    },
    /// The thread's card changed its needs-you counts once it had folded line `applied`.
    Needs {
        thread: ThreadId,
        applied: u64,
        key: Key,
        asks: u32,
        resends: u32,
    },
}

#[derive(Default)]
struct Fold {
    /// Runs in start order: (run id, finished outcome).
    runs: Vec<(String, Option<RunOutcome>)>,
    accepted_runs: Vec<String>,
    inputs: BTreeMap<String, InputId>,
    /// Inputs accepted but not yet in a started run.
    waiting: Vec<InputId>,
    /// Requests in open order.
    requests: Vec<RequestId>,
    /// Reasons of failed runs, for the outcome when no engine session started.
    failures: Vec<String>,
}
impl Fold {
    fn apply(&mut self, event: &LogEvent) {
        match event {
            LogEvent::InputAccepted(e) => {
                self.inputs
                    .insert(e.client_request_id.clone(), e.input_id.clone());
                self.waiting.push(e.input_id.clone());
            }
            LogEvent::InputChanged(e) if e.cancelled == Some(true) => {
                self.waiting.retain(|i| i != &e.input_id)
            }
            LogEvent::InputDelivered(e) => self.waiting.retain(|i| i != &e.input_id),
            LogEvent::RunStarted(e) => {
                self.waiting.retain(|i| !e.input_ids.contains(i));
                if !self.runs.iter().any(|(id, _)| id == e.run_id.as_str()) {
                    self.runs.push((e.run_id.to_string(), None));
                }
            }
            LogEvent::RunAccepted(e) => self.accepted_runs.push(e.run_id.to_string()),
            LogEvent::RunFinished(e) => {
                if e.outcome == RunOutcome::Failed {
                    self.failures
                        .push(e.reason.clone().unwrap_or_else(|| "run failed".into()));
                }
                if let Some(run) = self.runs.iter_mut().find(|(id, _)| id == e.run_id.as_str()) {
                    run.1 = Some(e.outcome.clone());
                }
            }
            LogEvent::RequestOpened(e) if !self.requests.contains(&e.request_id) => {
                self.requests.push(e.request_id.clone())
            }
            _ => {}
        }
    }
    fn run(&self, alias: &str) -> Option<&(String, Option<RunOutcome>)> {
        let n: usize = alias.strip_prefix('r')?.parse().ok()?;
        self.runs.get(n.checked_sub(1)?)
    }
    fn idle(&self) -> bool {
        !self.runs.is_empty()
            && self.runs.iter().all(|(_, o)| o.is_some())
            && self.waiting.is_empty()
    }
    fn holds(&self, cond: &AwaitCond) -> bool {
        match cond {
            AwaitCond::Idle => self.idle(),
            AwaitCond::Steerable { run } => self
                .run(run)
                .is_some_and(|(id, o)| o.is_none() && self.accepted_runs.contains(id)),
            // "running" is the run's own engine turn running (README), i.e. run.accepted.
            AwaitCond::RunStatus { run, status } => {
                self.run(run)
                    .is_some_and(|(id, o)| match (status.as_str(), o) {
                        ("running", None) => self.accepted_runs.contains(id),
                        (status, o) => matches!(
                            (status, o),
                            ("completed", Some(RunOutcome::Completed))
                                | ("interrupted", Some(RunOutcome::Interrupted))
                                | ("failed", Some(RunOutcome::Failed))
                        ),
                    })
            }
        }
    }
}

struct Host {
    child: Child,
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    /// `127.0.0.1:<port>` of the host's server, for `/health`.
    addr: String,
}
impl Host {
    /// Waits until the host's startup recovery has finished (`/health` startup phase
    /// `operational`). The server answers before `Host::start` ends, and that start creates
    /// the main GOAT bot's home thread on a fresh data dir; a card subscription sent before
    /// it ends can catch up without that thread and see it appear later, as if a step had
    /// made it.
    fn wait_operational(&self, deadline: Instant) -> Result<(), String> {
        let mut last = String::from("no answer");
        while Instant::now() < deadline {
            match self.startup_phase() {
                Ok(phase) if phase["phase"] == "operational" => return Ok(()),
                Ok(phase) if phase["phase"] == "failed" => {
                    return Err(format!("the host's startup recovery failed: {phase}"));
                }
                Ok(phase) => last = phase.to_string(),
                Err(err) => last = err,
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err(format!(
            "the host never finished its startup recovery (last /health startup: {last})"
        ))
    }
    fn startup_phase(&self) -> Result<Value, String> {
        let mut stream = TcpStream::connect(&self.addr).map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(|e| e.to_string())?;
        write!(
            stream,
            "GET /health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.addr
        )
        .map_err(|e| e.to_string())?;
        let mut response = String::new();
        stream
            .read_to_string(&mut response)
            .map_err(|e| e.to_string())?;
        let body = response
            .split_once("\r\n\r\n")
            .map(|(_, body)| body)
            .ok_or("a /health answer without a body")?;
        let health: Value =
            serde_json::from_str(body.trim()).map_err(|e| format!("/health body {body:?}: {e}"))?;
        Ok(health["startup"].clone())
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.ws.close(None);
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct Session {
    /// None only while the host restarts.
    host: Option<Host>,
    folds: BTreeMap<ThreadId, Fold>,
    seen: Vec<Seen>,
    lines: BTreeSet<(ThreadId, u64)>,
    results: BTreeMap<String, Value>,
    /// `error` frames since the last terminal step was sent.
    errors: Vec<Value>,
    /// Host ids by scenario alias (started threads and absent ones).
    threads: BTreeMap<String, ThreadId>,
    latest: BTreeMap<ThreadId, u64>,
    /// Per thread, in arrival order: (appliedSeq, key) of each card change.
    cards: BTreeMap<ThreadId, Vec<(u64, Key)>>,
    needs: BTreeMap<ThreadId, (u32, u32)>,
    /// Threads the host had before the scenario's first step (the GOAT bot's home thread).
    preexisting: BTreeSet<ThreadId>,
    cards_caught_up: bool,
    generation: u64,
    max_key: Key,
    last_change: Option<Instant>,
    /// Wall-clock start (ms) of each host, in order, for a settle's [SettledAt] place.
    host_starts: Vec<i64>,
    /// Threads whose subscription to the current host has caught up.
    caught_up: BTreeSet<ThreadId>,
}
impl Session {
    fn ws(&mut self) -> &mut WebSocket<MaybeTlsStream<TcpStream>> {
        &mut self.host.as_mut().expect("host is running").ws
    }
    fn send(&mut self, frame: &ClientFrame) -> Result<(), String> {
        self.send_value(&serde_json::to_value(frame).map_err(|e| e.to_string())?)
    }
    /// A frame as JSON, so a terminal step can send fields its type cannot hold.
    fn send_value(&mut self, frame: &Value) -> Result<(), String> {
        let text = serde_json::to_string(frame).map_err(|e| e.to_string())?;
        self.ws()
            .send(Message::text(text))
            .map_err(|e| e.to_string())
    }
    fn fold(&self, alias: &str) -> Option<&Fold> {
        self.folds.get(self.threads.get(alias)?)
    }
    /// A refused start must leave no thread behind: a card of a thread the scenario cannot
    /// name (no started or absent alias, not a thread the host had before the first step)
    /// is an error.
    fn stray_threads(&self) -> Option<String> {
        let named: BTreeSet<&ThreadId> = self.threads.values().collect();
        let strays: Vec<String> = self
            .needs
            .keys()
            .filter(|id| !named.contains(id) && !self.preexisting.contains(*id))
            .map(ToString::to_string)
            .collect();
        (!strays.is_empty()).then(|| {
            format!(
                "the host has threads the scenario does not name: {}",
                strays.join(", ")
            )
        })
    }
    fn inputs(&self) -> BTreeMap<String, InputId> {
        self.folds.values().flat_map(|f| f.inputs.clone()).collect()
    }
    fn subscribe(&mut self, alias: &str) -> Result<(), String> {
        let thread_id = self.threads[alias].clone();
        self.folds.entry(thread_id.clone()).or_default();
        // Test only (tests/goat2_runner.rs): a subscription answered late, as a loaded host
        // answers it, so the end-of-run wait is tested against lines that come after QUIET.
        if let Some(ms) = std::env::var("GOAT2_PARITY_SUBSCRIBE_DELAY_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            std::thread::sleep(Duration::from_millis(ms));
        }
        self.send(&ClientFrame::SubscribeThread {
            sub_id: format!("t:{alias}"),
            thread_id,
            machine: None,
            after: None,
            compact_window: None,
            max_turns: None,
            max_bytes: None,
            accept_batches: None,
            include_inherited: None,
            fold_settled_turns: None,
            allow_replay_gap: None,
            event_log_id: None,
        })
    }
    /// Read frames until pred holds or the deadline passes.
    fn pump(&mut self, deadline: Instant, mut pred: impl FnMut(&Self) -> bool) -> bool {
        loop {
            if pred(self) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            match self.ws().read() {
                Ok(Message::Text(text)) => self.frame(text.as_str()),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return pred(self),
            }
        }
    }
    fn frame(&mut self, text: &str) {
        let Ok(frame) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if std::env::var_os("GOAT2_PARITY_TRACE_FRAMES").is_some() {
            eprintln!("host frame: {}", text.chars().take(400).collect::<String>());
        }
        let thread = || ThreadId::from(frame["threadId"].as_str().unwrap_or_default());
        match frame["type"].as_str() {
            Some("thread_event") => self.line(thread(), &frame["line"]),
            // Subscribing replays from the latest checkpoint; read the lines before it.
            Some("thread_caught_up") => {
                self.caught_up.insert(thread());
                if let Some(seq) = frame["cursor"]["seq"].as_u64() {
                    let thread_id = thread();
                    let _ = self.send(&ClientFrame::ReadPage {
                        req_id: format!("page:{thread_id}"),
                        thread_id,
                        machine: None,
                        before: seq + 1,
                        limit: 500,
                        include_inherited: None,
                        inherited_cursor: None,
                        max_bytes: None,
                    });
                }
            }
            Some("page") => {
                let thread_id = thread();
                for line in frame["lines"].as_array().into_iter().flatten() {
                    self.line(thread_id.clone(), line);
                }
            }
            Some("card_changed") => self.card(&frame["card"]),
            Some("cards_caught_up") => self.cards_caught_up = true,
            Some("command_result") => {
                if let Some(id) = frame["reqId"].as_str() {
                    self.results.insert(id.to_owned(), frame.clone());
                }
            }
            Some("error") => self.errors.push(frame.clone()),
            _ => {}
        }
    }
    fn card(&mut self, card: &Value) {
        let (Some(id), Some(applied), Some(card_seq)) = (
            card["id"].as_str(),
            card["appliedSeq"].as_u64(),
            card["cardSeq"].as_u64(),
        ) else {
            return;
        };
        let thread = ThreadId::from(id);
        if !self.cards_caught_up && self.generation == 0 {
            self.preexisting.insert(thread.clone());
        }
        let key = (self.generation, card_seq);
        self.max_key = self.max_key.max(key);
        self.last_change = Some(Instant::now());
        self.cards
            .entry(thread.clone())
            .or_default()
            .push((applied, key));
        let counts = (
            card["openAsks"].as_u64().unwrap_or(0) as u32,
            card["openResends"].as_u64().unwrap_or(0) as u32,
        );
        let before = self.needs.insert(thread.clone(), counts);
        if before.unwrap_or((0, 0)) != counts {
            self.seen.push(Seen::Needs {
                thread,
                applied,
                key,
                asks: counts.0,
                resends: counts.1,
            });
        }
    }
    fn line(&mut self, thread: ThreadId, line: &Value) {
        let Some(seq) = line["seq"].as_u64() else {
            return;
        };
        if !self.lines.insert((thread.clone(), seq)) {
            return;
        }
        let latest = self.latest.entry(thread.clone()).or_default();
        *latest = (*latest).max(seq);
        self.last_change = Some(Instant::now());
        let text = line.to_string();
        if let Ok(ParsedLine::Known(parsed)) = goat2_contracts::parse_log_line(&text) {
            self.folds
                .entry(thread.clone())
                .or_default()
                .apply(&parsed.event);
        }
        self.seen.push(Seen::Line { thread, seq, text });
    }
    fn command(&mut self, req_id: &str, frame: &ClientFrame) -> Result<Value, String> {
        self.send(frame)?;
        let deadline = Instant::now() + STEP_TIMEOUT;
        if !self.pump(deadline, |s| s.results.contains_key(req_id)) {
            return Err(format!("no command_result for {req_id}"));
        }
        Ok(self.results[req_id].clone())
    }
    /// The key of a thread's line: the first card change that folded it.
    fn line_key(&self, thread: &ThreadId, seq: u64) -> Key {
        self.cards
            .get(thread)
            .and_then(|c| c.iter().find(|(applied, _)| *applied >= seq))
            .map_or(END, |(_, key)| *key)
    }
}

fn sibling(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    // Test binaries live in target/<profile>/deps; the bins one level up.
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
    h.write_u32(std::process::id());
    format!("{:016x}{:08x}", h.finish(), std::process::id())
}

/// Removes inherited GOAT 2 host-runtime and Electron Node-mode variables from a spawned
/// test `goat2-host` so self-hosted runs inside GOAT 2 never inherit the live host's data
/// directory, owner id, port, or bundled helper paths.
pub fn scrub_inherited_host_env(command: &mut Command) {
    const KEYS: &[&str] = &[
        "GOAT2_HOST_TOKEN",
        "GOAT2_PASSKEY_BRIDGE_TOKEN",
        "GOAT2_PASSKEY_BRIDGE_SOCKET",
        "GOAT2_PASSKEY_HELPER",
        "GOAT2_DATA_DIR",
        "GOAT2_HOST_PORT",
        "GOAT2_HOST_OWNER",
        "GOAT2_APP_OWNER_ID",
        "GOAT2_SERVICE_UNIT",
        "GOAT2_SHELL_ENV",
        "GOAT2_ENGINE_HELPER_ENTRY",
        "GOAT2_ENGINE_HELPER_NODE",
        "GOAT2_ENGINE_HELPER_RUN_AS_NODE",
        "GOAT2_FORGE_HELPER_ENTRY",
        "GOAT2_FORGE_HELPER_NODE",
        "GOAT2_FORGE_HELPER_RUN_AS_NODE",
        "GOAT2_SPEECH_ENGINE_DIR",
        "GOAT2_CUA_HELPER",
        "GOAT2_CUA_DRIVER",
        "ELECTRON_RUN_AS_NODE",
    ];
    for key in KEYS {
        command.env_remove(key);
    }
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        let upper = text.to_ascii_uppercase();
        if upper.starts_with("GOAT_")
            || upper.starts_with("T3CODE_")
            || upper.starts_with("T3_ACP_MCP_")
            || KEYS.contains(&upper.as_str())
        {
            command.env_remove(&name);
        }
    }
}

/// The environment that keeps a parity host away from this machine's terminal core: the
/// core socket and its state dir are in the run's folder, and the `hc` program that would
/// start a core is the run's sentinel (crates/goat2-host/src/terminal/paths.rs). No core
/// listens on the socket, so any core call starts `hc` (terminal/service.rs `client`), and
/// the sentinel records it ([install_core_sentinel], [core_contact]).
pub fn terminal_isolation(base: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("HC_SOCKET", base.join("hc/core.sock")),
        ("HC_SESSION", PathBuf::from("goat2-parity")),
        ("XDG_STATE_HOME", base.join("hc/state")),
        ("GOAT2_HC_BIN", base.join(CORE_SENTINEL)),
    ]
}

/// The `hc` stand-in of a run, and the file it appends its arguments to when a host runs it.
const CORE_SENTINEL: &str = "hc/sentinel-hc";
const CORE_CONTACTED: &str = "hc/core-contacted";

/// Writes the run's `hc` stand-in: it records that it ran (one line of arguments per run) beside
/// itself and fails, so the host gets no core and the run can tell the core was asked for.
/// The stand-in is a `/bin/sh` script, so only Unix can run it; elsewhere it is written but not
/// marked executable.
pub fn install_core_sentinel(base: &Path) -> Result<(), String> {
    let path = base.join(CORE_SENTINEL);
    std::fs::write(
        &path,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$(dirname \"$0\")/core-contacted\"\nexit 1\n",
    )
    .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Why the run fails if a host has asked for a terminal core: no scenario step opens a
/// terminal, so every refused frame must be answered before the core. `after` is the last
/// step sent (None: before the first).
pub fn core_contact(base: &Path, after: Option<&str>) -> Option<String> {
    let calls = std::fs::read_to_string(base.join(CORE_CONTACTED)).ok()?;
    let calls: Vec<&str> = calls.lines().collect();
    let when = after.map_or_else(|| "before the first step".to_owned(), str::to_owned);
    Some(format!(
        "{when}: the host contacted the terminal core (hc run {} time(s): {:?}); no step opens a terminal",
        calls.len(),
        calls
    ))
}

/// Wall clock in milliseconds since the epoch.
fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Stop a host the way an app leaving does: close the socket and its stdin, then wait for
/// it to exit by itself. A host that does not, or exits with a failure, fails the run.
fn stop_cleanly(host: &mut Host) -> Result<(), String> {
    let _ = host.ws.close(None);
    let _ = host.ws.flush();
    drop(host.child.stdin.take());
    let deadline = Instant::now() + CLEAN_STOP;
    loop {
        match host.child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("the host stopped with {status}")),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                return Err(format!(
                    "the host did not stop within {} s of its stdin closing",
                    CLEAN_STOP.as_secs()
                ));
            }
            Err(e) => return Err(format!("waiting for the host: {e}")),
        }
    }
}

/// The `pi` provider instance with the replay CLI as its binary, in the host's
/// `provider-instances.json` (kept as is when a restarted host finds it).
fn write_pi_instance(data_dir: &Path, binary: &Path) -> Result<(), String> {
    let path = data_dir.join("provider-instances.json");
    if path.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let instances = serde_json::json!([{
        "instanceId": "pi",
        "driver": "pi",
        "enabled": true,
        "config": {"binaryPath": binary.to_string_lossy()},
    }]);
    std::fs::write(&path, instances.to_string()).map_err(|e| e.to_string())
}

fn start_host(
    base: &Path,
    transcript: Option<&Path>,
    engine: &Engine,
    auto_settle_after: Option<&AutoSettleAfter>,
) -> Result<Host, String> {
    let acp = match engine {
        Engine::Acp { flavor } => Some(*flavor),
        Engine::Codex | Engine::Claude | Engine::Pi => None,
    };
    let claude = matches!(engine, Engine::Claude);
    let pi = matches!(engine, Engine::Pi);
    let host_bin = std::env::var_os("GOAT2_HOST_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| sibling("goat2-host"));
    let fake = std::env::var_os("GOAT2_PARITY_FAKE_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| sibling("goat2-parity-fake-codex"));
    let fake_acp = std::env::var_os("GOAT2_PARITY_FAKE_ACP_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| sibling("goat2-parity-fake-acp"));
    let fake_claude = std::env::var_os("GOAT2_PARITY_FAKE_CLAUDE_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| sibling("goat2-parity-fake-claude"));
    // The fake codex always answers title jobs; the other replay programs only their own
    // provider's recording.
    let mut needed = vec![
        ("goat2-host", &host_bin),
        ("goat2-parity-fake-codex", &fake),
    ];
    if acp.is_some() {
        needed.push(("goat2-parity-fake-acp", &fake_acp));
    }
    if claude {
        needed.push(("goat2-parity-fake-claude", &fake_claude));
    }
    let fake_pi = std::env::var_os("GOAT2_PARITY_FAKE_PI_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| sibling("goat2-parity-fake-pi"));
    if pi {
        needed.push(("goat2-parity-fake-pi", &fake_pi));
        // Pi has no program variable: its instance's binaryPath names the replay CLI
        // (goat2-host-engines providers settings BINARY_PATH), written before the host opens
        // its provider instances.
        write_pi_instance(&base.join("data"), &fake_pi)?;
    }
    for (what, path) in needed {
        if !path.is_file() {
            return Err(format!(
                "{what} not found at {} (build the workspace first)",
                path.display()
            ));
        }
    }
    let token = token();
    let stderr = std::fs::File::options()
        .create(true)
        .append(true)
        .open(base.join("host.stderr"))
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(&host_bin);
    scrub_inherited_host_env(&mut command);
    command
        .env("GOAT2_DATA_DIR", base.join("data"))
        .env("GOAT2_HOST_PORT", "0")
        .env("GOAT2_HOST_TOKEN", &token)
        // A standalone replay has no Hub. Automatic Pool enrollment can create the
        // main bot after cards_caught_up, making it look like a stray scenario thread.
        .env("GOAT2_CONTROL_PLANE", "off")
        .env("GOAT2_ENGINE", "codex")
        .env("GOAT2_CODEX_BIN", &fake)
        .env("GOAT2_PARITY_FAKE_DIR", base.join("fake"))
        .env("GOAT2_PARITY_FAKE_HOLD", "1")
        .envs(terminal_isolation(base));
    // Absent: the host's own default (7 days), whatever this process's environment says.
    match auto_settle_after {
        Some(after) => command.env("GOAT2_AUTO_SETTLE_AFTER_SECS", after.env_value()),
        None => command.env_remove("GOAT2_AUTO_SETTLE_AFTER_SECS"),
    };
    // Without a recording no engine turn may start; a fake that is started anyway fails.
    // An ACP recording goes to the replay agent, which the host runs as that flavor's
    // program; the fake codex then has none (it still answers title jobs).
    let none = base.join("no-recording.ndjson");
    let (codex_transcript, acp_transcript) = match engine {
        Engine::Codex => (transcript.map_or(none.clone(), Path::to_path_buf), none),
        Engine::Acp { .. } | Engine::Claude | Engine::Pi => {
            (none.clone(), transcript.map_or(none, Path::to_path_buf))
        }
    };
    command
        .env("GOAT2_PARITY_FAKE_TRANSCRIPT", codex_transcript)
        .env("GOAT2_PARITY_ACP_TRANSCRIPT", acp_transcript)
        .env("GOAT2_PARITY_ACP_DIR", base.join("acp"));
    // The recording's flavor runs the replay agent, never a real CLI found on PATH. GOAT
    // hands an agent without HTTP MCP its stdio MCP bridge (goat2-engine-acp mcp.rs
    // `mcp_servers_for`), as the app does from beside goat2-host: the replay agent never runs
    // it, so the path only has to be stable for a recording to name it.
    if let Some(flavor) = acp {
        command
            .env(flavor.bin_env(), &fake_acp)
            .env("GOAT2_PARITY_ACP_FLAVOR", flavor.instance_id())
            .env("GOAT2_ACP_MCP_BRIDGE", base.join("acp").join(ACP_BRIDGE));
    }
    // A Claude recording: the replay CLI is the host's Claude program (GOAT2_CLAUDE_BIN).
    if claude {
        command.env("GOAT2_CLAUDE_BIN", &fake_claude);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
        .map_err(|e| format!("spawn {}: {e}", host_bin.display()))?;
    let mut line = String::new();
    BufReader::new(child.stdout.take().ok_or("no host stdout")?)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let ready: Value =
        serde_json::from_str(line.trim()).map_err(|e| format!("host ready line {line:?}: {e}"))?;
    let url = ready["wsUrl"].as_str().ok_or("ready line has no wsUrl")?;
    let addr = url
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .filter(|addr| !addr.is_empty())
        .ok_or_else(|| format!("ready line wsUrl {url:?} has no address"))?
        .to_owned();
    let (ws, _) =
        tungstenite::connect(format!("{url}?token={token}")).map_err(|e| e.to_string())?;
    if let MaybeTlsStream::Plain(stream) = ws.get_ref() {
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|e| e.to_string())?;
    }
    Ok(Host { child, ws, addr })
}

/// Every claim the recording needs (crate::fake_codex::claim_count) must have reported and
/// consumed its significant requests; a recorded thread GOAT 2 never opened is a mismatch.
fn fake_reports(dir: &Path, expected: usize) -> StreamReport {
    let mut report = StreamReport {
        consumed_all: false,
        outbound_checked: 0,
        outbound_mismatches: Vec::new(),
    };
    let mut found = false;
    let mut all = true;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("report-") && name.ends_with(".json")) {
            continue;
        }
        let Ok(r) = std::fs::read(entry.path())
            .map_err(|_| ())
            .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|_| ()))
        else {
            report
                .outbound_mismatches
                .push(format!("unreadable fake report {name}"));
            all = false;
            continue;
        };
        found = true;
        all &= r["significantConsumed"] == r["significantTotal"];
        report.outbound_checked += r["outboundChecked"].as_u64().unwrap_or(0) as u32;
        for m in r["mismatches"].as_array().into_iter().flatten() {
            report
                .outbound_mismatches
                .push(format!("{name}: {}", m.as_str().unwrap_or_default()));
        }
    }
    if !found {
        report
            .outbound_mismatches
            .push("the fake engine never started (no session reached the engine)".into());
    } else {
        for claim in 0..expected {
            if !dir.join(format!("report-{claim}.json")).is_file() {
                report.outbound_mismatches.push(format!(
                    "recorded thread session {claim} was never opened by GOAT 2"
                ));
            }
        }
        if dir.join(format!("report-{expected}.json")).is_file() {
            report
                .outbound_mismatches
                .push("more engine sessions than the recording has".into());
        }
    }
    report.consumed_all = found && all && report.outbound_mismatches.is_empty();
    report
}

fn trace(
    scenario: &LoadedScenario,
    outcome: Outcome,
    events: Vec<TraceEvent>,
    streams: BTreeMap<String, StreamReport>,
    incomplete: bool,
) -> ObservedTrace {
    ObservedTrace {
        v: 1,
        target: "goat2".into(),
        scenario: scenario.scenario.name.clone(),
        outcome,
        events: events
            .into_iter()
            .enumerate()
            .map(|(i, event)| ObservedEvent {
                seq: i as u64 + 1,
                event,
            })
            .collect(),
        streams,
        incomplete,
    }
}

mod run;
pub use run::{main_with_args, run, run_for, unsupported};

#[cfg(test)]
mod tests {
    use super::*;

    /// r13: a recorded thread session GOAT 2 never opened leaves the stream unconsumed.
    #[test]
    fn a_missing_claim_report_is_a_mismatch() {
        let dir = std::env::temp_dir().join(format!("goat2-parity-reports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
        dir.join("report-0.json"),
        r#"{"consumed":3,"significantTotal":2,"significantConsumed":2,"outboundChecked":5,"mismatches":[],"synthesized":[]}"#,
    )
    .unwrap();
        let one = fake_reports(&dir, 1);
        let two = fake_reports(&dir, 2);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(one.consumed_all, "{one:?}");
        assert!(!two.consumed_all);
        assert!(
            two.outbound_mismatches
                .iter()
                .any(|m| m.contains("session 1 was never opened"))
        );
    }

    /// Every host the runner starts points the terminal core's socket, state and program
    /// into the run's folder, so nothing reaches this machine's own core.
    #[test]
    fn hosts_get_an_isolated_terminal_core() {
        let base = Path::new("/scratch/run");
        let env: BTreeMap<_, _> = terminal_isolation(base).into_iter().collect();
        for name in ["HC_SOCKET", "XDG_STATE_HOME", "GOAT2_HC_BIN"] {
            assert!(env[name].starts_with(base), "{name}: {:?}", env[name]);
        }
        assert_eq!(env["HC_SESSION"], PathBuf::from("goat2-parity"));
    }

    /// The run's `hc` stand-in fails like a missing core and leaves a mark the run reads back,
    /// naming the step it followed; without a run of it there is no mark.
    #[cfg(unix)]
    #[test]
    fn the_hc_sentinel_records_a_core_contact() {
        let base = std::env::temp_dir().join(format!("goat2-parity-sentinel-{}", token()));
        std::fs::create_dir_all(base.join("hc")).unwrap();
        install_core_sentinel(&base).unwrap();
        assert_eq!(core_contact(&base, Some("open_wide")), None);
        let env: BTreeMap<_, _> = terminal_isolation(&base).into_iter().collect();
        let status = std::process::Command::new(&env["GOAT2_HC_BIN"])
            .args(["server", "start"])
            .status()
            .unwrap();
        let contact = core_contact(&base, Some("open_wide"));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(status.code(), Some(1));
        let contact = contact.expect("a contact");
        assert!(contact.starts_with("open_wide: "), "{contact}");
        assert!(contact.contains("server start"), "{contact}");
    }

    /// A card of a thread the scenario never named (a start the host refused but still made,
    /// say) fails the run; the host's own threads from before the first step and the
    /// scenario's started threads do not.
    #[test]
    fn a_thread_the_scenario_cannot_name_is_an_error() {
        let card = |id: &str, seq: u64| serde_json::json!({"id": id, "appliedSeq": 1, "cardSeq": seq, "openAsks": 0, "openResends": 0});
        let mut session = Session::default();
        session.card(&card("bot-home", 1));
        session.cards_caught_up = true;
        session
            .threads
            .insert("main".into(), ThreadId::from("thr-main"));
        session
            .threads
            .insert("gone".into(), ThreadId::from("parity-absent-gone"));
        session.card(&card("thr-main", 2));
        assert_eq!(session.stray_threads(), None);
        session.card(&card("thr-refused", 3));
        let failure = session
            .stray_threads()
            .expect("a stray thread fails the run");
        assert!(failure.contains("thr-refused"), "{failure}");
        assert!(
            !failure.contains("bot-home") && !failure.contains("thr-main"),
            "{failure}"
        );
    }
}
