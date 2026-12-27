//! What the parts of the host that start a script or a looked-up program have in common while the Vault fence is on.
//!
//! Without a fence every function here gives the start GOAT made before there was one.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use goat2_engine_api::vault_fence::program::{self, FoundProgram};
use goat2_engine_api::vault_fence::{
    FenceFailure, FenceRequest, FenceScope, FenceStartError, FencedCommand, PrivateFolder,
    installed, is_loader_variable,
};

pub mod installer;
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
            private_folders: &[],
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

/// How long a start waits for an install by GOAT, which nothing may start beside.
const INSTALL_WAIT: Duration = Duration::from_secs(30);
/// Between two looks at the install.
const INSTALL_PAUSE: Duration = Duration::from_millis(100);

/// Find `program`, git or gh as a rule, for a start in `folder`. What a repository configures runs with it, so with a fence it
/// always starts behind it. `private_folders` are those that this start alone may see ([FenceScope::Work]).
///
/// Without a fence this gives `program` back and looks at nothing. It reads files and may wait, so call it off the runtime,
/// or use [find_for_work].
pub fn find_for_work_blocking(
    program: &Path,
    folder: &Path,
    private_folders: &[&Path],
) -> io::Result<FoundProgram> {
    let until = Instant::now() + INSTALL_WAIT;
    loop {
        let scope = FenceScope::Work {
            folder,
            private_folders,
        };
        match program::find(program, None, Some(scope)) {
            Err(error) if waits_for_install(&error) && Instant::now() < until => {
                std::thread::sleep(INSTALL_PAUSE);
            }
            found => return found,
        }
    }
}

fn waits_for_install(error: &io::Error) -> bool {
    FenceStartError::of(error).is_some_and(|error| error.failure == FenceFailure::InstallRuns)
}

/// [find_for_work_blocking] for async code.
pub async fn find_for_work(
    program: &Path,
    folder: &Path,
    private_folders: &[&Path],
) -> io::Result<FoundProgram> {
    if installed().is_none() {
        return find_for_work_blocking(program, folder, private_folders);
    }
    let (program, folder) = (program.to_path_buf(), folder.to_path_buf());
    let private: Vec<_> = private_folders
        .iter()
        .map(|path| path.to_path_buf())
        .collect();
    off_the_runtime(move || {
        let private: Vec<&Path> = private.iter().map(|path| &**path).collect();
        find_for_work_blocking(&program, &folder, &private)
    })
    .await
}

/// `program` behind the fence of `request`, set up by `configure`, which is what sets up the plain start too. It gets the
/// launcher's command: arguments added there go to the program.
///
/// Clearing the environment also takes back the removal of this host's own variables, so `configure` must not bring them in.
pub fn fenced_command(
    request: FenceRequest,
    program: &Path,
    keep_stdin: bool,
    configure: impl FnOnce(&mut Command),
) -> FencedCommand {
    let mut fenced = FencedCommand::new(request, program);
    configure(fenced.as_std_mut());
    if keep_stdin {
        fenced.keep_stdin()
    } else {
        fenced
    }
}

/// [fenced_command] for a plain start that is already set up. The environment of `command` must not have been cleared, because
/// nobody can read that from it.
pub fn fenced_like(
    request: FenceRequest,
    program: &Path,
    keep_stdin: bool,
    command: &Command,
) -> FencedCommand {
    fenced_command(request, program, keep_stdin, |fenced| {
        goat2_engine_api::vault_fence::copy(command, fenced);
    })
}

/// [program::unchangeable] for async code.
pub async fn unchangeable(program: &Path) -> io::Result<std::path::PathBuf> {
    if installed().is_none() {
        return Ok(program.to_path_buf());
    }
    let program = program.to_path_buf();
    off_the_runtime(move || program::unchangeable(&program)).await
}

/// How to start `program` without the fence, because it acts on something of the person that only works so: its path, and
/// arguments that come before its own. Refused when agents could have changed it. Without a fence it is `program` itself.
pub async fn unfenced(program: &Path) -> io::Result<(std::path::PathBuf, Vec<std::ffi::OsString>)> {
    let program = program.to_path_buf();
    if installed().is_none() {
        return Ok((program, Vec::new()));
    }
    off_the_runtime(move || unfenced_blocking(&program)).await
}

/// [unfenced] where it may read files.
pub fn unfenced_blocking(
    program: &Path,
) -> io::Result<(std::path::PathBuf, Vec<std::ffi::OsString>)> {
    let start = goat2_engine_api::vault_fence::unfenced_start(program, &[]);
    match start.map_err(io::Error::other)? {
        Some(start) => Ok((start.program, start.args)),
        None => Ok((program.to_path_buf(), Vec::new())),
    }
}

/// How to start a tool of the person, such as `adb`: without the fence when agents cannot change it, else behind it.
pub async fn find_tool(program: &Path) -> io::Result<FoundProgram> {
    let fence = None;
    match unchangeable(program).await {
        Ok(path) => return Ok(FoundProgram { path, fence }),
        Err(error) => match FenceStartError::of(&error).map(|error| &error.failure) {
            Some(FenceFailure::AgentWritable { .. }) => {}
            _ => return Err(error),
        },
    }
    let program = program.to_path_buf();
    off_the_runtime(move || program::find(&program, None, Some(FenceScope::Startup))).await
}

/// Start `command`, which has its arguments, environment and pipes already, for a program that runs what files of the person name,
/// such as `ssh`. With a fence it starts behind it, with pipes for its output and an empty input. The environment must not have been
/// cleared, see [fenced_like].
pub async fn spawn_behind_fence(
    command: &mut tokio::process::Command,
) -> io::Result<tokio::process::Child> {
    let found = find_behind_fence(command).await?;
    spawn_found(found, command, false).await
}

/// [spawn_behind_fence] for a program that has to read what lies in `folder`, a [goat2_engine_api::vault_fence::HostFolder]. No
/// other start sees that folder.
pub async fn spawn_behind_fence_with(
    command: &mut tokio::process::Command,
    folder: &Path,
) -> io::Result<tokio::process::Child> {
    let program = std::path::PathBuf::from(command.as_std().get_program());
    let found = find_for_work(&program, folder, &[folder]).await?;
    spawn_found(found, command, false).await
}

/// Without a fence in the answer the start is an ordinary one: none is installed, or this machine cannot put one up.
async fn find_behind_fence(command: &tokio::process::Command) -> io::Result<FoundProgram> {
    let program = std::path::PathBuf::from(command.as_std().get_program());
    if installed().is_none() {
        return program::find(program, None, None);
    }
    off_the_runtime(move || program::find(&program, None, Some(FenceScope::Startup))).await
}

/// The answer of a `command` for [spawn_behind_fence]. Dropping the future ends the program and its process group.
pub async fn output_behind_fence(
    command: &mut tokio::process::Command,
) -> io::Result<std::process::Output> {
    let found = find_behind_fence(command).await?;
    if found.fence.is_none() {
        return goat2_engine_api::spawn_guard::tokio_output_in_tree(command).await;
    }
    let child = spawn_found(found, command, false).await?;
    // The launcher made a session for it.
    let mut group = goat2_engine_api::GroupGuard::new(child.id());
    let output = child.wait_with_output().await;
    group.disarm();
    output
}

/// Start `command`, which is set up already, as [find_tool] found its program. Behind the fence it has pipes for its output, and an
/// input only with `keep_stdin`. The environment must not have been cleared, see [fenced_like].
pub async fn spawn_found(
    found: FoundProgram,
    command: &mut tokio::process::Command,
    keep_stdin: bool,
) -> io::Result<tokio::process::Child> {
    match found.fence {
        None => goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()),
        Some(request) => {
            let fenced = fenced_like(request, &found.path, keep_stdin, command.as_std());
            fenced.spawn()?.confirm().await
        }
    }
}

/// The exit code of a launcher whose program could not be run. No answer of git or gh.
const NOT_RUN: i32 = 126;

/// Whether a program that was started behind the fence never ran. Then its output and code say nothing.
pub fn never_ran(is_fenced: bool, code: Option<i32>) -> bool {
    is_fenced && code == Some(NOT_RUN)
}

/// What to say about it.
pub const NEVER_RAN: &str = "the program could not be run behind the Vault fence";

/// What git says when it finds no sign-in or a server does not take the one it has, in lower case.
const SIGN_IN_FAILED: &[&str] = &[
    "could not read username",
    "could not read password",
    "terminal prompts disabled",
    "authentication failed",
    "permission denied (publickey",
];

/// [sign_in_hint] when the error output of git, behind the fence, is about a sign-in.
pub fn sign_in_hint_for(is_fenced: bool, errors: &str) -> &'static str {
    let errors = errors.to_lowercase();
    if is_fenced && SIGN_IN_FAILED.iter().any(|text| errors.contains(text)) {
        sign_in_hint()
    } else {
        ""
    }
}

/// What to tell the person when a sign-in failed for a program behind the fence. Empty without a fence.
pub fn sign_in_hint() -> &'static str {
    match installed() {
        None => "",
        Some(_) => {
            " The Vault fence is on, and git and gh cannot read a sign-in that is only in the system's keychain then. Sign in with \"gh auth login --insecure-storage\" or add the credential in GOAT's settings."
        }
    }
}

/// [goat2_engine_api::vault_fence::HostFence::private_folder] for async code. None without a fence.
pub async fn private_folder() -> io::Result<Option<PrivateFolder>> {
    if installed().is_none() {
        return Ok(None);
    }
    off_the_runtime(|| installed().map_or(Ok(None), |fence| fence.private_folder())).await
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
