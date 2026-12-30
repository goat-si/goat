//! Which program a launch hands to std: always absolute on Unix, never a batch file on Windows.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// The program std is handed and the arguments that go before the caller's own. On Windows a bare
/// name or a full shim path that is an npm cmd-shim (npm-global installs leave only shims on PATH)
/// runs what the shim runs, its native `.exe` or `node.exe` with its script, never through
/// `cmd.exe` (crate::windows_shim, fuck-powershell `npm-global-install-is-only-shims`), and a bare
/// name PATH has nothing at all for runs its official per-user install when there is one
/// ([windows_launch_fallback](crate::registry::command_path::windows_launch_fallback), the file the
/// probe reports); everything else is [resolve_program]'s, with no leading arguments.
/// `child_var` reads the child's environment (PATH, PATHEXT, the profile folders).
pub fn resolve_launch(
    program: &Path,
    child_var: &dyn Fn(&str) -> Option<OsString>,
    cwd: Option<&Path>,
) -> io::Result<(PathBuf, Vec<OsString>)> {
    let child_path = child_var("PATH");
    #[cfg(windows)]
    {
        let pathext = child_var("PATHEXT");
        if let Some(found) =
            crate::windows_shim::resolve_on_host(program, child_path.as_deref(), pathext.as_deref())
        {
            return Ok(found.into_parts());
        }
        // Never let std hand an unrecognized (or changed since discovery) batch file to cmd.
        if program
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the ACP command is not a supported npm shim",
            ));
        }
        if let Some(installed) = windows_installed_program(program, child_var) {
            return Ok((installed, Vec::new()));
        }
    }
    Ok((
        resolve_program(program, child_path.as_deref(), cwd)?,
        Vec::new(),
    ))
}

/// [windows_launch_fallback](crate::registry::command_path::windows_launch_fallback) for this
/// launch: the child's PATH (std searches the host's when the child has none), PATHEXT and profile
/// folders, and std's own folders.
#[cfg(windows)]
fn windows_installed_program(
    program: &Path,
    child_var: &dyn Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let mut environment = crate::registry::command_path::Environment::new();
    for name in ["PATH", "PATHEXT", "LOCALAPPDATA", "USERPROFILE"] {
        let value = child_var(name)
            .or_else(|| (name == "PATH").then(|| std::env::var_os("PATH")).flatten());
        if let Some(value) = value.and_then(|value| value.into_string().ok()) {
            environment.insert(name.to_owned(), value);
        }
    }
    let std_folders = goat2_engine_api::windows_installs::host_std_folders();
    crate::registry::command_path::windows_launch_fallback(program, &environment, &std_folders)
}

/// The program to hand to std, always absolute on Unix: a name with a path separator joined to the
/// child's working directory, a bare name resolved the way `execvp` would in the child, against
/// `child_path` (None = `/usr/bin:/bin`) with relative entries joined to the child's working
/// directory. Keeps std on `posix_spawn`, which forks never (module docs): on macOS std declines
/// `posix_spawn` for a relative program when a cwd is set (Rust 1.95 `sys/process/unix/unix.rs`),
/// and joining a relative cwd here as well as in the child's chdir would apply it twice. A name found
/// nowhere is the ENOENT error std's own spawn returns, without spawning anything.
///
/// This resolves one launch. ACP startup iterates [Launch::program_candidates](super::Launch::program_candidates) before spawning.
pub fn resolve_program(
    program: &Path,
    child_path: Option<&std::ffi::OsStr>,
    cwd: Option<&Path>,
) -> io::Result<PathBuf> {
    let text = program.as_os_str();
    if !cfg!(unix) || program.is_absolute() || text.is_empty() {
        return Ok(program.to_path_buf());
    }
    // The directory the child runs in, absolute: a relative cwd is taken from the host's.
    let child_cwd = || -> io::Result<PathBuf> {
        match cwd {
            Some(dir) if dir.is_absolute() => Ok(dir.to_path_buf()),
            Some(dir) => Ok(std::env::current_dir()?.join(dir)),
            None => std::env::current_dir(),
        }
    };
    if text.to_string_lossy().contains('/') {
        return Ok(child_cwd()?.join(program));
    }
    let default = std::ffi::OsString::from("/usr/bin:/bin");
    let search = child_path.unwrap_or(&default);
    // execvp: an entry that exists but cannot be executed is skipped and remembered, so the
    // search ends in EACCES rather than ENOENT (final review 9 finding 1).
    let mut denied = false;
    for entry in goat2_engine_api::path_env::split_paths(search) {
        // An empty entry is the current directory, as in execvp.
        let dir = if entry.as_os_str().is_empty() {
            child_cwd()?
        } else if entry.is_relative() {
            child_cwd()?.join(entry)
        } else {
            entry
        };
        let candidate = dir.join(program);
        match executable(&candidate) {
            Candidate::Runs => return Ok(candidate),
            Candidate::Denied => denied = true,
            Candidate::Missing => {}
        }
    }
    Err(io::Error::from_raw_os_error(spawn_errno(denied)))
}

/// ENOENT, or EACCES when a candidate existed but could not be executed.
pub(super) fn spawn_errno(denied: bool) -> i32 {
    #[cfg(unix)]
    {
        if denied { libc::EACCES } else { libc::ENOENT }
    }
    #[cfg(not(unix))]
    {
        if denied { 13 } else { 2 }
    }
}

enum Candidate {
    Runs,
    /// Exists, but this process may not execute it (or it is a directory).
    Denied,
    Missing,
}

/// Whether this process may execute the path as execvp decides it: access(X_OK) with the
/// process's own ids, on a regular file.
fn executable(path: &Path) -> Candidate {
    // A directory on the way that cannot be searched is EACCES to execvp, as is the file.
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Candidate::Denied,
        Err(_) => return Candidate::Missing,
    };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return Candidate::Missing;
        };
        // SAFETY: plain syscall on a NUL-terminated path.
        let may_run = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0;
        if meta.is_file() && may_run {
            Candidate::Runs
        } else {
            Candidate::Denied
        }
    }
    #[cfg(not(unix))]
    {
        if meta.is_file() {
            Candidate::Runs
        } else {
            Candidate::Denied
        }
    }
}
