//! ACP client terminals: `terminal/create`, `terminal/output`, `terminal/wait_for_exit`,
//! `terminal/kill` and `terminal/release`, for agents that run their shell commands through the
//! client.
//!
//! v1 `packages/provider-acp/src/server/clientTerminals.ts:21-486` at 916b5ccc1b2: limits (16 live,
//! 64 unreleased, 32 released snapshots, 16 MiB retained, 4 MiB default and 8 MiB largest output
//! limit), output trimmed from its start at a UTF-8 boundary, each pipe decoded on its own, a 2 s
//! drain after exit, TERM then KILL 5 s later on kill, release ending the command, the agent's
//! environment without GOAT's MCP endpoint and thread id, then the request's variables. Only the
//! agents v1 enabled get them: Devin, with shell source in `command`
//! (`packages/provider-acp-registry/src/server/adapter.ts:451-459`).
//!
//! GOAT 2 spawns through [crate::process] like the agent itself: posix_spawn only, the program
//! resolved first, its own process group at lower priority, ETXTBSY retried, no Node inspector, and
//! the whole group ended. Differences from v1: stdin is closed at once (v1 left an unused pipe
//! open), Windows shell source is refused (v1 ran it in Git Bash), and an agent that names no output
//! limit gets a long output's start and end with the path of a file for the rest (v1 sent up to 4 MiB
//! into the agent's context).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_engine_api::output_cap::{ToolOutputSink, cut_middle};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{OnceCell, mpsc, watch};

use crate::process::{ChildProcess, Launch};
use crate::tool_redaction::ToolRedaction;

pub const MAX_LIVE_TERMINALS: usize = 16;
pub const MAX_UNRELEASED_TERMINALS: usize = 64;
const MAX_RETAINED_TERMINALS: usize = 32;
const MAX_RETAINED_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_OUTPUT_BYTE_LIMIT: usize = 4 * 1024 * 1024;
const MAX_OUTPUT_BYTE_LIMIT: usize = 8 * 1024 * 1024;
/// What `terminal/output` answers of a longer output's start and end when the agent named no limit. The
/// timeline keeps the retained output ([ClientTerminals::snapshot]).
const ANSWER_HEAD_BYTES: usize = 16 * 1024;
const ANSWER_TAIL_BYTES: usize = 24 * 1024;
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
/// v1 `forceKillAfter` (:194): TERM, then KILL this much later.
const FORCE_KILL_AFTER: Duration = Duration::from_secs(5);
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

/// How a flavor's agent uses client terminals (v1 `AcpClientTerminalsOptions`, :130-141).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClientTerminalOptions {
    /// The agent sends shell source in `command` with no `args` (v1 Devin, :131-132).
    pub shell_commands: bool,
}

/// The agent's own launch environment, which its terminals start from (v1 `environment`).
#[derive(Debug, Clone, Default)]
pub struct TerminalEnvironment {
    pub set: Vec<(String, String)>,
    pub removed: Vec<String>,
    pub removed_prefixes: Vec<String>,
}

/// An ACP error: code and message.
pub type TerminalError = (i32, String);

fn internal(message: impl Into<String>) -> TerminalError {
    (INTERNAL_ERROR, message.into())
}

fn invalid(message: impl Into<String>) -> TerminalError {
    (INVALID_PARAMS, message.into())
}

/// v1 `OutputBufferState` with `appendOutput`, `trimOutputStart` and `readOutput` (:36-78).
#[derive(Debug)]
struct OutputBuffer {
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
    truncated: bool,
    limit: usize,
    /// The first bytes of the output that left `chunks`, at most `head_limit`.
    head: Vec<u8>,
    head_limit: usize,
    /// Every byte that left `chunks`.
    trimmed: usize,
}

impl OutputBuffer {
    fn new(limit: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            bytes: 0,
            truncated: false,
            limit,
            head: Vec::new(),
            head_limit: 0,
            trimmed: 0,
        }
    }

    /// Keeps the output's first bytes past the limit too.
    fn keeping_head(mut self, head_limit: usize) -> Self {
        self.head_limit = head_limit;
        self
    }

    fn append(&mut self, chunk: Vec<u8>) {
        if chunk.is_empty() {
            return;
        }
        self.bytes += chunk.len();
        self.chunks.push_back(chunk);
        // The spec truncates from the beginning of the output.
        if self.bytes > self.limit {
            self.trim_start(self.bytes - self.limit);
        }
    }

    /// Drops up to `count` bytes from the start; returns how many went.
    fn trim_start(&mut self, count: usize) -> usize {
        let mut remaining = count.min(self.bytes);
        let removed = remaining;
        while remaining > 0 {
            let Some(head) = self.chunks.front_mut() else {
                break;
            };
            let gone = &head[..head.len().min(remaining)];
            let room = self.head_limit - self.head.len();
            self.head.extend_from_slice(&gone[..gone.len().min(room)]);
            self.trimmed += gone.len();
            if head.len() <= remaining {
                remaining -= head.len();
                self.bytes -= head.len();
                self.chunks.pop_front();
            } else {
                head.drain(..remaining);
                self.bytes -= remaining;
                remaining = 0;
            }
            self.truncated = true;
        }
        removed
    }

    /// The output as text; a truncated start begins at a UTF-8 character boundary.
    fn read(&self) -> String {
        let mut all = Vec::with_capacity(self.bytes);
        for chunk in &self.chunks {
            all.extend_from_slice(chunk);
        }
        let start = if self.truncated {
            all.iter()
                .take_while(|b| (**b & 0b1100_0000) == 0b1000_0000)
                .count()
        } else {
            0
        };
        String::from_utf8_lossy(&all[start..]).into_owned()
    }

    /// Everything still held, the kept start included, and how many bytes between it and the rest are
    /// gone.
    fn held(&self) -> (Vec<u8>, usize) {
        let gone = self.trimmed - self.head.len();
        let mut all = Vec::with_capacity(self.head.len() + self.bytes + 64);
        all.extend_from_slice(&self.head);
        if gone > 0 {
            all.extend_from_slice(format!("\n[... {gone} bytes not kept ...]\n").as_bytes());
        }
        for chunk in &self.chunks {
            all.extend_from_slice(chunk);
        }
        (all, gone)
    }
}

/// One pipe's streaming UTF-8 decoder (v1 `Channel.decodeText("utf-8", {ignoreBOM: true})` then
/// `encodeText`, :352-356): a character split across reads stays whole, invalid bytes become
/// U+FFFD and a byte-order mark is kept.
#[derive(Default)]
struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::with_capacity(self.pending.len());
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(text) => {
                    out.extend_from_slice(text.as_bytes());
                    self.pending.clear();
                    return out;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    out.extend_from_slice(&self.pending[..valid]);
                    match error.error_len() {
                        Some(bad) => {
                            let mut replacement = [0u8; 4];
                            out.extend_from_slice(
                                char::REPLACEMENT_CHARACTER
                                    .encode_utf8(&mut replacement)
                                    .as_bytes(),
                            );
                            self.pending.drain(..valid + bad);
                        }
                        None => {
                            self.pending.drain(..valid);
                            return out;
                        }
                    }
                }
            }
        }
    }

    /// End of the pipe: an unfinished character becomes U+FFFD.
    fn finish(&mut self) -> Vec<u8> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        self.pending.clear();
        char::REPLACEMENT_CHARACTER.to_string().into_bytes()
    }
}

enum Control {
    Kill,
    Dispose,
}

struct Terminal {
    id: String,
    session_id: String,
    command_line: String,
    buffer: OutputBuffer,
    exit_status: Option<Value>,
    exit: watch::Receiver<Option<Value>>,
    control: mpsc::UnboundedSender<Control>,
    released: bool,
    /// The agent named its own `outputByteLimit`: its answer is the end of the output, as ACP says.
    agent_limit: bool,
    /// The file with the whole output, written once the command exited. None inside: not kept.
    saved: Arc<OnceCell<Option<String>>>,
}

/// Where a session keeps whole outputs its agent got cut.
#[derive(Clone)]
struct OutputFiles {
    thread: ThreadId,
    sink: ToolOutputSink,
    /// The session's own secrets; the sink removes the host's.
    redaction: Arc<ToolRedaction>,
    /// Terminal numbers start again with each session, file names must not.
    session: String,
}

#[derive(Default)]
struct Inner {
    /// By creation number, so the oldest come first (v1's Map order).
    terminals: BTreeMap<u64, Terminal>,
    next: u64,
}

impl Inner {
    /// v1 `requireTerminal` (:225-237): the session's own, unreleased terminal.
    fn require(
        &mut self,
        session: &str,
        id: &str,
        operation: &str,
    ) -> Result<&mut Terminal, TerminalError> {
        self.terminals
            .values_mut()
            .find(|t| t.id == id && t.session_id == session && !t.released)
            .ok_or_else(|| {
                internal(format!(
                    "ACP {operation} received an unknown terminal ID '{id}'."
                ))
            })
    }

    /// v1 `enforceTotalOutputLimit` (:201-212).
    fn enforce_total_output_limit(&mut self) {
        let total: usize = self.terminals.values().map(|t| t.buffer.bytes).sum();
        let mut excess = total.saturating_sub(MAX_RETAINED_OUTPUT_BYTES);
        for terminal in self.terminals.values_mut() {
            if excess == 0 {
                return;
            }
            excess -= terminal.buffer.trim_start(excess);
        }
    }

    /// v1 `pruneReleasedSnapshots` (:214-223).
    fn prune_released(&mut self) {
        let released: Vec<u64> = self
            .terminals
            .iter()
            .filter(|(_, t)| t.released)
            .map(|(n, _)| *n)
            .collect();
        let mut retained: usize = released
            .iter()
            .map(|n| self.terminals[n].buffer.bytes)
            .sum();
        let mut count = released.len();
        for n in released {
            if count <= MAX_RETAINED_TERMINALS && retained <= MAX_RETAINED_OUTPUT_BYTES {
                break;
            }
            if let Some(terminal) = self.terminals.remove(&n) {
                retained -= terminal.buffer.bytes;
                count -= 1;
            }
        }
    }

    fn append(&mut self, number: u64, decoded: Vec<u8>) {
        if let Some(terminal) = self.terminals.get_mut(&number) {
            terminal.buffer.append(decoded);
        }
        self.enforce_total_output_limit();
    }
}

/// Locks the session's terminals. Each change leaves every terminal usable at each step, so a panic
/// while they were locked does not strand the other commands or the agents waiting for them.
fn locked(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

fn text<'a>(request: &'a Value, field: &str) -> Option<&'a str> {
    request.get(field).and_then(Value::as_str)
}

/// GOAT's own MCP endpoint, thread identity, host runtime wiring/secrets, provider auth keys,
/// cloud/VCS tokens, and MCP auth headers stay out of agent terminal commands (v1 :259-271;
/// Part 9 §3.1).
fn is_host_identity(name: &str) -> bool {
    goat2_engine_api::process::is_child_tool_scrubbed_env_key(name)
}

#[cfg(unix)]
fn signal_name(signal: i32) -> String {
    let name = match signal {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        _ => return format!("SIG{signal}"),
    };
    name.to_owned()
}

/// v1 `TerminalExitStatus` (:371-376): the exit code, or the signal that ended the command.
fn exit_status(status: Option<std::process::ExitStatus>) -> Value {
    let Some(status) = status else {
        return json!({"exitCode": null, "signal": null});
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return json!({"exitCode": null, "signal": signal_name(signal)});
        }
    }
    json!({"exitCode": status.code(), "signal": null})
}

/// Reads one pipe into the terminal's output until it ends.
/// Holds the terminals weakly: the tasks never keep a session's terminals (and their control
/// channels) alive after the session dropped them.
async fn pump(inner: Weak<Mutex<Inner>>, number: u64, mut pipe: impl AsyncRead + Unpin) {
    let mut decoder = Utf8Stream::default();
    let mut chunk = vec![0u8; 8192];
    loop {
        let (decoded, ended) = match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => (decoder.finish(), true),
            Ok(read) => (decoder.push(&chunk[..read]), false),
        };
        if let Some(inner) = inner.upgrade() {
            locked(&inner).append(number, decoded);
        }
        if ended {
            return;
        }
    }
}

/// Owns the command: waits for it to exit or for a kill, drains its output, publishes the exit
/// status, then ends whatever is left of its group on release (v1 :365-393, :343-346).
async fn supervise(
    inner: Weak<Mutex<Inner>>,
    number: u64,
    mut child: ChildProcess,
    mut pumps: Vec<tokio::task::JoinHandle<()>>,
    mut control: mpsc::UnboundedReceiver<Control>,
    exit_tx: watch::Sender<Option<Value>>,
) {
    // A kill, a release or the session's end (every sender gone) ends the command's group.
    let mut released = false;
    let status = tokio::select! {
        status = child.wait() => status.ok(),
        message = control.recv() => {
            released = !matches!(message, Some(Control::Kill));
            child.terminate_group().await.status
        }
    };
    let status = exit_status(status);
    let drain = futures::future::join_all(pumps.iter_mut());
    if tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, drain)
        .await
        .is_err()
    {
        for pump in &pumps {
            pump.abort();
        }
        if let Some(inner) = inner.upgrade()
            && let Some(terminal) = locked(&inner).terminals.get_mut(&number)
        {
            terminal.buffer.truncated = true;
        }
    }
    if let Some(inner) = inner.upgrade()
        && let Some(terminal) = locked(&inner).terminals.get_mut(&number)
    {
        terminal.exit_status = Some(status.clone());
    }
    let _ = exit_tx.send(Some(status));
    // The command's descendants may outlive it; release (or the session's end) ends the group, and
    // dropping the child ends its memory scope with what left the group.
    while !released {
        released = !matches!(control.recv().await, Some(Control::Kill));
    }
    child.terminate_group().await;
}

/// A session's client terminals (v1 `makeAcpClientTerminals`, :190-486).
#[derive(Clone)]
pub struct ClientTerminals {
    inner: Arc<Mutex<Inner>>,
    options: ClientTerminalOptions,
    default_cwd: String,
    environment: Arc<TerminalEnvironment>,
    /// The session agent's memory-limited scope (PERF-P1-07); each terminal command gets its own
    /// scope bound to it.
    agent_scope: Arc<std::sync::OnceLock<goat2_engine_api::agent_memory_limit::AgentScope>>,
    files: Option<OutputFiles>,
}

impl ClientTerminals {
    pub fn new(
        options: ClientTerminalOptions,
        default_cwd: String,
        environment: TerminalEnvironment,
    ) -> Self {
        Self {
            inner: Arc::default(),
            options,
            default_cwd,
            environment: Arc::new(environment),
            agent_scope: Arc::default(),
            files: None,
        }
    }

    /// Keep the whole output of a finished command in a file of the thread when the agent's answer is
    /// cut.
    pub fn with_output_files(
        mut self,
        thread: ThreadId,
        sink: ToolOutputSink,
        redaction: Arc<ToolRedaction>,
    ) -> Self {
        let session = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
        self.files = Some(OutputFiles {
            thread,
            sink,
            redaction,
            session,
        });
        self
    }

    /// Terminal commands started from now on each get a memory-limited scope of their own that stops
    /// with `scope` (the session agent's), so a runaway command is killed without the agent. The first
    /// scope set stays.
    pub fn set_agent_scope(&self, scope: goat2_engine_api::agent_memory_limit::AgentScope) {
        let _ = self.agent_scope.set(scope);
    }

    /// v1 `acpTerminalCommand` (:143-175) and the environment of `create` (:259-278).
    fn launch(
        &self,
        command: &str,
        args: &[String],
        cwd: &str,
        variables: Vec<(String, String)>,
    ) -> Result<Launch, TerminalError> {
        let shell_source = self.options.shell_commands && args.is_empty();
        let mut launch = if shell_source {
            if cfg!(windows) {
                return Err(internal(
                    "Git Bash is required to run ACP shell commands on Windows.",
                ));
            }
            Launch::new("/bin/sh").arg("-c").arg(command)
        } else {
            let mut launch = Launch::new(command);
            launch.args = args.iter().map(Into::into).collect();
            launch
        };
        launch.cwd = Some(cwd.into());
        launch = launch
            .without_host_identity()
            .without_unrelated_provider_credentials(&[]);
        launch.env_remove.extend(
            goat2_engine_api::process::CHILD_TOOL_SECRET_ENV_KEYS
                .iter()
                .map(Into::into),
        );
        launch.remove_env(self.environment.removed.iter().cloned());
        launch
            .env_remove_prefixes
            .extend(self.environment.removed_prefixes.iter().cloned());
        launch.env_remove_prefixes.push("T3_ACP_MCP_".to_owned());
        launch.env_set = self
            .environment
            .set
            .iter()
            .filter(|(name, _)| !is_host_identity(name))
            .chain(variables.iter())
            .map(|(name, value)| (name.into(), value.into()))
            .collect();
        launch.kill_grace = FORCE_KILL_AFTER;
        if let Some(scope) = self.agent_scope.get() {
            launch.memory_limit =
                goat2_engine_api::agent_memory_limit::MemoryLimit::ToolOf(scope.clone());
        }
        Ok(launch)
    }

    /// `terminal/create` (v1 :239-397). Call within a tokio runtime.
    pub fn create(&self, request: &Value) -> Result<Value, TerminalError> {
        let session_id = text(request, "sessionId").unwrap_or_default().to_owned();
        let command = text(request, "command")
            .filter(|c| !c.is_empty())
            .ok_or_else(|| invalid("ACP terminal/create needs a command."))?;
        let args: Vec<String> = match request.get("args") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(args)) => args
                .iter()
                .map(|a| a.as_str().map(str::to_owned))
                .collect::<Option<_>>()
                .ok_or_else(|| invalid("ACP terminal/create args must be strings."))?,
            Some(_) => return Err(invalid("ACP terminal/create args must be strings.")),
        };
        let variables: Vec<(String, String)> = request
            .get("env")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| Some((text(v, "name")?.to_owned(), text(v, "value")?.to_owned())))
            .collect();
        let cwd = text(request, "cwd").unwrap_or(&self.default_cwd).to_owned();
        let agent_limit = request.get("outputByteLimit").and_then(Value::as_u64);
        let limit = agent_limit
            .map_or(DEFAULT_OUTPUT_BYTE_LIMIT, |n| {
                usize::try_from(n).unwrap_or(usize::MAX)
            })
            .min(MAX_OUTPUT_BYTE_LIMIT);

        let mut inner = locked(&self.inner);
        let unreleased = inner.terminals.values().filter(|t| !t.released).count();
        let live = inner
            .terminals
            .values()
            .filter(|t| !t.released && t.exit_status.is_none())
            .count();
        if unreleased >= MAX_UNRELEASED_TERMINALS {
            return Err(internal(format!(
                "ACP terminal/create exceeded the limit of {MAX_UNRELEASED_TERMINALS} unreleased terminals."
            )));
        }
        if live >= MAX_LIVE_TERMINALS {
            return Err(internal(format!(
                "ACP terminal/create exceeded the limit of {MAX_LIVE_TERMINALS} concurrent terminals."
            )));
        }
        let launch = self.launch(command, &args, &cwd, variables)?;
        let mut child = ChildProcess::spawn_with_caller_stderr(&launch)
            .map_err(|_| internal(format!("Could not start terminal command '{command}'.")))?;
        drop(child.take_stdin());
        let stdout = child.take_stdout();
        let stderr = child.take_stderr();
        inner.next += 1;
        let number = inner.next;
        let id = format!("goat2-term-{number}");
        let (exit_tx, exit_rx) = watch::channel(None);
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let command_line = std::iter::once(command.to_owned())
            .chain(args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        inner.terminals.insert(
            number,
            Terminal {
                id: id.clone(),
                session_id,
                command_line,
                buffer: match agent_limit {
                    Some(_) => OutputBuffer::new(limit),
                    None => OutputBuffer::new(limit).keeping_head(ANSWER_HEAD_BYTES),
                },
                agent_limit: agent_limit.is_some(),
                saved: Arc::default(),
                exit_status: None,
                exit: exit_rx,
                control: control_tx,
                released: false,
            },
        );
        drop(inner);
        let mut pumps = Vec::new();
        if let Some(stdout) = stdout {
            pumps.push(tokio::spawn(pump(
                Arc::downgrade(&self.inner),
                number,
                stdout,
            )));
        }
        if let Some(stderr) = stderr {
            pumps.push(tokio::spawn(pump(
                Arc::downgrade(&self.inner),
                number,
                stderr,
            )));
        }
        tokio::spawn(supervise(
            Arc::downgrade(&self.inner),
            number,
            child,
            pumps,
            control_rx,
            exit_tx,
        ));
        Ok(json!({"terminalId": id}))
    }

    fn ids(request: &Value) -> Result<(&str, &str), TerminalError> {
        let session = text(request, "sessionId").unwrap_or_default();
        let id = text(request, "terminalId")
            .ok_or_else(|| invalid("ACP terminal requests need a terminalId."))?;
        Ok((session, id))
    }

    /// `terminal/output` (v1 :399-406). Without a limit of the agent's own, a long output is answered
    /// as its start and end around a marker, and the whole of a finished command goes to a file the
    /// marker names. The terminal is read before this returns, so a release sent right behind the
    /// request cannot win; the future does the slow part.
    pub fn output(
        &self,
        request: &Value,
    ) -> Result<impl Future<Output = Value> + Send + 'static, TerminalError> {
        let (session, id) = Self::ids(request)?;
        let mut inner = locked(&self.inner);
        let terminal = inner.require(session, id, "terminal/output")?;
        let truncated = terminal.buffer.truncated;
        let exit_status = terminal.exit_status.clone();
        let saved = Arc::clone(&terminal.saved);
        let whole = (!terminal.agent_limit).then(|| terminal.buffer.held());
        let plain = whole.is_none().then(|| terminal.buffer.read());
        let number = id.rsplit('-').next().unwrap_or_default().to_owned();
        drop(inner);
        let files = self.files.clone();
        Ok(async move {
            let (output, cut) = match (plain, whole) {
                (None, Some((held, gone))) => {
                    let text = String::from_utf8_lossy(&held).into_owned();
                    let ended = exit_status.is_some();
                    answer(text, gone, ended, files, &saved, &number).await
                }
                (plain, _) => (plain.unwrap_or_default(), false),
            };
            let mut out = json!({"output": output, "truncated": truncated || cut});
            if let Some(status) = exit_status {
                out["exitStatus"] = status;
            }
            out
        })
    }

    /// `terminal/wait_for_exit` (v1 :408-411).
    pub async fn wait_for_exit(&self, request: &Value) -> Result<Value, TerminalError> {
        let (session, id) = Self::ids(request)?;
        let mut exit = locked(&self.inner)
            .require(session, id, "terminal/wait_for_exit")?
            .exit
            .clone();
        let status = exit
            .wait_for(Option::is_some)
            .await
            .map_err(|_| internal("ACP terminal ended without an exit status."))?
            .clone();
        Ok(status.unwrap_or(Value::Null))
    }

    /// `terminal/kill` (v1 :413-417): TERM, then KILL after 5 s; the terminal stays.
    pub fn kill(&self, request: &Value) -> Result<Value, TerminalError> {
        let (session, id) = Self::ids(request)?;
        let mut inner = locked(&self.inner);
        let terminal = inner.require(session, id, "terminal/kill")?;
        let _ = terminal.control.send(Control::Kill);
        Ok(json!({}))
    }

    /// `terminal/release` (v1 :419-433): ends the command if it still runs, waits for its exit,
    /// keeps its output for embedded tool content.
    pub async fn release(&self, request: &Value) -> Result<Value, TerminalError> {
        let (session, id) = Self::ids(request)?;
        let mut exit = {
            let mut inner = locked(&self.inner);
            let terminal = inner.require(session, id, "terminal/release")?;
            terminal.released = true;
            let _ = terminal.control.send(Control::Dispose);
            terminal.exit.clone()
        };
        let _ = exit.wait_for(Option::is_some).await;
        locked(&self.inner).prune_released();
        Ok(json!({}))
    }

    /// v1 `readOutputSnapshot` (:435-443): a terminal's output, released ones included.
    pub fn snapshot(&self, session: &str, id: &str) -> Option<String> {
        let inner = locked(&self.inner);
        inner
            .terminals
            .values()
            .find(|t| t.id == id && t.session_id == session)
            .map(|t| t.buffer.read())
    }

    /// v1 `readCommandLine` (:445-446).
    pub fn command_line(&self, id: &str) -> Option<String> {
        let inner = locked(&self.inner);
        inner
            .terminals
            .values()
            .find(|t| t.id == id)
            .map(|t| t.command_line.clone())
    }

    /// True while an unreleased terminal's command has not exited (Part 4 P4-D: stopping the
    /// session would end it).
    pub fn has_running(&self) -> bool {
        let inner = locked(&self.inner);
        inner
            .terminals
            .values()
            .any(|t| !t.released && t.exit_status.is_none())
    }

    /// v1 `disposeAll` (:448-459): the session ends, so every command does.
    pub async fn dispose_all(&self) {
        let exits: Vec<watch::Receiver<Option<Value>>> = {
            let mut inner = locked(&self.inner);
            inner
                .terminals
                .values_mut()
                .map(|terminal| {
                    terminal.released = true;
                    let _ = terminal.control.send(Control::Dispose);
                    terminal.exit.clone()
                })
                .collect()
        };
        for mut exit in exits {
            let _ = exit.wait_for(Option::is_some).await;
        }
        locked(&self.inner).prune_released();
    }
}

/// An output as the agent gets it, and whether it was cut.
async fn answer(
    text: String,
    gone: usize,
    ended: bool,
    files: Option<OutputFiles>,
    saved: &OnceCell<Option<String>>,
    number: &str,
) -> (String, bool) {
    if cut_middle(&text, ANSWER_HEAD_BYTES, ANSWER_TAIL_BYTES).is_none() {
        return (text, gone > 0);
    }
    let text = Arc::new(text);
    let path = match (&files, ended) {
        (Some(files), true) => {
            let write = || save(files.clone(), Arc::clone(&text), number);
            saved.get_or_init(write).await.clone()
        }
        _ => None,
    };
    let note = match (&path, ended) {
        (Some(path), _) if gone > 0 => {
            format!("Secrets removed, {gone} bytes of the middle were not kept: {path}")
        }
        (Some(path), _) => format!("Full output, secrets removed: {path}"),
        (None, false) if files.is_some() => {
            "The command still runs; ask again after it exits for a file with the full output."
                .to_owned()
        }
        (None, _) => "The omitted part was not saved.".to_owned(),
    };
    match cut_middle(&text, ANSWER_HEAD_BYTES, ANSWER_TAIL_BYTES) {
        Some(cut) => (cut.render(&note), true),
        None => (text.as_str().to_owned(), gone > 0),
    }
}

async fn save(files: OutputFiles, text: Arc<String>, number: &str) -> Option<String> {
    let name = format!("command-{}-{number}.log", files.session);
    // Redaction and the write take a while for megabytes of output.
    tokio::task::spawn_blocking(move || {
        let text = files.redaction.scrub_text(&text);
        (files.sink)(&files.thread, &name, text)
    })
    .await
    .ok()
    .flatten()
    .map(|path| path.display().to_string())
}

/// v1 `resolveEmbeddedTerminalContent` (:488-512): a tool call's `terminal` content becomes the
/// terminal's output as text. None when the update holds no terminal content.
pub fn resolve_embedded_terminals(params: &Value, terminals: &ClientTerminals) -> Option<Value> {
    let update = params.get("update")?;
    if !matches!(
        update.get("sessionUpdate").and_then(Value::as_str),
        Some("tool_call" | "tool_call_update")
    ) {
        return None;
    }
    let content = update.get("content")?.as_array()?;
    if !content
        .iter()
        .any(|entry| entry.get("type").and_then(Value::as_str) == Some("terminal"))
    {
        return None;
    }
    let session = text(params, "sessionId").unwrap_or_default();
    let mapped: Vec<Value> = content
        .iter()
        .map(|entry| {
            if entry.get("type").and_then(Value::as_str) != Some("terminal") {
                return entry.clone();
            }
            let id = text(entry, "terminalId").unwrap_or_default();
            let text = terminals
                .snapshot(session, id)
                .unwrap_or_else(|| format!("[terminal {id}]"));
            json!({"type": "content", "content": {"type": "text", "text": text}})
        })
        .collect();
    let mut resolved = params.clone();
    resolved["update"]["content"] = Value::Array(mapped);
    Some(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Part 4 P4-D: a command that still runs counts as background work until it exits or is
    /// released; an exited one does not.
    #[cfg(unix)]
    #[tokio::test]
    async fn has_running_follows_each_terminal_until_exit_or_release() {
        let terminals = ClientTerminals::new(
            ClientTerminalOptions::default(),
            std::env::temp_dir().to_string_lossy().into_owned(),
            TerminalEnvironment::default(),
        );
        assert!(!terminals.has_running());
        let done = terminals
            .create(&json!({"sessionId": "s", "command": "/bin/sh", "args": ["-c", "exit 0"]}))
            .expect("terminal");
        let done = json!({"sessionId": "s", "terminalId": done["terminalId"]});
        terminals.wait_for_exit(&done).await.expect("exit");
        assert!(!terminals.has_running(), "an exited command is not running");
        let long = terminals
            .create(
                &json!({"sessionId": "s", "command": "/bin/sh", "args": ["-c", "exec sleep 30"]}),
            )
            .expect("terminal");
        assert!(
            terminals.has_running(),
            "a command that has not exited runs"
        );
        let long = json!({"sessionId": "s", "terminalId": long["terminalId"]});
        terminals.release(&long).await.expect("release");
        assert!(
            !terminals.has_running(),
            "a released command is not running"
        );
        terminals.dispose_all().await;
    }

    /// A panic while the terminals were locked: a running command still ends and reports its exit.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_panic_under_the_lock_does_not_strand_a_running_command() {
        let terminals = ClientTerminals::new(
            ClientTerminalOptions::default(),
            std::env::temp_dir().to_string_lossy().into_owned(),
            TerminalEnvironment::default(),
        );
        let command = terminals
            .create(
                &json!({"sessionId": "s", "command": "/bin/sh", "args": ["-c", "exec sleep 30"]}),
            )
            .expect("terminal");
        let command = json!({"sessionId": "s", "terminalId": command["terminalId"]});
        let inner = Arc::clone(&terminals.inner);
        std::thread::spawn(move || {
            let _inner = inner.lock().unwrap();
            panic!("terminal request failed");
        })
        .join()
        .unwrap_err();
        terminals.kill(&command).expect("kill");
        let status = terminals.wait_for_exit(&command).await.expect("exit");
        assert_eq!(status["signal"], "SIGTERM");
        terminals.release(&command).await.expect("release");
        assert!(!terminals.has_running());
    }

    /// PERF-P1-07: once the session agent has a memory-limited scope, each terminal command gets its
    /// own, bound to it. Releasing the terminal ends that scope, detached processes included, and
    /// leaves the agent running. Without a scope commands start as before (a failure when
    /// `GOAT2_TEST_REQUIRE_MEMORY_SCOPES=1`).
    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_commands_get_their_own_scope_beside_the_session_agents() {
        use goat2_engine_api::agent_memory_limit::MemoryLimit;
        async fn eventually(mut done: impl FnMut() -> bool) -> bool {
            for _ in 0..1000 {
                if done() {
                    return true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep poll interval of a bounded wait
            }
            done()
        }
        let cgroup =
            |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
        // Gone, or ended and not reaped yet.
        let ended = |pid: u32| {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map_or(true, |stat| stat.contains(") Z "))
        };
        let mut agent_launch = Launch::new("/bin/sh").arg("-c").arg("exec sleep 30");
        agent_launch.memory_limit = MemoryLimit::Own;
        let mut agent = ChildProcess::spawn(&agent_launch).unwrap();
        let terminals = ClientTerminals::new(
            ClientTerminalOptions::default(),
            std::env::temp_dir().to_string_lossy().into_owned(),
            TerminalEnvironment::default(),
        );
        let before = terminals.launch("sh", &[], "/", Vec::new()).unwrap();
        assert_eq!(before.memory_limit, MemoryLimit::None);
        let Some(scope) = agent.memory_placement().wait().await else {
            // No scope on this machine (not Linux, or limits unavailable): nothing to bind to.
            agent.terminate_group().await;
            let required = std::env::var_os("GOAT2_TEST_REQUIRE_MEMORY_SCOPES");
            assert!(required.is_none_or(|v| v != "1"), "memory scopes required");
            return;
        };
        terminals.set_agent_scope(scope.clone());
        let after = terminals.launch("sh", &[], "/", Vec::new()).unwrap();
        assert_eq!(after.memory_limit, MemoryLimit::ToolOf(scope.clone()));
        // The command starts a detached process, prints both pids and keeps running; the cgroups are
        // read from outside (they are placed in the background right after the spawn).
        let script = "setsid sleep 30 >/dev/null 2>&1 & echo $$ $!; exec sleep 30";
        let created = terminals
            .create(&json!({"sessionId": "s", "command": "/bin/sh", "args": ["-c", script]}))
            .expect("terminal");
        let id = json!({"sessionId": "s", "terminalId": created["terminalId"]});
        let mut pids = Vec::new();
        eventually(|| {
            let terminal = id["terminalId"].as_str().unwrap_or_default();
            let output = terminals.snapshot("s", terminal).unwrap_or_default();
            let line = output.split_once('\n');
            pids = line
                .map(|(pids, _)| pids.split(' ').filter_map(|p| p.parse().ok()).collect())
                .unwrap_or_default();
            pids.len() == 2
        })
        .await;
        let [command, detached] = pids[..] else {
            panic!("the terminal did not print its pids: {pids:?}");
        };
        let placed = eventually(|| {
            cgroup(command).contains("/goat2-tool-") && cgroup(command) == cgroup(detached)
        })
        .await;
        let cgroups = (cgroup(command), cgroup(detached));
        terminals.release(&id).await.expect("release");
        let stopped = eventually(|| ended(command) && ended(detached)).await;
        let agent_cgroup = cgroup(agent.pid());
        terminals.dispose_all().await;
        agent.terminate_group().await;
        assert!(placed, "{cgroups:?}");
        assert!(stopped, "the released terminal left a process behind");
        let unit = format!("/{}", scope.unit());
        assert!(agent_cgroup.trim_end().ends_with(&unit), "{agent_cgroup}");
    }

    #[test]
    fn output_is_trimmed_from_the_start_at_a_character_boundary() {
        let mut buffer = OutputBuffer::new(4);
        buffer.append("ab".as_bytes().to_vec());
        assert_eq!((buffer.read(), buffer.truncated), ("ab".to_owned(), false));
        // "é" is two bytes; seven bytes in, four kept: the first kept byte is é's second.
        buffer.append("é123".as_bytes().to_vec());
        assert!(buffer.truncated);
        assert_eq!(buffer.bytes, 4);
        assert_eq!(buffer.read(), "123");
        let mut buffer = OutputBuffer::new(100);
        buffer.append(b"abcdef".to_vec());
        assert_eq!(buffer.trim_start(4), 4);
        assert_eq!(buffer.read(), "ef");
        assert_eq!(buffer.trim_start(10), 2);
        assert_eq!(buffer.read(), "");
    }

    #[test]
    fn each_pipe_keeps_split_characters_whole() {
        let mut decoder = Utf8Stream::default();
        let snowman = "\u{2603}".to_owned();
        let bytes = snowman.as_bytes();
        assert_eq!(decoder.push(&bytes[..1]), b"");
        assert_eq!(decoder.push(&bytes[1..]), bytes);
        // An invalid byte is replaced; a byte-order mark is kept.
        assert_eq!(
            String::from_utf8(decoder.push(&[0xEF, 0xBB, 0xBF, b'a', 0xFF, b'b'])).unwrap(),
            "\u{FEFF}a\u{FFFD}b"
        );
        assert_eq!(decoder.push(&[0xE2, 0x98]), b"");
        assert_eq!(String::from_utf8(decoder.finish()).unwrap(), "\u{FFFD}");
    }

    #[test]
    fn the_retained_output_of_every_terminal_is_bounded() {
        let mut inner = Inner::default();
        for number in 1..=3 {
            let (control, _) = mpsc::unbounded_channel();
            let (_, exit) = watch::channel(None);
            let mut buffer = OutputBuffer::new(MAX_OUTPUT_BYTE_LIMIT);
            buffer.append(vec![b'x'; 7 * 1024 * 1024]);
            inner.terminals.insert(
                number,
                Terminal {
                    id: format!("goat2-term-{number}"),
                    session_id: "s".into(),
                    command_line: "x".into(),
                    buffer,
                    exit_status: None,
                    exit,
                    control,
                    released: number == 1,
                    agent_limit: false,
                    saved: Arc::default(),
                },
            );
        }
        inner.enforce_total_output_limit();
        let total: usize = inner.terminals.values().map(|t| t.buffer.bytes).sum();
        assert_eq!(total, MAX_RETAINED_OUTPUT_BYTES);
        // The oldest lost its output first.
        assert_eq!(inner.terminals[&1].buffer.bytes, 2 * 1024 * 1024);
        assert!(
            inner
                .require("s", "goat2-term-1", "terminal/output")
                .is_err()
        );
        assert!(
            inner
                .require("other", "goat2-term-2", "terminal/output")
                .is_err()
        );
        assert!(
            inner
                .require("s", "goat2-term-2", "terminal/output")
                .is_ok()
        );
    }

    #[test]
    fn host_identity_stays_out_of_commands() {
        for name in [
            "GOAT_ACP_MCP_AUTHORIZATION",
            "goat_thread_id",
            "T3_ACP_MCP_ENDPOINT",
            "GOAT2_HOST_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_SOCKET",
            "GOAT2_PASSKEY_HELPER",
            "GOAT2_DATA_DIR",
            "GOAT2_HOST_PORT",
            "GOAT2_HOST_OWNER",
            "GOAT2_APP_OWNER_ID",
            "GOAT2_ENGINE_HELPER_ENTRY",
            "GOAT2_FORGE_HELPER_ENTRY",
            "ELECTRON_RUN_AS_NODE",
            "T3CODE_THREAD_ID",
        ] {
            assert!(is_host_identity(name), "{name}");
        }
        for name in ["PATH", "HOME", "DEVIN_API_KEY", "GOATEE"] {
            assert!(!is_host_identity(name), "{name}");
        }
    }
}

#[cfg(all(test, unix))]
#[path = "client_terminals_output_tests.rs"]
mod output_tests;
