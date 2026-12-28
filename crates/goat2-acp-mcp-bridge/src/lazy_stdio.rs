//! `lazy-stdio`: starts a user-configured stdio MCP server only when a session first needs it and stops it after an
//! idle window (PERF-P0-09, docs/design/devlog/2026-12-08-perf-p0-09-mcp-lazy-spawn.md).
//!
//! The provider launches this proxy where it launched the server before (one proxy per session and server; nothing is
//! shared). The proxy answers `initialize` and the first page of `tools/list` from a schema cache the host names,
//! starts the real server on the first other request (replaying the client's own `initialize`), and stops the
//! server's whole process group after [LazyStdioConfig::idle] with nothing in flight. It never logs message content.
//!
//! Each server runs in a process group led by a small reaper (`lazy-reaper`) that starts first and holds the read end
//! of a pipe only the proxy writes: when the proxy dies for any reason (SIGKILL included) the pipe closes and the
//! reaper stops the group, so no server outlives its session.
//!
//! Both directions are written by their own tasks; the event loop never waits on a pipe. When a peer stops reading,
//! the loop stops reading the other side (backpressure) but keeps serving timers and shutdown.

#![cfg(unix)]

use crate::tool_catalog::{self, DescribeCall, Shortened};
use crate::tool_preflight::{self, ToolIndex};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    ffi::OsString,
    future::Future,
    io,
    os::fd::{FromRawFd, OwnedFd},
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{
        AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufReader,
    },
    process::{Child, Command},
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc},
    time::Instant,
};

/// Idle window after which a server with nothing in flight is stopped (`MCP_LAZY_IDLE_RECLAIM_SECS` on the host).
pub const DEFAULT_IDLE: Duration = Duration::from_secs(120);
/// A server must answer `initialize` (replayed or the client's own) within this time.
pub const DEFAULT_START_TIMEOUT: Duration = Duration::from_secs(60);
/// Time between SIGTERM and SIGKILL when a server's process group is stopped.
pub const DEFAULT_STOP_GRACE: Duration = Duration::from_secs(3);
/// A cancelled request still protects its server from reclaim for this long, or until it is answered.
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(30);
/// First wait after a failed start or crash; doubles per failure up to [DEFAULT_BACKOFF_MAX].
pub const DEFAULT_BACKOFF_BASE: Duration = Duration::from_secs(1);
pub const DEFAULT_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Maximum crashes allowed within [DEFAULT_CRASH_WINDOW] before quarantining the server fail-closed.
pub const DEFAULT_MAX_CRASHES_IN_WINDOW: usize = 5;
/// Rolling crash window (10 minutes) for the fail-closed quarantine cap.
pub const DEFAULT_CRASH_WINDOW: Duration = Duration::from_secs(600);
/// A server that ran this long before it crashed starts its backoff from the base again.
const BACKOFF_RESET_AFTER: Duration = Duration::from_secs(60);
/// The reaper must report that it is ready within this time.
const REAPER_READY_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Bytes waiting for one side before the loop stops reading the other side.
const MAX_PENDING_BYTES: usize = 32 * 1024 * 1024;
/// Lines a reader may hand to the loop ahead of it; their bytes also count against [MAX_PENDING_BYTES].
/// How long queued replies may take to reach the client when the proxy exits.
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const READ_AHEAD_LINES: usize = 4;
/// Messages waiting behind a start before the loop stops reading the client.
const MAX_QUEUED_MESSAGES: usize = 1024;
/// Larger cache records are not written (the server is then started eagerly each session).
pub const MAX_CACHE_BYTES: usize = 4 * 1024 * 1024;
const CACHE_VERSION: u64 = 2;
const PROXY_ID_PREFIX: &str = "goat-lazy-proxy:";
const SERVER_ID_PREFIX: &str = "goat-lazy:";
const INTERNAL_ERROR: i64 = -32603;
const INVALID_REQUEST: i64 = -32600;

/// How to run one lazily started server.
#[derive(Debug, Clone)]
pub struct LazyStdioConfig {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub idle: Duration,
    /// Schema cache record (named by the host from a keyed digest of the launch); None = no cache.
    pub cache_path: Option<PathBuf>,
    pub start_timeout: Duration,
    pub stop_grace: Duration,
    pub cancel_grace: Duration,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    /// Maximum crashes inside [Self::crash_window] before quarantining fail-closed (default 5).
    pub max_crashes: usize,
    /// Rolling window for counting crashes toward quarantine (default 600 s).
    pub crash_window: Duration,
    /// Clear any persisted quarantine state for [Self::cache_path] before starting (explicit manual restart).
    pub reset_quarantine: bool,
    /// Configured MCP server name for event spool attribution.
    pub server_name: Option<String>,
    /// Optional bounded NDJSON event spool file (`<dataDir>/cache/mcp-lazy/mcp-events.jsonl`).
    pub events_spool: Option<PathBuf>,
    /// Lists of many tools go to the client in the short form of [crate::tool_catalog].
    pub short_lists: bool,
    /// The reaper command (this binary with `lazy-reaper`); it leads the server's process group.
    pub reaper_program: PathBuf,
    pub reaper_args: Vec<OsString>,
}

impl LazyStdioConfig {
    pub fn new(program: OsString, args: Vec<OsString>, reaper_program: PathBuf) -> Self {
        Self {
            program,
            args,
            idle: DEFAULT_IDLE,
            cache_path: None,
            start_timeout: DEFAULT_START_TIMEOUT,
            stop_grace: DEFAULT_STOP_GRACE,
            cancel_grace: DEFAULT_CANCEL_GRACE,
            backoff_base: DEFAULT_BACKOFF_BASE,
            backoff_max: DEFAULT_BACKOFF_MAX,
            max_crashes: DEFAULT_MAX_CRASHES_IN_WINDOW,
            crash_window: DEFAULT_CRASH_WINDOW,
            reset_quarantine: false,
            server_name: None,
            events_spool: None,
            short_lists: false,
            reaper_program,
            reaper_args: Vec::new(),
        }
    }
}

enum Line {
    Data(Vec<u8>),
    TooLong,
    Eof,
}

/// Reads one newline-terminated line of at most `max` bytes; a longer line is skipped whole.
async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R, max: usize) -> io::Result<Line> {
    let mut buf = Vec::new();
    let mut too_long = false;
    let mut any = false;
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            return Ok(if too_long {
                Line::TooLong
            } else if any {
                Line::Data(buf)
            } else {
                Line::Eof
            });
        }
        any = true;
        let (chunk, used, done) = match avail.iter().position(|b| *b == b'\n') {
            Some(pos) => (&avail[..pos], pos + 1, true),
            None => (avail, avail.len(), false),
        };
        if !too_long {
            if buf.len() + chunk.len() > max {
                too_long = true;
                buf = Vec::new();
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        reader.consume(used);
        if done {
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Data(buf)
            });
        }
    }
}

/// A writer task for one pipe: the loop queues lines and never waits for the peer to read them.
struct Outbox {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    pending: Arc<AtomicUsize>,
}

impl Outbox {
    /// `on_error` runs once if a write fails; the task then drops the writer (closing the pipe).
    fn spawn<W, F>(mut writer: W, drained: Arc<Notify>, on_error: F) -> Self
    where
        W: AsyncWrite + Unpin + Send + 'static,
        F: Future<Output = ()> + Send + 'static,
    {
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let pending = Arc::new(AtomicUsize::new(0));
        let counter = pending.clone();
        tokio::spawn(async move {
            let mut failed = false;
            while let Some(bytes) = rx.recv().await {
                if !failed {
                    failed =
                        writer.write_all(&bytes).await.is_err() || writer.flush().await.is_err();
                    if failed {
                        rx.close();
                    }
                }
                counter.fetch_sub(bytes.len(), Ordering::AcqRel);
                drained.notify_one();
            }
            drop(writer);
            if failed {
                on_error.await;
            }
        });
        Self { tx, pending }
    }

    fn send(&self, msg: &Value) {
        let Ok(mut bytes) = serde_json::to_vec(msg) else {
            return;
        };
        bytes.push(b'\n');
        let len = bytes.len();
        self.pending.fetch_add(len, Ordering::AcqRel);
        if self.tx.send(bytes).is_err() {
            self.pending.fetch_sub(len, Ordering::AcqRel);
        }
    }

    fn pending(&self) -> usize {
        self.pending.load(Ordering::Acquire)
    }
}

fn id_key(id: &Value) -> String {
    id.to_string()
}

fn has_cursor(msg: &Value) -> bool {
    msg.get("params")
        .and_then(|p| p.get("cursor"))
        .is_some_and(|c| !c.is_null())
}

fn protocol_version(v: Option<&Value>) -> Option<&str> {
    v?.get("protocolVersion")?.as_str()
}

/// The schema cache record: the client's `initialize` params, the server's answer and its single-page tool list.
#[derive(Debug, Clone, Default, PartialEq)]
struct Cache {
    params: Option<Value>,
    init: Option<Value>,
    tools: Option<Value>,
}

impl Cache {
    fn load(path: Option<&PathBuf>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let Ok(meta) = std::fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() as usize > MAX_CACHE_BYTES {
            return Self::default();
        }
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            return Self::default();
        };
        if value.get("version").and_then(Value::as_u64) != Some(CACHE_VERSION) {
            return Self::default();
        }
        let params = value
            .get("initializeParams")
            .filter(|v| v.is_object())
            .cloned();
        let init = value
            .get("initializeResult")
            .filter(|v| v.is_object())
            .cloned();
        if params.is_none() || init.is_none() {
            return Self::default();
        }
        let tools = value.get("toolsList").filter(|v| v.is_object()).cloned();
        Self {
            params,
            init,
            tools,
        }
    }

    /// Writes the record atomically with owner-only permissions; a failure only costs the next session a lazy start.
    fn save(&self, path: Option<&PathBuf>) {
        let (Some(path), Some(params), Some(init)) = (path, &self.params, &self.init) else {
            return;
        };
        let record = json!({
            "version": CACHE_VERSION,
            "initializeParams": params,
            "initializeResult": init,
            "toolsList": self.tools,
        });
        let Ok(bytes) = serde_json::to_vec(&record) else {
            return;
        };
        if bytes.len() > MAX_CACHE_BYTES {
            let _ = std::fs::remove_file(path);
            return;
        }
        let Some(dir) = path.parent() else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        let tmp = dir.join(format!(
            ".{}.{}.tmp",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("cache"),
            std::process::id()
        ));
        let written = (|| -> io::Result<()> {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            std::fs::rename(&tmp, path)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn remove(path: Option<&PathBuf>) {
        if let Some(path) = path {
            let _ = std::fs::remove_file(path);
        }
    }
}

struct Inflight {
    tools_first_page: bool,
    /// A tools/list request of the client: its answer may be shortened.
    lists_tools: bool,
    cancelled_at: Option<Instant>,
}

enum Phase {
    /// Replaying the client's `initialize`; requests wait here behind the single start.
    Starting {
        queue: VecDeque<Value>,
        queued_bytes: usize,
    },
    Ready,
}

struct Running {
    generation: u64,
    child: Child,
    stdin: Option<Outbox>,
    pgid: i32,
    reaper: Option<(Child, OwnedFd)>,
    started_at: Instant,
    phase: Phase,
    /// The server must answer `initialize` (replayed, or the client's own) before this.
    handshake_deadline: Option<Instant>,
    /// `notifications/initialized` was sent to this process.
    initialized_sent: bool,
    /// The session used state the server keeps for it (`resources/subscribe`, `logging/setLevel`).
    pinned: bool,
}

enum ChildEvent {
    /// The permit holds the line's bytes against the read budget until the loop has handled it.
    Line(Vec<u8>, OwnedSemaphorePermit),
    Eof,
}

struct Proxy {
    cfg: LazyStdioConfig,
    out: Outbox,
    drained: Arc<Notify>,
    child_tx: mpsc::Sender<(u64, ChildEvent)>,
    child_budget: Arc<Semaphore>,
    running: Option<Running>,
    next_generation: u64,
    client_init: Option<Value>,
    client_initialized: bool,
    /// The `initialize` result the client holds (from the cache or from the server).
    negotiated: Option<Value>,
    pending_client_init: Option<String>,
    cache: Cache,
    served_tools: Option<Value>,
    inflight: HashMap<String, Inflight>,
    /// Open goat_describe_tools calls by the client's request id: the server is asked for its tool list instead.
    describes: HashMap<String, DescribeCall>,
    /// The server has a tool of that name itself, so calls of it are the server's.
    describe_name_taken: bool,
    /// What the server listed, in full.
    tools: ToolIndex,
    /// Server-to-client requests waiting for the client: rewritten id -> original id.
    server_pending: HashMap<String, Value>,
    last_activity: Instant,
    failures: u32,
    crash_timestamps: VecDeque<u64>,
    quarantined: Option<String>,
    retry_at: Option<Instant>,
    poisoned: Option<String>,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn quarantine_state_path(cache_path: Option<&PathBuf>) -> Option<PathBuf> {
    let p = cache_path?;
    let mut os = p.as_os_str().to_os_string();
    os.push(".quarantine.json");
    Some(PathBuf::from(os))
}

fn load_quarantine_state(
    cache_path: Option<&PathBuf>,
    window: Duration,
    reset: bool,
) -> (VecDeque<u64>, Option<String>) {
    let Some(path) = quarantine_state_path(cache_path) else {
        return (VecDeque::new(), None);
    };
    if reset {
        let _ = std::fs::remove_file(&path);
        return (VecDeque::new(), None);
    }
    if !path.exists() {
        return (VecDeque::new(), None);
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return (
            VecDeque::new(),
            Some(
                "McpServerQuarantined: unreadable quarantine state file; manual restart (--reset-quarantine) required."
                    .to_owned(),
            ),
        );
    };
    let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
        return (
            VecDeque::new(),
            Some(
                "McpServerQuarantined: corrupt quarantine state file; manual restart (--reset-quarantine) required."
                    .to_owned(),
            ),
        );
    };
    let now = now_epoch_ms();
    let window_ms = u64::try_from(window.as_millis()).unwrap_or(u64::MAX);
    let mut crashes = VecDeque::new();
    if let Some(arr) = v.get("crashTimestampsMs").and_then(Value::as_array) {
        for ts in arr.iter().filter_map(Value::as_u64) {
            if now.saturating_sub(ts) < window_ms {
                crashes.push_back(ts);
            }
        }
    }
    let quarantined = v
        .get("quarantinedReason")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    (crashes, quarantined)
}

fn save_quarantine_state(
    cache_path: Option<&PathBuf>,
    window: Duration,
    max_crashes: usize,
    crashes: &mut VecDeque<u64>,
    quarantined: &mut Option<String>,
) {
    let Some(path) = quarantine_state_path(cache_path) else {
        return;
    };
    // Merge with any existing on-disk state so a non-quarantined proxy can NEVER erase
    // another concurrent proxy's crashes or established quarantine.
    let (disk_crashes, disk_quarantined) = load_quarantine_state(cache_path, window, false);
    if quarantined.is_none()
        && let Some(reason) = disk_quarantined
    {
        *quarantined = Some(reason);
    }
    let now_ms = now_epoch_ms();
    let window_ms = u64::try_from(window.as_millis()).unwrap_or(u64::MAX);
    let mut merged: Vec<u64> = disk_crashes
        .into_iter()
        .chain(crashes.iter().copied())
        .filter(|&ts| now_ms.saturating_sub(ts) < window_ms)
        .collect();
    merged.sort_unstable();
    merged.dedup();
    *crashes = merged.into_iter().collect();
    if quarantined.is_none() && max_crashes > 0 && crashes.len() >= max_crashes {
        *quarantined = Some(format!(
            "McpServerQuarantined: MCP server quarantined after {}/{} crashes within {}s; automatic restarts are disabled until manual restart.",
            crashes.len(),
            max_crashes,
            window.as_secs(),
        ));
    }

    let payload = json!({
        "crashTimestampsMs": crashes.iter().copied().collect::<Vec<u64>>(),
        "quarantinedReason": quarantined.as_deref(),
    });
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    static TMP_SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Runs the proxy until the client closes its input or `shutdown` completes, then stops the server.
pub async fn run_lazy_stdio<R, W, S>(
    cfg: LazyStdioConfig,
    input: R,
    output: W,
    shutdown: S,
) -> io::Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    S: Future<Output = ()>,
{
    // Every line a reader holds for the loop takes its size from a byte budget, released once the loop handled it,
    // so read-ahead never exceeds MAX_PENDING_BYTES per direction (plus the one line being read).
    let client_budget = Arc::new(Semaphore::new(MAX_PENDING_BYTES));
    let (client_tx, mut client_rx) =
        mpsc::channel::<(Line, Option<OwnedSemaphorePermit>)>(READ_AHEAD_LINES);
    tokio::spawn(async move {
        let mut reader = BufReader::new(input);
        loop {
            let line = read_line(&mut reader, MAX_LINE_BYTES)
                .await
                .unwrap_or(Line::Eof);
            let permit = match &line {
                Line::Data(bytes) => match budget(&client_budget, bytes.len()).await {
                    Some(permit) => Some(permit),
                    None => return,
                },
                _ => None,
            };
            let eof = matches!(line, Line::Eof);
            if client_tx.send((line, permit)).await.is_err() || eof {
                return;
            }
        }
    });
    let drained = Arc::new(Notify::new());
    let client_gone = Arc::new(AtomicBool::new(false));
    let gone = client_gone.clone();
    let wake = drained.clone();
    let out = Outbox::spawn(output, drained.clone(), async move {
        gone.store(true, Ordering::Release);
        wake.notify_one();
    });
    let (child_tx, mut child_rx) = mpsc::channel::<(u64, ChildEvent)>(READ_AHEAD_LINES);
    let cache = Cache::load(cfg.cache_path.as_ref());
    let (crash_timestamps, quarantined) = load_quarantine_state(
        cfg.cache_path.as_ref(),
        cfg.crash_window,
        cfg.reset_quarantine,
    );
    let mut proxy = Proxy {
        cfg,
        out,
        drained: drained.clone(),
        child_tx,
        child_budget: Arc::new(Semaphore::new(MAX_PENDING_BYTES)),
        running: None,
        next_generation: 1,
        client_init: None,
        client_initialized: false,
        negotiated: None,
        pending_client_init: None,
        cache,
        served_tools: None,
        inflight: HashMap::new(),
        describes: HashMap::new(),
        describe_name_taken: false,
        tools: ToolIndex::default(),
        server_pending: HashMap::new(),
        last_activity: Instant::now(),
        failures: 0,
        crash_timestamps,
        quarantined,
        retry_at: None,
        poisoned: None,
    };
    // The record may be older than the checks.
    if let Some(mut tools) = proxy.cache.tools.take() {
        proxy.ingest(&mut tools, true);
        proxy.cache.tools = Some(tools);
    }
    tokio::pin!(shutdown);
    loop {
        if client_gone.load(Ordering::Acquire) {
            break;
        }
        let wake = proxy.next_wake();
        let read_client = proxy.accepts_client_input();
        let read_child = proxy.out.pending() < MAX_PENDING_BYTES;
        tokio::select! {
            line = client_rx.recv(), if read_client => match line {
                Some((Line::Data(bytes), permit)) => {
                    proxy.on_client_line(&bytes).await;
                    drop(permit);
                }
                Some((Line::TooLong, _)) => {}
                Some((Line::Eof, _)) | None => break,
            },
            Some((generation, event)) = child_rx.recv(), if read_child => {
                proxy.on_child_event(generation, event).await;
            }
            () = drained.notified() => {}
            () = sleep_until_opt(wake) => proxy.on_timer().await,
            () = &mut shutdown => break,
        }
    }
    if let Some(running) = proxy.running.take() {
        stop_process(running, proxy.cfg.stop_grace).await;
    }
    // Give replies already queued for the client a bounded chance to reach it before the process exits.
    let deadline = Instant::now() + OUTPUT_DRAIN_TIMEOUT;
    while proxy.out.pending() > 0
        && !client_gone.load(Ordering::Acquire)
        && Instant::now() < deadline
    {
        let _ = tokio::time::timeout_at(deadline, drained.notified()).await;
    }
    Ok(())
}

/// Takes `len` bytes (at least one, at most the whole budget) from `budget`; None once the budget is closed.
async fn budget(budget: &Arc<Semaphore>, len: usize) -> Option<OwnedSemaphorePermit> {
    let permits = u32::try_from(len.clamp(1, MAX_PENDING_BYTES)).unwrap_or(u32::MAX);
    budget.clone().acquire_many_owned(permits).await.ok()
}

async fn sleep_until_opt(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

impl Proxy {
    fn send_client(&self, msg: &Value) {
        self.out.send(msg);
    }

    fn reply_result(&self, id: Value, result: Value) {
        self.send_client(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn reply_error(&mut self, id: Value, code: i64, message: &str) {
        self.describes.remove(&id_key(&id));
        self.send_client(&error_reply(id, code, message));
    }

    fn send_child(&self, msg: &Value) {
        if let Some(stdin) = self.running.as_ref().and_then(|r| r.stdin.as_ref()) {
            stdin.send(msg);
        }
    }

    /// False while the server side holds too much unsent input: the client is then not read (backpressure).
    fn accepts_client_input(&self) -> bool {
        let Some(running) = self.running.as_ref() else {
            return true;
        };
        let stdin = running.stdin.as_ref().map_or(0, Outbox::pending);
        let (queued, queued_bytes) = match &running.phase {
            Phase::Starting {
                queue,
                queued_bytes,
            } => (queue.len(), *queued_bytes),
            Phase::Ready => (0, 0),
        };
        queued < MAX_QUEUED_MESSAGES && stdin + queued_bytes < MAX_PENDING_BYTES
    }

    fn next_wake(&self) -> Option<Instant> {
        let running = self.running.as_ref()?;
        if let Some(deadline) = running.handshake_deadline {
            return Some(deadline);
        }
        let mut wake: Option<Instant> = None;
        for req in self.inflight.values() {
            match req.cancelled_at {
                // An open request keeps the server; its answer wakes the loop.
                None => return None,
                Some(at) => {
                    let until = at + self.cfg.cancel_grace;
                    wake = Some(wake.map_or(until, |w| w.max(until)));
                }
            }
        }
        if !self.reclaimable_without_time() {
            return wake;
        }
        let idle_at = self.last_activity + self.cfg.idle;
        Some(wake.map_or(idle_at, |w| w.max(idle_at)))
    }

    /// Everything except the clock allows stopping the server now.
    fn reclaimable_without_time(&self) -> bool {
        let Some(running) = self.running.as_ref() else {
            return false;
        };
        matches!(running.phase, Phase::Ready)
            && running.handshake_deadline.is_none()
            && !running.pinned
            && self.server_pending.is_empty()
            && self.pending_client_init.is_none()
            && self.client_init.is_some()
            && self.negotiated.is_some()
            && self.poisoned.is_none()
    }

    async fn on_timer(&mut self) {
        let now = Instant::now();
        let handshake_late = self
            .running
            .as_ref()
            .and_then(|r| r.handshake_deadline)
            .is_some_and(|deadline| now >= deadline);
        if handshake_late {
            return self
                .fail_running("The MCP server did not answer initialize in time.")
                .await;
        }
        let grace = self.cfg.cancel_grace;
        self.inflight
            .retain(|_, req| req.cancelled_at.is_none_or(|at| now < at + grace));
        if self.inflight.is_empty()
            && self.reclaimable_without_time()
            && now >= self.last_activity + self.cfg.idle
            && let Some(running) = self.running.take()
        {
            stop_process(running, self.cfg.stop_grace).await;
        }
    }

    async fn on_client_line(&mut self, bytes: &[u8]) {
        self.last_activity = Instant::now();
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            return;
        };
        match value {
            Value::Array(items) => {
                for item in items {
                    self.on_client_message(item).await;
                }
            }
            other => self.on_client_message(other).await,
        }
    }

    async fn on_client_message(&mut self, msg: Value) {
        let method = msg.get("method").and_then(Value::as_str).map(str::to_owned);
        let id = msg.get("id").filter(|v| !v.is_null()).cloned();
        match (method, id) {
            (Some(method), Some(id)) => self.on_client_request(method, id, msg).await,
            (Some(method), None) => self.on_client_notification(&method, msg),
            (None, Some(id)) => self.on_client_response(id, msg),
            (None, None) => {}
        }
    }

    async fn on_client_request(&mut self, method: String, id: Value, mut msg: Value) {
        if id.as_str().is_some_and(|s| s.starts_with(PROXY_ID_PREFIX)) {
            return self.reply_error(
                id,
                INVALID_REQUEST,
                "This request id is reserved by GOAT's MCP proxy.",
            );
        }
        if let Some(reason) = self.poisoned.clone() {
            if method == "ping" {
                return self.reply_result(id, json!({}));
            }
            return self.reply_error(id, INTERNAL_ERROR, &reason);
        }
        match method.as_str() {
            "initialize" => {
                if self.negotiated.is_some() || self.pending_client_init.is_some() {
                    return self.reply_error(id, INVALID_REQUEST, "initialize was already sent.");
                }
                let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                self.client_init = Some(params.clone());
                if self.running.is_none()
                    && self.cache.params.as_ref() == Some(&params)
                    && let Some(init) = self.cache.init.clone()
                {
                    self.negotiated = Some(init.clone());
                    return self.reply_result(id, init);
                }
                if let Some(reason) = self.quarantined.clone() {
                    return self.reply_error(id, INTERNAL_ERROR, &reason);
                }
                if let Some(at) = self.retry_at
                    && Instant::now() < at
                {
                    let secs = at
                        .saturating_duration_since(Instant::now())
                        .as_secs_f64()
                        .ceil();
                    let message = format!(
                        "The MCP server failed to start or stopped unexpectedly; GOAT retries it in {secs:.0} s."
                    );
                    return self.reply_error(id, INTERNAL_ERROR, &message);
                }
                // No matching cache record: start now and let the client's own handshake reach the server.
                if self.running.is_none()
                    && let Err(message) = self.spawn(true).await
                {
                    return self.reply_error(id, INTERNAL_ERROR, &message);
                }
                self.pending_client_init = Some(id_key(&id));
                if let Some(running) = self.running.as_mut() {
                    running.handshake_deadline = Some(Instant::now() + self.cfg.start_timeout);
                }
                self.forward_request(&id, &method, msg);
            }
            "ping" if self.running.is_none() => self.reply_result(id, json!({})),
            "tools/list"
                if self.running.is_none()
                    && !has_cursor(&msg)
                    && self.negotiated.is_some()
                    && self.cache.tools.is_some() =>
            {
                let mut tools = self.cache.tools.clone().unwrap_or_default();
                self.served_tools = Some(tools.clone());
                self.shorten(&mut tools, true);
                self.reply_result(id, tools);
            }
            "tools/call"
                if self.cfg.short_lists
                    && !self.describe_name_taken
                    && let Some(call) = tool_catalog::describe_call(&msg) =>
            {
                self.describe(id, call).await;
            }
            "tools/call" => {
                self.tools.strip_internal(&mut msg);
                // Before the server is started for a call it would refuse.
                match self.tools.check(&msg) {
                    Ok(()) => self.dispatch_request(id, method, msg).await,
                    Err(refusal) => self.send_client(&refusal.answer(id)),
                }
            }
            _ => self.dispatch_request(id, method, msg).await,
        }
    }

    async fn dispatch_request(&mut self, id: Value, method: String, msg: Value) {
        if self.running.is_none() && self.quarantined.is_none() {
            let (_, disk_q) =
                load_quarantine_state(self.cfg.cache_path.as_ref(), self.cfg.crash_window, false);
            if let Some(reason) = disk_q {
                self.quarantined = Some(reason);
            }
        }
        if let Some(reason) = self.quarantined.clone() {
            return self.reply_error(id, INTERNAL_ERROR, &reason);
        }
        if self.running.is_none() {
            if let Some(at) = self.retry_at
                && Instant::now() < at
            {
                let secs = at
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
                    .ceil();
                let message = format!(
                    "The MCP server failed to start or stopped unexpectedly; GOAT retries it in {secs:.0} s."
                );
                return self.reply_error(id, INTERNAL_ERROR, &message);
            }
            let replay = self.client_init.is_some() && self.negotiated.is_some();
            if let Err(message) = self.spawn(!replay).await {
                return self.reply_error(id, INTERNAL_ERROR, &message);
            }
            if replay && let Some(running) = self.running.as_mut() {
                running.handshake_deadline = Some(Instant::now() + self.cfg.start_timeout);
                let generation = running.generation;
                let params = self.client_init.clone().unwrap_or_else(|| json!({}));
                self.send_child(&json!({
                    "jsonrpc": "2.0",
                    "id": format!("{PROXY_ID_PREFIX}init:{generation}"),
                    "method": "initialize",
                    "params": params,
                }));
            }
        }
        match self.running.as_mut().map(|r| &mut r.phase) {
            Some(Phase::Starting {
                queue,
                queued_bytes,
            }) => {
                *queued_bytes += msg.to_string().len();
                queue.push_back(msg);
            }
            Some(Phase::Ready) => self.forward_request(&id, &method, msg),
            None => self.reply_error(
                id,
                INTERNAL_ERROR,
                "The MCP server stopped while it was starting.",
            ),
        }
    }

    fn forward_request(&mut self, id: &Value, method: &str, msg: Value) {
        let tools_first_page = method == "tools/list" && !has_cursor(&msg);
        self.inflight.insert(
            id_key(id),
            Inflight {
                tools_first_page,
                lists_tools: method == "tools/list",
                cancelled_at: None,
            },
        );
        if (method == "resources/subscribe" || method == "logging/setLevel")
            && let Some(running) = self.running.as_mut()
        {
            running.pinned = true;
        }
        self.send_child(&msg);
    }

    fn on_client_notification(&mut self, method: &str, msg: Value) {
        match method {
            "notifications/initialized" => {
                self.client_initialized = true;
                let send = self.running.as_ref().is_some_and(|r| {
                    !r.initialized_sent
                        && matches!(r.phase, Phase::Ready)
                        && self.negotiated.is_some()
                });
                if send {
                    if let Some(r) = self.running.as_mut() {
                        r.initialized_sent = true;
                    }
                    self.send_child(&msg);
                }
            }
            "notifications/cancelled" => {
                let Some(key) = msg
                    .get("params")
                    .and_then(|p| p.get("requestId"))
                    .map(id_key)
                else {
                    return;
                };
                self.describes.remove(&key);
                if let Some(Running {
                    phase:
                        Phase::Starting {
                            queue,
                            queued_bytes,
                        },
                    ..
                }) = self.running.as_mut()
                {
                    let before = queue.len();
                    queue.retain(|m| {
                        let keep = m.get("id").map(id_key).as_deref() != Some(key.as_str());
                        if !keep {
                            *queued_bytes = queued_bytes.saturating_sub(m.to_string().len());
                        }
                        keep
                    });
                    if queue.len() != before {
                        return;
                    }
                }
                if let Some(req) = self.inflight.get_mut(&key) {
                    req.cancelled_at.get_or_insert_with(Instant::now);
                    self.send_child(&msg);
                }
            }
            _ => match self.running.as_mut().map(|r| &mut r.phase) {
                Some(Phase::Ready) => self.send_child(&msg),
                Some(Phase::Starting {
                    queue,
                    queued_bytes,
                }) => {
                    *queued_bytes += msg.to_string().len();
                    queue.push_back(msg);
                }
                None => {}
            },
        }
    }

    fn on_client_response(&mut self, id: Value, mut msg: Value) {
        let Some(text) = id.as_str() else {
            return;
        };
        let Some(rest) = text.strip_prefix(SERVER_ID_PREFIX) else {
            return;
        };
        let Some((generation, _)) = rest.split_once(':') else {
            return;
        };
        let current = self.running.as_ref().map(|r| r.generation.to_string());
        let Some(original) = self.server_pending.remove(text) else {
            return;
        };
        if current.as_deref() != Some(generation) {
            return;
        }
        msg["id"] = original;
        self.send_child(&msg);
    }

    async fn on_child_event(&mut self, generation: u64, event: ChildEvent) {
        if self.running.as_ref().map(|r| r.generation) != Some(generation) {
            return;
        }
        match event {
            ChildEvent::Eof => self.on_server_gone(generation).await,
            ChildEvent::Line(bytes, _permit) => {
                self.last_activity = Instant::now();
                match serde_json::from_slice::<Value>(&bytes) {
                    Ok(Value::Array(items)) => {
                        for item in items {
                            self.on_child_message(generation, item).await;
                        }
                    }
                    Ok(msg @ Value::Object(_)) => self.on_child_message(generation, msg).await,
                    _ => {}
                }
            }
        }
    }

    async fn on_child_message(&mut self, generation: u64, mut msg: Value) {
        if self.running.as_ref().map(|r| r.generation) != Some(generation) {
            return;
        }
        let method = msg.get("method").and_then(Value::as_str).map(str::to_owned);
        let id = msg.get("id").filter(|v| !v.is_null()).cloned();
        match (method, id) {
            (None, Some(id)) => {
                if let Some(text) = id.as_str()
                    && let Some(rest) = text.strip_prefix(PROXY_ID_PREFIX)
                {
                    if rest == format!("init:{generation}") {
                        return self.on_replayed_init(msg).await;
                    }
                    if rest == format!("tools:{generation}") {
                        return self.on_tools_refresh(msg);
                    }
                    return;
                }
                let key = id_key(&id);
                let req = self.inflight.remove(&key);
                if self.pending_client_init.as_deref() == Some(key.as_str()) {
                    self.pending_client_init = None;
                    if let Some(running) = self.running.as_mut() {
                        running.handshake_deadline = None;
                    }
                    if let Some(result) = msg.get("result").filter(|r| r.is_object()) {
                        self.negotiated = Some(result.clone());
                        if self.cache.params != self.client_init
                            || self.cache.init.as_ref() != Some(result)
                        {
                            self.cache = Cache {
                                params: self.client_init.clone(),
                                init: Some(result.clone()),
                                tools: None,
                            };
                            self.cache.save(self.cfg.cache_path.as_ref());
                        }
                    }
                }
                let first_page = req.as_ref().is_some_and(|r| r.tools_first_page);
                if req.as_ref().is_some_and(|r| r.lists_tools)
                    && let Some(result) = msg.get_mut("result")
                {
                    self.ingest(result, first_page);
                }
                if first_page
                    && let Some(result) = msg.get("result").filter(|r| r.is_object()).cloned()
                {
                    self.store_tools(&result);
                }
                if let Some(call) = self.describes.remove(&key) {
                    return self.on_describe_page(id, call, msg).await;
                }
                if req.is_some_and(|r| r.lists_tools)
                    && let Some(result) = msg.get_mut("result")
                {
                    self.shorten(result, first_page);
                }
                self.send_client(&msg);
            }
            (Some(_), Some(id)) => {
                let rewritten = format!("{SERVER_ID_PREFIX}{generation}:{}", id_key(&id));
                self.server_pending.insert(rewritten.clone(), id);
                msg["id"] = Value::String(rewritten);
                self.send_client(&msg);
            }
            (Some(method), None) => {
                if method == "notifications/cancelled"
                    && let Some(request_id) = msg.get("params").and_then(|p| p.get("requestId"))
                {
                    let rewritten =
                        format!("{SERVER_ID_PREFIX}{generation}:{}", id_key(request_id));
                    if self.server_pending.remove(&rewritten).is_none() {
                        return;
                    }
                    msg["params"]["requestId"] = Value::String(rewritten);
                } else if method == "notifications/tools/list_changed" {
                    self.cache.tools = None;
                    self.tools.clear();
                    self.cache.save(self.cfg.cache_path.as_ref());
                    self.emit_spool_event(
                        "tools_list_changed",
                        Some(method.as_str()),
                        None,
                        msg.get("params").cloned().unwrap_or_else(|| json!({})),
                    );
                } else if matches!(
                    method.as_str(),
                    "notifications/resources/updated"
                        | "notifications/resources/list_changed"
                        | "notifications/prompts/list_changed"
                        | "notifications/message"
                ) {
                    let kind = match method.as_str() {
                        "notifications/resources/updated" => "resources_updated",
                        "notifications/resources/list_changed" => "resources_list_changed",
                        "notifications/prompts/list_changed" => "prompts_list_changed",
                        _ => "notification",
                    };
                    let uri = msg
                        .pointer("/params/uri")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    self.emit_spool_event(
                        kind,
                        Some(method.as_str()),
                        uri.as_deref(),
                        msg.get("params").cloned().unwrap_or_else(|| json!({})),
                    );
                }
                self.send_client(&msg);
            }
            (None, None) => {}
        }
    }

    /// Leaves tools with an impossible schema out of one page of the server's list and learns the others.
    fn ingest(&mut self, result: &mut Value, first_page: bool) {
        for tool in tool_preflight::ingest_page(&mut self.tools, result, first_page) {
            let details = tool.details();
            eprintln!("lazy-stdio: {details}");
            self.emit_spool_event("server_state_changed", None, None, details);
        }
    }

    /// The form of a tool list the client gets. The cache keeps the full one.
    fn shorten(&mut self, result: &mut Value, first_page: bool) {
        if self.cfg.short_lists
            && tool_catalog::shorten_page(result, first_page) == Shortened::NameTaken
        {
            self.describe_name_taken = true;
        }
    }

    /// Answers a goat_describe_tools call from the cached list, else asks the server for its list under the client's
    /// request id, so a cancel or a stopped server ends the call like any other.
    async fn describe(&mut self, id: Value, mut call: DescribeCall) {
        if let Some(tools) = &self.cache.tools {
            call.add_page(tools);
            return self.reply_result(id, call.finish());
        }
        self.describes.insert(id_key(&id), call);
        let list = json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"});
        self.dispatch_request(id, "tools/list".to_owned(), list)
            .await;
    }

    async fn on_describe_page(&mut self, id: Value, mut call: DescribeCall, msg: Value) {
        let Some(result) = msg.get("result") else {
            return self.send_client(&msg);
        };
        let Some(cursor) = call.add_page(result) else {
            return self.reply_result(id, call.finish());
        };
        self.describes.insert(id_key(&id), call);
        let list = json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {"cursor": cursor}});
        self.dispatch_request(id, "tools/list".to_owned(), list)
            .await;
    }

    fn store_tools(&mut self, result: &Value) {
        let single_page = result.get("nextCursor").is_none_or(Value::is_null);
        let tools = single_page.then(|| result.clone());
        if self.cache.tools != tools {
            self.cache.tools = tools;
            self.cache.save(self.cfg.cache_path.as_ref());
        }
    }

    async fn on_replayed_init(&mut self, msg: Value) {
        let Some(result) = msg.get("result").filter(|r| r.is_object()).cloned() else {
            return self
                .fail_running("The MCP server refused initialize when GOAT started it.")
                .await;
        };
        let negotiated = self.negotiated.as_ref();
        let same_version = protocol_version(Some(&result)) == protocol_version(negotiated);
        let same_capabilities =
            result.get("capabilities") == negotiated.and_then(|n| n.get("capabilities"));
        if !same_version || !same_capabilities {
            // The client holds what was negotiated before; never forward against promises the server no longer
            // makes.
            Cache::remove(self.cfg.cache_path.as_ref());
            self.cache = Cache::default();
            let reason =
                "The MCP server changed its protocol version or capabilities since this session \
                          started; start a new session to use it."
                    .to_owned();
            self.poisoned = Some(reason.clone());
            return self.fail_running(&reason).await;
        }
        if self.cache.init.as_ref() != Some(&result) {
            self.cache.init = Some(result.clone());
            self.cache.save(self.cfg.cache_path.as_ref());
        }
        let send_initialized = self.client_initialized;
        let Some(running) = self.running.as_mut() else {
            return;
        };
        running.handshake_deadline = None;
        let generation = running.generation;
        let queue = match std::mem::replace(&mut running.phase, Phase::Ready) {
            Phase::Starting { queue, .. } => queue,
            Phase::Ready => VecDeque::new(),
        };
        if send_initialized {
            running.initialized_sent = true;
            self.send_child(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        }
        for queued in queue {
            let method = queued
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let id = queued.get("id").filter(|v| !v.is_null()).cloned();
            match (method, id) {
                (Some(method), Some(id)) => self.forward_request(&id, &method, queued),
                _ => self.send_child(&queued),
            }
        }
        let has_tools = self
            .negotiated
            .as_ref()
            .and_then(|n| n.pointer("/capabilities/tools"))
            .is_some();
        if has_tools {
            self.send_child(&json!({
                "jsonrpc": "2.0",
                "id": format!("{PROXY_ID_PREFIX}tools:{generation}"),
                "method": "tools/list",
                "params": {},
            }));
        }
    }

    fn on_tools_refresh(&mut self, msg: Value) {
        let Some(mut result) = msg.get("result").filter(|r| r.is_object()).cloned() else {
            return;
        };
        self.ingest(&mut result, true);
        self.store_tools(&result);
        let list_changed = self
            .negotiated
            .as_ref()
            .and_then(|n| n.pointer("/capabilities/tools/listChanged"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(served) = self.served_tools.as_ref()
            && *served != result
            && list_changed
        {
            self.served_tools = None;
            self.send_client(
                &json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}),
            );
        }
    }

    /// Starts the reaper, then the server inside the reaper's process group. `client_driven`: the client's own
    /// handshake goes to the server (no replay, no queue).
    async fn spawn(&mut self, client_driven: bool) -> Result<(), String> {
        let generation = self.next_generation;
        self.next_generation += 1;
        let (mut reaper, pipe) = match spawn_reaper(&self.cfg).await {
            Ok(reaper) => reaper,
            Err(err) => {
                self.record_failure(None);
                return Err(format!(
                    "GOAT could not start the MCP server's process guard: {}",
                    err.kind()
                ));
            }
        };
        let pgid = reaper.id().map_or(0, |pid| pid as i32);
        let mut cmd = Command::new(&self.cfg.program);
        cmd.args(&self.cfg.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(false)
            .process_group(pgid);
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                drop(pipe);
                // SAFETY: plain signal to the group the reaper leads (it is not reaped yet, so the id is ours).
                unsafe { libc::killpg(pgid, libc::SIGKILL) };
                let _ = reaper.wait().await;
                self.record_failure(None);
                return Err(format!(
                    "GOAT could not start the MCP server: {}",
                    err.kind()
                ));
            }
        };
        let stdin = child.stdin.take().map(|stdin| {
            let tx = self.child_tx.clone();
            Outbox::spawn(stdin, self.drained.clone(), async move {
                let _ = tx.send((generation, ChildEvent::Eof)).await;
            })
        });
        if let Some(stdout) = child.stdout.take() {
            let tx = self.child_tx.clone();
            let child_budget = self.child_budget.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                loop {
                    match read_line(&mut reader, MAX_LINE_BYTES).await {
                        Ok(Line::Data(bytes)) => {
                            let Some(permit) = budget(&child_budget, bytes.len()).await else {
                                return;
                            };
                            if tx
                                .send((generation, ChildEvent::Line(bytes, permit)))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        Ok(Line::TooLong) => {}
                        Ok(Line::Eof) | Err(_) => {
                            let _ = tx.send((generation, ChildEvent::Eof)).await;
                            return;
                        }
                    }
                }
            });
        }
        let now = Instant::now();
        self.running = Some(Running {
            generation,
            child,
            stdin,
            pgid,
            reaper: Some((reaper, pipe)),
            started_at: now,
            phase: if client_driven {
                Phase::Ready
            } else {
                Phase::Starting {
                    queue: VecDeque::new(),
                    queued_bytes: 0,
                }
            },
            handshake_deadline: None,
            initialized_sent: false,
            pinned: false,
        });
        self.last_activity = now;
        Ok(())
    }

    fn emit_spool_event(
        &self,
        kind: &str,
        method: Option<&str>,
        uri: Option<&str>,
        payload: Value,
    ) {
        if let (Some(spool), Some(server_name)) = (
            self.cfg.events_spool.as_deref(),
            self.cfg.server_name.as_deref(),
        ) {
            crate::event_spool::append_event(spool, server_name, kind, method, uri, payload);
        }
    }

    fn record_failure(&mut self, ran_for: Option<Duration>) {
        let now_mono = Instant::now();
        let now_ms = now_epoch_ms();
        let window_ms = u64::try_from(self.cfg.crash_window.as_millis()).unwrap_or(u64::MAX);
        while let Some(&oldest) = self.crash_timestamps.front() {
            if now_ms.saturating_sub(oldest) >= window_ms {
                self.crash_timestamps.pop_front();
            } else {
                break;
            }
        }
        self.crash_timestamps.push_back(now_ms);
        if self.cfg.max_crashes > 0 && self.crash_timestamps.len() >= self.cfg.max_crashes {
            self.quarantined = Some(format!(
                "McpServerQuarantined: MCP server quarantined after {}/{} crashes within {}s; automatic restarts are disabled until manual restart.",
                self.crash_timestamps.len(),
                self.cfg.max_crashes,
                self.cfg.crash_window.as_secs(),
            ));
            save_quarantine_state(
                self.cfg.cache_path.as_ref(),
                self.cfg.crash_window,
                self.cfg.max_crashes,
                &mut self.crash_timestamps,
                &mut self.quarantined,
            );
            self.retry_at = None;
            self.emit_spool_event(
                "server_state_changed",
                None,
                None,
                json!({ "state": "quarantined", "crashesInWindow": self.crash_timestamps.len() }),
            );
            return;
        }
        save_quarantine_state(
            self.cfg.cache_path.as_ref(),
            self.cfg.crash_window,
            self.cfg.max_crashes,
            &mut self.crash_timestamps,
            &mut self.quarantined,
        );
        if self.quarantined.is_some() {
            self.retry_at = None;
            self.emit_spool_event(
                "server_state_changed",
                None,
                None,
                json!({ "state": "quarantined", "crashesInWindow": self.crash_timestamps.len() }),
            );
            return;
        }
        self.emit_spool_event(
            "server_state_changed",
            None,
            None,
            json!({ "state": "crashed", "crashesInWindow": self.crash_timestamps.len() }),
        );
        if ran_for.is_some_and(|d| d >= BACKOFF_RESET_AFTER) {
            self.failures = 0;
        }
        self.failures = self.failures.saturating_add(1);
        let factor = 1u32 << (self.failures - 1).min(16);
        let delay = self
            .cfg
            .backoff_base
            .saturating_mul(factor)
            .min(self.cfg.backoff_max);
        self.retry_at = Some(now_mono + delay);
    }

    async fn on_server_gone(&mut self, generation: u64) {
        if self.running.as_ref().map(|r| r.generation) != Some(generation) {
            return;
        }
        self.fail_running(
            "The MCP server stopped unexpectedly; GOAT starts it again on the next call.",
        )
        .await;
    }

    /// Stops the current server and answers every open and queued request with `message`.
    async fn fail_running(&mut self, message: &str) {
        let Some(running) = self.running.take() else {
            return;
        };
        let ran_for = matches!(running.phase, Phase::Ready).then(|| running.started_at.elapsed());
        let queued: Vec<Value> = match &running.phase {
            Phase::Starting { queue, .. } => queue
                .iter()
                .filter_map(|m| m.get("id").filter(|v| !v.is_null()).cloned())
                .collect(),
            Phase::Ready => Vec::new(),
        };
        stop_process(running, self.cfg.stop_grace).await;
        if self.poisoned.is_none() {
            self.record_failure(ran_for);
        }
        self.server_pending.clear();
        self.describes.clear();
        let mut open: Vec<Value> = Vec::new();
        for (key, req) in self.inflight.drain() {
            if req.cancelled_at.is_none()
                && let Ok(id) = serde_json::from_str::<Value>(&key)
            {
                open.push(id);
            }
        }
        if let Some(key) = self.pending_client_init.take()
            && let Ok(id) = serde_json::from_str::<Value>(&key)
            && !open.contains(&id)
        {
            open.push(id);
        }
        for id in open.into_iter().chain(queued) {
            self.reply_error(id, INTERNAL_ERROR, message);
        }
    }
}

/// Closes the server's stdin, SIGTERMs its group, SIGKILLs the group after `grace`, and reaps the server and the
/// reaper. The reaper leads the group and is reaped last, so the group id cannot be reused while it is signalled.
async fn stop_process(mut running: Running, grace: Duration) {
    drop(running.stdin.take());
    let pgid = running.pgid;
    // SAFETY: plain signals to the server's group, which the unreaped reaper still leads.
    unsafe { libc::killpg(pgid, libc::SIGTERM) };
    let _ = tokio::time::timeout(grace, running.child.wait()).await;
    // SAFETY: as above; also ends the reaper and anything that ignored SIGTERM.
    unsafe { libc::killpg(pgid, libc::SIGKILL) };
    let _ = running.child.wait().await;
    if let Some((mut reaper, pipe)) = running.reaper.take() {
        drop(pipe);
        let _ = reaper.wait().await;
    }
}

/// Starts the reaper as the leader of a new process group and waits until it reports that it ignores the group's
/// SIGTERM and watches its pipe.
async fn spawn_reaper(cfg: &LazyStdioConfig) -> io::Result<(Child, OwnedFd)> {
    let mut fds = [0i32; 2];
    // SAFETY: `fds` is a valid two-element array for pipe(2).
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe(2) just returned these two descriptors, owned from here on.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in fds {
        // SAFETY: valid descriptors; FD_CLOEXEC keeps the write end out of every child (the server included).
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let mut cmd = Command::new(&cfg.reaper_program);
    cmd.args(&cfg.reaper_args)
        .arg("--grace-ms")
        .arg(cfg.stop_grace.as_millis().to_string())
        .env_clear()
        .stdin(Stdio::from(read))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(false)
        .process_group(0);
    let mut child = cmd.spawn()?;
    let ready = async {
        let mut byte = [0u8; 1];
        match child.stdout.as_mut() {
            Some(out) => out.read_exact(&mut byte).await.map(|_| byte[0] == b'R'),
            None => Ok(false),
        }
    };
    match tokio::time::timeout(REAPER_READY_TIMEOUT, ready).await {
        Ok(Ok(true)) => Ok((child, write)),
        _ => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(io::Error::other("the process guard did not start"))
        }
    }
}

/// `lazy-reaper --grace-ms <ms>`: leads a new process group (the proxy starts the server inside it), writes `R` once
/// it is ready, waits for its stdin to close, then stops the group. Refuses to act unless it leads its own group, so
/// it can only ever stop a group it started.
pub fn run_reaper(grace: Duration) -> i32 {
    // SAFETY: getpgrp/getpid have no preconditions.
    let (group, pid) = unsafe { (libc::getpgrp(), libc::getpid()) };
    if group != pid || pid <= 1 {
        eprintln!("lazy-reaper only runs as the leader of the MCP server group the proxy created.");
        return 2;
    }
    // SAFETY: ignoring these signals keeps the reaper alive through the group SIGTERM; set before it reports ready.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    // SAFETY: one byte to stdout (the proxy's pipe) from a valid buffer.
    if unsafe { libc::write(1, b"R".as_ptr().cast(), 1) } != 1 {
        return 1;
    }
    // SAFETY: closing stdout after the ready byte; nothing else is written.
    unsafe { libc::close(1) };
    let mut buf = [0u8; 64];
    loop {
        // SAFETY: reading into a valid buffer from stdin.
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            continue;
        }
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        break;
    }
    // SAFETY: signals to the group this process leads, verified above.
    unsafe { libc::killpg(pid, libc::SIGTERM) };
    std::thread::sleep(grace);
    // SAFETY: as above; this also ends the reaper.
    unsafe { libc::killpg(pid, libc::SIGKILL) };
    0
}
