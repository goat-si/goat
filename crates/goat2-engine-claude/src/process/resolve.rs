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

/// The program to hand to std: on Unix an absolute path found as `execvp` would in the child
/// ([goat2_engine_api::path_env::resolve_program]), which keeps std on `posix_spawn` (module docs).
/// On Windows an npm install leaves only shims and the native installer stays off PATH, so a bare
/// `claude` is found the way [crate::windows_program] describes; anything else is std's.
pub fn resolve_program(
    program: &Path,
    child_path: Option<&std::ffi::OsStr>,
    cwd: Option<&Path>,
) -> io::Result<PathBuf> {
    if cfg!(windows)
        && program.as_os_str() == "claude"
        && let Some(found) = crate::windows_program::resolve_on_host(child_path)
    {
        return Ok(found);
    }
    goat2_engine_api::path_env::resolve_program(program, child_path, cwd)
}
