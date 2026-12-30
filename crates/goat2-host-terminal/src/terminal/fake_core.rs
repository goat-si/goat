//! A small stand-in for herdr-core speaking its plain hello and framed mode, for the terminal tests.
//! It returns every terminal from `terminal.list` whatever the label filter, so the tests prove the host
//! filters by its own labels.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::mpsc;

use super::frame;

// The path also holds for a test that takes this file in by path.
#[path = "fake_core/programs.rs"]
mod programs;

struct FakeState {
    terminals: Vec<Value>,
    next: u32,
    /// address -> (connection writer, channel)
    streams: Vec<(String, mpsc::UnboundedSender<Vec<u8>>, u32)>,
    /// event subscriptions: (connection writer, channel)
    event_streams: Vec<(mpsc::UnboundedSender<Vec<u8>>, u32)>,
    /// Version string reported in the `hello` reply (`"fake"` by default).
    hello_version: Option<String>,
    /// When set and readable, the `hello` version is read from this file on every connection (a
    /// fake `hc server restart` writes the next core's version there).
    version_file: Option<PathBuf>,
    /// Bumped by [FakeCore::drop_clients]: every open connection ends (the core restarted).
    kick: Arc<tokio::sync::watch::Sender<u64>>,
    /// The version each `hello` reported, in connection order.
    hellos: Vec<Option<String>>,
    /// Never answer `server.status` (a core that hangs).
    hang_status: bool,
    /// Answer `server.status` with this result instead of the computed one.
    status_result: Option<Value>,
    /// `terminal.list` answers with this instead of the terminals (a malformed list).
    list_result: Option<Value>,
    /// Refuse `terminal.attach` as the real core does while a kept terminal waits for its new shell.
    refuse_attach: bool,
    refuse_next: usize,
    modern: bool,
    decline_notifications: bool,
    refuse_hellos: usize,
    log: Vec<String>,
    tui_runs: Vec<TuiRun>,
    /// The `env` of every `terminal.run`, in call order.
    run_envs: Vec<Value>,
    /// Answer every `terminal.run` with an error (a core that cannot start a program).
    fail_runs: bool,
    /// Every `terminal.run` starts its program and answers with an error all the same.
    lose_runs: bool,
    /// Answer every `terminal.run` with hc 0.1.22's holder build mismatch while this file is
    /// missing (a core whose `hc` file an update replaced; the fake `hc server restart` makes it).
    holder_mismatch_until: Option<PathBuf>,
    /// How many `terminal.list` calls were answered.
    lists: Arc<tokio::sync::watch::Sender<usize>>,
    /// Holds the reply to the next `terminal.get`: tells the first sender once it is held and sends
    /// the reply when the second is fired, so a test can order two callers exactly.
    hold_get: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    /// The same for the next `terminal.kill` (the kill is applied when it arrives; only its reply
    /// waits), so a test can let time pass between a kill that landed and what follows it.
    hold_kill: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    /// The same for the next `terminal.read`.
    hold_read: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    /// What `terminal.read` answers.
    read_result: Option<Value>,
    /// Set when `terminal.run` starts real programs: the folder for their output.
    programs: Option<PathBuf>,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            terminals: Vec::new(),
            next: 0,
            streams: Vec::new(),
            event_streams: Vec::new(),
            hello_version: None,
            version_file: None,
            kick: Arc::new(tokio::sync::watch::channel(0).0),
            hellos: Vec::new(),
            hang_status: false,
            status_result: None,
            list_result: None,
            refuse_attach: false,
            refuse_next: 0,
            modern: false,
            decline_notifications: false,
            refuse_hellos: 0,
            log: Vec::new(),
            tui_runs: Vec::new(),
            run_envs: Vec::new(),
            fail_runs: false,
            lose_runs: false,
            holder_mismatch_until: None,
            lists: Arc::new(tokio::sync::watch::channel(0).0),
            hold_get: None,
            hold_kill: None,
            hold_read: None,
            read_result: None,
            programs: None,
        }
    }
}

fn lock_state(state: &Mutex<FakeState>) -> std::sync::MutexGuard<'_, FakeState> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Clone)]
pub struct TuiRun {
    pub params: Value,
    /// The CLI's arguments after its program, as the launcher receives them.
    pub args: Vec<OsString>,
    pub env: std::collections::BTreeMap<OsString, OsString>,
}

pub struct FakeCore {
    pub socket: PathBuf,
    state: Arc<Mutex<FakeState>>,
    /// Notified when a client connection ends.
    pub ended: Arc<tokio::sync::Notify>,
    _dir: tempfile::TempDir,
}

pub fn record(address: &str, labels: Value, state: &str) -> Value {
    json!({"address": address, "labels": labels, "argv": ["/bin/zsh", "-l"], "cwd": "/tmp", "state": state,
        "created_ms": 1, "screen": "exact", "cols": 80, "rows": 24, "title": ""})
}

impl FakeCore {
    pub async fn start(preload: Vec<Value>) -> Self {
        Self::start_with_version(preload, Some("fake".to_owned())).await
    }

    pub async fn start_with_version(preload: Vec<Value>, hello_version: Option<String>) -> Self {
        Self::try_start_with_version(preload, hello_version)
            .await
            .expect("start fake herdr-core")
    }

    pub async fn try_start_with_version(
        preload: Vec<Value>,
        hello_version: Option<String>,
    ) -> std::io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("c.sock");
        let listener = UnixListener::bind(&socket)?;
        let state = Arc::new(Mutex::new(FakeState {
            next: preload.len() as u32 + 1,
            terminals: preload,
            hello_version,
            ..Default::default()
        }));
        let shared = state.clone();
        let ended = Arc::new(tokio::sync::Notify::new());
        let ended_tx = ended.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (shared, ended) = (shared.clone(), ended_tx.clone());
                tokio::spawn(async move {
                    serve(stream, shared.clone()).await;
                    lock_state(&shared).log.push("eof".into());
                    ended.notify_one();
                });
            }
        });
        Ok(Self {
            socket,
            state,
            ended,
            _dir: dir,
        })
    }

    pub fn log(&self) -> Vec<String> {
        self.locked().log.clone()
    }

    pub fn tui_runs(&self) -> Vec<TuiRun> {
        self.locked().tui_runs.clone()
    }

    /// The `env` each `terminal.run` asked for, in call order.
    pub fn run_envs(&self) -> Vec<Value> {
        self.locked().run_envs.clone()
    }

    /// From now on every `terminal.run` fails.
    pub fn fail_runs(&self) {
        self.locked().fail_runs = true;
    }

    /// Whether every `terminal.run` from now on starts its program but answers with an error, as when the answer is lost.
    pub fn lose_runs(&self, lose: bool) {
        self.locked().lose_runs = lose;
    }

    /// Every `terminal.run` fails as hc 0.1.22 does when its `hc` file was replaced under it
    /// (`runtime/holders.rs` `take_over`), until `path` exists.
    pub fn refuse_holders_until(&self, path: PathBuf) {
        self.locked().holder_mismatch_until = Some(path);
    }

    /// From now on `hello` reports the trimmed contents of `path` as the core's version (the
    /// configured version while the file is missing or empty).
    pub fn set_version_file(&self, path: PathBuf) {
        self.locked().version_file = Some(path);
    }

    /// The version each `hello` reported, in connection order.
    pub fn hellos(&self) -> Vec<Option<String>> {
        self.locked().hellos.clone()
    }

    /// From now on `server.status` gets no reply.
    pub fn hang_status(&self) {
        self.locked().hang_status = true;
    }

    /// From now on `server.status` answers with `result`.
    pub fn status_result(&self, result: Value) {
        self.locked().status_result = Some(result);
    }

    /// From now on `terminal.list` answers with `result`, or with the terminals again.
    pub fn list_result(&self, result: Option<Value>) {
        self.locked().list_result = result;
    }

    /// Ends every open connection, as a core that stops or restarts does.
    pub fn drop_clients(&self) {
        let mut st = self.locked();
        st.streams.clear();
        st.event_streams.clear();
        st.kick.send_modify(|n| *n += 1);
    }

    /// The count of answered `terminal.list` calls; each answer is fixed when it is counted.
    pub fn lists(&self) -> tokio::sync::watch::Receiver<usize> {
        self.locked().lists.subscribe()
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, FakeState> {
        lock_state(&self.state)
    }

    pub fn refuse_next_hellos(&self, count: usize) {
        self.locked().refuse_hellos = count;
    }

    pub fn decline_resize_notifications(&self) {
        self.locked().decline_notifications = true;
    }

    pub fn enable_size_control(&self) {
        self.locked().modern = true;
    }

    pub fn refuse_next_attaches(&self, count: usize) {
        self.locked().refuse_next = count;
    }

    pub fn emit_frame(&self, address: &str, kind: u8, bytes: &[u8]) {
        for (a, out, channel) in &self.locked().streams {
            if a == address {
                let _ = out.send(frame::encode(*channel, kind, bytes));
            }
        }
    }

    /// Program output on every attach of `address`.
    pub fn emit(&self, address: &str, bytes: &[u8]) {
        self.emit_frame(address, frame::DATA, bytes);
    }

    /// Emits a `herdr-core` `status` event on subscribed event streams for `address`.
    pub fn emit_status_event(&self, address: &str, data: Value) {
        let st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let event = json!({
            "jsonrpc": "2.0",
            "method": "event",
            "params": {"seq": 3, "type": "status", "terminal": address, "data": data}
        });
        let mut line = event.to_string().into_bytes();
        line.push(b'\n');
        for (out, channel) in &st.event_streams {
            let _ = out.send(frame::encode(*channel, frame::DATA, &line));
        }
    }

    /// Another client of the core (a second host, `hc attach`) resized the terminal: the core tells
    /// every attach that asked for resize notifications.
    pub fn resized_elsewhere(&self, address: &str, cols: u16, rows: u16) {
        for (a, out, channel) in &self.locked().streams {
            if a == address {
                let _ = out.send(frame::encode(
                    *channel,
                    frame::RESIZE,
                    &frame::resize_payload(cols, rows),
                ));
            }
        }
    }

    /// Someone (a person with `hc label`) changes a terminal's labels: the core tells subscribers.
    pub fn relabel(&self, address: &str, labels: Value) {
        let mut st = self.locked();
        if let Some(t) = st.terminals.iter_mut().find(|t| t["address"] == address) {
            t["labels"] = labels.clone();
        }
        let event = json!({"jsonrpc": "2.0", "method": "event",
            "params": {"seq": 2, "type": "labels", "terminal": address, "data": {"labels": labels}}});
        let mut line = event.to_string().into_bytes();
        line.push(b'\n');
        for (out, channel) in &st.event_streams {
            // Split the line in two frames: the client must reassemble lines.
            let _ = out.send(frame::encode(*channel, frame::DATA, &line[..10]));
            let _ = out.send(frame::encode(*channel, frame::DATA, &line[10..]));
        }
    }

    pub fn refuse_attach(&self, refuse: bool) {
        self.locked().refuse_attach = refuse;
    }

    /// Holds the reply to the next `terminal.get` (answered from the state at the time it arrived):
    /// the first receiver fires once it is held, the reply goes out when the returned sender is fired.
    pub fn hold_next_get(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (held_tx, held_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        self.locked().hold_get = Some((held_tx, release_rx));
        (held_rx, release_tx)
    }

    /// Holds the reply to the next `terminal.kill` (applied when it arrives), as [Self::hold_next_get].
    pub fn hold_next_kill(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (held_tx, held_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        self.locked().hold_kill = Some((held_tx, release_rx));
        (held_rx, release_tx)
    }

    /// Holds the reply to the next `terminal.read`, as [Self::hold_next_get].
    pub fn hold_next_read(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (held_tx, held_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        self.locked().hold_read = Some((held_tx, release_rx));
        (held_rx, release_tx)
    }

    /// What `terminal.read` answers from now on (a screen reading `screen` before).
    pub fn set_read_result(&self, result: Value) {
        self.locked().read_result = Some(result);
    }

    /// The first process of a terminal. The fake core starts none of its own.
    pub fn set_pid(&self, address: &str, pid: u32) {
        let mut st = self.locked();
        for terminal in &mut st.terminals {
            if terminal["address"] == address {
                terminal["pid"] = json!(pid);
            }
        }
    }

    /// The core gives up on a terminal (keep turned off while it waited for a new shell).
    pub fn finish(&self, address: &str, reason: &str, exit_code: Option<i32>) {
        let mut st = self.locked();
        if let Some(t) = st.terminals.iter_mut().find(|t| t["address"] == address) {
            t["state"] = json!("finished");
            t["reason"] = json!(reason);
            t["exit_code"] = json!(exit_code);
        }
    }

    /// A terminal event for subscribers (`restarted`, ...).
    pub fn event(&self, kind: &str, address: &str) {
        self.event_with(kind, address, json!({}));
    }

    pub fn event_with(&self, kind: &str, address: &str, data: Value) {
        let st = self.locked();
        let event = json!({"jsonrpc": "2.0", "method": "event",
            "params": {"seq": 3, "type": kind, "terminal": address, "data": data}});
        let mut line = event.to_string().into_bytes();
        line.push(b'\n');
        for (out, channel) in &st.event_streams {
            let _ = out.send(frame::encode(*channel, frame::DATA, &line));
        }
    }

    /// The core closes every attach of a terminal that stays live (a kept terminal lost its program
    /// and gets a new shell, herdr-core runtime.rs "Loss closes existing attach streams").
    pub fn close_streams(&self, address: &str, reason: Value) {
        let mut st = self.locked();
        let payload = reason.to_string().into_bytes();
        st.streams.retain(|(a, out, channel)| {
            if a == address {
                let _ = out.send(frame::encode(*channel, frame::CLOSE, &payload));
                false
            } else {
                true
            }
        });
    }
}

fn error(id: &Value, kind: &str, message: String) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": message, "data": {"kind": kind, "hint": "fake"}}})
}

async fn serve(stream: tokio::net::UnixStream, state: Arc<Mutex<FakeState>>) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let mut kick = lock_state(&state).kick.subscribe();
    let mut line = String::new();
    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
        return;
    }
    let Ok(hello) = serde_json::from_str::<Value>(&line) else {
        return;
    };
    let mut result = json!({"framed": true, "generation": 1,
        "core": {"id": "x", "name": "fake"}, "methods": ["events.subscribe","terminal.get","terminal.list","terminal.attach","terminal.run","terminal.kill","terminal.rm","terminal.read"], "features": ["framed"]});
    {
        let mut st = lock_state(&state);
        let from_file = st
            .version_file
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        if st.refuse_hellos > 0 {
            st.refuse_hellos -= 1;
            return;
        }
        let version = from_file.or_else(|| st.hello_version.clone());
        if st.modern {
            result["features"] = json!(["framed", "size_control", "automatic_input"]);
        }
        st.hellos.push(version.clone());
        if let Some(version) = version {
            result["version"] = json!(version);
        }
    }
    let reply = json!({"jsonrpc": "2.0", "id": hello["id"], "result": result});
    if write
        .write_all(format!("{reply}\n").as_bytes())
        .await
        .is_err()
    {
        return;
    }
    let (out, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let mut writer_kick = kick.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                bytes = out_rx.recv() => match bytes {
                    Some(bytes) if write.write_all(&bytes).await.is_ok() => {}
                    _ => break,
                },
                _ = writer_kick.changed() => break,
            }
        }
    });
    let mut channels: HashMap<u32, String> = HashMap::new();
    let mut next_channel = 1u32;
    loop {
        let f = tokio::select! {
            f = frame::read_frame(&mut reader) => match f {
                Ok(Some(f)) => f,
                _ => break,
            },
            _ = kick.changed() => break,
        };
        if f.channel != 0 {
            let address = channels.get(&f.channel).cloned().unwrap_or_default();
            let mut st = lock_state(&state);
            match f.kind {
                frame::AUTOMATIC_INPUT => st.log.push(format!(
                    "automatic input {address} {}",
                    String::from_utf8_lossy(&f.payload)
                )),
                frame::DATA => {
                    st.log.push(format!(
                        "input {address} {}",
                        String::from_utf8_lossy(&f.payload)
                    ));
                    let mut echo = b"echo:".to_vec();
                    echo.extend(&f.payload);
                    let _ = out.send(frame::encode(f.channel, frame::DATA, &echo));
                }
                frame::RESIZE => {
                    if let Some((c, r)) = frame::parse_resize(&f.payload) {
                        st.log.push(format!("resize {address} {c}x{r}"));
                    }
                }
                frame::CREDIT if address.is_empty() => st.log.push("credit events".into()),
                frame::CREDIT => st.log.push(format!("credit {address}")),
                _ => {}
            }
            continue;
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&f.payload) else {
            break;
        };
        let id = msg["id"].clone();
        let params = &msg["params"];
        let method = msg["method"].as_str().unwrap_or_default();
        // hc refuses a run it has no holder for before anything starts, so the launcher never
        // reaches the relay.
        let refused_holder = method == "terminal.run"
            && lock_state(&state)
                .holder_mismatch_until
                .as_ref()
                .is_some_and(|path| !path.exists());
        let tui_run: Result<Option<TuiRun>, String> = if method == "terminal.run"
            && !refused_holder
            && let Some(path) = params["env"][super::tui::LAUNCH_SOCKET].as_str()
        {
            match tokio::net::UnixStream::connect(path).await {
                Ok(mut stream) => {
                    let mut bytes = Vec::new();
                    match stream.read_to_end(&mut bytes).await {
                        Ok(_) => match serde_json::from_slice::<super::tui::Payload>(&bytes) {
                            Ok(payload) => Ok(Some(TuiRun {
                                params: params.clone(),
                                args: payload.args,
                                env: payload.env.into_iter().collect(),
                            })),
                            Err(err) => Err(format!("invalid tui launch payload: {err}")),
                        },
                        Err(err) => Err(format!("read tui launch socket failed: {err}")),
                    }
                }
                Err(err) => Err(format!("connect tui launch socket failed: {err}")),
            }
        } else {
            Ok(None)
        };
        let mut after: Option<Vec<u8>> = None;
        let reply = {
            let mut st = lock_state(&state);
            let find =
                |st: &FakeState, a: &str| st.terminals.iter().position(|t| t["address"] == a);
            match method {
                "terminal.run" if st.fail_runs => {
                    st.log.push("run refused".into());
                    error(&id, "spawn_failed", "cannot start".into())
                }
                "terminal.run" if refused_holder => {
                    st.log.push("run refused: holder build".into());
                    error(
                        &id,
                        "unavailable",
                        "no holder: holder build 16777229:119302848:1796800051:6563712 / login None \
                         is not current for core build 16777229:108570864:1796600365:6563712 / login None \
                         (draining=false)"
                            .into(),
                    )
                }
                "terminal.run" => match tui_run {
                    Err(msg) => {
                        st.log.push(format!("run failed: {msg}"));
                        error(&id, "internal", msg)
                    }
                    Ok(tui_run) => {
                        st.tui_runs.extend(tui_run);
                        st.run_envs.push(params["env"].clone());
                        let address = format!("t{}", st.next);
                        st.next += 1;
                        st.log.push(format!("run {address}"));
                        let mut r = record(&address, params["labels"].clone(), "live");
                        if params["argv"]
                            .as_array()
                            .is_some_and(|argv| !argv.is_empty())
                        {
                            r["argv"] = params["argv"].clone();
                        }
                        r["cwd"] = params["cwd"].clone();
                        r["cols"] = params["size"]["cols"].clone();
                        r["rows"] = params["size"]["rows"].clone();
                        if let Some(dir) = st.programs.clone() {
                            match programs::start(&state, &dir, &address, params) {
                                Ok(pid) => r["pid"] = json!(pid),
                                Err(error) => r["reason"] = json!(error.to_string()),
                            }
                        }
                        st.terminals.push(r.clone());
                        if st.lose_runs {
                            error(&id, "internal", "the answer was lost".into())
                        } else {
                            json!({"jsonrpc": "2.0", "id": id, "result": r})
                        }
                    }
                },
                "terminal.list" if st.list_result.is_some() => {
                    json!({"jsonrpc": "2.0", "id": id, "result": st.list_result.clone()})
                }
                "terminal.list" => {
                    st.log.push("list".into());
                    st.lists.send_modify(|n| *n += 1);
                    json!({"jsonrpc": "2.0", "id": id, "result": {"terminals": st.terminals, "hidden_finished": 0, "machines": []}})
                }
                // hc 0.1.22 `server.status`: `live` counts live terminals, `holders` the processes
                // that keep programs across core restarts.
                "server.status" => {
                    st.log.push("status".into());
                    let live = st.terminals.iter().filter(|t| t["state"] == "live").count();
                    let result = st.status_result.clone().unwrap_or_else(|| {
                        json!({"core": {"id": "x", "name": "fake"}, "live": live,
                            "finished": st.terminals.len() - live, "holders": [], "holder": null,
                            "version": st.hello_version})
                    });
                    json!({"jsonrpc": "2.0", "id": id, "result": result})
                }
                "events.subscribe" => {
                    let channel = next_channel;
                    next_channel += 1;
                    st.event_streams.push((out.clone(), channel));
                    json!({"jsonrpc": "2.0", "id": id, "result": {"channel": channel, "seq": 1, "terminals": []}})
                }
                "terminal.read" => {
                    st.log.push(format!(
                        "read {} lines={}",
                        params["terminal"].as_str().unwrap_or_default(),
                        params["lines"]
                    ));
                    let real = (st.programs.as_ref()).map(|dir| {
                        programs::output(dir, params["terminal"].as_str().unwrap_or_default())
                    });
                    let result = st.read_result.clone().or(real).unwrap_or_else(
                        || json!({"text": "screen", "complete": true, "how": "screen"}),
                    );
                    json!({"jsonrpc": "2.0", "id": id, "result": result})
                }
                "terminal.get" | "terminal.attach" | "terminal.kill" | "terminal.rm" => {
                    let a = params["terminal"].as_str().unwrap_or_default().to_string();
                    match find(&st, &a) {
                        None => error(&id, "not_found", format!("no terminal {a}")),
                        Some(i) => {
                            match method {
                                "terminal.get" => {
                                    json!({"jsonrpc": "2.0", "id": id, "result": st.terminals[i]})
                                }
                                // hc 0.1.22 `terminal.rm`: "Remove a finished terminal", refused while live.
                                "terminal.rm" if st.terminals[i]["state"] == "live" => {
                                    st.log.push(format!("rm refused {a}"));
                                    error(&id, "live", format!("{a} is live"))
                                }
                                "terminal.rm" => {
                                    st.log.push(format!("rm {a}"));
                                    st.terminals.remove(i);
                                    json!({"jsonrpc": "2.0", "id": id, "result": {"removed": a}})
                                }
                                "terminal.attach" if st.refuse_attach || st.refuse_next > 0 => {
                                    st.refuse_next = st.refuse_next.saturating_sub(1);
                                    st.log.push(format!("attach refused {a}"));
                                    error(
                                        &id,
                                        "unavailable",
                                        format!("{a} is lost, waiting for its new shell"),
                                    )
                                }
                                "terminal.attach" => {
                                    let channel = next_channel;
                                    next_channel += 1;
                                    channels.insert(channel, a.clone());
                                    st.log.push(format!(
                                        "attach {a} {}x{}{}",
                                        params["cols"],
                                        params["rows"],
                                        if params["resize_notifications"] == true {
                                            ""
                                        } else {
                                            " (no resize notifications)"
                                        }
                                    ));
                                    if params["size_control"] == true {
                                        st.log.push(format!("size_control {a}"));
                                    }
                                    st.streams.push((a.clone(), out.clone(), channel));
                                    after = Some(frame::encode(
                                        channel,
                                        frame::DATA,
                                        format!("PAINT {a}\r\n").as_bytes(),
                                    ));
                                    json!({"jsonrpc": "2.0", "id": id, "result": {"channel": channel, "terminal": st.terminals[i],
                                    "resize_notifications": !st.decline_notifications && params["resize_notifications"] == true,
                                    "size_control": st.modern && params["size_control"] == true, "automatic_input": st.modern}})
                                }
                                _ => {
                                    st.log.push(format!("kill {a}"));
                                    if st.programs.is_some() {
                                        programs::kill(&st.terminals[i]);
                                    }
                                    st.terminals[i]["state"] = json!("finished");
                                    let close = json!({"reason": "killed", "exit_code": null, "signal": null})
                                        .to_string()
                                        .into_bytes();
                                    for (sa, so, ch) in &st.streams {
                                        if *sa == a {
                                            let _ =
                                                so.send(frame::encode(*ch, frame::CLOSE, &close));
                                        }
                                    }
                                    json!({"jsonrpc": "2.0", "id": id, "result": st.terminals[i]})
                                }
                            }
                        }
                    }
                }
                other => error(&id, "usage", format!("fake core has no {other}")),
            }
        };
        let hold = match method {
            "terminal.get" => lock_state(&state).hold_get.take(),
            "terminal.kill" => lock_state(&state).hold_kill.take(),
            "terminal.read" => lock_state(&state).hold_read.take(),
            "server.status" if lock_state(&state).hang_status => continue,
            _ => None,
        };
        if let Some((held, release)) = hold {
            let out = out.clone();
            tokio::spawn(async move {
                let _ = held.send(());
                let _ = release.await;
                let _ = out.send(frame::encode(0, frame::DATA, reply.to_string().as_bytes()));
            });
            continue;
        }
        let _ = out.send(frame::encode(0, frame::DATA, reply.to_string().as_bytes()));
        if let Some(bytes) = after {
            let _ = out.send(bytes);
        }
    }
}
