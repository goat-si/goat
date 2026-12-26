//! `muse serve` launch (arguments, environment) and the MSP handshake (`initialize`, `initialized`).
//!
//! Arguments and environment follow engine-helper muse/sdk.ts (`museServeArgs`, `museEnvironment`, the
//! read-only launch) and the provider launch the helper receives (`launch_json` / `launch_json_with_skills`
//! in helper/session.rs). The handshake follows `@muse-code/sdk` 1.4.6 `spawn.js` (`initialize` result needs a
//! string `schema.fingerprint`, then the `initialized` notification) and sdk.ts (`schema.version` must be 1,
//! `sessionMcp` requested for sessions, nothing for read-only hosts). Shutdown follows `spawn.js`: end the
//! child's input, let it drain (the helper passes `shutdownTimeoutMs: 10_000`), then end the process group
//! (TERM, a grace, KILL).

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use goat2_engine_api::LaunchSpec;
use goat2_engine_api::agent_memory_limit::MemoryLimit;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use super::program::{FileIdentity, RunningCli};
use super::wire::{MspClient, MspError, MspInbound, ServerRequests};
use crate::process::{ChildProcess, Launch, StartupOutput};

/// sdk.ts: the session host's handshake deadline.
pub(crate) const SESSION_INITIALIZE_TIMEOUT: Duration = Duration::from_secs(20);

/// The drain a closing host gets after its input ends (engine-helper sdk.ts `shutdownTimeoutMs`).
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// spawn.js `SIGTERM_GRACE_MS`: TERM to KILL.
const TERM_GRACE: Duration = Duration::from_secs(2);

/// TERM to KILL when the person forces a stop.
const FORCED_TERM_GRACE: Duration = Duration::from_millis(300);

/// The client identity sent in the Muse handshake.
fn client_info() -> Value {
    json!({ "name": "goat2", "title": "GOAT 2", "version": "1" })
}

/// How `muse serve` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServeMode {
    /// A thread session: trusted workspace, sandbox off under full access, `sessionMcp` requested.
    Session { full_access: bool },
    /// Probe and text generation: no shell, no writes; session logging only when turn events are needed.
    ReadOnly { session_logging: bool },
}

impl ServeMode {
    /// sdk.ts `museServeArgs` and the read-only arguments.
    pub(crate) fn args(self) -> Vec<&'static str> {
        match self {
            Self::Session { full_access } => {
                let mut args = vec!["serve", "--trust-workspace"];
                if full_access {
                    args.push("--disable-sandbox");
                }
                args
            }
            Self::ReadOnly { session_logging } => {
                let mut args = vec!["serve", "--disable-shell", "--disable-write"];
                if !session_logging {
                    args.push("--no-session-log");
                }
                args
            }
        }
    }

    /// How this host's server requests are answered: receipts for sessions, refusals for text
    /// generation (the read-only host with session logging), `methodNotFound` for the probe.
    fn server_requests(self) -> ServerRequests {
        match self {
            Self::Session { .. } => ServerRequests::Receipt,
            Self::ReadOnly {
                session_logging: true,
            } => ServerRequests::Refuse,
            Self::ReadOnly {
                session_logging: false,
            } => ServerRequests::MethodNotFound,
        }
    }

    fn requested_capabilities(self) -> Value {
        match self {
            Self::Session { .. } => json!(["sessionMcp"]),
            Self::ReadOnly { .. } => json!([]),
        }
    }
}

/// The Muse CLI and its environment, from the provider instance's launch settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MuseLaunch {
    /// None: `muse` from the child's PATH (sdk.ts `params.launch?.binary || "muse"`).
    pub(crate) binary: Option<PathBuf>,
    /// Launch arguments, before `serve`.
    pub(crate) args: Vec<String>,
    /// Variables set over the inherited environment (instance launch env, plus allowlisted skill env for
    /// sessions; the instance's value wins).
    pub(crate) env: Vec<(String, String)>,
    pub(crate) cwd: Option<PathBuf>,
}

impl MuseLaunch {
    /// The instance's launch settings as the helper received them (`launch_json`).
    pub(crate) fn from_spec(launch: Option<&LaunchSpec>) -> Self {
        let Some(launch) = launch else {
            return Self::default();
        };
        Self {
            binary: launch.binary.clone(),
            args: launch.args.clone(),
            env: launch
                .env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            cwd: None,
        }
    }

    /// A session's launch: allowlisted skill env under the instance's own (`launch_json_with_skills`).
    pub(crate) fn for_session(
        launch: Option<&LaunchSpec>,
        skills: &goat2_engine_api::SessionSkills,
    ) -> Self {
        let mut merged: std::collections::BTreeMap<String, String> =
            skills.safe_env().into_iter().collect();
        let mut out = Self::from_spec(launch);
        for (key, value) in out.env.drain(..) {
            merged.insert(key, value);
        }
        out.env = merged.into_iter().collect();
        out
    }

    pub(crate) fn with_cwd(mut self, cwd: Option<PathBuf>) -> Self {
        self.cwd = cwd;
        self
    }

    /// The provider profile the launch selects (`--provider <mode>` or `--provider=<mode>`), if any.
    pub(crate) fn provider(&self) -> Option<&str> {
        let mut found = None;
        let mut args = self.args.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            if arg == "--provider" {
                found = args.next();
            } else if let Some(value) = arg.strip_prefix("--provider=") {
                found = Some(value);
            }
        }
        found.map(str::trim).filter(|value| !value.is_empty())
    }

    /// The program the child runs.
    pub(crate) fn program(&self) -> PathBuf {
        self.binary.clone().unwrap_or_else(|| PathBuf::from("muse"))
    }

    /// The process launch for `mode`, or for `extra` arguments (`--version`) when `mode` is None.
    /// Environment as sdk.ts `museEnvironment`: no `META_API_KEY` under any case, `MUSE_NO_AUTO_UPDATE=1`.
    pub(crate) fn command(&self, mode: Option<ServeMode>, extra: &[&str]) -> Launch {
        let mut launch = Launch::new(self.program())
            .without_host_identity()
            .without_unrelated_provider_credentials(&["MUSE_API_KEY"]);
        launch.args = self.args.iter().map(OsString::from).collect();
        if let Some(mode) = mode {
            launch
                .args
                .extend(mode.args().into_iter().map(OsString::from));
        }
        launch.args.extend(extra.iter().map(OsString::from));
        launch.cwd = self.cwd.clone();
        launch.env_set = self
            .env
            .iter()
            .filter(|(key, _)| !is_meta_api_key(key))
            .map(|(key, value)| (OsString::from(key), OsString::from(value)))
            .collect();
        launch.env_remove.extend(
            std::env::vars_os()
                .map(|(key, _)| key)
                .filter(|key| key.to_str().is_some_and(is_meta_api_key)),
        );
        launch.env_remove.push("META_API_KEY".into());
        launch
            .env_set
            .push(("MUSE_NO_AUTO_UPDATE".into(), "1".into()));
        launch
    }
}

fn is_meta_api_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("META_API_KEY")
}

/// Why a host did not come up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LaunchError {
    /// The CLI is not installed (spawn answered not found).
    NotFound,
    /// The process could not start.
    Spawn(String),
    /// The CLI exited unsuccessfully without writing any protocol bytes.
    EarlyExit(Option<String>),
    Authentication,
    /// The handshake failed or timed out; the child was stopped.
    Handshake(MspError),
    /// The host answered with a protocol envelope this driver does not speak.
    Unsupported(String),
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Authentication => f.write_str("Muse requires sign-in"),
            Self::NotFound => f.write_str("Muse CLI was not found"),
            Self::Spawn(reason) => write!(f, "Muse could not start: {reason}"),
            Self::EarlyExit(Some(cause)) => write!(f, "Muse could not start: {cause}"),
            Self::EarlyExit(None) => f.write_str("Muse exited before initialization"),
            Self::Handshake(error) => write!(f, "Muse SDK initialization failed: {error}"),
            Self::Unsupported(reason) => f.write_str(reason),
        }
    }
}

impl LaunchError {
    pub(super) fn can_try_next(&self) -> bool {
        matches!(self, Self::NotFound | Self::Spawn(_) | Self::EarlyExit(_))
    }

    pub(super) fn startup_cause(&self) -> Option<&str> {
        match self {
            Self::EarlyExit(cause) => cause.as_deref(),
            _ => None,
        }
    }

    /// The handshake error looked like a sign-in problem (index.ts start's auth_required check).
    pub(crate) fn looks_like_auth(&self) -> bool {
        match self {
            Self::Authentication => true,
            Self::Handshake(error) => error.looks_like_auth(),
            _ => false,
        }
    }
}

/// A running, initialized `muse serve`.
pub(crate) struct MuseHost {
    pub(crate) client: MspClient,
    pub(crate) inbound: mpsc::UnboundedReceiver<MspInbound>,
    pub(crate) process: ChildProcess,
    /// `initialize` result `grantedCapabilities`.
    pub(crate) granted_capabilities: Vec<String>,
    pub(crate) cli: RunningCli,
}

impl MuseHost {
    /// Whether the host granted `capability` (e.g. `sessionMcp`).
    pub(crate) fn granted(&self, capability: &str) -> bool {
        self.granted_capabilities.iter().any(|c| c == capability)
    }

    /// spawn.js shutdown: end the input, let the host drain, then end the process group.
    pub(crate) async fn close(self) {
        let mut process = self.process;
        stop(&self.client, &mut process).await;
    }
}

/// [MuseHost::close] over parts a session already split. Once `forced` turns true, the drain and the long
/// TERM grace end: TERM, [FORCED_TERM_GRACE], KILL, and the child is reaped.
pub(crate) async fn close_parts(
    client: &MspClient,
    mut process: ChildProcess,
    mut forced: watch::Receiver<bool>,
) {
    let force = async {
        if forced.wait_for(|forced| *forced).await.is_err() {
            // The session is gone: nobody can force the stop any more.
            std::future::pending::<()>().await;
        }
    };
    let stopped = tokio::select! {
        biased;
        () = force => false,
        _ = stop(client, &mut process) => true,
    };
    if stopped {
        return;
    }
    let kill = async {
        let term = tokio::time::timeout(FORCED_TERM_GRACE, process.terminate_group());
        if term.await.is_err() {
            process.kill_group();
            process.terminate_group().await;
        }
    };
    // A write stuck on a child that stopped reading must not delay the kill.
    let input = tokio::time::timeout(FORCED_TERM_GRACE, client.close_input());
    let _ = tokio::join!(input, kill);
}

async fn stop(client: &MspClient, process: &mut ChildProcess) -> crate::process::ExitSummary {
    client.close_input().await;
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, process.wait()).await;
    process.terminate_group().await
}

/// Start `muse serve` in `mode` and complete the handshake within `timeout`. On any failure the child is
/// stopped before this returns.
pub(crate) async fn spawn_and_initialize(
    launch: &MuseLaunch,
    mode: ServeMode,
    memory_limit: MemoryLimit,
    timeout: Duration,
) -> Result<MuseHost, LaunchError> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut command = launch.command(Some(mode), &[]);
    command.memory_limit = memory_limit;
    command.kill_grace = TERM_GRACE;
    let configured = command.clone();
    let mut tried = Vec::new();
    let mut candidates = command.cli_candidates().peekable();
    while let Some(program) = candidates.next() {
        command.program = program;
        // Before the spawn: a CLI replaced from here on is a different one.
        tried.push(FileIdentity::of(&command));
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(LaunchError::Handshake(MspError::Timeout));
        }
        match spawn_one(&command, mode, remaining).await {
            Err(error) if error.can_try_next() && candidates.peek().is_some() => continue,
            Err(error) => return Err(error),
            Ok(started) => {
                return Ok(MuseHost {
                    client: started.client,
                    inbound: started.inbound,
                    process: started.process,
                    granted_capabilities: started.hello.granted_capabilities,
                    cli: RunningCli::new(configured, tried, started.hello.version),
                });
            }
        }
    }
    Err(LaunchError::NotFound)
}

/// What the host said in its `initialize` answer.
struct Hello {
    granted_capabilities: Vec<String>,
    version: Option<String>,
}

/// One started candidate.
struct Started {
    client: MspClient,
    inbound: mpsc::UnboundedReceiver<MspInbound>,
    process: ChildProcess,
    hello: Hello,
}

async fn spawn_one(
    command: &Launch,
    mode: ServeMode,
    timeout: Duration,
) -> Result<Started, LaunchError> {
    let mut process = ChildProcess::spawn(command).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            LaunchError::NotFound
        } else {
            LaunchError::Spawn(error.to_string())
        }
    })?;
    let (Some(stdin), Some(stdout)) = (process.take_stdin(), process.take_stdout()) else {
        process.kill_group();
        return Err(LaunchError::Spawn("Muse has no stdio".to_string()));
    };
    let (stdout, empty) = StartupOutput::observe(stdout);
    let (client, inbound) = MspClient::start(stdin, stdout, mode.server_requests());
    match handshake(&client, mode, timeout).await {
        Ok(hello) => Ok(Started {
            client,
            inbound,
            process,
            hello,
        }),
        Err(error) => {
            let exit = stop(&client, &mut process).await;
            let transport = match &error {
                LaunchError::Handshake(MspError::Transport(_)) => true,
                LaunchError::Handshake(MspError::NotSent(reason)) => matches!(
                    reason.as_str(),
                    "engine input closed" | "engine closed its output"
                ),
                _ => false,
            };
            if transport && exit.failed_before_output(empty).await {
                let diagnostic = process.stderr_tail();
                if super::failure::failure_category(None, None, &diagnostic)
                    == Some(super::failure::FailureCategory::Auth)
                {
                    return Err(LaunchError::Authentication);
                }
                return Err(LaunchError::EarlyExit(
                    goat2_engine_api::cli::node_startup_cause(&diagnostic),
                ));
            }
            Err(error)
        }
    }
}

/// `initialize` -> checks -> `initialized`. A fingerprint other than the
/// one the SDK pins is accepted (MSP evolves additively; the helper ignored the SDK's warning too).
async fn handshake(
    client: &MspClient,
    mode: ServeMode,
    timeout: Duration,
) -> Result<Hello, LaunchError> {
    let deadline = tokio::time::Instant::now() + timeout;
    let params = json!({
        "clientInfo": client_info(),
        "capabilities": { "requestedCapabilities": mode.requested_capabilities() },
    });
    let result = client
        .request("initialize", Some(params), timeout)
        .await
        .map_err(LaunchError::Handshake)?;
    let schema = result.get("schema");
    let Some(_fingerprint) = schema
        .and_then(|schema| schema.get("fingerprint"))
        .and_then(Value::as_str)
    else {
        return Err(LaunchError::Unsupported(
            "Muse initialize result has no schema fingerprint".to_string(),
        ));
    };
    if schema
        .and_then(|schema| schema.get("version"))
        .and_then(Value::as_i64)
        != Some(1)
    {
        return Err(LaunchError::Unsupported(
            "Muse SDK returned an unsupported protocol envelope version.".to_string(),
        ));
    }
    let granted = result
        .get("grantedCapabilities")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let version = result
        .pointer("/serverInfo/version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|version| !version.is_empty() && version.len() <= 64)
        .map(str::to_string);
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    match tokio::time::timeout(
        remaining.max(Duration::from_millis(1)),
        client.notify("initialized"),
    )
    .await
    {
        Ok(Ok(())) => Ok(Hello {
            granted_capabilities: granted,
            version,
        }),
        Ok(Err(error)) => Err(LaunchError::Handshake(error)),
        Err(_) => Err(LaunchError::Handshake(MspError::Timeout)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_arguments_match_the_helper() {
        assert_eq!(
            ServeMode::Session { full_access: true }.args(),
            ["serve", "--trust-workspace", "--disable-sandbox"]
        );
        assert_eq!(
            ServeMode::Session { full_access: false }.args(),
            ["serve", "--trust-workspace"]
        );
        assert_eq!(
            ServeMode::ReadOnly {
                session_logging: false
            }
            .args(),
            [
                "serve",
                "--disable-shell",
                "--disable-write",
                "--no-session-log"
            ]
        );
        assert_eq!(
            ServeMode::ReadOnly {
                session_logging: true
            }
            .args(),
            ["serve", "--disable-shell", "--disable-write"]
        );
    }

    #[test]
    fn the_last_provider_flag_names_the_provider() {
        let provider = |args: &[&str]| {
            let launch = MuseLaunch {
                args: args.iter().map(|arg| arg.to_string()).collect(),
                ..Default::default()
            };
            launch.provider().map(str::to_string)
        };
        assert_eq!(provider(&["--base-url", "x"]), None);
        assert_eq!(provider(&["--provider"]), None);
        assert_eq!(provider(&["--provider", " "]), None);
        assert_eq!(
            provider(&["--provider", "a", "--provider=b"]).as_deref(),
            Some("b")
        );
    }

    #[test]
    fn command_puts_launch_args_first_and_drops_meta_api_key() {
        let launch = MuseLaunch {
            binary: Some(PathBuf::from("/opt/muse")),
            args: vec!["--base-url".into(), "https://m".into()],
            env: vec![
                ("meta_api_key".into(), "secret".into()),
                ("MUSE_HOME".into(), "/h".into()),
            ],
            cwd: Some(PathBuf::from("/w")),
        };
        let command = launch.command(Some(ServeMode::Session { full_access: false }), &[]);
        assert_eq!(command.program, PathBuf::from("/opt/muse"));
        let args: Vec<_> = command
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            ["--base-url", "https://m", "serve", "--trust-workspace"]
        );
        assert_eq!(command.cwd, Some(PathBuf::from("/w")));
        let set: Vec<_> = command
            .env_set
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();
        assert_eq!(
            set,
            [
                ("MUSE_HOME".to_string(), "/h".to_string()),
                ("MUSE_NO_AUTO_UPDATE".to_string(), "1".to_string())
            ]
        );
        assert!(command.env_remove.iter().any(|k| k == "META_API_KEY"));
        let version = MuseLaunch::default().command(None, &["--version"]);
        assert_eq!(version.program, PathBuf::from("muse"));
        assert_eq!(version.args, [OsString::from("--version")]);
    }

    #[test]
    fn session_launch_merges_skill_env_under_the_instance_env() {
        let mut skills = goat2_engine_api::SessionSkills::default();
        let keys: Vec<&str> = goat2_engine_api::ALLOWED_SKILL_ENV_KEYS
            .iter()
            .copied()
            .take(2)
            .collect();
        if keys.len() < 2 {
            return;
        }
        assert!(skills.set_safe_env(keys[0], "skill"));
        assert!(skills.set_safe_env(keys[1], "skill"));
        let spec = LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: [(keys[1].to_string(), "instance".to_string())]
                .into_iter()
                .collect(),
        };
        let launch = MuseLaunch::for_session(Some(&spec), &skills);
        assert!(
            launch
                .env
                .contains(&(keys[0].to_string(), "skill".to_string()))
        );
        assert!(
            launch
                .env
                .contains(&(keys[1].to_string(), "instance".to_string()))
        );
    }
}
