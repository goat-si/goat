//! PATH split the way Windows starts programs.
//!
//! `std::env::split_paths` on Windows reads `"` as opening a quoted span and keeps it open to the
//! end: one hand-edited entry with an unmatched quote (`"C:\Tools;C:\node`) turns every later entry
//! into part of one bogus folder, so tools installed after it read as not installed. Windows' own
//! process search does not read quotes at all (fuck-powershell path-unmatched-quote-swallows,
//! docs/design/windows-landmine-audit.md WA-7). [split_paths] keeps a quoted entry whole
//! (`"C:\a;b"` is one folder) and drops a quote that never closes instead of letting it swallow the
//! rest; it lists every entry, as what Windows itself would search (the Node inspector guard and a
//! child's rebuilt PATH need them all). [executable_folders] is for GOAT's own choice of a program to
//! run: on Windows it keeps only absolute folders (a drive root or a UNC share), so a `.` or relative
//! entry cannot let the host's working folder, a cloned checkout, supply `node.exe` or `git.exe`
//! (the rule of the device and Codex lookups). Elsewhere both are std's split.
//!
//! [resolve_program] turns a bare program name into the absolute path the child would run, so std
//! keeps using `posix_spawn` when a spawn changes the child's PATH.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Every folder of a PATH-style value: on Windows through [split_windows] (std's split for a value
/// that is not Unicode), elsewhere std's split.
pub fn split_paths<T: AsRef<OsStr> + ?Sized>(path: &T) -> std::vec::IntoIter<PathBuf> {
    let path = path.as_ref();
    #[cfg(windows)]
    if let Some(text) = path.to_str() {
        return split_windows(text)
            .into_iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>()
            .into_iter();
    }
    std::env::split_paths(path).collect::<Vec<_>>().into_iter()
}

/// The folders GOAT may take a program from: [split_paths], on Windows only the absolute ones (a
/// drive root or a UNC share; see [windows_absolute]); elsewhere every folder, as before.
#[cfg(windows)]
pub fn executable_folders<T: AsRef<OsStr> + ?Sized>(path: &T) -> std::vec::IntoIter<PathBuf> {
    split_paths(path)
        .filter(|dir| dir.to_str().map_or(dir.is_absolute(), windows_absolute))
        .collect::<Vec<_>>()
        .into_iter()
}

/// The folders GOAT may take a program from: on POSIX only absolute, non-empty, `..`-free folders
/// of [split_paths] (blocking CWD/relative-PATH binary hijacking from cloned checkouts).
#[cfg(not(windows))]
pub fn executable_folders<T: AsRef<OsStr> + ?Sized>(path: &T) -> std::vec::IntoIter<PathBuf> {
    split_paths(path)
        .filter(|dir| is_safe_posix_exec_dir(dir))
        .collect::<Vec<_>>()
        .into_iter()
}

/// Whether a POSIX PATH directory is safe for executable lookup: non-empty, absolute (`/`-rooted),
/// and free of `..` parent-directory traversal segments.
pub fn is_safe_posix_exec_dir(dir: &Path) -> bool {
    let Some(raw) = dir.to_str() else {
        return dir.is_absolute()
            && !dir.as_os_str().is_empty()
            && !dir
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
    };
    raw.starts_with('/') && !raw.split('/').any(|seg| seg == "..")
}

/// Pure POSIX PATH filter returning only safe absolute, `..`-free folders (tested on every OS).
pub fn posix_safe_executable_folders(raw: &str) -> Vec<PathBuf> {
    raw.split(':')
        .map(PathBuf::from)
        .filter(|dir| is_safe_posix_exec_dir(dir))
        .collect()
}

/// Executable files in trusted absolute PATH folders, preserving the first spelling of each file.
pub fn executable_candidates(program: &Path, child_path: Option<&OsStr>) -> Vec<PathBuf> {
    candidate_iter(program, child_path).collect()
}

pub(crate) fn candidate_iter(
    program: &Path,
    child_path: Option<&OsStr>,
) -> impl Iterator<Item = PathBuf> + use<> {
    let bare = program.file_name() == Some(program.as_os_str());
    let program = program.to_owned();
    let mut seen = std::collections::HashSet::new();
    executable_folders(child_path.unwrap_or(OsStr::new("/usr/bin:/bin")))
        .take_while(move |_| bare)
        .map(move |dir| dir.join(&program))
        .filter(|candidate| runnable(candidate) == Some(true))
        .filter(move |candidate| {
            seen.insert(std::fs::canonicalize(candidate).unwrap_or_else(|_| candidate.clone()))
        })
}

/// A Windows PATH value split on `;`. A piece with an odd number of quotes opens a span that runs to
/// the next piece with an odd number (so `"C:\a;b"` and `C:\tools"semi;colon"` stay one folder),
/// stopping where a piece starts a quoted entry of its own; a span that never closes keeps its
/// pieces apart (the stray quote is dropped), and quotes are removed. Pure string logic, so it is
/// tested on every OS.
pub fn split_windows(raw: &str) -> Vec<String> {
    let parts: Vec<&str> = raw.split(';').collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at < parts.len() {
        let part = parts[at];
        let odd = |piece: &str| piece.matches('"').count() % 2 == 1;
        let opens = odd(part);
        // The partner: a later piece with an odd quote count, before any piece that starts its own.
        let closes = opens
            .then(|| {
                parts[at + 1..]
                    .iter()
                    .take_while(|next| !next.starts_with('"'))
                    .position(|next| odd(next))
                    .map(|offset| at + 1 + offset)
            })
            .flatten();
        let end = closes.unwrap_or(at);
        entries.push(parts[at..=end].join(";").replace('"', ""));
        at = end + 1;
    }
    entries
}

/// Whether a Windows PATH entry names an absolute folder: a drive root (`C:\`, `C:/`) or a UNC
/// share (`\\server\share`). Pure, so it is tested on every OS.
pub fn windows_absolute(entry: &str) -> bool {
    let bytes = entry.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    drive || entry.starts_with("\\\\")
}

/// The program to give std for a child whose environment changes PATH (`env_clear`, a PATH
/// override): on Unix an absolute path, found the way `execvp` would find it in the child. std
/// 1.95 falls back to fork and exec when the child's PATH changed and the program name has no `/`
/// (`sys/process/unix/unix.rs`, `posix_spawn`). On macOS such a fork aborts the child in
/// `_notify_fork_child` when another host thread is inside a libSystem once-initializer (backlog
/// P1 "pre_exec forces fork+exec on macOS at host spawn sites").
///
/// A name with a `/` is joined to the child's working folder. A bare name is searched in
/// `child_path` (None: `/usr/bin:/bin`), with empty and relative entries taken from the child's
/// working folder; a relative `cwd` is taken from the host's. An entry that exists but cannot be
/// run is skipped, and the search then ends in EACCES instead of ENOENT, as execvp reports it.
/// Nothing is spawned for a name found nowhere. Off Unix the program is returned unchanged: std
/// on Windows searches the child's PATH itself and never forks.
///
/// Same rules as `goat2-engine-acp` `process::resolve_program`, for crates below the engines.
pub fn resolve_program(
    program: &Path,
    child_path: Option<&OsStr>,
    cwd: Option<&Path>,
) -> std::io::Result<PathBuf> {
    let text = program.as_os_str();
    if !cfg!(unix) || program.is_absolute() || text.is_empty() {
        return Ok(program.to_path_buf());
    }
    let child_cwd = || -> std::io::Result<PathBuf> {
        match cwd {
            Some(dir) if dir.is_absolute() => Ok(dir.to_path_buf()),
            Some(dir) => Ok(std::env::current_dir()?.join(dir)),
            None => std::env::current_dir(),
        }
    };
    if text.as_encoded_bytes().contains(&b'/') {
        return Ok(child_cwd()?.join(program));
    }
    let default = std::ffi::OsString::from("/usr/bin:/bin");
    let mut denied = false;
    for entry in split_paths(child_path.unwrap_or(&default)) {
        let dir = if entry.as_os_str().is_empty() || entry.is_relative() {
            child_cwd()?.join(entry)
        } else {
            entry
        };
        let candidate = dir.join(program);
        match runnable(&candidate) {
            Some(true) => return Ok(candidate),
            Some(false) => denied = true,
            None => {}
        }
    }
    // The errors std's own spawn returns, so messages read the same as before.
    #[cfg(unix)]
    let (eacces, enoent) = (libc::EACCES, libc::ENOENT);
    #[cfg(not(unix))]
    let (eacces, enoent) = (13, 2);
    Err(std::io::Error::from_raw_os_error(if denied {
        eacces
    } else {
        enoent
    }))
}

/// Some(true) when this process may execute `path` (a regular file passing `X_OK` checked with the
/// effective ids, as exec checks it: `faccessat(AT_EACCESS)`, where plain `access` would use the
/// real ids), Some(false) when it exists or a folder on the way cannot be searched, None when it
/// is missing.
#[cfg(unix)]
pub(crate) fn runnable(path: &Path) -> Option<bool> {
    use std::os::unix::ffi::OsStrExt;
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return Some(false),
        Err(_) => return None,
    };
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: a plain syscall on a NUL-terminated path that outlives the call.
    let may_run = unsafe {
        libc::faccessat(
            libc::AT_FDCWD,
            c_path.as_ptr(),
            libc::X_OK,
            libc::AT_EACCESS,
        )
    } == 0;
    Some(meta.is_file() && may_run)
}

#[cfg(not(unix))]
pub(crate) fn runnable(path: &Path) -> Option<bool> {
    Some(path.is_file())
}

#[cfg(all(test, unix))]
mod resolve_tests {
    use super::resolve_program;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn script(path: &Path, mode: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn candidates_keep_order_deduplicate_and_ignore_relative_entries() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        script(&first.join("tool"), 0o755);
        script(&second.join("tool"), 0o755);
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&first, &alias).unwrap();
        let path = std::env::join_paths([
            first.as_path(),
            alias.as_path(),
            Path::new("relative"),
            second.as_path(),
        ])
        .unwrap();
        assert_eq!(
            super::executable_candidates(Path::new("tool"), Some(&path)),
            [first.join("tool"), second.join("tool")]
        );
    }

    /// The first runnable hit wins; a non-runnable earlier hit turns a miss into EACCES; a name
    /// found nowhere is ENOENT.
    #[test]
    fn bare_names_follow_execvp_order() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a"), dir.path().join("b"));
        script(&first.join("tool"), 0o644);
        script(&second.join("tool"), 0o755);
        let both = std::env::join_paths([&first, &second]).unwrap();
        let only_first = std::env::join_paths([&first]).unwrap();
        assert_eq!(
            resolve_program(Path::new("tool"), Some(&both), None).unwrap(),
            second.join("tool")
        );
        assert_eq!(
            resolve_program(Path::new("tool"), Some(&only_first), None)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            resolve_program(Path::new("missing"), Some(&both), None)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
    }

    /// Empty and relative PATH entries and a program with a `/` are taken from the child's folder;
    /// an absolute program is kept.
    #[test]
    fn relative_entries_use_the_child_folder() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("bin").join("tool");
        script(&tool, 0o755);
        let cwd = Some(dir.path());
        let bin = Some(dir.path().join("bin"));
        assert_eq!(
            resolve_program(Path::new("tool"), Some("bin".as_ref()), cwd).unwrap(),
            tool
        );
        assert_eq!(
            resolve_program(Path::new("tool"), Some(":".as_ref()), bin.as_deref()).unwrap(),
            tool
        );
        assert_eq!(
            resolve_program(Path::new("./bin/tool"), None, cwd).unwrap(),
            dir.path().join("./bin/tool")
        );
        assert_eq!(
            resolve_program(&tool, Some("".as_ref()), None).unwrap(),
            tool
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{split_windows, windows_absolute};

    #[test]
    fn quoted_entries_hold_semicolons_and_lose_their_quotes() {
        assert_eq!(
            split_windows(r#"C:\x;"C:\a;b";C:\y"#),
            [r"C:\x", r"C:\a;b", r"C:\y"]
        );
        assert_eq!(
            split_windows(r#""C:\Program Files\tool";C:\y"#),
            [r"C:\Program Files\tool", r"C:\y"]
        );
        assert_eq!(split_windows(r"C:\x;;C:\y"), [r"C:\x", "", r"C:\y"]);
        // A quoted span inside an entry, as std reads it (review r2 of WA-7).
        assert_eq!(
            split_windows(r#"C:\tools"semi;colon";C:\y"#),
            [r"C:\toolssemi;colon", r"C:\y"]
        );
    }

    #[test]
    fn an_unmatched_quote_swallows_nothing() {
        assert_eq!(
            split_windows(r#"C:\x;"C:\broken;C:\nodejs"#),
            [r"C:\x", r"C:\broken", r"C:\nodejs"]
        );
        // A stray quote before a valid quoted entry (review r1 of WA-7).
        assert_eq!(
            split_windows(r#""C:\broken;C:\node;"C:\Program Files\tool""#),
            [r"C:\broken", r"C:\node", r"C:\Program Files\tool"]
        );
        assert_eq!(
            split_windows(r#"C:\a;C:\b";C:\c"#),
            [r"C:\a", r"C:\b", r"C:\c"]
        );
    }

    #[test]
    fn only_drive_and_unc_folders_are_absolute() {
        for entry in [r"C:\x", "C:/x", r"\\server\share\x"] {
            assert!(windows_absolute(entry), "{entry}");
        }
        for entry in [".", "", r"tools\bin", r"C:x", r"\x"] {
            assert!(!windows_absolute(entry), "{entry}");
        }
    }

    /// On Windows every entry is listed (what Windows itself searches), while only absolute folders
    /// may supply a program GOAT runs: a malformed PATH recovered there cannot hand out `.` (reviews
    /// r1 and r2 of WA-7).
    #[cfg(windows)]
    #[test]
    fn windows_lists_every_folder_but_runs_programs_from_absolute_ones() {
        use std::path::PathBuf;
        let path = std::ffi::OsStr::new(r#""C:\broken;.;tools;C:\trusted"#);
        let all: Vec<PathBuf> = super::split_paths(path).collect();
        assert_eq!(
            all,
            [r"C:\broken", ".", "tools", r"C:\trusted"].map(PathBuf::from)
        );
        let runnable: Vec<PathBuf> = super::executable_folders(path).collect();
        assert_eq!(runnable, [r"C:\broken", r"C:\trusted"].map(PathBuf::from));
    }

    #[test]
    fn posix_safe_executable_folders_blocks_empty_relative_and_traversal_entries() {
        let filtered = super::posix_safe_executable_folders(
            ":.:./bin:tools:/usr/local/bin:/usr/../bin::/usr/bin:/bin:",
        );
        assert_eq!(
            filtered,
            ["/usr/local/bin", "/usr/bin", "/bin"].map(std::path::PathBuf::from)
        );
    }
}
