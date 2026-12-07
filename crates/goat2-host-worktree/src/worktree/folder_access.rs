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
    match fs_gate::probe(path, move || read_folder(&owned)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(FolderAccessError {
            problem: classify_io(&error),
            detail: error.to_string(),
        }),
        Err(FsGateError::NotResponding { .. }) => Err(FolderAccessError {
            problem: FolderProblem::Io,
            detail: format!(
                "it did not answer within {} seconds; {}",
                fs_gate::PROBE_TIMEOUT.as_secs(),
                if cfg!(target_os = "macos") {
                    "its drive or share may be stalled, or macOS may be waiting for an answer to a privacy prompt"
                } else {
                    "its drive or share may be stalled"
                }
            ),
        }),
        Err(FsGateError::Busy { .. }) => Err(FolderAccessError {
            problem: FolderProblem::Io,
            detail: "too many checks of it are still waiting for an answer".to_owned(),
        }),
    }
}

fn read_folder(path: &Path) -> io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(error) = test_hooks::fault_for(path) {
        return Err(error);
    }
    std::fs::read_dir(path).map(|_| ())
}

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

/// A failed git's stderr, when it says git could not read the folder (`fatal: Unable to read
/// current working directory: Interrupted system call`). None for anything else, including
/// `not a git repository`.
pub fn classify_git_failure(stderr: &str) -> Option<FolderAccessError> {
    stderr.lines().find_map(|line| {
        let line = line.trim();
        let message = line
            .strip_prefix("fatal: ")
            .or_else(|| line.strip_prefix("error: "))?;
        GIT_SYSTEM_ERRORS
            .iter()
            .find(|(text, _)| message.contains(&format!(": {text}")))
            .map(|(_, problem)| FolderAccessError {
                problem: *problem,
                detail: format!("git: {message}"),
            })
    })
}

/// Test hook: probes of a folder fail with a chosen system error, standing in for an unmounted,
/// refused or failing volume.
#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static FAULTS: Mutex<Vec<(PathBuf, i32)>> = Mutex::new(Vec::new());

    /// Probes of `prefix` (and below) fail while this lives.
    pub struct FolderFault {
        prefix: PathBuf,
    }

    /// Make every probe of `prefix` (and below) fail with the OS error `raw_os_error`.
    pub fn fail(prefix: &Path, raw_os_error: i32) -> FolderFault {
        FAULTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((prefix.to_path_buf(), raw_os_error));
        FolderFault {
            prefix: prefix.to_path_buf(),
        }
    }

    pub(super) fn fault_for(path: &Path) -> Option<io::Error> {
        FAULTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|(prefix, _)| path.starts_with(prefix))
            .map(|(_, code)| io::Error::from_raw_os_error(*code))
    }

    impl Drop for FolderFault {
        fn drop(&mut self) {
            let mut faults = FAULTS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = faults.iter().rposition(|(p, _)| p == &self.prefix) {
                faults.remove(at);
            }
        }
    }
}
