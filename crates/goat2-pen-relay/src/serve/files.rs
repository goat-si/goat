//! Atomic state file writes and the cleanup of temporaries a crash left behind (`writeFileAtomic`,
//! `removeStaleTemps`, `relaycmd.go:672-727`). The meter state keeper ([`super::meter`]) writes through them.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The temporary-name prefix of `path`'s saves: `.<base>.tmp`, as Go's `os.CreateTemp(dir, "."+base+".tmp*")`.
fn temp_prefix(path: &Path) -> Option<String> {
    let base = path.file_name()?.to_str()?;
    Some(format!(".{base}.tmp"))
}

fn parent_dir(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// An OS error as Go's `*fs.PathError` prints it: `<op> <path>: <reason>`, with the reason as Go's `syscall.Errno`
/// text (the platform message, lower-cased first letter, without Rust's `(os error N)` suffix).
pub(crate) fn go_path_error(op: &str, path: &Path, e: &io::Error) -> String {
    format!("{op} {}: {}", path.display(), go_errno_text(e))
}

/// The reason part of [`go_path_error`].
pub(crate) fn go_errno_text(e: &io::Error) -> String {
    let shown = e.to_string();
    let reason = match shown.rfind(" (os error ") {
        Some(i) if e.raw_os_error().is_some() => &shown[..i],
        _ => shown.as_str(),
    };
    let mut chars = reason.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `removeStaleTemps`: removes the temporaries that saves of `path` the process did not live to finish left beside
/// it: exactly [`write_file_atomic`]'s names, `.<base>.tmp` followed by one or more digits, matched by name (never
/// a pattern built from the path) and only when they are regular files, so no other file goes. Errors are ignored,
/// as in Go.
pub fn remove_stale_temps(path: &Path) {
    let Some(prefix) = temp_prefix(path) else {
        return;
    };
    let dir = parent_dir(path);
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // file_type does not follow symlinks, as Go's DirEntry.Type.
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let _ = fs::remove_file(dir.join(name));
    }
}

/// Creates a new temporary file `.<base>.tmp<digits>` beside `path`, never reusing an existing name.
fn create_temp(path: &Path) -> io::Result<(File, PathBuf)> {
    let prefix = temp_prefix(path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "state file has no name"))?;
    let dir = parent_dir(path);
    for _ in 0..10_000 {
        let n: u32 = rand::random();
        let tmp = dir.join(format!("{prefix}{n}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(f) => return Ok((f, tmp)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free temporary name beside the state file",
    ))
}

/// Replaces `to` with `from` (Go's `state.Replace`). On Windows a concurrent open of the same file can fail the
/// rename for a moment (access denied, sharing violation); those are retried for up to about a second, as Go's
/// `retryTransient` does.
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut waited = std::time::Duration::ZERO;
        let mut next = std::time::Duration::from_millis(1);
        loop {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                // ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32).
                Err(e)
                    if matches!(e.raw_os_error(), Some(5) | Some(32))
                        && waited + next <= std::time::Duration::from_secs(1) =>
                {
                    std::thread::sleep(next);
                    waited += next;
                    next += std::time::Duration::from_millis(
                        rand::random::<u64>() % (next.as_millis() as u64).max(1),
                    );
                }
                Err(e) => return Err(e),
            }
        }
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

/// `writeFileAtomic`: streams `write` into a temporary file beside `path` with mode `perm` (unix), syncs it,
/// renames it over `path` and syncs the folder (unix only: Windows cannot open a folder for syncing), so a reader
/// sees the old file or the whole new one, and a power cut cannot bring the old one back. Unlike Go, a failed folder
/// sync is an error. On any error the temporary
/// is removed and `path` is untouched.
pub fn write_file_atomic(
    path: &Path,
    perm: u32,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let (mut f, tmp) = create_temp(path)?;
    let result = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(perm))?;
        }
        #[cfg(not(unix))]
        let _ = perm;
        {
            let mut w = io::BufWriter::new(&mut f);
            write(&mut w)?;
            w.flush()?;
        }
        f.sync_all()?;
        Ok(())
    })();
    drop(f);
    if let Err(e) = result.and_then(|()| replace(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // Go ignores this sync; a save whose rename is not durable is reported here, so the meter keeper marks the
    // counts changed and saves them again.
    #[cfg(unix)]
    File::open(parent_dir(path))?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }

    #[cfg(unix)]
    #[test]
    fn p3d_os_errors_read_as_go_prints_them() {
        let e = io::Error::from_raw_os_error(2);
        assert_eq!(
            go_path_error("open", Path::new("/x/y"), &e),
            "open /x/y: no such file or directory"
        );
        assert_eq!(go_errno_text(&io::Error::other("Custom")), "custom");
    }

    #[test]
    fn p3d_write_file_atomic_replaces_whole_and_leaves_no_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meter.json");
        fs::write(&path, b"old").unwrap();
        write_file_atomic(&path, 0o600, |w| w.write_all(b"new contents")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new contents");
        assert_eq!(names(dir.path()), ["meter.json"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn p3d_write_file_atomic_failure_keeps_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meter.json");
        fs::write(&path, b"old").unwrap();
        let err = write_file_atomic(&path, 0o600, |w| {
            w.write_all(b"partial")?;
            Err(io::Error::other("encoder failed"))
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "encoder failed");
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(names(dir.path()), ["meter.json"]);
    }

    #[test]
    fn p3d_remove_stale_temps_removes_only_exact_temporaries() {
        // Only ".<base>.tmp<digits>" regular files go.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let path = p.join("meter.json");
        for n in [
            ".meter.json.tmp123",
            ".meter.json.tmp9",
            ".meter.json.tmp",
            ".meter.json.tmp12a",
            ".meter.json.tmpx",
            "meter.json",
            ".other.json.tmp1",
            "x.meter.json.tmp1",
        ] {
            fs::write(p.join(n), b"x").unwrap();
        }
        fs::create_dir(p.join(".meter.json.tmp77")).unwrap();
        remove_stale_temps(&path);
        assert_eq!(
            names(p),
            [
                ".meter.json.tmp",
                ".meter.json.tmp12a",
                ".meter.json.tmp77",
                ".meter.json.tmpx",
                ".other.json.tmp1",
                "meter.json",
                "x.meter.json.tmp1",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn p3d_remove_stale_temps_never_follows_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("keep");
        fs::write(&target, b"x").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(".m.tmp5")).unwrap();
        remove_stale_temps(&dir.path().join("m"));
        assert!(target.exists());
        assert!(fs::symlink_metadata(dir.path().join(".m.tmp5")).is_ok());
    }
}
