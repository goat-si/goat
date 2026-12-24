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
mod start;
#[cfg(unix)]
mod start_std;
#[cfg(not(unix))]
mod unsupported;

#[cfg(unix)]
pub use start::StartingChild;
#[cfg(unix)]
pub use start_std::StartingStdChild;
#[cfg(not(unix))]
pub use unsupported::{StartingChild, StartingStdChild};

/// How long a launcher may take to answer once somebody waits for it.
pub const FENCE_START_TIMEOUT: Duration = Duration::from_secs(15);

/// Runs a program with its error output sent to its standard output. The launcher's own error output stays apart.
const MERGE_OUTPUT: &str = r#"exec "$0" "$@" 2>&1"#;

/// A program and how to start it behind the fence.
///
/// It leads a process group of its own. Its standard output and error are pipes, and its standard input is at its end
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
    answer_timeout: Duration,
}

impl FencedCommand {
    /// `program` must be an absolute path. A name would be looked up inside the launcher, on a `PATH` agents can change.
    pub fn new(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(request, program.into(), false)
    }

    /// Like [Self::new], with the program's error output in its standard output, in the order it was written.
    pub fn merged(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(request, program.into(), true)
    }

    fn build(request: FenceRequest, program: PathBuf, merged: bool) -> Self {
        let mut command = Command::new(request.launcher());
        crate::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        // Before anything the caller sets.
        crate::process::scrub_host_runtime_env(&mut command);
        command.args(["--vault-fence", "--agent-stdio", "--"]);
        if merged {
            command.args(["/bin/sh", "-c", MERGE_OUTPUT]);
        }
        command.arg(&program);
        Self {
            request,
            program,
            command,
            keep_stdin: false,
            merged,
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
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut self.command, 0);
        self.prepare_env(std::env::vars_os().map(|(name, _)| name));
        Ok(())
    }

    /// Remove the loader's variables, those the caller set and the `inherited` ones.
    fn prepare_env(&mut self, inherited: impl IntoIterator<Item = OsString>) {
        let set = self.command.get_envs().map(|(name, _)| name.to_os_string());
        let names: Vec<_> = set.chain(inherited).collect();
        for name in names.iter().filter(|name| is_loader_variable(name)) {
            self.command.env_remove(name);
        }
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
