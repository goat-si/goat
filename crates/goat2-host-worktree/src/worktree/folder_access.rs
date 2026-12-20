//! Tells a project folder GOAT cannot read apart from one that is not a Git repository (#4106).
//!
//! A worktree launch on a Mac whose checkout lives on an external SSD failed with "is not a Git
//! repository" while git had said `Unable to read current working directory: Interrupted system
//! call`: the volume was stalling. So the folder is read first through the bounded [`fs_gate`]
//! probe (a folder that never answers, such as one waiting on a macOS privacy prompt, fails after
//! [`fs_gate::PROBE_TIMEOUT`] and shows in host_status), and a failed git is checked for the system
//! errors it prints when it cannot read its folder. Each kind is retryable once the folder is back.

use std::io;
use std::path::Path;

use goat2_contracts::PreparationFailureReason;
use goat2_engine_api::fs_gate::{self, FsGateError};

/// Why a folder cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderProblem {
    /// Not there: deleted or moved, not a folder, or on a drive or share that is not mounted.
    Missing,
    /// The system refused access (EACCES, EPERM; on macOS usually a privacy grant).
    PermissionDenied,
    /// Reading failed or did not answer (EIO, EINTR, ESTALE, ENXIO, a stalled volume, ...).
    Io,
}

impl FolderProblem {
    pub fn failure_reason(self) -> PreparationFailureReason {
        match self {
            Self::Missing => PreparationFailureReason::FolderMissing,
            Self::PermissionDenied => PreparationFailureReason::FolderPermissionDenied,
            Self::Io => PreparationFailureReason::FolderIoError,
        }
    }

    /// The reason a refusal names (the same strings as [`PreparationFailureReason`]).
    pub fn reason_code(self) -> &'static str {
        match self {
            Self::Missing => "folder_missing",
            Self::PermissionDenied => "folder_permission_denied",
            Self::Io => "folder_io_error",
        }
    }
}

/// A folder that cannot be read, with the system's or git's own words for why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderAccessError {
    pub problem: FolderProblem,
    pub detail: String,
}

impl FolderAccessError {
    /// What a person reads: `subject` names the folder (`Project "goat2" (/Volumes/SSD/goat2)`).
    pub fn describe(&self, subject: &str) -> String {
        let detail = &self.detail;
        match self.problem {
            FolderProblem::Missing => format!(
                "{subject} cannot be found ({detail}). If it is on an external drive or network share, that volume may not be mounted: connect it, then retry."
            ),
            FolderProblem::PermissionDenied => format!(
                "{subject} cannot be read: GOAT is not allowed to open it ({detail}). {}",
                permission_hint()
            ),
            FolderProblem::Io => format!(
                "{subject} could not be read ({detail}). The drive or network share it is on may be disconnected, asleep or failing: check it, then retry."
            ),
        }
    }
}

/// On macOS a folder on another disk needs Removable Volumes (or Network Volumes); Full Disk Access
/// also covers it (docs/design/macos-tcc-external-volumes.md R7, the host_status hint).
fn permission_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Allow goat2-host in System Settings > Privacy & Security > Files & Folders (Removable Volumes, or Network Volumes, for a folder on another disk) or Full Disk Access, then retry."
    } else {
        "Make sure the user GOAT runs as can read it, then retry."
    }
}

/// What an error from reading a folder means for it.
pub fn classify_io(error: &io::Error) -> FolderProblem {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => return FolderProblem::Missing,
        io::ErrorKind::PermissionDenied => return FolderProblem::PermissionDenied,
        _ => {}
    }
    // ERROR_INVALID_DRIVE, ERROR_NOT_READY, ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME and
    // ERROR_DEVICE_NOT_CONNECTED: a drive letter or share that is not there right now.
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(15 | 21 | 53 | 67 | 1167)) {
        return FolderProblem::Missing;
    }
    FolderProblem::Io
}

/// Reads `path` as a folder through the bounded probe: Ok when it can be listed.
pub async fn probe_folder(path: &Path) -> Result<(), FolderAccessError> {
    let owned = path.to_path_buf();
    let started = std::time::Instant::now();
    match fs_gate::probe_workspace(path, move || read_folder(&owned)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(FolderAccessError {
            problem: classify_io(&error),
            detail: format!(
                "read_dir failed after {} ms: {error}",
                started.elapsed().as_millis()
            ),
        }),
        Err(FsGateError::NotResponding { cached: true, .. }) => Err(FolderAccessError {
            problem: FolderProblem::Io,
            detail: "an earlier folder check is still pending. No new read was started".into(),
        }),
        Err(FsGateError::NotResponding { cached: false, .. }) => Err(FolderAccessError {
            problem: FolderProblem::Io,
            detail: format!(
                "it did not answer within {} seconds (read_dir, {} ms elapsed). {}",
                fs_gate::PROBE_TIMEOUT.as_secs(),
                started.elapsed().as_millis(),
                if cfg!(target_os = "macos") {
                    "The drive or share may be stalled, or macOS may be waiting for an answer to a privacy prompt"
                } else {
                    "The drive or share may be stalled"
                }
            ),
        }),
        Err(FsGateError::Busy { .. }) => Err(FolderAccessError {
            problem: FolderProblem::Io,
            detail: "too many checks of it are still waiting for an answer".to_owned(),
        }),
    }
}

/// Resolve explicit workspace grants on the engine's machine. Canonicalizing before
/// deduplication makes aliases of the primary directory or another selection harmless.
/// The filesystem gate keeps an unresponsive mount off the runtime workers.
pub async fn additional_workspace_roots(
    primary: Option<&Path>,
    paths: Vec<String>,
) -> io::Result<Option<Vec<String>>> {
    async fn resolve(directory: &Path) -> io::Result<std::path::PathBuf> {
        let owned = directory.to_owned();
        fs_gate::probe(directory, move || {
            let canonical = std::fs::canonicalize(owned)?;
            if !canonical.metadata()?.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    "not a directory",
                ));
            }
            Ok(canonical)
        })
        .await
        .map_err(|err| io::Error::new(io::ErrorKind::TimedOut, err))?
    }
    let mut seen = std::collections::HashSet::new();
    if let Some(primary) = primary {
        seen.insert(resolve(primary).await?);
    }
    let mut roots = Vec::new();
    for path in paths {
        let path = Path::new(&path);
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Workspace folder must be an absolute path",
            ));
        }
        let canonical = resolve(path).await.map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("Cannot open workspace folder {}: {err}", path.display()),
            )
        })?;
        if seen.insert(canonical.clone()) {
            let plain = goat2_engine_api::verbatim::plain_path(&canonical);
            roots.push(
                plain
                    .to_str()
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Workspace folder is not valid UTF-8",
                        )
                    })?
                    .to_owned(),
            );
        }
    }
    Ok((!roots.is_empty()).then_some(roots))
}

fn read_folder(path: &Path) -> io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(error) = test_hooks::fault_for(path) {
        return Err(error);
    }
    std::fs::read_dir(path).map(|_| ())
}

/// The messages git dies with when it cannot reach its working folder (`setup.c`), each followed
/// by the system error. Only these blame the folder: the same system error in another message (a
/// config file git cannot open, say) is about something else.
const GIT_FOLDER_MESSAGES: [&str; 4] = [
    "Unable to read current working directory: ",
    "cannot change to '",
    "cannot come back to cwd: ",
    "failed to stat '",
];

/// The system error texts git prints (POSIX `strerror`, glibc and macOS spellings) when it cannot
/// read its working folder or a file in it, and what each means for the folder. Git runs with
/// `LC_ALL=C` for the check, so they are in English.
const GIT_SYSTEM_ERRORS: [(&str, FolderProblem); 18] = [
    ("No such file or directory", FolderProblem::Missing),
    ("Not a directory", FolderProblem::Missing),
    ("Permission denied", FolderProblem::PermissionDenied),
    ("Operation not permitted", FolderProblem::PermissionDenied),
    ("Interrupted system call", FolderProblem::Io),
    ("Input/output error", FolderProblem::Io),
    ("Stale NFS file handle", FolderProblem::Io),
    ("Stale file handle", FolderProblem::Io),
    ("Device not configured", FolderProblem::Io),
    ("No such device or address", FolderProblem::Io),
    ("No such device", FolderProblem::Io),
    ("Operation not supported by device", FolderProblem::Io),
    ("Operation timed out", FolderProblem::Io),
    ("Connection timed out", FolderProblem::Io),
    ("Host is down", FolderProblem::Io),
    ("Socket is not connected", FolderProblem::Io),
    ("Transport endpoint is not connected", FolderProblem::Io),
    ("Resource deadlock avoided", FolderProblem::Io),
];

/// A failed git's stderr, when it says git could not reach the folder (`fatal: Unable to read
/// current working directory: Interrupted system call`). None for anything else, including
/// `not a git repository` and a system error about another file ([`git_system_error`]).
pub fn classify_git_failure(stderr: &str) -> Option<FolderAccessError> {
    git_messages(stderr).find_map(|message| {
        if !GIT_FOLDER_MESSAGES.iter().any(|m| message.starts_with(m)) {
            return None;
        }
        system_error(message).map(|problem| FolderAccessError {
            problem,
            detail: format!("git: {message}"),
        })
    })
}

/// A failed git's message naming a system error that is not about the folder (`fatal: unable to
/// access '/home/a/.config/git/config': Permission denied`): git could not check the folder, which
/// says nothing about whether it is a repository.
pub fn git_system_error(stderr: &str) -> Option<String> {
    git_messages(stderr)
        .find(|message| system_error(message).is_some())
        .map(str::to_owned)
}

fn git_messages(stderr: &str) -> impl Iterator<Item = &str> {
    stderr.lines().filter_map(|line| {
        let line = line.trim();
        line.strip_prefix("fatal: ")
            .or_else(|| line.strip_prefix("error: "))
    })
}

fn system_error(message: &str) -> Option<FolderProblem> {
    GIT_SYSTEM_ERRORS
        .iter()
        .find(|(text, _)| message.contains(&format!(": {text}")))
        .map(|(_, problem)| *problem)
}

/// Test hook: probes of a folder fail with a chosen system error, standing in for an unmounted,
/// refused or failing volume.
#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// Prefix, OS error, probes still to let through before failing.
    static FAULTS: Mutex<Vec<(PathBuf, i32, usize)>> = Mutex::new(Vec::new());

    /// Probes of `prefix` (and below) fail while this lives.
    pub struct FolderFault {
        prefix: PathBuf,
    }

    /// Make every probe of `prefix` (and below) fail with the OS error `raw_os_error`.
    pub fn fail(prefix: &Path, raw_os_error: i32) -> FolderFault {
        fail_after(prefix, raw_os_error, 0)
    }

    /// [fail], after letting the first `pass` probes through (a volume lost between two reads).
    pub fn fail_after(prefix: &Path, raw_os_error: i32, pass: usize) -> FolderFault {
        FAULTS.lock().unwrap_or_else(|e| e.into_inner()).push((
            prefix.to_path_buf(),
            raw_os_error,
            pass,
        ));
        FolderFault {
            prefix: prefix.to_path_buf(),
        }
    }

    pub(super) fn fault_for(path: &Path) -> Option<io::Error> {
        let mut faults = FAULTS.lock().unwrap_or_else(|e| e.into_inner());
        let (_, code, pass) = faults
            .iter_mut()
            .rev()
            .find(|(prefix, _, _)| path.starts_with(prefix))?;
        if *pass > 0 {
            *pass -= 1;
            return None;
        }
        Some(io::Error::from_raw_os_error(*code))
    }

    impl Drop for FolderFault {
        fn drop(&mut self) {
            let mut faults = FAULTS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = faults.iter().rposition(|(p, _, _)| p == &self.prefix) {
                faults.remove(at);
            }
        }
    }
}
