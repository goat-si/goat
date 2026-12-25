//! How a driver starts a provider's program: as without a fence, behind it, or without it although others run behind it.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use tokio::process::{Child, Command};

use super::{
    FenceRequest, FenceScope, FencedCommand, HostFence, UnfencedStart, active, installed,
    is_loader_variable,
};
use crate::spawn_guard::ProcessTree;

/// What a start is for. Without an installed fence only [Self::Session] differs from an ordinary start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramFence {
    /// No session: version, sign-in and model checks, text, voice and image generation. Behind the fence.
    Helper {
        /// The account's own folder, when it has one.
        home: Option<PathBuf>,
        /// The project it is asked about, when there is one.
        folder: Option<PathBuf>,
    },
    /// A session that the host fenced, and what helps it to start. Each process gets a [FenceRequest::attempt] of its own.
    Session(FenceRequest),
    /// For an account or access mode that works only without the fence. Refused when agents could have changed what it runs.
    Unfenced {
        /// The id of the provider instance.
        account: Option<String>,
        /// Its arguments that name a script or program, by full path.
        arguments: Vec<PathBuf>,
        /// Folders and files it reads its settings from.
        homes: Vec<PathBuf>,
        /// The same, in a home that fenced sessions of this account write to.
        settings: Vec<PathBuf>,
    },
}

impl Default for ProgramFence {
    fn default() -> Self {
        Self::Helper {
            home: None,
            folder: None,
        }
    }
}

/// The host's answer for one start.
enum Way {
    Plain,
    /// With the folders of the `PATH` in which agents can put nothing.
    Unfenced(UnfencedStart, Vec<PathBuf>),
    Fenced(FenceRequest),
}

impl ProgramFence {
    async fn way(&self, program: PathBuf) -> io::Result<Way> {
        // Taken here, because a fence of a test is only seen on its own thread.
        let fence = installed();
        if fence.is_none() || matches!(self, Self::Session(_)) {
            return self.clone().way_blocking(program, fence);
        }
        let kind = self.clone();
        let asked = tokio::task::spawn_blocking(move || kind.way_blocking(program, fence));
        asked.await.map_err(io::Error::other)?
    }

    fn way_blocking(self, program: PathBuf, fence: Option<Arc<dyn HostFence>>) -> io::Result<Way> {
        if let Self::Session(request) = &self {
            return Ok(Way::Fenced(request.attempt()));
        }
        let Some(fence) = fence else {
            return Ok(Way::Plain);
        };
        match self {
            Self::Session(request) => Ok(Way::Fenced(request.attempt())),
            Self::Helper { home, folder } => {
                let scope = FenceScope::Provider {
                    home: home.as_deref(),
                    folder: folder.as_deref(),
                };
                let request = fence.decide(scope).request()?;
                Ok(request.map_or(Way::Plain, Way::Fenced))
            }
            Self::Unfenced {
                account,
                arguments,
                homes,
                settings,
            } => {
                let refused = account.and_then(|account| fence.account_refusal(&account));
                let start = refused
                    .map_or(Ok(()), Err)
                    .and_then(|()| fence.claim_account(&homes, &settings))
                    .and_then(|()| fence.unfenced_start(&program, &arguments));
                let start = start.map_err(io::Error::other)?;
                Ok(start.map_or(Way::Plain, |start| {
                    Way::Unfenced(start, super::program::unchangeable_folders(&*fence))
                }))
            }
        }
    }
}

impl Way {
    /// `command` for a start without the fence. An error for one behind it.
    fn open(self, command: std::process::Command) -> io::Result<std::process::Command> {
        match self {
            Self::Plain => Ok(command),
            Self::Unfenced(start, closed) => {
                let mut other = std::process::Command::new(&start.program);
                crate::spawn_guard::NoConsoleWindow::no_console_window(&mut other);
                other.args(&start.args);
                copy(&command, &mut other);
                let inherited = std::env::vars_os().map(|(name, _)| name);
                forget_inherited(&mut other, inherited);
                look_in_first(&mut other, &closed);
                keep_git_from_starting_others(&mut other);
                Ok(other)
            }
            Self::Fenced(_) => Err(io::Error::other(
                "this program cannot start behind the Vault fence",
            )),
        }
    }
}

/// `command`, which has everything except its pipes and process group, as it may start now. For a driver that starts it itself and
/// never behind the fence.
pub async fn open_program(kind: &ProgramFence, command: Command) -> io::Result<Command> {
    let command = command.into_std();
    let way = kind.way(command.get_program().into()).await?;
    way.open(command).map(Command::from)
}

/// [open_program] where files may be read.
pub fn open_program_blocking(
    kind: &ProgramFence,
    command: std::process::Command,
) -> io::Result<std::process::Command> {
    let way = (kind.clone()).way_blocking(command.get_program().into(), installed())?;
    way.open(command)
}

/// A provider's program that was started.
pub struct StartedProgram {
    pub child: Child,
    pub tree: ProcessTree,
    /// What it was started with, when it runs behind the fence. The driver confirms it after its own handshake.
    pub fence: Option<FenceRequest>,
}

/// Start `command`, which has everything except its pipes: all three get one. Behind the fence it leads a process group of its own.
/// `plain` starts it in the driver's own way otherwise, and decides about its group.
///
/// The environment of `command` must not have been cleared, because nobody can read that from it.
pub async fn start_program(
    kind: &ProgramFence,
    command: Command,
    plain: impl FnOnce(&mut Command) -> io::Result<(Child, ProcessTree)>,
) -> io::Result<StartedProgram> {
    let program = PathBuf::from(command.as_std().get_program());
    let mut command = match kind.way(program.clone()).await? {
        Way::Fenced(request) => {
            let mut fenced = FencedCommand::new(request.clone(), program).keep_stdin();
            copy(command.as_std(), fenced.as_std_mut());
            return Ok(StartedProgram {
                child: fenced.spawn()?.confirm().await?,
                tree: ProcessTree::default(),
                fence: Some(request),
            });
        }
        way => Command::from(way.open(command.into_std())?),
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (child, tree) = plain(&mut command)?;
    Ok(StartedProgram {
        child,
        tree,
        fence: None,
    })
}

/// Give `to` the arguments, the changes of the environment and the working folder of `from`.
pub fn copy(from: &std::process::Command, to: &mut std::process::Command) {
    to.args(from.get_args());
    for (name, value) in from.get_envs() {
        match value {
            Some(value) => to.env(name, value),
            None => to.env_remove(name),
        };
    }
    if let Some(folder) = from.get_current_dir() {
        to.current_dir(folder);
    }
}

/// Whether a loader or an interpreter takes code from what this variable names.
fn names_code(name: &OsStr) -> bool {
    let is_interpreter = name.to_str().is_some_and(|name| {
        matches!(name, "NODE_OPTIONS" | "NODE_PATH")
            || name.starts_with("PYTHON")
            || name.starts_with("BUN_")
    });
    is_interpreter || is_loader_variable(name)
}

/// Remove those variables that GOAT itself was started with. The account's own ones were looked at with its settings.
fn forget_inherited(
    command: &mut std::process::Command,
    inherited: impl IntoIterator<Item = OsString>,
) {
    let own: Vec<OsString> = (command.get_envs())
        .filter(|(_, value)| value.is_some())
        .map(|(name, _)| name.to_owned())
        .collect();
    for name in inherited {
        if names_code(&name) && !own.contains(&name) {
            command.env_remove(name);
        }
    }
}

/// The value that `name` will have for `command`.
fn value_of(command: &std::process::Command, name: &str) -> Option<OsString> {
    let own = command.get_envs().find(|(own, _)| *own == name);
    own.map_or_else(
        || std::env::var_os(name),
        |(_, value)| value.map(OsStr::to_owned),
    )
}

/// Let it find programs in these folders before those where agents can write.
fn look_in_first(command: &mut std::process::Command, closed: &[PathBuf]) {
    let path = value_of(command, "PATH").unwrap_or_default();
    if let Some(path) = super::program::with_folders_first(closed, &path) {
        command.env("PATH", path);
    }
}

/// What `strtoul`, with which Git reads it, makes of the number of settings in the environment.
fn number_for_git(text: &str) -> Option<usize> {
    if text.is_empty() {
        return Some(0);
    }
    let text = text.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (is_negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = digits.parse().ok()?;
    (!is_negative || number == 0).then_some(number)
}

/// Git runs the program that a repository names here on every `git status`, and agents can write to the repository. A setting in the
/// environment counts more. The hooks and filters of a project are left alone, because people see and expect those.
fn keep_git_from_starting_others(command: &mut std::process::Command) {
    let count = value_of(command, "GIT_CONFIG_COUNT").unwrap_or_default();
    // With a number that Git does not take it starts nothing and says why, so that is left as it is.
    let Some(count) = count.to_str().and_then(number_for_git) else {
        return;
    };
    command
        .env(format!("GIT_CONFIG_KEY_{count}"), "core.fsmonitor")
        .env(format!("GIT_CONFIG_VALUE_{count}"), "false")
        .env("GIT_CONFIG_COUNT", (count + 1).to_string());
}

/// For a start that nobody made ready for the fence. An error while the fence holds agents back, so that nothing starts which
/// agents could have changed, and a forgotten one is noticed.
pub fn refuse_unasked() -> io::Result<()> {
    match active() {
        None => Ok(()),
        Some(_) => Err(io::Error::other(NOT_READY)),
    }
}

const NOT_READY: &str = "GOAT does not start this program while the Vault fence is on, because it cannot keep agents from changing what it \
     runs or reads. Codex and Claude work with the fence";

#[cfg(all(test, unix))]
#[path = "launch_tests.rs"]
mod tests;
