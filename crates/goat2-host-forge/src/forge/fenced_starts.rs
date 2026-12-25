//! Starting git, gh, glab, az and origin for the forge code, behind the Vault fence while one is installed.
//!
//! What a repository or a settings folder names can run with these programs, and agents can write both. So a start behind the
//! fence never falls back to a plain one. Without a fence every start is the one its caller makes.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree};
use goat2_engine_api::vault_fence::{FenceStartError, PrivateFolder, installed};
use goat2_host_kit::fenced_start::{fenced_command, find_for_work, log_refusal, private_folder};
use tokio::process::Child;

/// A program that runs, and whether that is behind the fence.
pub(crate) struct Started {
    pub(crate) child: Child,
    /// On Windows all it started, which has no fence. Empty elsewhere.
    pub(crate) tree: ProcessTree,
    pub(crate) is_fenced: bool,
}

impl Started {
    /// Read and drop the error output of a program behind the fence, which always has that pipe.
    pub(crate) fn ignore_errors(mut self) -> Self {
        if self.is_fenced
            && let Some(mut errors) = self.child.stderr.take()
        {
            tokio::spawn(async move { tokio::io::copy(&mut errors, &mut tokio::io::sink()).await });
        }
        self
    }
}

/// Start `program` in `folder`. `configure` sets its arguments, environment and working folder, in both cases. `plain` starts the
/// command without a fence, with the pipes of the caller. Behind the fence all three streams are pipes, and standard input
/// stays open for `keep_stdin`. The wait for the launcher is over when this returns, so a time limit begins after it.
///
/// Only a start behind the fence sees `private`, folders that [CredentialFolder] made.
pub(crate) async fn start(
    program: &Path,
    folder: &Path,
    private: &[&Path],
    keep_stdin: bool,
    configure: impl Fn(&mut Command),
    plain: impl FnOnce(&mut tokio::process::Command) -> io::Result<(Child, ProcessTree)>,
) -> io::Result<Started> {
    start_while(
        || true,
        program,
        folder,
        private,
        keep_stdin,
        configure,
        plain,
    )
    .await
}

/// [start] for a program that gets a credential, as long as `is_current` says that it still counts. `plain` asks that itself. Behind the
/// fence it is asked before the launcher gets its policy, without which it starts nothing, and again when the program runs. Then
/// the program is ended, and the error is the one that [is_outdated] knows.
pub(crate) async fn start_while(
    is_current: impl Fn() -> bool,
    program: &Path,
    folder: &Path,
    private: &[&Path],
    keep_stdin: bool,
    configure: impl Fn(&mut Command),
    plain: impl FnOnce(&mut tokio::process::Command) -> io::Result<(Child, ProcessTree)>,
) -> io::Result<Started> {
    let name = program
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let refused = |error: io::Error| {
        log_refusal(name.as_deref().unwrap_or("a forge program"), &error);
        error
    };
    let found = find_for_work(program, folder, private)
        .await
        .map_err(refused)?;
    let Some(request) = found.fence else {
        let mut command = Command::new(&found.path);
        command.no_console_window();
        configure(&mut command);
        let (child, tree) = plain(&mut command.into())?;
        return Ok(Started {
            child,
            tree,
            is_fenced: false,
        });
    };
    let launcher = fenced_command(request, &found.path, keep_stdin, configure)
        .spawn()
        .map_err(refused)?;
    let outdated = || io::Error::new(io::ErrorKind::Interrupted, "the credential changed");
    if !is_current() {
        return Err(outdated());
    }
    let child = launcher.confirm().await.map_err(refused)?;
    if !is_current() {
        goat2_engine_api::GroupGuard::new(child.id()).kill_now();
        return Err(outdated());
    }
    Ok(Started {
        child,
        tree: ProcessTree::default(),
        is_fenced: true,
    })
}

/// Whether [start_while] started nothing because the credential changed.
pub(crate) fn is_outdated(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Interrupted
}

/// What to tell the person when the fence is why nothing started.
pub(crate) fn refusal(error: &io::Error) -> Option<String> {
    FenceStartError::of(error).map(ToString::to_string)
}

/// An empty folder in which GOAT keeps a credential, or what git or gh reads next to one. Agents run as the same user, so a
/// temporary folder is open to them. While a fence is installed this one is hidden, and only the start that names it sees it.
/// It is removed with this value.
#[derive(Debug)]
pub(crate) enum CredentialFolder {
    Temporary(tempfile::TempDir),
    Hidden(PrivateFolder),
}

impl CredentialFolder {
    pub(crate) async fn new(prefix: &str) -> io::Result<Self> {
        if let Some(folder) = private_folder().await? {
            return Ok(Self::Hidden(folder));
        }
        let folder = tempfile::Builder::new().prefix(prefix).tempdir()?;
        Ok(Self::Temporary(folder))
    }

    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Temporary(folder) => folder.path(),
            Self::Hidden(folder) => folder.path(),
        }
    }
}

/// A folder for a program that is asked about nothing in a folder.
pub(crate) fn anywhere() -> PathBuf {
    std::env::temp_dir()
}

/// Whether starts of this thread go behind a fence.
pub(crate) fn is_on() -> bool {
    installed().is_some()
}

#[cfg(all(test, unix))]
#[path = "fenced_starts_tests.rs"]
mod tests;
