//! Which Muse CLI a session runs, recorded before its spawn, so the host can restart an idle session after the
//! CLI was updated or replaced.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use goat2_engine_api::ProgramStatus;

use crate::process::Launch;

/// One CLI file as it was when looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileIdentity {
    path: PathBuf,
    canonical: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64),
}

impl FileIdentity {
    fn read(path: &Path) -> Option<Self> {
        let canonical = path.canonicalize().ok()?;
        let meta = canonical.metadata().ok()?;
        meta.is_file().then(|| Self {
            path: path.to_path_buf(),
            canonical,
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            inode: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            },
        })
    }

    /// The file `command` runs, resolved as its spawn resolves it.
    pub(super) fn of(command: &Launch) -> Option<Self> {
        let program = command
            .direct_executable()
            .unwrap_or_else(|| command.program.clone());
        Self::read(&program)
    }
}

/// The CLI a running session was started with. No `Debug`: the launch holds the environment.
pub(crate) struct RunningCli {
    /// The launch as configured, before one PATH candidate was picked.
    command: Launch,
    /// The candidates tried, in PATH order. The last one is the one that runs.
    tried: Vec<Option<FileIdentity>>,
    /// `initialize` result `serverInfo.version`.
    pub(super) version: Option<String>,
}

impl RunningCli {
    pub(super) fn new(
        command: Launch,
        tried: Vec<Option<FileIdentity>>,
        version: Option<String>,
    ) -> Self {
        Self {
            command,
            tried,
            version,
        }
    }

    pub(super) fn path(&self) -> Option<&Path> {
        self.tried.last()?.as_ref().map(|file| file.path.as_path())
    }

    /// Whether the same PATH search finds the same files. A candidate that failed at the start only counts
    /// once it changes, so a broken CLI ahead of the working one does not restart the session every turn.
    pub(super) fn status(&self) -> ProgramStatus {
        let now: Vec<_> = self
            .command
            .cli_candidates()
            .take(self.tried.len())
            .map(|program| {
                let mut command = self.command.clone();
                command.program = program;
                FileIdentity::of(&command)
            })
            .collect();
        match (now.last(), self.tried.last()) {
            (Some(Some(_)), Some(Some(_))) if now == self.tried => ProgramStatus::Current,
            (Some(Some(_)), Some(Some(_))) => ProgramStatus::Stale,
            _ => ProgramStatus::Unknown,
        }
    }
}
