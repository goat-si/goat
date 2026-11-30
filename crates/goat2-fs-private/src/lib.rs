//! One atomic, owner-only file write for every crate that stores something private (owner routing
//! 2026-11-30, Neon's dedup audit): provider settings, ACP agent keys and sign-in state, and the
//! phone list. It replaces the per-crate writers that reused a fixed ".tmp" name with truncate, so a
//! file or symlink already at that name could be reused, and that did not always set the mode or
//! sync the folder.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Writes `bytes` to `path` so a reader sees the old or the new content, never a mix, and only this
/// user can read it. A fresh temporary file beside `path` (a unique name, opened with
/// O_CREAT|O_EXCL|O_NOFOLLOW and mode 0600, so nothing already there is reused or followed) is
/// written and synced, renamed over `path` (a symlink at `path` is replaced, never followed), and then
/// the folder is synced. If any step before the rename fails, the temporary file is removed and
/// `path` is left as it was.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = create_temp(path, bytes)?;
    let written = std::fs::rename(&tmp, path);
    if let Err(error) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    sync_dir(folder(path))
}

fn folder(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Creates and fills a fresh temporary file beside `path` and returns its name. The name is unique
/// (process id, time and a per-process counter); O_EXCL refuses anything already there, and a taken
/// name only means another try with the next one.
fn create_temp(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a private file needs a file name",
        )
    })?;
    let mut last = None;
    for _ in 0..16 {
        let tmp = path.with_file_name(temp_name(name));
        match write_new(&tmp, bytes) {
            Ok(()) => return Ok(tmp),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = Some(error),
            Err(error) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(error);
            }
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no free temporary name")))
}

/// `.<name>.<pid>.<nanos>.<counter>.tmp` in the same folder (so the rename stays on one file
/// system); std only, no random crate (structure/40_deps: libc only).
fn temp_name(name: &std::ffi::OsStr) -> OsString {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut tmp = OsString::from(".");
    tmp.push(name);
    tmp.push(format!(".{}.{nanos}.{count}.tmp", std::process::id()));
    tmp
}

fn write_new(tmp: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(tmp)?;
    #[cfg(unix)]
    {
        // The umask can only narrow 0600; set it anyway so the mode never depends on it.
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.sync_all()
}

/// Makes the rename durable. Windows cannot open a folder this way and makes renames durable itself.
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = (dir, File::open);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn writes_and_replaces_the_content_leaving_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("providers.json");
        write_private(&path, b"first").unwrap();
        write_private(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_owner_only_even_when_it_replaces_a_readable_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, b"new").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // The old writers reused a fixed "<name>.tmp" with truncate: a symlink planted there was
    // followed and its target overwritten. Neither the temporary name nor a symlink at the
    // destination is followed now.
    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_destination_is_replaced_and_its_target_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::write(&elsewhere, b"untouched").unwrap();
        let path = dir.path().join("key");
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        write_private(&path, b"secret").unwrap();
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"untouched");
        assert!(
            !std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        // A planted symlink at the old fixed temporary name is not used either.
        let planted = dir.path().join("key.tmp");
        std::os::unix::fs::symlink(&elsewhere, &planted).unwrap();
        write_private(&path, b"again").unwrap();
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"untouched");
    }

    #[test]
    fn a_failed_write_leaves_the_destination_and_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        // A folder at the destination: the rename fails.
        let path = dir.path().join("settings.json");
        std::fs::create_dir(&path).unwrap();
        assert!(write_private(&path, b"x").is_err());
        assert!(path.is_dir());
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn concurrent_writers_never_collide_on_the_temporary_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let writers: Vec<_> = (0..4)
            .map(|n| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        write_private(&path, format!("writer {n}").as_bytes()).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let content = String::from_utf8(std::fs::read(&path).unwrap()).unwrap();
        assert!(content.starts_with("writer "));
        assert!(leftovers(dir.path()).is_empty());
    }
}
