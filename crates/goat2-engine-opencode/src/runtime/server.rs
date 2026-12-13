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

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_engine_api::LaunchSpec;
use goat2_engine_api::agent_memory_limit::MemoryLimit;
use goat2_engine_sdk::process::{ChildProcess, Launch};
use regex::Regex;
use tokio::io::AsyncReadExt;
use tokio::sync::{oneshot, watch};

use super::http::basic_auth_token;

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
    pub launch: Option<LaunchSpec>,
    /// Inherited variables removed before anything is set (case-insensitive on Windows).
    pub env_remove: Vec<String>,
    /// The generation's own variables, set after the instance env (password, config content).
    pub env_set: Vec<(String, String)>,
    /// The password the server was given (kept for the client and for redaction).
    pub password: String,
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
    #[error("OpenCode server did not start in time")]
    Timeout,
    #[error("OpenCode server start was cancelled")]
    Cancelled,
}

/// A running server this session owns.
pub(crate) struct OwnedServer {
    url: String,
    password: String,
    pgid: Option<i32>,
    exited: watch::Receiver<bool>,
    stop: std::sync::Mutex<Option<oneshot::Sender<()>>>,
    stopped: tokio::sync::Mutex<Option<oneshot::Receiver<()>>>,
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
        let stop = self.stop.lock().ok().and_then(|mut stop| stop.take());
        if let Some(stop) = stop {
            let _ = stop.send(());
        }
        let stopped = self.stopped.lock().await.take();
        if let Some(stopped) = stopped {
            let _ = stopped.await;
        }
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

fn command(options: &OwnedLaunch, port: u16) -> Launch {
    let spec = options.launch.clone().unwrap_or_default();
    let program = spec
        .binary
        .clone()
        .filter(|binary| !binary.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("opencode"));
    let mut launch = Launch::new(program);
    launch.args.extend(spec.args.iter().map(Into::into));
    launch.args.extend(
        [
            "serve".to_owned(),
            "--hostname=127.0.0.1".to_owned(),
            format!("--port={port}"),
        ]
        .map(Into::into),
    );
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
    launch
}

/// Read stdout until the announcement, the child's exit, or the timeout.
async fn await_announcement(
    process: &mut ChildProcess,
    stdout: &mut tokio::process::ChildStdout,
    options: &OwnedLaunch,
    port: u16,
    cancel: &mut (impl std::future::Future<Output = ()> + Unpin),
) -> Result<String, LaunchError> {
    let pattern = announcement(options.strict_announcement).ok_or(LaunchError::Spawn)?;
    let deadline = tokio::time::Instant::now() + options.startup_timeout;
    let mut window = String::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = tokio::select! {
            read = stdout.read(&mut buffer) => read,
            _ = tokio::time::sleep_until(deadline) => return Err(LaunchError::Timeout),
            _ = &mut *cancel => return Err(LaunchError::Cancelled),
        };
        match read {
            Ok(0) | Err(_) => {
                // stdout closed: wait (bounded) for the exit so stderr's last words are in.
                let _ = tokio::time::timeout(Duration::from_millis(500), process.wait()).await;
                return Err(LaunchError::Exited);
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
                        .and_then(|m| accepted_url(m.as_str(), options.strict_announcement, port))
                    {
                        return Ok(url);
                    }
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
    options: OwnedLaunch,
    cancel: impl std::future::Future<Output = ()>,
) -> Result<OwnedServer, LaunchError> {
    let mut cancel = std::pin::pin!(cancel);
    for attempt in 0..MAX_ATTEMPTS {
        let port = free_port()?;
        let launch = command(&options, port);
        let mut process = ChildProcess::spawn(&launch).map_err(|_| LaunchError::Spawn)?;
        let Some(mut stdout) = process.take_stdout() else {
            process.kill_group();
            return Err(LaunchError::Spawn);
        };
        match await_announcement(&mut process, &mut stdout, &options, port, &mut cancel).await {
            Ok(url) => return Ok(own(process, stdout, url, options.password.clone())),
            Err(error) => {
                // shutdown() waits (bounded) for the stderr reader, so the last words are in the tail.
                process.shutdown().await;
                let retry = error == LaunchError::Exited
                    && attempt + 1 < MAX_ATTEMPTS
                    && address_in_use(&process.stderr_tail());
                if !retry {
                    return Err(error);
                }
            }
        }
    }
    Err(LaunchError::Exited)
}

/// Hand the running child to its owner task: it drains stdout, reports an exit of its own, and
/// stops the process group on close (or when the handle is dropped).
fn own(
    mut process: ChildProcess,
    mut stdout: tokio::process::ChildStdout,
    url: String,
    password: String,
) -> OwnedServer {
    let pgid = i32::try_from(process.pid()).ok();
    let (exited_tx, exited) = watch::channel(false);
    let (stop, stop_rx) = oneshot::channel::<()>();
    let (stopped_tx, stopped) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let mut stop_rx = stop_rx;
        let drain = tokio::spawn(async move {
            let mut sink = [0u8; 4096];
            while matches!(stdout.read(&mut sink).await, Ok(n) if n > 0) {}
        });
        tokio::select! {
            _ = process.wait() => {
                let _ = exited_tx.send(true);
                process.shutdown().await;
                // Wait for close() so callers see one lifetime.
                let _ = (&mut stop_rx).await;
            }
            _ = &mut stop_rx => {
                process.shutdown().await;
            }
        }
        drain.abort();
        let _ = stopped_tx.send(());
    });
    OwnedServer {
        url,
        password,
        pgid,
        exited,
        stop: std::sync::Mutex::new(Some(stop)),
        stopped: tokio::sync::Mutex::new(Some(stopped)),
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
