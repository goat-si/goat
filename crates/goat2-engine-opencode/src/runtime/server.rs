//! The OpenCode server a session talks to: one GOAT owns (`opencode serve` on loopback, one per
//! session, killed with its process group) or a configured external one GOAT never starts or stops.
//!
//! Ported from the helper's two launchers, which differ only in their environment
//! (`apps/engine-helper/src/engines/opencode/runtime.ts` `startServer` and
//! `apps/engine-helper/src/engines/opencode2/runtime.ts` `launchOwned`): pick a free loopback port,
//! start `<binary> <args> serve --hostname=127.0.0.1 --port=<port>`, wait up to the startup timeout
//! for `opencode server listening ... on <url>` on stdout, and start again on a new port (three
//! tries) when the process exits saying its address was in use. The child is spawned through
//! [goat2_engine_sdk::process::ChildProcess] (its own process group, `nice` +10, npm shims followed on
//! Windows without `cmd.exe`, the host's identity variables removed, every spawn inside
//! `goat2_engine_api::spawn_guard::spawn_locked`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_engine_api::{ProgramStatus, RunningProgram, agent_memory_limit::MemoryLimit};
use goat2_engine_sdk::process::{ChildProcess, Launch};
use regex::Regex;
use tokio::io::AsyncReadExt;
use tokio::sync::watch;

use super::http::basic_auth_token;
use crate::select::{self, Failure};

/// How long a new server may take to announce itself (both helper launchers: 15 s).
pub(crate) const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ATTEMPTS: usize = 3;
/// The most stdout kept while waiting for the announcement.
const ANNOUNCE_WINDOW: usize = 16 * 1024;

/// A server one session talks to.
#[async_trait]
pub(crate) trait Server: Send + Sync {
    /// Base URL (`http://127.0.0.1:<port>` for an owned server).
    fn url(&self) -> &str;
    /// Basic-auth password; empty when none.
    fn password(&self) -> &str;
    fn is_external(&self) -> bool;
    /// Resolves when an owned server exits on its own (never for an external one, never after
    /// [Server::close]).
    async fn exited(&self);
    /// Stop an owned server and its process group; a no-op for an external one. Idempotent.
    async fn close(&self);
    /// Kill an owned server's process group now, also while [Server::close] is stopping it
    /// gracefully; [Server::close] still waits for the end. A no-op for an external server.
    fn force_close(&self) {}
    /// The program an owned server was started from (its path is not redacted here).
    fn running_program(&self) -> Option<RunningProgram> {
        None
    }
    /// Whether a server started now would run the same program. No process is started.
    fn program_status(&self) -> ProgramStatus {
        ProgramStatus::Unknown
    }
    /// Values to scrub from anything GOAT shows or logs: the password and its Basic token.
    fn redaction_secrets(&self) -> Vec<String> {
        redaction_secrets(self.password())
    }
    /// The owned server's process group, for the host's memory accounting.
    fn process_group_id(&self) -> Option<i32> {
        None
    }
}

/// The password and its Basic-auth token (the helper's `passwordRedactionSecrets`).
pub(crate) fn redaction_secrets(password: &str) -> Vec<String> {
    if password.is_empty() {
        Vec::new()
    } else {
        vec![password.to_owned(), basic_auth_token(password)]
    }
}

/// A configured external server: GOAT connects and never starts or stops it.
/// `Debug` prints whether a password is set, never the password.
#[derive(Clone)]
pub(crate) struct ExternalHandle {
    url: String,
    password: String,
}

impl std::fmt::Debug for ExternalHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalHandle")
            .field("url", &super::http::safe_origin(&self.url))
            .field(
                "password",
                &(!self.password.is_empty()).then_some("<redacted>"),
            )
            .finish()
    }
}

impl ExternalHandle {
    /// `url` must already be validated by the caller (see [crate::runtime::http::Http::new]).
    pub(crate) fn new(url: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            password: password.into(),
        }
    }
}

#[async_trait]
impl Server for ExternalHandle {
    fn url(&self) -> &str {
        &self.url
    }
    fn password(&self) -> &str {
        &self.password
    }
    fn is_external(&self) -> bool {
        true
    }
    async fn exited(&self) {
        std::future::pending::<()>().await;
    }
    async fn close(&self) {}
}

/// How to start an owned server.
#[derive(Clone)]
pub(crate) struct OwnedLaunch {
    pub cwd: PathBuf,
    /// Binary (default `opencode` on PATH), args before `serve`, and the instance env.
    pub launch: Option<crate::select::Cli>,
    /// Inherited variables removed before anything is set (case-insensitive on Windows).
    pub env_remove: Vec<String>,
    /// The generation's own variables, set after the instance env.
    pub env_set: Vec<(String, String)>,
    /// Only 1.x supports an instance password. Otherwise each process gets its own.
    pub password: Option<String>,
    pub password_env: &'static str,
    /// OpenCode 2: the announced URL must be exactly `http://127.0.0.1:<port>` (case-insensitive
    /// announcement match); OpenCode 1.x takes the announced URL as is.
    pub strict_announcement: bool,
    pub startup_timeout: Duration,
    /// A session's server joins (or makes) the session's memory scope; probes stay with the host.
    pub memory_limit: MemoryLimit,
}

impl std::fmt::Debug for OwnedLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set: Vec<&str> = self.env_set.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("OwnedLaunch")
            .field("launch", &self.launch)
            .field("env_remove", &self.env_remove)
            .field("env_set_keys", &set)
            .field("strict_announcement", &self.strict_announcement)
            .finish_non_exhaustive()
    }
}

/// Why an owned server did not start. Fixed texts: never the command line, env or output.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LaunchError {
    #[error("OpenCode could not select a loopback port")]
    Port,
    #[error("OpenCode server could not start")]
    Spawn,
    #[error("OpenCode server exited before it was ready")]
    Exited,
    #[error("OpenCode server exited before it was ready\n{0}")]
    Node(String),
    #[error("OpenCode server closed its output before it was ready")]
    Closed,
    #[error("OpenCode server did not start in time")]
    Timeout,
    #[error("OpenCode server start was cancelled")]
    Cancelled,
}

/// The file a program path led to: another one, or the same one written again, compares unequal.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileIdentity {
    canonical: PathBuf,
    #[cfg(unix)]
    device_inode: (u64, u64),
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl FileIdentity {
    fn read(path: &Path) -> Option<Self> {
        // A relative path means another file in another folder.
        if !path.is_absolute() {
            return None;
        }
        let canonical = path.canonicalize().ok()?;
        let meta = canonical.metadata().ok()?;
        Some(Self {
            canonical,
            #[cfg(unix)]
            device_inode: {
                use std::os::unix::fs::MetadataExt as _;
                (meta.dev(), meta.ino())
            },
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

/// The program an owned server was started from.
#[derive(Debug, Clone)]
struct SpawnedProgram {
    path: PathBuf,
    /// Read right before the spawn, so a replacement right after it shows.
    file: Option<FileIdentity>,
    /// What the program answered when it was selected.
    version: Option<String>,
}

impl SpawnedProgram {
    fn status(&self) -> ProgramStatus {
        match (&self.file, FileIdentity::read(&self.path)) {
            (Some(started), Some(now)) if *started == now => ProgramStatus::Current,
            (Some(_), Some(_)) => ProgramStatus::Stale,
            // Not there right now, as in the middle of an update.
            _ => ProgramStatus::Unknown,
        }
    }
}

/// The version `cli` was selected by; None for a direct launch, which nothing asked.
async fn selected_version(cli: &select::Cli) -> Option<String> {
    let mut cli = cli.clone();
    // A selected launch needs no lookup here, a direct one looks for the program and finds none:
    // `local` would start it to ask for its version.
    let mut nowhere = Launch::new("goat2-no-such-opencode");
    nowhere.env_set.push(("PATH".into(), "".into()));
    cli.prepare_server(&mut nowhere)?;
    let selected = select::local(&mut Some(cli), None).await.ok()?;
    Some(selected.version)
}

/// What an owned server's task is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Run,
    Close,
    Kill,
}

/// A running server this session owns.
pub(crate) struct OwnedServer {
    url: String,
    password: String,
    pgid: Option<i32>,
    program: SpawnedProgram,
    exited: watch::Receiver<bool>,
    stop: watch::Sender<Stop>,
    stopped: watch::Receiver<bool>,
}

impl std::fmt::Debug for OwnedServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnedServer")
            .field("url", &self.url)
            .field("pgid", &self.pgid)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Server for OwnedServer {
    fn url(&self) -> &str {
        &self.url
    }
    fn password(&self) -> &str {
        &self.password
    }
    fn is_external(&self) -> bool {
        false
    }
    async fn exited(&self) {
        let mut exited = self.exited.clone();
        // An exit after close() is not reported: the owner task keeps the flag false then.
        let _ = exited.wait_for(|gone| *gone).await;
        if !*exited.borrow() {
            std::future::pending::<()>().await;
        }
    }
    async fn close(&self) {
        self.stop.send_if_modified(|stop| {
            let running = *stop == Stop::Run;
            if running {
                *stop = Stop::Close;
            }
            running
        });
        // An error is an owner task that is gone, and its child with it.
        let _ = self.stopped.clone().wait_for(|stopped| *stopped).await;
    }
    fn force_close(&self) {
        self.stop.send_replace(Stop::Kill);
    }
    fn running_program(&self) -> Option<RunningProgram> {
        Some(RunningProgram {
            path: self.program.path.to_string_lossy().into_owned(),
            version: self.program.version.clone(),
        })
    }
    fn program_status(&self) -> ProgramStatus {
        self.program.status()
    }
    fn process_group_id(&self) -> Option<i32> {
        self.pgid
    }
}

fn announcement(strict: bool) -> Option<Regex> {
    let pattern = if strict {
        // OpenCode 2.x prints `server listening on <url>` (2.0.28); GOAT v1 matched
        // `server listening on <url>` on any line (provider-opencode openCodeServerUrl.ts:3), the
        // helper's opencode2/runtime.ts:135 only the `opencode `-prefixed form, which a real 2.x
        // never printed. Both are accepted; the URL must still be exactly this launch's port.
        r"(?i)(?:\bopencode\s+)?\bserver listening[^\r\n]*\bon\s+(https?://[^\s]+)\r?\n"
    } else {
        r"opencode server listening[^\r\n]*\bon\s+(https?://[^\s]+)\r?\n"
    };
    Regex::new(pattern).ok()
}

fn address_in_use(stderr: &str) -> bool {
    Regex::new(
        r"(?i)EADDRINUSE|address already in use|only one usage of each socket address|port\s+\d+\s+is\s+already\s+in\s+use",
    )
    .is_ok_and(|pattern| pattern.is_match(stderr))
}

/// The announced URL when it is acceptable for this launch.
fn accepted_url(found: &str, strict: bool, port: u16) -> Option<String> {
    if !strict {
        return Some(found.to_owned());
    }
    let parsed = url::Url::parse(found).ok()?;
    (parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port() == Some(port))
    .then(|| format!("http://127.0.0.1:{port}"))
}

fn free_port() -> Result<u16, LaunchError> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|_| LaunchError::Port)?;
    listener
        .local_addr()
        .map(|address| address.port())
        .map_err(|_| LaunchError::Port)
}

fn command(options: &OwnedLaunch, spec: &goat2_engine_api::LaunchSpec) -> Launch {
    let program = spec
        .binary
        .clone()
        .filter(|binary| !binary.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("opencode"));
    let mut launch = Launch::new(program);
    launch.args.extend(spec.args.iter().map(Into::into));
    launch
        .args
        .extend(["serve", "--hostname=127.0.0.1"].map(Into::into));
    launch.cwd = Some(options.cwd.clone());
    launch.memory_limit = options.memory_limit.clone();
    let mut launch = launch.without_host_identity();
    launch.env_remove.extend(
        [
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
            "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
            "CLAUDE_CODE_MESSAGING_TOKEN",
            "CURSOR_API_KEY",
            "CURSOR_AUTH_TOKEN",
            "MUSE_API_KEY",
            "META_API_KEY",
        ]
        .map(Into::into),
    );
    launch
        .env_remove
        .extend(options.env_remove.iter().map(Into::into));
    // On Windows a removed name also drops an instance env entry of any case (env_set wins over
    // env_remove in ChildProcess, so filter the instance env here).
    let removed = |key: &str| {
        options.env_remove.iter().any(|gone| {
            if cfg!(windows) {
                gone.eq_ignore_ascii_case(key)
            } else {
                gone == key
            }
        })
    };
    for (key, value) in &spec.env {
        if !removed(key) {
            launch.env_set.push((key.into(), value.into()));
        }
    }
    for (key, value) in &options.env_set {
        launch.env_set.push((key.into(), value.into()));
    }
    super::suppress_linux_dbus_autolaunch(&mut launch);
    launch
}

/// Read stdout until the announcement, the child's exit, or the timeout.
async fn await_announcement(
    process: &mut ChildProcess,
    stdout: &mut tokio::process::ChildStdout,
    strict: bool,
    port: u16,
    deadline: tokio::time::Instant,
    cancel: &mut (impl std::future::Future<Output = ()> + Unpin),
) -> Result<String, LaunchError> {
    let pattern = announcement(strict).ok_or(LaunchError::Spawn)?;
    let mut invalid_announcement = false;
    let mut window = String::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = tokio::select! {
            biased;
            _ = &mut *cancel => return Err(LaunchError::Cancelled),
            _ = tokio::time::sleep_until(deadline) => return Err(LaunchError::Timeout),
            read = stdout.read(&mut buffer) => read,
        };
        match read {
            Ok(0) | Err(_) => {
                if invalid_announcement || select::rejected(&window) {
                    return Err(LaunchError::Closed);
                }
                // EOF is not proof of death. Only a wait completed before shutdown
                // can authorize another executable (including address-in-use retries).
                return Err(tokio::select! {
                    biased;
                    _ = &mut *cancel => LaunchError::Cancelled,
                    _ = tokio::time::sleep_until(deadline) => LaunchError::Timeout,
                    status = tokio::time::timeout(Duration::from_millis(500), process.wait()) => {
                        if matches!(status, Ok(Ok(_))) { LaunchError::Exited } else { LaunchError::Closed }
                    }
                });
            }
            Ok(n) => {
                window.push_str(&String::from_utf8_lossy(&buffer[..n]));
                if window.len() > ANNOUNCE_WINDOW {
                    let mut cut = window.len() - ANNOUNCE_WINDOW;
                    while !window.is_char_boundary(cut) {
                        cut += 1;
                    }
                    window.drain(..cut);
                }
                for found in pattern.captures_iter(&window) {
                    if let Some(url) = found
                        .get(1)
                        .and_then(|m| accepted_url(m.as_str(), strict, port))
                    {
                        return Ok(url);
                    }
                    invalid_announcement = true;
                }
            }
        }
    }
}

/// Start an owned server and wait until it announces its URL.
pub(crate) async fn launch_owned(options: OwnedLaunch) -> Result<OwnedServer, LaunchError> {
    launch_owned_until(options, std::future::pending()).await
}

/// [launch_owned] that also stops waiting when `cancel` resolves: the child is shut down (its
/// process group stopped and reaped) before [LaunchError::Cancelled] returns, as the OpenCode 2
/// launcher did on its abort signal (opencode2/runtime.ts:129-154 `abort` then `await close()`).
pub(crate) async fn launch_owned_until(
    mut options: OwnedLaunch,
    cancel: impl std::future::Future<Output = ()>,
) -> Result<OwnedServer, LaunchError> {
    let mut cancel = std::pin::pin!(cancel);
    let deadline = tokio::time::Instant::now() + options.startup_timeout;
    let mut cli = options.launch.take().unwrap_or_default();
    let mut launch = command(&options, &cli.spec);
    cli.prepare_server(&mut launch).ok_or(LaunchError::Spawn)?;
    // A caller-supplied password, arbitrary argument values and configuration
    // can carry credentials. An OS spawn error consumed none of them, but
    // after a process has run these values must not reach another executable.
    let pinned_after_spawn = options.password.is_some()
        || cli
            .spec
            .args
            .iter()
            .any(|arg| !arg.starts_with("--") || arg.contains('='))
        || cli.spec.env.keys().any(|key| {
            goat2_engine_api::process::is_child_tool_scrubbed_env_key(key)
                || goat2_secret_redaction::is_secret_name(key)
                || key.eq_ignore_ascii_case("OPENCODE_CONFIG_CONTENT")
        })
        || std::env::var_os("OPENCODE_CONFIG_CONTENT").is_some();
    let mut cause = None;
    let mut conflicts = 0;
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(LaunchError::Timeout);
        }
        // A failed executable must not learn the next server's generated credentials.
        let port = free_port()?;
        let password = options.password.clone().unwrap_or_else(random_password);
        let mut attempt = launch.clone().arg(format!("--port={port}"));
        attempt
            .env_set
            .push((options.password_env.into(), password.clone().into()));
        let file = FileIdentity::read(&attempt.program);
        let last = match ChildProcess::spawn(&attempt) {
            Err(_) => LaunchError::Spawn,
            Ok(mut process) => {
                let Some(mut stdout) = process.take_stdout() else {
                    process.shutdown().await;
                    return Err(LaunchError::Spawn);
                };
                let error = match await_announcement(
                    &mut process,
                    &mut stdout,
                    options.strict_announcement,
                    port,
                    deadline,
                    &mut cancel,
                )
                .await
                {
                    Ok(url) => {
                        let program = SpawnedProgram {
                            path: attempt.program,
                            file,
                            version: selected_version(&cli).await,
                        };
                        return Ok(own(process, stdout, url, password, program));
                    }
                    Err(error) => error,
                };
                process.shutdown().await;
                let stderr = process.stderr_tail();
                if error != LaunchError::Exited || select::rejected(&stderr) {
                    return Err(error);
                }
                if address_in_use(&stderr) {
                    conflicts += 1;
                    if conflicts == MAX_ATTEMPTS {
                        return Err(error);
                    }
                    continue;
                }
                cause = goat2_engine_api::cli::node_startup_cause(&stderr).or(cause);
                if pinned_after_spawn {
                    return Err(cause.map_or(error, LaunchError::Node));
                }
                error
            }
        };
        conflicts = 0;
        // Only a spawn failure or an exit confirmed before shutdown can get here.
        // The server password/config are never added to the version command.
        tokio::select! {
            biased;
            _ = &mut cancel => return Err(LaunchError::Cancelled),
            _ = tokio::time::sleep_until(deadline) => return Err(LaunchError::Timeout),
            next = cli.next_server() => match next {
                Ok(program) => launch.program = program,
                Err(Failure::Timeout) => return Err(LaunchError::Timeout),
                Err(Failure::Rejected) => return Err(last),
                Err(Failure::Broken(Some(reason))) => return Err(LaunchError::Node(reason)),
                Err(_) => return Err(cause.map_or(last, LaunchError::Node)),
            }
        }
    }
}

/// Resolves once the handle asked for `wanted` (true) or is gone (false).
async fn asked(stop: &mut watch::Receiver<Stop>, wanted: impl Fn(Stop) -> bool) -> bool {
    stop.wait_for(|stop| wanted(*stop)).await.is_ok()
}

/// Stop the group: gracefully, or at once when a forced close asks for it, also midway.
async fn end_group(process: &mut ChildProcess, stop: &mut watch::Receiver<Stop>) {
    let killed = tokio::select! {
        biased;
        true = asked(stop, |stop| stop == Stop::Kill) => true,
        _ = process.shutdown() => false,
    };
    if killed {
        process.kill_group();
        // Reaps the leader and waits until the killed group is gone.
        process.shutdown().await;
    }
}

/// Hand the running child to its owner task: it drains stdout, reports an exit of its own, and
/// stops the process group on close (or when the handle is dropped).
fn own(
    mut process: ChildProcess,
    mut stdout: tokio::process::ChildStdout,
    url: String,
    password: String,
    program: SpawnedProgram,
) -> OwnedServer {
    let pgid = i32::try_from(process.pid()).ok();
    let (exited_tx, exited) = watch::channel(false);
    let (stop, mut stop_rx) = watch::channel(Stop::Run);
    let (stopped_tx, stopped) = watch::channel(false);
    tokio::spawn(async move {
        let drain = tokio::spawn(async move {
            let mut sink = [0u8; 4096];
            while matches!(stdout.read(&mut sink).await, Ok(n) if n > 0) {}
        });
        tokio::select! {
            // First, so a child this close killed never counts as an exit of its own.
            biased;
            _ = asked(&mut stop_rx, |stop| stop != Stop::Run) => {
                end_group(&mut process, &mut stop_rx).await;
            }
            _ = process.wait() => {
                let _ = exited_tx.send(true);
                end_group(&mut process, &mut stop_rx).await;
                // Wait for close() so callers see one lifetime.
                asked(&mut stop_rx, |stop| stop != Stop::Run).await;
            }
        }
        drain.abort();
        stopped_tx.send_replace(true);
    });
    OwnedServer {
        url,
        password,
        pgid,
        program,
        exited,
        stop,
        stopped,
    }
}

/// A random password for an owned server (32 bytes, base64url, as the helper's `randomBytes(32)`).
pub(crate) fn random_password() -> String {
    use base64::Engine as _;
    use rand::RngCore as _;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// A shared handle to either kind of server.
pub(crate) type SharedServer = Arc<dyn Server>;

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
