//! One program started behind the fence.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::FenceRequest;

#[cfg(unix)]
mod answer;
#[cfg(unix)]
mod pipes;
#[cfg(unix)]
mod probe;
#[cfg(unix)]
mod start;
#[cfg(unix)]
mod start_std;
#[cfg(unix)]
mod stop;
#[cfg(not(unix))]
mod unsupported;

#[cfg(unix)]
pub use probe::probe_machine;
#[cfg(unix)]
pub use start::StartingChild;
#[cfg(unix)]
pub use start_std::StartingStdChild;
#[cfg(not(unix))]
pub use unsupported::{StartingChild, StartingStdChild, probe_machine};

/// How long a launcher may take to answer once somebody waits for it.
pub const FENCE_START_TIMEOUT: Duration = Duration::from_secs(15);

/// Runs a program with its error output sent to its standard output. The launcher's own error output stays apart.
const MERGE_OUTPUT: &str = r#"exec "$0" "$@" 2>&1"#;

/// A program and how to start it behind the fence.
///
/// It leads a process group of its own. After [Self::new_session] it leads a session too, which the launcher makes
/// before it reads the policy. Its standard output and error are pipes, and its standard input is at its end
/// unless [Self::keep_stdin] was called. Of this host's environment it gets everything except the variables that belong
/// to the host itself and those of the dynamic loader. The loader's cannot be set either, because they would act in the
/// launcher before it puts up the fence.
///
/// Starting has two steps. The first starts the launcher and does not wait: [Self::spawn], or [Self::spawn_std] where no
/// Tokio runtime exists. The second waits for the launcher's answer and returns the program. An error of either step
/// that holds a [super::FenceStartError] is about the fence, and trying another program does not help. Every other error
/// is about the program or its folder.
pub struct FencedCommand {
    request: FenceRequest,
    program: PathBuf,
    /// The launcher with everything it gets.
    command: Command,
    keep_stdin: bool,
    merged: bool,
    #[cfg(unix)]
    new_session: bool,
    answer_timeout: Duration,
}

/// What the program runs in and where its error output goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Plain,
    Merged,
    NewSession,
}

impl FencedCommand {
    /// `program` must be an absolute path. A name would be looked up inside the launcher, on a `PATH` agents can change.
    pub fn new(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(request, program.into(), Form::Plain)
    }

    /// Like [Self::new], with the program's error output in its standard output, in the order it was written.
    pub fn merged(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(request, program.into(), Form::Merged)
    }

    /// Like [Self::new], with a session of its own for the program. An interactive login shell needs that: in this
    /// host's session it would take the terminal the host was started from. A caller that puts the launcher into
    /// another session or process group gets a refusal, because the launcher then cannot make the session.
    pub fn new_session(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(request, program.into(), Form::NewSession)
    }

    fn build(request: FenceRequest, program: PathBuf, form: Form) -> Self {
        let mut command = Command::new(request.launcher());
        crate::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        // Before anything the caller sets.
        crate::process::scrub_host_runtime_env(&mut command);
        command.args(["--vault-fence", "--agent-stdio"]);
        if form == Form::NewSession {
            command.arg("--new-session");
        }
        command.arg("--");
        if form == Form::Merged {
            command.args(["/bin/sh", "-c", MERGE_OUTPUT]);
        }
        command.arg(&program);
        Self {
            request,
            program,
            command,
            keep_stdin: false,
            merged: form == Form::Merged,
            #[cfg(unix)]
            new_session: form == Form::NewSession,
            answer_timeout: FENCE_START_TIMEOUT,
        }
    }

    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.command.arg(arg);
        self
    }

    pub fn args(mut self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Self {
        self.command.args(args);
        self
    }

    /// For the program's environment and working folder, also through GOAT's helpers for a [Command]. Its program is the
    /// launcher. Arguments added here go to the program. Its streams and process group are set when it starts.
    pub fn as_std_mut(&mut self) -> &mut Command {
        &mut self.command
    }

    /// Leave standard input open for the caller.
    pub fn keep_stdin(mut self) -> Self {
        self.keep_stdin = true;
        self
    }

    /// Wait this long for the launcher's answer instead of [FENCE_START_TIMEOUT].
    pub fn answer_timeout(mut self, limit: Duration) -> Self {
        self.answer_timeout = limit;
        self
    }

    /// Check what the launcher could only report as a failure of its own, and set what no caller may change.
    fn prepare(&mut self) -> io::Result<()> {
        crate::process::check_working_folder(self.command.get_current_dir())?;
        super::program::check_runnable(&self.program)?;
        self.command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // setsid fails in a process that leads a group already.
        #[cfg(unix)]
        if !self.new_session {
            std::os::unix::process::CommandExt::process_group(&mut self.command, 0);
        }
        let inherited = std::env::vars_os().map(|(name, _)| name);
        remove_loader_variables(&mut self.command, inherited);
        Ok(())
    }
}

/// Remove the loader's variables from what the launcher gets, those set on `command` and the `inherited` ones.
fn remove_loader_variables(command: &mut Command, inherited: impl IntoIterator<Item = OsString>) {
    let set = command.get_envs().map(|(name, _)| name.to_os_string());
    let names: Vec<_> = set.chain(inherited).collect();
    for name in names.iter().filter(|name| is_loader_variable(name)) {
        command.env_remove(name);
    }
}

/// Whether the dynamic loader reads this variable.
fn is_loader_variable(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"LD_") || name.starts_with(b"DYLD_") || name == b"GLIBC_TUNABLES"
}

#[cfg(all(test, unix))]
#[path = "command_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "command_session_tests.rs"]
mod session_tests;
