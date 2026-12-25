//! One program started behind the fence.

use std::ffi::{OsStr, OsString};
use std::io;
#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::FenceRequest;

#[cfg(unix)]
mod answer;
#[cfg(unix)]
mod compile;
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
pub use compile::compile_profile;
#[cfg(unix)]
pub use probe::probe_machine;
#[cfg(unix)]
pub use start::StartingChild;
#[cfg(unix)]
pub use start_std::StartingStdChild;
#[cfg(not(unix))]
pub use unsupported::{StartingChild, StartingStdChild, compile_profile, probe_machine};

/// How long a launcher may take to answer once somebody waits for it.
pub const FENCE_START_TIMEOUT: Duration = Duration::from_secs(15);

/// Runs a program with its error output sent to its standard output. The launcher's own error output stays apart.
const MERGE_OUTPUT: &str = r#"exec "$0" "$@" 2>&1"#;
/// Runs a program whose output nobody reads. The launcher still answers on its standard output.
const DISCARD_OUTPUT: &str = r#"exec "$0" "$@" >/dev/null 2>&1"#;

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
    // Only read by the starts, which Windows does not have.
    #[cfg_attr(not(unix), allow(dead_code))]
    form: Form,
    /// For the launcher, which knows it by its number.
    #[cfg(unix)]
    folder: Option<OwnedFd>,
    answer_timeout: Duration,
}

/// What the program runs in and where its output goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Plain,
    Merged,
    Discarded,
    NewSession,
}

impl Form {
    /// The script that starts the program in this form, when it needs one.
    fn script(self) -> Option<&'static str> {
        match self {
            Self::Merged => Some(MERGE_OUTPUT),
            Self::Discarded => Some(DISCARD_OUTPUT),
            Self::Plain | Self::NewSession => None,
        }
    }
}

impl FencedCommand {
    /// `program` must be an absolute path. A name would be looked up inside the launcher, on a `PATH` agents can change.
    pub fn new(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(request, program.into(), Form::Plain, &[])
    }

    /// Like [Self::new], with the program's error output in its standard output, in the order it was written.
    pub fn merged(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(request, program.into(), Form::Merged, &[])
    }

    /// Like [Self::new] for a program whose output nobody reads. It can write as much as it wants. The child that starts
    /// has neither of the two pipes.
    pub fn discarded(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(request, program.into(), Form::Discarded, &[])
    }

    /// Like [Self::new], in the open folder `folder`. The program gets this very folder, also when it has another name by
    /// then or something else lies at its old one. A working folder set through [Self::as_std_mut] is an error.
    #[cfg(unix)]
    pub fn in_folder(
        request: FenceRequest,
        program: impl Into<PathBuf>,
        folder: impl AsFd,
    ) -> io::Result<Self> {
        // A copy of its own, so that the number stays right until the launcher has it.
        let folder = std::fs::File::from(folder.as_fd().try_clone_to_owned()?);
        if !folder.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "the open working folder is not a folder",
            ));
        }
        let number = folder.as_raw_fd().to_string();
        let flags = ["--folder-fd", &number];
        let mut command = Self::build(request, program.into(), Form::Plain, &flags);
        command.folder = Some(folder.into());
        Ok(command)
    }

    /// Like [Self::new], with a session of its own for the program. An interactive login shell needs that: in this
    /// host's session it would take the terminal the host was started from. A caller that puts the launcher into
    /// another session or process group gets a refusal, because the launcher then cannot make the session.
    pub fn new_session(request: FenceRequest, program: impl Into<PathBuf>) -> Self {
        Self::build(
            request,
            program.into(),
            Form::NewSession,
            &["--new-session"],
        )
    }

    /// `flags` are more flags for the launcher.
    fn build(request: FenceRequest, program: PathBuf, form: Form, flags: &[&str]) -> Self {
        let mut command = Command::new(request.launcher());
        crate::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        // Before anything the caller sets.
        crate::process::scrub_host_runtime_env(&mut command);
        command.args(["--vault-fence", "--agent-stdio"]);
        command.args(flags);
        if request.has_compiled_profile() {
            command.arg("--compiled-profile");
        }
        command.arg("--");
        if let Some(script) = form.script() {
            command.args(["/bin/sh", "-c", script]);
        }
        command.arg(&program);
        Self {
            request,
            program,
            command,
            keep_stdin: false,
            form,
            #[cfg(unix)]
            folder: None,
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
        #[cfg(unix)]
        if self.folder.is_some() && self.command.get_current_dir().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a start in an open folder takes no other working folder",
            ));
        }
        super::program::check_runnable(&self.program)?;
        self.command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // setsid fails in a process that leads a group already.
        #[cfg(unix)]
        if self.form != Form::NewSession {
            std::os::unix::process::CommandExt::process_group(&mut self.command, 0);
        }
        let inherited = std::env::vars_os().map(|(name, _)| name);
        remove_loader_variables(&mut self.command, inherited);
        Ok(())
    }
}

/// Let the launcher that starts next inherit `folder`. Called under the spawn lock, and the caller closes it before that
/// lock is free again, so no other guarded start gets it.
#[cfg(unix)]
fn leave_open(folder: Option<&OwnedFd>) -> io::Result<()> {
    let Some(folder) = folder else {
        return Ok(());
    };
    // SAFETY: changes a flag of a descriptor that stays open during the call.
    if unsafe { libc::fcntl(folder.as_raw_fd(), libc::F_SETFD, 0) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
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
pub fn is_loader_variable(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"LD_") || name.starts_with(b"DYLD_") || name == b"GLIBC_TUNABLES"
}

#[cfg(all(test, unix))]
#[path = "command_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "command_session_tests.rs"]
mod session_tests;
