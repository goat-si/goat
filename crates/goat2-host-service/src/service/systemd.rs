//! Linux per-user service management. All manager invocations pass through `ManagerRunner`.
use super::lock_unit;
use super::{Spec, render_unit, render_unit_s4b, unit_base};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod context;
mod execute;
mod manager;
mod unit_file;
mod update;
use context::*;
use execute::*;
use manager::*;
use unit_file::*;

pub(super) use manager::bad_binary;
pub(crate) use manager::{ManagerEnv, property_value, user_manager_env};
pub use update::{update, update_expecting};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceCommand {
    Install {
        no_start: bool,
        allow_dev_binary: bool,
    },
    Status,
    Restart,
    Uninstall,
}

pub fn parse_args(mut args: Vec<String>) -> Result<(ServiceCommand, PathBuf), String> {
    if args.is_empty() {
        return Err("service needs install, status, restart or uninstall".into());
    }
    let verb = args.remove(0);
    let mut dir = None;
    let (mut no_start, mut allow_dev) = (false, false);
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--data-dir" => dir = Some(it.next().ok_or("--data-dir needs a value")?.into()),
            "--no-start" if verb == "install" => no_start = true,
            "--allow-dev-binary" if verb == "install" => allow_dev = true,
            _ => return Err(format!("unknown service argument {arg}")),
        }
    }
    let command = match verb.as_str() {
        "install" => ServiceCommand::Install {
            no_start,
            allow_dev_binary: allow_dev,
        },
        "status" => ServiceCommand::Status,
        "restart" => ServiceCommand::Restart,
        "uninstall" => ServiceCommand::Uninstall,
        _ => return Err(format!("unknown service command {verb}")),
    };
    Ok((command, crate::config::resolve_data_dir(dir)?))
}

#[derive(Debug)]
pub enum RunError {
    Timeout,
    Spawn(String),
    Failed(String),
}
#[derive(Debug)]
pub struct Output {
    pub stdout: String,
}
pub trait ManagerRunner {
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError>;
    fn before_boundary(&self, _operation: &str, _unit: &Path) {}
    fn host_status(&self, dir: &Path, timeout: Duration) -> Value {
        crate::host_process::service_host(dir, timeout)
    }
    fn ensure_host_absent(&self, dir: &Path) -> Result<(), String> {
        crate::host_process::ensure_host_absent(dir)
    }
    fn stop_host(&self, dir: &Path, pid: u32, timeout: Duration) -> Result<Value, String> {
        crate::host_process::request_stop_expecting(dir, pid, timeout)
    }
    fn host_stopping(&self, dir: &Path, pid: u32, timeout: Duration) -> Result<bool, String> {
        crate::host_process::service_stopping(dir, pid, timeout)
    }
    /// Start time and executable of `pid`, read before it is stopped so a reused pid is told apart.
    fn pid_identity(&self, pid: u32) -> Option<String> {
        crate::host_process::process_identity(pid)
    }
    fn pid_gone(&self, pid: u32, identity: Option<&str>) -> bool {
        crate::host_process::process_gone_since(pid, identity) == Some(true)
    }
    fn wait_for_stop_poll(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
    fn verification_timeout(&self) -> Duration {
        Duration::from_secs(15)
    }
}

pub struct ProcessRunner;
impl ManagerRunner for ProcessRunner {
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| RunError::Spawn(e.to_string()))?;
        rt.block_on(async {
            let found = goat2_engine_api::vault_fence::program::unchangeable(program)
                .map_err(|e| RunError::Spawn(e.to_string()))?;
            let mut cmd = tokio::process::Command::new(found);
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            cmd.no_console_window();
            if MANAGER_PROGRAMS.contains(&program) {
                for (key, value) in user_manager_env() {
                    match value {
                        Some(value) => cmd.env(key, value),
                        None => cmd.env_remove(key),
                    };
                }
            }
            cmd.args(args)
                .kill_on_drop(true)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
            let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
                .map_err(|e| RunError::Spawn(e.to_string()))?;
            let output = tokio::time::timeout(timeout, child.wait_with_output())
                .await
                .map_err(|_| RunError::Timeout)?
                .map_err(|e| RunError::Spawn(e.to_string()))?;
            if !output.status.success() {
                // Redacted and bounded where the error is built (GOAT 1 #3262, P0-01.5).
                return Err(RunError::Failed(format!(
                    "{program} {}: {}",
                    args.join(" "),
                    crate::ssh::host_prepare::command_output_detail(
                        &String::from_utf8_lossy(&output.stderr),
                        None
                    )
                )));
            }
            Ok(Output {
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            })
        })
    }
}

/// Every folder the running systemd user manager reads unit files from, for callers outside service
/// commands (version garbage collection): `None` when no manager answers, an error when one answers
/// but cannot say.
pub fn manager_unit_dirs() -> Result<Option<Vec<PathBuf>>, String> {
    manager_unit_paths(&ProcessRunner)
}

/// Whether this machine's systemd is older than the oldest one the service supports.
#[must_use]
pub fn older_than_supported() -> bool {
    ProcessRunner
        .run("systemctl", &["--version"], Duration::from_secs(5))
        .ok()
        .and_then(|out| manager::systemd_version(&out.stdout))
        .is_some_and(|version| version < manager::MIN_SYSTEMD)
}

/// Removes `dir`'s unit file at `path`, and the link that enables it, while no user manager answers: systemd would start
/// it again at the next login. Refuses when a manager runs (its own uninstall applies) or the unit is not GOAT's.
pub fn remove_unloaded(path: &Path, dir: &Path) -> Result<(), String> {
    if manager_unit_dirs()?.is_some() {
        return Err("the systemd user manager runs; uninstall the service through it".into());
    }
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(format!("{} is not a regular file", path.display()));
    }
    let body = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    if !validate_definition(&body, dir) {
        return Err(format!(
            "{} is not the unit GOAT writes for this data folder",
            path.display()
        ));
    }
    if let (Some(folder), Some(name)) = (path.parent(), path.file_name()) {
        let link = folder.join("default.target.wants").join(name);
        if std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()) {
            std::fs::remove_file(&link).map_err(|e| format!("{}: {e}", link.display()))?;
        }
    }
    std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn dispatch(command: ServiceCommand, dir: &Path, os: &str) -> Result<Value, (i32, String)> {
    if os != "linux" {
        return Err((2, "not supported on this OS yet".into()));
    }
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| (1, e.to_string()))?;
    // A dev or test binary is refused before the user manager is asked anything.
    if matches!(
        command,
        ServiceCommand::Install {
            allow_dev_binary: false,
            ..
        }
    ) && bad_binary(&exe)
    {
        return Err((
            1,
            "refusing binary under a temporary or cargo target directory; use --allow-dev-binary"
                .into(),
        ));
    }
    let account = service_account().map_err(|e| (1, e))?;
    let Some(unit_dir) = resolve_unit_dir(
        &ProcessRunner,
        std::env::var_os("XDG_CONFIG_HOME"),
        &account.home,
    )
    .map_err(|e| (1, e))?
    else {
        return match command {
            ServiceCommand::Status => Ok(manager_unavailable_report(dir)),
            _ => Err((1, MANAGER_UNREACHABLE.into())),
        };
    };
    execute(
        &ProcessRunner,
        command,
        dir,
        &unit_dir,
        &exe,
        &account.name,
        &std::env::var("PATH").unwrap_or_default(),
    )
    .map_err(|e| (1, e))
}

// The service is systemd-only and its unit replace/remove path uses Linux renameat2, so its tests run on
// Linux; other OSes refuse at dispatch (lane G: 8 of these failed on macOS at 7180351236c).
#[cfg(all(test, target_os = "linux"))]
mod tests;
