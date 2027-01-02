//! Starting and locating the herdr-core (hc) process: the start command, its systemd placement
//! and the staged program it runs.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::super::client::{HcClient, HcError};
use super::super::paths;
use super::TerminalError;

/// Connects right after `hc server start` exits, tolerating a brief named-pipe / socket listener
/// spin-up window (especially on Windows).
pub(super) async fn connect_after_start(socket: &Path) -> Result<HcClient, HcError> {
    const START_CONNECT_TIMEOUT: Duration = Duration::from_millis(1_500);
    const START_CONNECT_RETRY_DELAY: Duration = Duration::from_millis(50);

    let deadline = tokio::time::Instant::now() + START_CONNECT_TIMEOUT;
    loop {
        match HcClient::connect(socket).await {
            Ok((client, _)) => return Ok(client),
            Err(HcError::Unavailable(err)) => {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return Err(HcError::Unavailable(err));
                }
                tokio::time::sleep(START_CONNECT_RETRY_DELAY.min(deadline - now)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// The data dir's copy of `program` (paths::stable_hc on Unix, paths::versioned_hc on Windows);
/// `program` when it cannot be made.
pub(super) async fn stable_program(program: &Path, data_dir: &Path) -> paths::StagedHc {
    let (bundled, data) = (program.to_path_buf(), data_dir.to_path_buf());
    let staged = tokio::task::spawn_blocking(move || {
        #[cfg(unix)]
        return paths::stable_hc(&bundled, &data);
        #[cfg(windows)]
        return paths::versioned_hc(&bundled, &data);
        #[cfg(not(any(unix, windows)))]
        return Ok::<_, String>(paths::StagedHc::as_is(bundled));
    })
    .await;
    let error = match staged {
        Ok(Ok(staged)) => return staged,
        Ok(Err(error)) => error,
        Err(error) => error.to_string(),
    };
    tracing::warn!(target: "goat2_host_terminal::terminal::service", %error, "herdr-core starts from the bundled hc");
    paths::StagedHc::as_is(program.to_path_buf())
}

/// A core runs from `staged` now: drop what it replaced (paths::StagedHc::keep).
pub(super) async fn keep_staged(staged: paths::StagedHc) {
    let _ = tokio::task::spawn_blocking(move || staged.keep()).await;
}

/// Whether the core behind `client` is known to have started after `instant` (`server.status`
/// `uptime_ms`; an answer without it, or none, reads as no).
pub(super) async fn started_after(client: &HcClient, instant: std::time::Instant) -> bool {
    let since = u64::try_from(instant.elapsed().as_millis()).unwrap_or(u64::MAX);
    client
        .call_within("server.status", json!({}), COUNT_TIMEOUT)
        .await
        .ok()
        .and_then(|status| status.get("uptime_ms").and_then(Value::as_u64))
        .is_some_and(|uptime| uptime <= since)
}

/// How often a core kept while terminals ran in it is checked again (see
/// [TerminalService::adopt_core](super::TerminalService::adopt_core)).
pub(super) const ADOPTION_RECHECK: Duration = Duration::from_secs(5);

/// Each call of [running_terminals] gives up after this long (it runs under the connection lock).
pub(super) const COUNT_TIMEOUT: Duration = Duration::from_secs(2);

/// After a restart for a refused holder, the next one waits this long (see
/// [TerminalService::recover_refused_holder](super::TerminalService::recover_refused_holder)).
pub(super) const HOLDER_RESTART_WINDOW: Duration = Duration::from_secs(30);

/// hc refused `terminal.run` because none of its holders is of the core's own build (herdr-core
/// v0.1.22 `runtime/holders.rs` `take_over`: "holder build .. is not current for core build ..").
/// The core remembers its build when it starts (the file identity of its `hc` on macOS and
/// Windows, the ELF build id on Linux) and starts each holder from the same path, so once an update
/// replaced that file it refuses every new holder (#4756). hc refuses before it creates a record.
pub(super) fn is_holder_refusal(error: &TerminalError) -> bool {
    matches!(error, TerminalError::Core(HcError::Rpc { message, .. })
        if message.contains("is not current for core build"))
}

/// How many terminals run in the core, anyone's: the larger of hc's `server.status` `live`
/// count, the terminals its holders keep (programs a previous core handed over) and the live
/// terminals `terminal.list` returns. A missing or malformed count is an error, never zero.
pub(super) async fn running_terminals(client: &HcClient) -> Result<u64, HcError> {
    let status = client
        .call_within("server.status", json!({}), COUNT_TIMEOUT)
        .await?;
    let malformed =
        || HcError::Protocol(format!("server.status without terminal counts: {status}"));
    let live = status
        .get("live")
        .and_then(Value::as_u64)
        .ok_or_else(malformed)?;
    let mut held = 0u64;
    for holder in status
        .get("holders")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?
    {
        let terminals = holder
            .get("terminals")
            .and_then(Value::as_u64)
            .ok_or_else(malformed)?;
        held = held.saturating_add(terminals);
    }
    let listed = client
        .call_within("terminal.list", json!({}), COUNT_TIMEOUT)
        .await?;
    let listed = listed
        .get("terminals")
        .and_then(Value::as_array)
        .ok_or_else(|| HcError::Protocol(format!("terminal.list without terminals: {listed}")))?
        .iter()
        .filter(|record| record.get("state").and_then(Value::as_str) != Some("finished"))
        .count() as u64;
    Ok(live.max(held).max(listed))
}

/// Starts this machine's core with `hc server start` (it loads the login environment itself). A
/// start in its own systemd scope that fails is tried once more as a plain child (the core then
/// lives in this host's unit, as before #4766, and the warning says so). It listens on `socket`, whatever its
/// config.toml says by now.
pub(super) async fn start_core(program: &Path, socket: &Path) -> Result<(), HcError> {
    let placement = core_placement();
    match run_core_command_in(program, "start", socket, placement).await {
        Err(error) if *placement != CorePlacement::Here => {
            tracing::warn!(target: "goat2_host_terminal::terminal::service", %error, "herdr-core (hc) did not start in its own systemd scope; starting it inside this host's service, which stops it with the service");
            run_core_command_in(program, "start", socket, &CorePlacement::Here).await
        }
        other => other,
    }
}

/// Runs `hc server <action>` (`start`, or `restart` to move a running core to `program`) and
/// waits for it, bounded.
pub(super) async fn run_core_command(
    program: &std::path::Path,
    action: &str,
    socket: &Path,
) -> Result<(), HcError> {
    run_core_command_in(program, action, socket, core_placement()).await
}

/// Where `hc server start|restart` runs, and so where the core it starts (and every holder and
/// terminal it starts later) lives.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) enum CorePlacement {
    /// A plain child of this host.
    Here,
    /// Its own transient systemd user scope (`systemd-run --user --scope`), outside this host's
    /// service: the host's unit stops with `KillMode=mixed` and `SendSIGKILL=yes`, which would
    /// SIGKILL a core left in its cgroup, and every terminal with it, at each server update (#4766).
    /// `runtime_dir`: the user's runtime folder, set for `systemd-run` when this host lacks it.
    Scope {
        systemd_run: PathBuf,
        runtime_dir: Option<PathBuf>,
    },
}

/// This host's [CorePlacement], worked out once.
fn core_placement() -> &'static CorePlacement {
    static PLACEMENT: std::sync::OnceLock<CorePlacement> = std::sync::OnceLock::new();
    PLACEMENT.get_or_init(|| {
        #[cfg(target_os = "linux")]
        {
            let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
            let env_runtime = std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            let runtime = env_runtime
                .clone()
                .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
            let systemd_run = std::env::var_os("PATH")
                .and_then(|path| {
                    goat2_engine_api::path_env::executable_folders(&path)
                        .map(|dir| dir.join("systemd-run"))
                        .find(|candidate| candidate.is_file())
                })
                .and_then(|found| {
                    goat2_engine_api::vault_fence::program::unchangeable(found).ok()
                });
            let placement = placement_for(
                cgroup.as_deref(),
                runtime.join("bus").exists(),
                systemd_run,
                env_runtime.is_none().then_some(runtime),
            );
            if placement == CorePlacement::Here
                && cgroup.as_deref().is_some_and(in_service_cgroup)
            {
                tracing::warn!(target: "goat2_host_terminal::terminal::service", "this host runs in a systemd service but cannot reach the user manager or systemd-run: herdr-core (hc) starts inside the service, and stopping the service ends every terminal");
            }
            placement
        }
        #[cfg(not(target_os = "linux"))]
        CorePlacement::Here
    })
}

/// [CorePlacement] from `/proc/self/cgroup` (None: unreadable), whether the user manager's bus
/// socket is there, `systemd-run` on PATH, and the runtime folder to pass when this host has none.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn placement_for(
    cgroup: Option<&str>,
    bus: bool,
    systemd_run: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
) -> CorePlacement {
    match (cgroup.is_some_and(in_service_cgroup), bus, systemd_run) {
        (true, true, Some(systemd_run)) => CorePlacement::Scope {
            systemd_run,
            runtime_dir,
        },
        _ => CorePlacement::Here,
    }
}

/// Whether a `/proc/self/cgroup` text puts this process inside a systemd service (any `.service`
/// in its path except the user manager `user@<uid>.service` that holds every user unit), as
/// goat2-host-service's `auto_update::in_service_cgroup` reads it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn in_service_cgroup(cgroup: &str) -> bool {
    cgroup
        .lines()
        .filter_map(|line| line.splitn(3, ':').nth(2))
        .flat_map(|path| path.split('/'))
        .any(|part| part.ends_with(".service") && !part.starts_with("user@"))
}

/// The command for `hc server <action>` at `placement`.
pub(super) fn core_command(
    program: &std::path::Path,
    action: &str,
    placement: &CorePlacement,
) -> tokio::process::Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    // No console window for hc or systemd-run (Windows).
    let mut command = match placement {
        CorePlacement::Here => {
            let mut command = tokio::process::Command::new(program);
            command.no_console_window();
            command.args(["server", action]);
            command
        }
        CorePlacement::Scope {
            systemd_run,
            runtime_dir,
        } => {
            let mut command = tokio::process::Command::new(systemd_run);
            command.no_console_window();
            if let Some(runtime) = runtime_dir {
                command.env("XDG_RUNTIME_DIR", runtime);
                if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
                    let mut bus = std::ffi::OsString::from("unix:path=");
                    bus.push(runtime.join("bus"));
                    command.env("DBUS_SESSION_BUS_ADDRESS", bus);
                }
            }
            // systemd refuses a second scope under a loaded unit name, so two calls in the same
            // millisecond (a start and a restart, or parallel services in one process) need the
            // per-process sequence number to stay apart.
            static SCOPE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let unit = format!(
                "goat2-hc-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis()),
                SCOPE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            command
                .args(["--user", "--scope", "--collect", "--quiet", "--unit"])
                .arg(unit)
                .arg("--")
                .arg(program)
                .args(["server", action]);
            command
        }
    };
    // The embedded VT does not implement VTE quirks and interactive PTYs should
    // not inherit host NO_COLOR, misleading COLORFGBG, or outer TERM_PROGRAM
    // identities. Per-terminal overrides arrive later in terminal.run.
    command
        .env_remove("VTE_VERSION")
        .env_remove("NO_COLOR")
        .env_remove("COLORFGBG")
        .env_remove("TERM_PROGRAM")
        .env_remove("TERM_PROGRAM_VERSION");
    command
}

async fn run_core_command_in(
    program: &std::path::Path,
    action: &str,
    socket: &Path,
    placement: &CorePlacement,
) -> Result<(), HcError> {
    let mut command = core_command(program, action, placement);
    command
        .stdin(std::process::Stdio::null())
        // Both piped, as tokio's `output()` set them before it spawned.
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // The core inherits this environment and hands it to every terminal shell it starts: scrub
    // GOAT 2's host-runtime wiring (data dir, port, owner id, bundled helpers, tokens), inherited
    // Antigravity gateway/auth overrides, OTEL_* (when telemetry export is disabled), and any
    // Node inspector options so user/agent drawer terminals stay isolated from this host.
    let telemetry_export_enabled = goat2_engine_api::process::is_telemetry_export_env_enabled();
    goat2_engine_api::process::scrub_host_runtime_env(command.as_std_mut());
    goat2_engine_api::process::scrub_inherited_agy_and_otel_env(
        command.as_std_mut(),
        telemetry_export_enabled,
    );
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
    if cfg!(unix) {
        command.env("HC_SOCKET", socket);
    }
    // Spawned under the host's spawn lock (goat2_engine_api::spawn_guard): its stdio pipes are made
    // there, so no guarded spawn on another thread inherits them. The wait runs outside the lock.
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
        .map_err(|e| HcError::Unavailable(format!("{}: {e}", program.display())))?;
    let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .map_err(|_| {
            HcError::Unavailable(format!(
                "{} server {action} did not finish in 20 s",
                program.display()
            ))
        })?
        .map_err(|e| HcError::Unavailable(format!("{}: {e}", program.display())))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = format_start_core_stderr(&stderr);
        return Err(HcError::Unavailable(format!(
            "{} server {action} failed ({}): {detail}",
            program.display(),
            output.status,
        )));
    }
    Ok(())
}

/// Formats `hc server start` stderr: parses herdr-core's structured JSON error
/// (`{"error":{"message":...,"hint":...}}`, matching herdr-app `hc.rs`), falling back to raw
/// trimmed stderr when non-JSON.
pub(super) fn format_start_core_stderr(stderr: &str) -> String {
    let trimmed = stderr.trim();
    if let Ok(reply) = serde_json::from_str::<Value>(trimmed)
        && let Some(error) = reply.get("error").or(Some(&reply))
        && let Some(message) = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let hint = error
            .get("hint")
            .or_else(|| error.get("data").and_then(|d| d.get("hint")))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return match hint {
            Some(hint) => format!("{message} ({hint})"),
            None => message.to_owned(),
        };
    }
    trimmed.to_owned()
}
