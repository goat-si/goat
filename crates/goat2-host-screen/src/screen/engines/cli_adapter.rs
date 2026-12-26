//! Wrapped external browser CLIs as agent tab engines (PRD Part 4-02 section 2.8): one short-lived
//! process per call, started with a direct argv (never a shell), a scrubbed environment and a
//! deadline, answering one JSON object on stdout.
//!
//! The wrapped CLI contract, for an executable `<cli>`:
//!
//! | call | argv | success answer |
//! |---|---|---|
//! | open | `open --json -- <url>` | `{"ok":true,"tab":"<id>","url":..,"title":..}` |
//! | navigate | `navigate --json --tab <id> -- <url>` | page |
//! | back, forward | `back --json --tab <id>`, `forward --json --tab <id>` | page plus `moved` |
//! | reload, status | `reload --json --tab <id>`, `info --json --tab <id>` | page |
//! | read_page | `read --json --tab <id>` | page plus `text` |
//! | close | `close --json --tab <id>` | `{"ok":true}` |
//!
//! A failure answers `{"ok":false,"error":{"code":"tab_closed|blocked_host|no_history|not_running|not_signed_in|busy|..."}}`.
//!
//! Everything fails closed:
//! - the executable is one allowed bare name ([ALLOWED_EXECUTABLES], `.exe` on Windows) found as a
//!   regular, executable file in a folder of `goat2_engine_api::path_env::executable_folders`
//!   (absolute, `..`-free); any other name or path is refused;
//! - readiness is a lookup only: it never starts a process, so the automatic order costs no
//!   launch per open, and a missing CLI reads `not_installed`;
//! - every argument is checked before the spawn: no NUL or control characters, a bounded length,
//!   and no positional value (URL, tab id) that could read as a flag;
//! - a URL must pass the host's agent URL rule narrowed to http(s) and `about:blank`
//!   ([super::aside::agent_page_url]: one plain form, no userinfo, no obfuscated host, tier A
//!   refused), and the live browser policy (agent access, blocked hosts) is checked before the call;
//!   after a zero exit every result but close must report a page that passes the same rule and
//!   policy, or the tab is closed, forgotten and refused with no title or text;
//! - tab ids are minted here (`<prefix><32 hex>`) and bound to the thread that opened them; the CLI's
//!   own tab id never leaves the host;
//! - the answer must be one JSON object (at most [MAX_JSON_DEPTH] deep) with `ok` set, and a success
//!   needs exit status 0 as well;
//! - stdout is capped at [MAX_CLI_STDOUT_BYTES] and stderr (drained concurrently, never returned) at
//!   [MAX_CLI_STDERR_BYTES]; overflow or the deadline kills the process and refuses the call
//!   (`unavailable`);
//! - an operation the CLI does not implement is refused (`unsupported_op`), never answered as done;
//! - only `url`, `title`, `moved` and (read_page only) `text` reach the agent, redacted like every
//!   observed page;
//! - an open reserves its tab slot before the CLI runs, so concurrent opens never pass the cap.

use super::aside::{
    RECHECK_AFTER, agent_page_url, blocked_by, ok, page_refusal, read_page_value,
    redact_page_fields, refused,
};
use super::port::ExternalTabEngine;
use crate::screen::headless_browser::request_tab;
use crate::screen::relay::TabSend;
use async_trait::async_trait;
use goat2_contracts::screen_relay::{
    ScreenBrowserPolicy, ScreenRelayTabId, ScreenRelayThreadKey, ScreenTabHistoryDirection,
    ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason, ScreenTabRequest,
    ScreenTabUnknownReason,
};
use goat2_contracts::{BrowserEngine, EngineDiagnosis, EngineDiagnosisState, ThreadId};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::Instant;

/// Most stdout bytes one call may print; more kills the process and fails the call.
pub const MAX_CLI_STDOUT_BYTES: usize = 1024 * 1024;
/// Most stderr bytes one call may print; more kills the process and fails the call.
pub const MAX_CLI_STDERR_BYTES: usize = 64 * 1024;
/// Deepest nesting of arrays and objects an answer may have.
pub const MAX_JSON_DEPTH: usize = 16;
/// Longest single argument.
const MAX_ARG_BYTES: usize = 8 * 1024;
/// Longest executable name.
const MAX_EXECUTABLE_NAME: usize = 64;
/// Longest tab id the CLI may answer.
const MAX_ENGINE_TAB_ID: usize = 128;
/// Most tabs one engine holds; a full table refuses new tabs.
const MAX_TABS: usize = 1024;
/// The only executable basenames a wrapped CLI may have (`.exe` added on Windows).
pub const ALLOWED_EXECUTABLES: &[&str] = &["ego"];
/// Longest one call may run, even when the caller's deadline is later.
const CALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// A wrapped CLI's fixed identity and its next-step texts (fixed vocabulary, never CLI output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrappedCliSpec {
    pub engine: BrowserEngine,
    /// Bare executable name, looked up in PATH and the standard bin folders.
    pub executable: &'static str,
    /// Prefix of the tab ids this engine mints (never collides with another engine's).
    pub tab_prefix: &'static str,
    pub next_install: &'static str,
    pub next_open: &'static str,
    pub next_sign_in: &'static str,
    pub next_busy: &'static str,
}

impl WrappedCliSpec {
    /// The Ego browser through its `ego` command line.
    pub fn ego() -> Self {
        Self {
            engine: BrowserEngine::Ego,
            executable: "ego",
            tab_prefix: "ego-",
            next_install: "Install the Ego command line on this machine; GOAT browser serves tabs until then",
            next_open: "Open Ego on this machine; GOAT checks it again on a later tab",
            next_sign_in: "Sign in to Ego on this machine",
            next_busy: "Ego did not answer within 2 seconds; GOAT checks it again on a later tab",
        }
    }
}

/// What one finished CLI call printed: its exit status and its (bounded) stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
}

/// Why a CLI call produced no output to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliRunError {
    /// The executable is gone: nothing ran.
    NotInstalled,
    /// The process could not start: nothing ran.
    SpawnFailed,
    /// The deadline passed; the process was killed and may have acted.
    Timeout,
    /// stdout or stderr went past its cap; the process was killed and may have acted.
    OutputTooLarge,
    /// Reading its output or status failed.
    Io,
}

/// Finds and runs a wrapped CLI (the real process, or a fake in tests).
#[async_trait]
pub trait WrappedCliRunner: Send + Sync {
    /// The executable for a bare name, or None when it is not installed (or the name is unsafe).
    fn locate(&self, executable: &str) -> Option<PathBuf>;
    /// Runs `program` with exactly `args` before `deadline`.
    async fn run(
        &self,
        program: &Path,
        args: &[String],
        deadline: Instant,
    ) -> Result<CliOutput, CliRunError>;
}

/// Runs wrapped CLIs as child processes.
#[derive(Debug, Default)]
pub struct ProcessCliRunner;

#[async_trait]
impl WrappedCliRunner for ProcessCliRunner {
    fn locate(&self, executable: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        locate_in(
            goat2_engine_api::path_env::executable_folders(&path),
            executable,
        )
    }

    async fn run(
        &self,
        program: &Path,
        args: &[String],
        deadline: Instant,
    ) -> Result<CliOutput, CliRunError> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow as _;
        if !program.is_absolute() || !args.iter().all(|a| arg_ok(a)) {
            return Err(CliRunError::SpawnFailed);
        }
        // It drives the person's own browser, so it cannot run behind the Vault fence.
        let started = goat2_host_kit::fenced_start::unfenced(program).await;
        let (program, first) = started.map_err(|error| {
            tracing::warn!(%error, "a browser's command line tool is not used while the Vault fence is on");
            CliRunError::SpawnFailed
        })?;
        let mut command = tokio::process::Command::new(program);
        command
            .args(first)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .no_console_window();
        goat2_engine_api::process::scrub_host_runtime_env(command.as_std_mut());
        // Spawn lock, kill on drop and (Windows) a job for the whole tree.
        let mut child =
            goat2_engine_api::spawn_guard::OwnedChild::spawn(&mut command).map_err(|e| match e
                .kind()
            {
                std::io::ErrorKind::NotFound => CliRunError::NotInstalled,
                _ => CliRunError::SpawnFailed,
            })?;
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(CliRunError::SpawnFailed);
        };
        let status = async { child.wait().await.map(|s| s.success()) };
        // On overflow or timeout this returns early and dropping the child kills it.
        collect_output(stdout, stderr, status, deadline).await
    }
}

/// Reads both streams within their caps, then the exit status, all before `deadline`.
pub(super) async fn collect_output<O, E, W>(
    stdout: O,
    stderr: E,
    status: W,
    deadline: Instant,
) -> Result<CliOutput, CliRunError>
where
    O: AsyncRead + Unpin,
    E: AsyncRead + Unpin,
    W: Future<Output = std::io::Result<bool>>,
{
    let work = async {
        let (stdout, _stderr) = tokio::try_join!(
            read_capped(stdout, MAX_CLI_STDOUT_BYTES),
            read_capped(stderr, MAX_CLI_STDERR_BYTES)
        )?;
        let success = status.await.map_err(|_| CliRunError::Io)?;
        Ok(CliOutput { success, stdout })
    };
    tokio::time::timeout_at(deadline, work)
        .await
        .unwrap_or(Err(CliRunError::Timeout))
}

/// Reads a stream to its end, failing as soon as it passes `limit` bytes.
async fn read_capped(reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>, CliRunError> {
    let mut buf = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut buf)
        .await
        .map_err(|_| CliRunError::Io)?;
    if buf.len() > limit {
        return Err(CliRunError::OutputTooLarge);
    }
    Ok(buf)
}

/// The first regular, executable file named `executable` (an [ALLOWED_EXECUTABLES] name) in an
/// absolute, `..`-free folder of `dirs`.
pub(super) fn locate_in(
    dirs: impl IntoIterator<Item = PathBuf>,
    executable: &str,
) -> Option<PathBuf> {
    if !executable_name_ok(executable) || !ALLOWED_EXECUTABLES.contains(&executable) {
        return None;
    }
    let file = if cfg!(windows) {
        format!("{executable}.exe")
    } else {
        executable.to_owned()
    };
    dirs.into_iter()
        .filter(|dir| {
            dir.is_absolute()
                && !dir
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
        })
        .map(|dir| dir.join(&file))
        .find(|path| is_runnable_file(path))
}

/// A bare executable name: ASCII letters, digits, `-`, `_` and `.`, no path, no `..`, no
/// leading `-`.
pub(super) fn executable_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_EXECUTABLE_NAME
        && !name.contains("..")
        && !name.starts_with(['-', '.'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_runnable_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && has_exec_bit(&meta))
}

#[cfg(unix)]
fn has_exec_bit(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn has_exec_bit(_meta: &std::fs::Metadata) -> bool {
    true
}

/// One argument: non-empty, bounded, with no NUL or other control character.
pub(super) fn arg_ok(arg: &str) -> bool {
    !arg.is_empty() && arg.len() <= MAX_ARG_BYTES && !arg.chars().any(char::is_control)
}

/// A positional value: a valid argument that cannot read as a flag.
pub(super) fn positional_ok(value: &str) -> bool {
    arg_ok(value) && !value.starts_with('-')
}

/// A tab id the CLI answered: short, plain ASCII, starting with a letter or digit.
pub(super) fn engine_tab_id_ok(id: &str) -> bool {
    id.len() <= MAX_ENGINE_TAB_ID
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

/// The plain form of a URL the CLI may load, or None: [agent_page_url] of a bounded URL without
/// control characters or whitespace that cannot read as a flag. The answer is the text checked
/// against blocked hosts and sent to the CLI.
pub(super) fn cli_url(raw: &str) -> Option<String> {
    if raw.len() > MAX_ARG_BYTES
        || raw.starts_with('-')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let plain = agent_page_url(raw)?;
    positional_ok(&plain).then_some(plain)
}

/// The argv of one call: the verb, `--json`, an optional `--tab <id>` and an optional URL after
/// `--`. None when any part fails validation.
pub(super) fn build_args(verb: &str, tab: Option<&str>, url: Option<&str>) -> Option<Vec<String>> {
    let mut argv = vec![verb.to_owned(), "--json".to_owned()];
    if let Some(tab) = tab {
        if !engine_tab_id_ok(tab) {
            return None;
        }
        argv.extend(["--tab".to_owned(), tab.to_owned()]);
    }
    if let Some(url) = url {
        if !positional_ok(url) {
            return None;
        }
        argv.extend(["--".to_owned(), url.to_owned()]);
    }
    argv.iter().all(|a| arg_ok(a)).then_some(argv)
}

/// Whether `bytes` nests arrays and objects at most `max` deep (strings and escapes skipped).
pub(super) fn json_depth_within(bytes: &[u8], max: usize) -> bool {
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for &b in bytes {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max {
                    return false;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}

/// A failure answer's code, from a fixed vocabulary (the CLI's own text never travels on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ErrorCode {
    TabClosed,
    BlockedHost,
    NoHistory,
    NotRunning,
    NotSignedIn,
    Busy,
    Other,
}

impl ErrorCode {
    fn of(envelope: &Map<String, Value>) -> Self {
        let code = envelope
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        match code {
            "tab_closed" => Self::TabClosed,
            "blocked_host" => Self::BlockedHost,
            "no_history" => Self::NoHistory,
            "not_running" => Self::NotRunning,
            "not_signed_in" => Self::NotSignedIn,
            "busy" => Self::Busy,
            _ => Self::Other,
        }
    }
}

/// A well-formed answer.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Reply {
    Ok(Map<String, Value>),
    Error(ErrorCode),
}

/// Why a call has no well-formed answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    /// An argument failed validation: nothing was started.
    Invalid,
    /// Nothing ran (missing executable, spawn failure).
    NotStarted,
    NotInstalled,
    Timeout,
    /// Killed for printing too much.
    Overflow,
    /// Nonzero exit status without a failure answer.
    Exit,
    /// Not one JSON object with `ok`, or nested too deep.
    Malformed,
    Io,
}

impl From<CliRunError> for Failure {
    fn from(error: CliRunError) -> Self {
        match error {
            CliRunError::NotInstalled => Self::NotInstalled,
            CliRunError::SpawnFailed => Self::NotStarted,
            CliRunError::Timeout => Self::Timeout,
            CliRunError::OutputTooLarge => Self::Overflow,
            CliRunError::Io => Self::Io,
        }
    }
}

/// Reads one answer. A success needs `ok: true` and exit status 0; a failure answer is read with
/// any exit status.
pub(super) fn parse_envelope(stdout: &[u8], success: bool) -> Result<Reply, Failure> {
    if stdout.len() > MAX_CLI_STDOUT_BYTES {
        return Err(Failure::Overflow);
    }
    if !json_depth_within(stdout, MAX_JSON_DEPTH) {
        return Err(Failure::Malformed);
    }
    let Ok(Value::Object(envelope)) = serde_json::from_slice::<Value>(stdout) else {
        return Err(if success {
            Failure::Malformed
        } else {
            Failure::Exit
        });
    };
    match envelope.get("ok") {
        Some(Value::Bool(true)) if success => Ok(Reply::Ok(envelope)),
        Some(Value::Bool(false)) => Ok(Reply::Error(ErrorCode::of(&envelope))),
        _ if !success => Err(Failure::Exit),
        _ => Err(Failure::Malformed),
    }
}

struct Checked {
    at: Instant,
    diagnosis: EngineDiagnosis,
}

/// A wrapped CLI serving agent tabs on this machine.
pub struct WrappedCliBrowserEngine {
    device: String,
    spec: WrappedCliSpec,
    runner: Arc<dyn WrappedCliRunner>,
    policy: Mutex<ScreenBrowserPolicy>,
    checked: Mutex<Option<Checked>>,
    /// (thread key, minted tab id) -> the CLI's own tab id.
    tabs: Mutex<HashMap<(String, String), String>>,
    /// Opens holding a tab slot while their CLI call runs.
    opening: AtomicUsize,
    max_tabs: usize,
}

impl std::fmt::Debug for WrappedCliBrowserEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WrappedCliBrowserEngine")
            .field("device", &self.device)
            .field("engine", &self.spec.engine)
            .finish()
    }
}

impl WrappedCliBrowserEngine {
    pub fn new(
        device: impl Into<String>,
        spec: WrappedCliSpec,
        runner: Arc<dyn WrappedCliRunner>,
    ) -> Self {
        Self {
            device: device.into(),
            spec,
            runner,
            policy: Mutex::new(ScreenBrowserPolicy {
                generation: 0,
                agent_access: true,
                blocked_browser_hosts: Vec::new(),
                capture_redaction: None,
            }),
            checked: Mutex::new(None),
            tabs: Mutex::new(HashMap::new()),
            opening: AtomicUsize::new(0),
            max_tabs: MAX_TABS,
        }
    }

    /// The Ego browser through its installed command line.
    pub fn ego(device: impl Into<String>) -> Self {
        Self::new(device, WrappedCliSpec::ego(), Arc::new(ProcessCliRunner))
    }

    fn checked(&self) -> MutexGuard<'_, Option<Checked>> {
        self.checked.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tabs(&self) -> MutexGuard<'_, HashMap<(String, String), String>> {
        self.tabs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn policy(&self) -> ScreenBrowserPolicy {
        self.policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn blocked(&self, url: &str) -> bool {
        blocked_by(&self.policy(), url)
    }

    /// Why the page a zero-exit reply reports is one no agent tab may stay on ([page_refusal]: a
    /// missing or restricted URL, a blocked host or agent access off).
    fn page_problem(&self, reply: &Map<String, Value>) -> Option<ScreenTabRefusalReason> {
        page_refusal(&self.policy(), reply.get("url").and_then(Value::as_str))
    }

    /// Holds one tab slot for an open in flight, or None when the table (with the opens already
    /// in flight) is full. Checked and taken under the table's lock.
    fn reserve_slot(&self) -> Option<Slot<'_>> {
        let tabs = self.tabs();
        if tabs.len() + self.opening.load(Ordering::SeqCst) >= self.max_tabs {
            return None;
        }
        self.opening.fetch_add(1, Ordering::SeqCst);
        Some(Slot(&self.opening))
    }

    /// Readiness, from a recent check or a new lookup. Never starts a process: the CLI is ready
    /// when its executable is installed, and a call that finds it not running forgets that.
    pub async fn diagnose(&self) -> EngineDiagnosis {
        if let Some(checked) = self.checked().as_ref()
            && (checked.diagnosis.state == EngineDiagnosisState::Ready
                || checked.at.elapsed() < RECHECK_AFTER)
        {
            return checked.diagnosis.clone();
        }
        let (state, next_step) = match self.runner.locate(self.spec.executable) {
            Some(_) => (EngineDiagnosisState::Ready, ""),
            None => (EngineDiagnosisState::NotInstalled, self.spec.next_install),
        };
        let diagnosis = EngineDiagnosis {
            device: self.device.clone(),
            engine: self.spec.engine.clone(),
            state,
            next_step: (!next_step.is_empty()).then(|| next_step.to_owned()),
            checked_at: crate::util::now_rfc3339(),
        };
        *self.checked() = Some(Checked {
            at: Instant::now(),
            diagnosis: diagnosis.clone(),
        });
        diagnosis
    }

    /// After a failed call: remembers the engine as not ready (with `state`), so the automatic
    /// order skips it until [RECHECK_AFTER].
    fn mark_not_ready(&self, state: EngineDiagnosisState, next_step: &str) {
        let mut checked = self.checked();
        *checked = Some(Checked {
            at: Instant::now(),
            diagnosis: EngineDiagnosis {
                device: self.device.clone(),
                engine: self.spec.engine.clone(),
                state,
                next_step: (!next_step.is_empty()).then(|| next_step.to_owned()),
                checked_at: crate::util::now_rfc3339(),
            },
        });
    }

    /// Forgets a ready answer after a failed call, so the next tab looks again.
    fn forget_ready(&self) {
        let mut checked = self.checked();
        if checked
            .as_ref()
            .is_some_and(|c| c.diagnosis.state == EngineDiagnosisState::Ready)
        {
            *checked = None;
        }
    }

    async fn call(
        &self,
        program: &Path,
        argv: &[String],
        deadline: Instant,
    ) -> Result<Reply, Failure> {
        if !argv.iter().all(|a| arg_ok(a)) {
            return Err(Failure::Invalid);
        }
        let deadline = deadline.min(Instant::now() + CALL_BUDGET);
        let out = self.runner.run(program, argv, deadline).await?;
        parse_envelope(&out.stdout, out.success)
    }

    /// One tab call: its success answer, or the [TabSend] it ends with.
    async fn tab_call(
        &self,
        argv: Vec<String>,
        deadline: Instant,
        effecting: bool,
        key: Option<&(String, String)>,
    ) -> Result<Map<String, Value>, TabSend> {
        let Some(program) = self.runner.locate(self.spec.executable) else {
            self.forget_ready();
            return Err(refused(ScreenTabRefusalReason::Unavailable));
        };
        match self.call(&program, &argv, deadline).await {
            Ok(Reply::Ok(reply)) => Ok(reply),
            Ok(Reply::Error(code)) => Err(self.refusal_for(code, effecting, key)),
            Err(failure) => Err(self.failed(failure, effecting)),
        }
    }

    fn refusal_for(
        &self,
        code: ErrorCode,
        effecting: bool,
        key: Option<&(String, String)>,
    ) -> TabSend {
        match code {
            ErrorCode::TabClosed => {
                if let Some(key) = key {
                    self.tabs().remove(key);
                }
                refused(ScreenTabRefusalReason::TabClosed)
            }
            ErrorCode::BlockedHost => refused(ScreenTabRefusalReason::BlockedHost),
            ErrorCode::NoHistory => refused(ScreenTabRefusalReason::NoHistoryEntry),
            ErrorCode::NotRunning => {
                self.mark_not_ready(EngineDiagnosisState::NotRunning, self.spec.next_open);
                refused(ScreenTabRefusalReason::Unavailable)
            }
            ErrorCode::NotSignedIn => {
                self.mark_not_ready(EngineDiagnosisState::NotSignedIn, self.spec.next_sign_in);
                refused(ScreenTabRefusalReason::Unavailable)
            }
            ErrorCode::Busy => {
                self.mark_not_ready(EngineDiagnosisState::Busy, self.spec.next_busy);
                refused(ScreenTabRefusalReason::Unavailable)
            }
            ErrorCode::Other if effecting => lost(),
            ErrorCode::Other => refused(ScreenTabRefusalReason::Unavailable),
        }
    }

    fn failed(&self, failure: Failure, effecting: bool) -> TabSend {
        if failure != Failure::Invalid {
            self.forget_ready();
        }
        match failure {
            // Nothing ran, or the process was killed for its deadline or its output.
            Failure::Invalid
            | Failure::NotStarted
            | Failure::NotInstalled
            | Failure::Timeout
            | Failure::Overflow => refused(ScreenTabRefusalReason::Unavailable),
            Failure::Exit | Failure::Malformed | Failure::Io if effecting => lost(),
            Failure::Exit | Failure::Malformed | Failure::Io => {
                refused(ScreenTabRefusalReason::Unavailable)
            }
        }
    }

    /// Closes a CLI tab the agent must not keep (best effort: the refusal stands either way).
    async fn close_quietly(&self, engine_tab: &str, deadline: Instant) {
        if let Some(argv) = build_args("close", Some(engine_tab), None) {
            let _ = self.tab_call(argv, deadline, true, None).await;
        }
    }

    /// Whether `id` has the shape this engine mints.
    fn minted(&self, id: &str) -> bool {
        id.strip_prefix(self.spec.tab_prefix).is_some_and(|rest| {
            rest.len() == 32
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    }

    /// Serves one request (see the module docs for which).
    pub async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        match &request {
            ScreenTabRequest::Open { url } => {
                return self.open(thread_key, url.as_str(), deadline).await;
            }
            ScreenTabRequest::OpenInEngine {
                url,
                engine,
                profile,
            } => {
                if *engine != self.spec.engine || profile.is_some() {
                    return refused(ScreenTabRefusalReason::UnsupportedOp);
                }
                return self.open(thread_key, url.as_str(), deadline).await;
            }
            _ => {}
        }
        let Some(tab) = request_tab(&request) else {
            return refused(ScreenTabRefusalReason::UnsupportedOp);
        };
        if tab.thread_id.as_str() != thread_key.as_str() {
            return refused(ScreenTabRefusalReason::NotOwner);
        }
        if !self.minted(tab.tab_id.as_str()) {
            return refused(ScreenTabRefusalReason::TabClosed);
        }
        let key = (
            thread_key.as_str().to_owned(),
            tab.tab_id.as_str().to_owned(),
        );
        let Some(engine_tab) = self.tabs().get(&key).cloned() else {
            return refused(ScreenTabRefusalReason::TabClosed);
        };
        let is_close = matches!(request, ScreenTabRequest::Close { .. });
        if !is_close && !self.policy().agent_access {
            return refused(ScreenTabRefusalReason::BlockedHost);
        }
        let (verb, url, effecting) = match &request {
            ScreenTabRequest::Navigate { url, .. } => {
                let Some(url) = cli_url(url.as_str()) else {
                    return refused(ScreenTabRefusalReason::RestrictedUrl);
                };
                if self.blocked(&url) {
                    return refused(ScreenTabRefusalReason::BlockedHost);
                }
                ("navigate", Some(url), true)
            }
            ScreenTabRequest::History { direction, .. } => match direction {
                ScreenTabHistoryDirection::Back => ("back", None, true),
                ScreenTabHistoryDirection::Forward => ("forward", None, true),
            },
            ScreenTabRequest::Reload { .. } => ("reload", None, true),
            ScreenTabRequest::Close { .. } => ("close", None, true),
            ScreenTabRequest::Status { .. } => ("info", None, false),
            ScreenTabRequest::ReadPage { .. } => ("read", None, false),
            _ => return refused(ScreenTabRefusalReason::UnsupportedOp),
        };
        let Some(argv) = build_args(verb, Some(&engine_tab), url.as_deref()) else {
            return refused(ScreenTabRefusalReason::RestrictedUrl);
        };
        let reply = match self.tab_call(argv, deadline, effecting, Some(&key)).await {
            Ok(reply) => reply,
            Err(sent) => return sent,
        };
        if is_close {
            self.tabs().remove(&key);
            return ok(None, json!({}));
        }
        if let Some(reason) = self.page_problem(&reply) {
            self.close_quietly(&engine_tab, deadline).await;
            self.tabs().remove(&key);
            return refused(reason);
        }
        if matches!(request, ScreenTabRequest::History { .. })
            && reply.get("moved") == Some(&Value::Bool(false))
        {
            return refused(ScreenTabRefusalReason::NoHistoryEntry);
        }
        let value = match &request {
            ScreenTabRequest::ReadPage {
                max_chars, offset, ..
            } => read_page_value(page_value(&reply, true), *offset, *max_chars),
            _ => page_value(&reply, false),
        };
        ok(None, value)
    }

    async fn open(
        &self,
        thread_key: &ScreenRelayThreadKey,
        raw_url: &str,
        deadline: Instant,
    ) -> TabSend {
        let Some(url) = cli_url(raw_url) else {
            return refused(ScreenTabRefusalReason::RestrictedUrl);
        };
        if self.blocked(&url) {
            return refused(ScreenTabRefusalReason::BlockedHost);
        }
        // A full table refuses the new tab; a live tab is never forgotten to make room.
        let Some(_slot) = self.reserve_slot() else {
            return refused(ScreenTabRefusalReason::TabLimit);
        };
        let Some(argv) = build_args("open", None, Some(&url)) else {
            return refused(ScreenTabRefusalReason::RestrictedUrl);
        };
        let reply = match self.tab_call(argv, deadline, true, None).await {
            Ok(reply) => reply,
            Err(sent) => return sent,
        };
        let Some(engine_tab) = reply
            .get("tab")
            .and_then(Value::as_str)
            .filter(|id| engine_tab_id_ok(id))
            .map(str::to_owned)
        else {
            // A tab may have opened that the CLI did not name in a usable form: never driven.
            self.forget_ready();
            return lost();
        };
        if let Some(reason) = self.page_problem(&reply) {
            self.close_quietly(&engine_tab, deadline).await;
            return refused(reason);
        }
        let id = format!("{}{}", self.spec.tab_prefix, uuid::Uuid::new_v4().simple());
        let Some(tab_id) = ScreenRelayTabId::new(id.clone()) else {
            self.close_quietly(&engine_tab, deadline).await;
            return refused(ScreenTabRefusalReason::Unavailable);
        };
        self.tabs()
            .insert((thread_key.as_str().to_owned(), id), engine_tab);
        let tab_ref = ScreenTabRef {
            thread_id: ThreadId::new(thread_key.as_str()),
            tab_id,
            generation: 1,
        };
        ok(Some(tab_ref), page_value(&reply, false))
    }
}

/// A tab slot held by an open in flight; dropping it frees the slot (the open recorded its tab
/// first, or failed).
struct Slot<'a>(&'a AtomicUsize);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The fields of a reply that reach the agent (`url`, `title`, `moved`, and `text` only when
/// `with_text`), redacted.
fn page_value(reply: &Map<String, Value>, with_text: bool) -> Value {
    let mut out = Map::new();
    let fields: &[&str] = if with_text {
        &["url", "title", "text"]
    } else {
        &["url", "title"]
    };
    for field in fields {
        if let Some(Value::String(text)) = reply.get(*field) {
            out.insert((*field).to_owned(), Value::String(text.clone()));
        }
    }
    if let Some(Value::Bool(moved)) = reply.get("moved") {
        out.insert("moved".to_owned(), Value::Bool(*moved));
    }
    let mut value = Value::Object(out);
    redact_page_fields(&mut value);
    value
}

/// A call that may have acted without a usable answer.
fn lost() -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Unknown {
        reason: ScreenTabUnknownReason::LostChannel,
    })
}

#[async_trait]
impl ExternalTabEngine for WrappedCliBrowserEngine {
    fn engine(&self) -> BrowserEngine {
        self.spec.engine.clone()
    }

    async fn diagnose(&self) -> EngineDiagnosis {
        WrappedCliBrowserEngine::diagnose(self).await
    }

    async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        WrappedCliBrowserEngine::send(self, thread_key, request, deadline).await
    }

    async fn apply_browser_policy(&self, policy: ScreenBrowserPolicy) {
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = policy;
    }
}

#[cfg(test)]
#[path = "cli_adapter_tests.rs"]
mod tests;
