//! Finding the programs GOAT starts by name.
//!
//! Without an installed fence both functions return the name they got, so that a start looks it up as before. With one,
//! a name is never enough: agents can change some folders of `PATH` and put a program of their own there.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use super::{
    FenceFailure, FenceRequest, FenceScope, FenceStartError, HostFence, UnfencedStart, installed,
};

/// The programs [system] knows. All of them belong to the operating system. Git's credential helpers are not among them,
/// because git finds them itself, behind the fence.
const SYSTEM_PROGRAMS: &[&str] = &[
    "busctl",
    "ifconfig",
    "loginctl",
    "lsof",
    "ps",
    "route",
    "scp",
    "sh",
    "ssh",
    "systemctl",
];
/// Those that only this system has.
const OF_THIS_SYSTEM: &[&str] = if cfg!(target_os = "macos") {
    &["security", "tmutil"]
} else if cfg!(target_os = "linux") {
    &["gdbus"]
} else {
    &[]
};
/// Where they are. Only the system's administrator changes these folders.
const SYSTEM_FOLDERS: &[&str] = &["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

/// The program to start for one of the system's own tools, never one that somebody put on `PATH`.
pub fn system(name: &str) -> io::Result<PathBuf> {
    if !SYSTEM_PROGRAMS.contains(&name) && !OF_THIS_SYSTEM.contains(&name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name} is not one of the system programs GOAT knows"),
        ));
    }
    let Some(fence) = installed() else {
        return Ok(name.into());
    };
    let found = SYSTEM_FOLDERS
        .iter()
        .map(|folder| Path::new(folder).join(name))
        .find(|path| crate::path_env::runnable(path) == Some(true));
    let Some(path) = found else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{name} is not in the system's program folders"),
        ));
    };
    refuse_agent_writable(fence.as_ref(), &path)?;
    Ok(path)
}

/// The program to start for `name` without the fence: the system's own, or else the one that a lookup finds, when agents cannot
/// change it. Without an installed fence this gives the name back. For programs that cannot run behind the fence, or that
/// GOAT needs before anybody works. It reads files.
pub fn unchangeable(name: impl AsRef<Path>) -> io::Result<PathBuf> {
    let name = name.as_ref();
    let Some(fence) = installed() else {
        return Ok(name.to_path_buf());
    };
    if let Some(path) = of_system(fence.as_ref(), name) {
        return Ok(path);
    }
    find(name, None, None).map(|found| found.path)
}

/// The program for a start that gets a credential in its environment, which has to be the one that a person installed: the
/// system's own, or else the one that was written down when the fence went on. Being behind the fence is not enough there,
/// because a program of an agent would hand the credential on. None without an installed fence. It reads files.
///
/// Give it [unchangeable_path] as its `PATH`, because it hands the credential to what it starts.
pub fn for_credential(name: &Path) -> io::Result<Option<UnfencedStart>> {
    let Some(fence) = installed() else {
        return Ok(None);
    };
    if let Some(program) = of_system(fence.as_ref(), name) {
        let args = Vec::new();
        return Ok(Some(UnfencedStart { program, args }));
    }
    match (fence.unfenced_start(name, &[])).map_err(io::Error::other)? {
        Some(start) => Ok(Some(start)),
        // Nobody is held back here.
        None => Ok(Some(UnfencedStart {
            program: find(name, None, None)?.path,
            args: Vec::new(),
        })),
    }
}

/// The system's own program of this name, unless agents can change it.
fn of_system(fence: &dyn HostFence, name: &Path) -> Option<PathBuf> {
    if name.file_name() != Some(name.as_os_str()) {
        return None;
    }
    (SYSTEM_FOLDERS.iter())
        .map(|folder| Path::new(folder).join(name))
        .find(|path| crate::path_env::runnable(path) == Some(true))
        .filter(|path| !fence.agent_writable(path))
}

/// The folders of this process's `PATH` in which agents can put nothing. For a program that looks others up itself and runs without
/// the fence. None without an installed fence: leave its `PATH` as it is.
pub fn unchangeable_path() -> Option<std::ffi::OsString> {
    std::env::join_paths(unchangeable_folders(&*installed()?)).ok()
}

/// The folders of [unchangeable_path]. Reads the file system.
pub(super) fn unchangeable_folders(fence: &dyn super::HostFence) -> Vec<PathBuf> {
    let own = std::env::var_os("PATH").unwrap_or_default();
    // A name that nobody has, because a program that is there already can be protected by itself.
    let is_closed = |folder: &PathBuf| {
        folder.is_absolute() && !fence.agent_writable(&folder.join("goat2-not-there"))
    };
    let folders = crate::path_env::split_paths(&own).filter(is_closed);
    folders
        .chain(SYSTEM_FOLDERS.iter().map(PathBuf::from))
        .collect()
}

/// `path` with the folders `first` before all others. An agent session without the fence needs the person's own tools, which lie where
/// agents can write. This way none of those stands in for a program that the system or an administrator installed.
pub(super) fn with_folders_first(first: &[PathBuf], path: &OsStr) -> Option<std::ffi::OsString> {
    let mut all = first.to_vec();
    for folder in crate::path_env::split_paths(path) {
        if folder.is_absolute() && !all.contains(&folder) {
            all.push(folder);
        }
    }
    std::env::join_paths(all).ok()
}

/// A program and how to start it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundProgram {
    pub path: PathBuf,
    /// Start it with this through a [super::FencedCommand]. None for an ordinary start.
    pub fence: Option<FenceRequest>,
}

/// Find a program that is not part of the system.
///
/// `path` is the `PATH` to search, None for this process's own. Only absolute folders on it count. `scope` says what the
/// start is for, None when the caller cannot start the program behind the fence. A program agents can change is refused
/// unless it starts fenced. The search does not go on to another program of that name, because the person would then get
/// another version without a word.
pub fn find(
    name: impl AsRef<Path>,
    path: Option<&OsStr>,
    scope: Option<FenceScope<'_>>,
) -> io::Result<FoundProgram> {
    let name = name.as_ref();
    let Some(fence) = installed() else {
        return Ok(FoundProgram {
            path: name.to_path_buf(),
            fence: None,
        });
    };
    let found = if name.is_absolute() {
        name.to_path_buf()
    } else if name.file_name() == Some(name.as_os_str()) {
        let own = std::env::var_os("PATH");
        let mut candidates = crate::path_env::candidate_iter(name, path.or(own.as_deref()));
        candidates.next().ok_or_else(|| missing(name))?
    } else {
        return Err(not_absolute(name));
    };
    check_runnable(&found)?;
    let request = match scope {
        Some(scope) => fence.decide(scope).request()?,
        None => None,
    };
    if request.is_none() {
        refuse_agent_writable(fence.as_ref(), &found)?;
    }
    Ok(FoundProgram {
        path: found,
        fence: request,
    })
}

fn refuse_agent_writable(fence: &dyn HostFence, program: &Path) -> Result<(), FenceStartError> {
    if fence.agent_writable(program) {
        let program = program.to_path_buf();
        return Err(FenceFailure::AgentWritable { program }.into());
    }
    Ok(())
}

/// The error a direct start of `program` would give, for a start that hides it behind the launcher.
pub(super) fn check_runnable(program: &Path) -> io::Result<()> {
    if !program.is_absolute() {
        return Err(not_absolute(program));
    }
    match crate::path_env::runnable(program) {
        Some(true) => Ok(()),
        Some(false) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} cannot be run", program.display()),
        )),
        None => Err(missing(program)),
    }
}

fn missing(program: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{} was not found", program.display()),
    )
}

fn not_absolute(program: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "{:?} is not a full path, which a start needs while the Vault fence is on",
            program
        ),
    )
}

#[cfg(all(test, unix))]
#[path = "program_tests.rs"]
mod tests;
