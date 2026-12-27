//! Opens files that must lie in a given folder, without following a link out of it.

use std::path::{Component, Path};

fn regular(file: std::fs::File) -> std::io::Result<(std::fs::File, u64)> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok((file, meta.len()))
}

/// Where a run's transcripts are, with every link on the way resolved. Taken once, when Claude names
/// the folder: a link put anywhere into this path later is then refused ([open_in]).
pub(super) fn resolved_folder(dir: &str) -> Option<String> {
    let dir = Path::new(dir);
    let plain = dir
        .components()
        .all(|part| !matches!(part, Component::ParentDir | Component::CurDir));
    if !dir.is_absolute() || !plain {
        return None;
    }
    // Claude may create the folder only with its first transcript.
    dir.ancestors().find_map(|known| {
        let real = std::fs::canonicalize(known).ok()?;
        let rest = dir.strip_prefix(known).ok()?;
        real.join(rest).to_str().map(str::to_owned)
    })
}

/// Whether the [resolved_folder] `dir` lies in the `projects` of the Claude home `config_dir`, where Claude
/// Code keeps every transcript (v1 workflowFileRead.ts:15-60).
pub(super) fn is_in_projects(dir: &str, config_dir: &Path) -> bool {
    let projects = config_dir.join("projects");
    projects
        .to_str()
        .and_then(resolved_folder)
        .is_some_and(|projects| Path::new(dir).starts_with(projects))
}

/// The output file of the run `task_id` if `named` is one: `<session id>/tasks/<task id>.output`, where
/// Claude Code writes it, with every link before it resolved. Any other file a frame names is not read.
pub(super) fn run_output_file(named: &str, session_id: &str, task_id: &str) -> Option<String> {
    let named = Path::new(named);
    let name = format!("{task_id}.output");
    if named.file_name()?.to_str()? != name {
        return None;
    }
    let folder = resolved_folder(named.parent()?.to_str()?)?;
    let folder = Path::new(&folder);
    if folder.file_name()? != "tasks" || folder.parent()?.file_name()? != session_id {
        return None;
    }
    folder.join(name).to_str().map(str::to_owned)
}

/// Opens `name` in the folder `dir` by walking down from the root through folder handles, none of
/// them and not the file itself a link, so nothing swapped in on the way leads out of the folder.
#[cfg(unix)]
pub(super) fn open_in(dir: &Path, name: &str) -> std::io::Result<(std::fs::File, u64)> {
    use std::ffi::OsStr;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    // Passing through a folder needs no right to list it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const FOLDER: libc::c_int = libc::O_PATH | libc::O_DIRECTORY;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const FOLDER: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY;
    let step = |at: &std::fs::File, part: &OsStr, flags: libc::c_int| {
        let part = std::ffi::CString::new(part.as_bytes())?;
        let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `at` is open for the call and `part` is a nul-terminated string.
        let fd = unsafe { libc::openat(at.as_raw_fd(), part.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `openat` just returned this descriptor and nothing else owns it.
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    };
    let mut folder = std::fs::File::open("/")?;
    for part in dir.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(part) => folder = step(&folder, part, FOLDER)?,
            _ => return Err(std::io::Error::other("not a resolved folder")),
        }
    }
    let file = step(&folder, OsStr::new(name), libc::O_RDONLY | libc::O_NONBLOCK)?;
    regular(file)
}

/// The same where a folder has no such handle: the opened path must still be the one in the folder.
#[cfg(not(unix))]
pub(super) fn open_in(dir: &Path, name: &str) -> std::io::Result<(std::fs::File, u64)> {
    let inside = || -> std::io::Result<std::path::PathBuf> {
        let real = std::fs::canonicalize(dir.join(name))?;
        if real.parent() == Some(std::fs::canonicalize(dir)?.as_path()) {
            Ok(real)
        } else {
            Err(std::io::Error::other("outside the transcript folder"))
        }
    };
    let real = inside()?;
    let opened = regular(std::fs::File::open(&real)?)?;
    if inside()? != real {
        return Err(std::io::Error::other("the transcript folder changed"));
    }
    Ok(opened)
}
