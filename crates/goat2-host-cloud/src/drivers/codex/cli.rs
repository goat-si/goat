//! The codex program, and the two starts for shared::cli that vault_fence_starts.rs and spawn-guard-allowlist.ts allow here.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use goat2_engine_api::ProviderTarget;
use goat2_engine_api::home::home_dir;
use goat2_engine_api::spawn_guard::NoConsoleWindow;
use goat2_engine_api::vault_fence::FenceRequest;
use goat2_engine_codex::home_layout;
use goat2_host_kit::fenced_start;
use tokio::process::Child;

use crate::drivers::DriverError;
use crate::drivers::shared::cli as shared_cli;

pub(in crate::drivers) fn new_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.no_console_window();
    command
}

pub(in crate::drivers) async fn spawn_fenced(
    request: FenceRequest,
    program: &Path,
    command: &Command,
) -> io::Result<Child> {
    let launcher = fenced_start::fenced_like(request, program, false, command).spawn()?;
    launcher.confirm().await
}

/// The account's codex, with the home a thread of the account would get.
pub(super) fn codex(
    target: &ProviderTarget,
    args: &[String],
    cwd: &Path,
) -> Result<Command, DriverError> {
    let launch = target.launch.as_ref();
    let program = (launch.and_then(|l| l.binary.clone())).unwrap_or_else(|| "codex".into());
    let path = std::env::var_os("PATH");
    let program =
        goat2_engine_codex::process::resolve_program(&program, path.as_deref(), Some(cwd))
            .map_err(|_| shared_cli::missing("Codex"))?;
    let mut command = shared_cli::command(&program, args, cwd);
    if let Some(launch) = launch {
        command.envs(&launch.env);
    }
    if target.home.is_some() || target.shared_home.is_some() {
        let inherited =
            || (std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty())).map(PathBuf::from);
        let layout = home_layout::resolve(
            (target.shared_home.clone().or_else(inherited)).as_deref(),
            target.home.as_deref(),
            &home_dir().unwrap_or_default(),
        );
        layout.materialize().map_err(|error| {
            tracing::warn!(%error, "a Codex home could not be prepared");
            shared_cli::not_prepared()
        })?;
        let mut env = launch.map_or_else(Vec::new, |launch| {
            (launch.env.iter())
                .map(|(key, value)| (OsString::from(key), OsString::from(value)))
                .collect()
        });
        layout.push_env(&mut env);
        command.envs(env);
    }
    Ok(command)
}

#[cfg(all(test, windows))]
#[path = "cli_windows_tests.rs"]
mod windows_tests;
