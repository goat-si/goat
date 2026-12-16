use super::*;

pub(crate) fn command_parts(
    program: &Path,
    path: Option<&std::ffi::OsStr>,
    pathext: Option<&std::ffi::OsStr>,
    cwd: Option<&Path>,
) -> io::Result<(PathBuf, Vec<OsString>)> {
    let program = resolve_program(program, path, cwd)?;
    if cfg!(windows) {
        return crate::windows_program::command_parts(&program, path, pathext);
    }
    Ok((program, Vec::new()))
}

/// The program to hand to std, always absolute on Unix: a name with a path separator joined to the
/// child's working directory, a bare name resolved the way `execvp` would in the child, against
/// `child_path` (None = `/usr/bin:/bin`) with relative entries joined to the child's working
/// directory. Keeps std on `posix_spawn`, which forks never (module docs): on macOS std declines
/// `posix_spawn` for a relative program when a cwd is set (Rust 1.95 `sys/process/unix/unix.rs`),
/// and joining a relative cwd here as well as in the child's chdir would apply it twice. A name found
/// nowhere is the ENOENT error std's own spawn returns, without spawning anything.
pub fn resolve_program(
    program: &Path,
    child_path: Option<&std::ffi::OsStr>,
    cwd: Option<&Path>,
) -> io::Result<PathBuf> {
    let text = program.as_os_str();
    // Windows: an npm install leaves only shims and the native installer stays off PATH, so a
    // bare `claude` is found the way crate::windows_program describes; anything else as before.
    if cfg!(windows)
        && text == "claude"
        && let Some(found) = crate::windows_program::resolve_on_host(child_path)
    {
        return Ok(found);
    }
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

pub(super) enum Candidate {
    Runs,
    /// Exists, but this process may not execute it (or it is a directory).
    Denied,
    Missing,
}

/// Whether this process may execute the path as execvp decides it: access(X_OK) with the
/// process's own ids, on a regular file.
pub(super) fn executable(path: &Path) -> Candidate {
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
