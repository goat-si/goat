//! What the parts of the host that start a script or a looked-up program have in common while the Vault fence is on.
//!
//! Without a fence every function here gives the start GOAT made before there was one.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Command;

use goat2_engine_api::vault_fence::program::{self, FoundProgram};
use goat2_engine_api::vault_fence::{
    FenceRequest, FenceScope, FenceStartError, installed, is_loader_variable,
};

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

/// How to start something from `folder`: behind the fence with this request, or as always for None. An error means that it
/// must not start.
///
/// The files that run decide, so it does not matter who asked for the start.
pub async fn work_request(folder: &Path) -> io::Result<Option<FenceRequest>> {
    let Some(fence) = installed() else {
        return Ok(None);
    };
    let folder = folder.to_path_buf();
    let decided = tokio::task::spawn_blocking(move || {
        let scope = FenceScope::Work {
            folder: &folder,
            private_repository: None,
        };
        fence.decide(scope).request()
    });
    Ok(decided.await.map_err(io::Error::other)??)
}

/// [program::find] for async code. A program in a folder agents can change runs behind the fence, without a work folder.
pub async fn find_program(name: &'static str) -> io::Result<FoundProgram> {
    if installed().is_none() {
        return program::find(name, None, None);
    }
    off_the_runtime(move || program::find(name, None, Some(FenceScope::Startup))).await
}

/// A command for one of the system's own programs. With a fence it is never one from a folder of `PATH`.
pub fn system_command(name: &str) -> io::Result<Command> {
    let path = program::system(name)?;
    let is_checked = path.is_absolute();
    let mut command = Command::new(path);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    if is_checked {
        remove_code_variables(&mut command);
    }
    Ok(command)
}

/// [system_command] for async code.
pub async fn system_command_off_runtime(name: &'static str) -> io::Result<tokio::process::Command> {
    let command = match installed() {
        None => system_command(name),
        Some(_) => off_the_runtime(move || system_command(name)).await,
    };
    command.map(Into::into)
}

/// Remove the variables of this host's environment through which somebody could give a program code to load. For programs
/// that run without the fence although agents run behind it.
pub fn remove_code_variables(command: &mut Command) {
    remove_code_variables_of(command, std::env::vars_os().map(|(name, _)| name));
}

fn remove_code_variables_of(
    command: &mut Command,
    inherited: impl IntoIterator<Item = std::ffi::OsString>,
) {
    for name in inherited {
        if names_code(&name) {
            command.env_remove(name);
        }
    }
}

fn names_code(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    is_loader_variable(name)
        || matches!(bytes, b"NODE_OPTIONS" | b"NODE_PATH")
        || bytes.starts_with(b"PYTHON")
        || bytes.starts_with(b"BUN_")
}

/// Log why `what` did not start, when the fence is the reason. The error's own text is for the person and leaves the paths
/// out.
pub fn log_refusal(what: &str, error: &io::Error) {
    if let Some(refusal) = FenceStartError::of(error) {
        tracing::warn!(
            what,
            code = refusal.failure.code(),
            detail = refusal.detail(),
            "not started because of the Vault fence"
        );
    }
}

/// Run `ask`, which reads files and may wait for the launcher, where that holds up nothing else. It sees the fence that this
/// thread sees.
pub async fn off_the_runtime<T: Send + 'static>(
    ask: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    // A test's fence belongs to its thread.
    #[cfg(any(test, feature = "test-support"))]
    let seen = installed();
    tokio::task::spawn_blocking(move || {
        #[cfg(any(test, feature = "test-support"))]
        let _seen = goat2_engine_api::vault_fence::fence_for_this_thread(seen);
        ask()
    })
    .await
    .map_err(io::Error::other)?
}

#[cfg(all(test, unix))]
#[path = "fenced_start_tests.rs"]
mod tests;
