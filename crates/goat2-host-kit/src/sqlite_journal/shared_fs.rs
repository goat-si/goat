//! Which file system shared between a virtual machine or a container and its host holds a path.
//!
//! Only `std` (and `libc` on macOS): `goat2-client-cache` ships in the phone apps, depends on no goat2 crate and
//! compiles this same file.

use std::path::{Path, PathBuf};

/// File systems that forward one machine's files into another. Their `mmap` is not the same memory on both sides, and a
/// write-ahead log keeps its index in shared memory.
const SHARED: [&str; 5] = ["fakeowner", "grpcfuse", "osxfs", "virtiofs", "9p"];

/// The shared file system holding `path`, which need not exist yet. None: a local one, or not known.
pub fn shared_filesystem(path: &Path) -> Option<&'static str> {
    let real = existing_ancestor(path)?;
    #[cfg(target_os = "linux")]
    {
        let mounts = std::fs::read("/proc/self/mountinfo").ok()?;
        classify(filesystem_at(&String::from_utf8_lossy(&mounts), &real)?)
    }
    #[cfg(target_os = "macos")]
    {
        classify(&statfs_name(&real)?)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = real;
        None
    }
}

/// The deepest existing part of `path` with every link resolved: links decide which mount a file is on.
fn existing_ancestor(path: &Path) -> Option<PathBuf> {
    let absolute = std::path::absolute(path).ok()?;
    absolute.ancestors().find_map(|p| p.canonicalize().ok())
}

#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))] // reason: other systems have no lookup to classify
fn classify(kind: &str) -> Option<&'static str> {
    let kind = kind.to_ascii_lowercase();
    let kind = kind.strip_prefix("fuse.").unwrap_or(&kind);
    // A macOS guest names virtiofs this way.
    let kind = kind.strip_prefix("apple").unwrap_or(kind);
    SHARED.into_iter().find(|shared| *shared == kind)
}

/// The file system type of the mount holding `path` in a `mountinfo` table: the longest mount point wins, and the later
/// of two equal ones, which hides the earlier.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // reason: only Linux has this table; its parser is tested everywhere
fn filesystem_at<'a>(mounts: &'a str, path: &Path) -> Option<&'a str> {
    let mut best: Option<(usize, &str)> = None;
    for line in mounts.lines() {
        let Some((mount, source)) = line.split_once(" - ") else {
            continue;
        };
        let (Some(point), Some(kind)) = (mount.split(' ').nth(4), source.split(' ').next()) else {
            continue;
        };
        let point = PathBuf::from(unescape(point));
        let depth = point.components().count();
        if path.starts_with(&point) && best.is_none_or(|(deepest, _)| depth >= deepest) {
            best = Some((depth, kind));
        }
    }
    best.map(|(_, kind)| kind)
}

/// Undoes the octal escapes (`\040` is a space) of a `mountinfo` path.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // reason: used by the Linux table parser above
fn unescape(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = raw
            .get(at + 1..at + 4)
            .filter(|_| bytes[at] == b'\\')
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 4 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(target_os = "macos")]
fn statfs_name(path: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `path` is NUL-terminated and `info` is writable memory of the size statfs fills.
    if unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: zeroed is a valid `statfs`, and the call above filled it.
    let info = unsafe { info.assume_init() };
    let name: Vec<u8> = info
        .f_fstypename
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| c.to_ne_bytes()[0])
        .collect();
    String::from_utf8(name).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTS: &str = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
30 22 0:50 / /data rw - fakeowner /run/host_mark/Users rw
31 22 0:51 / /my\\040work rw master:2 - fuse.grpcfuse grpcfuse rw
32 22 0:52 / /mnt/c rw - 9p C:\\134 rw
33 30 8:2 / /data/local rw - ext4 /dev/sdb rw
34 22 0:53 / /twice rw - ext4 /dev/sdc rw
35 22 0:54 / /twice rw - virtiofs share rw
broken line
";

    fn at(path: &str) -> Option<&'static str> {
        classify(filesystem_at(MOUNTS, Path::new(path))?)
    }

    #[test]
    fn the_deepest_and_latest_mount_decides() {
        assert_eq!(at("/home/me/db"), None);
        assert_eq!(at("/data"), Some("fakeowner"));
        assert_eq!(at("/data/goat/db"), Some("fakeowner"));
        // A name that only starts like a mount point is not inside it.
        assert_eq!(at("/database/db"), None);
        assert_eq!(at("/data/local/db"), None);
        assert_eq!(at("/my work/db"), Some("grpcfuse"));
        assert_eq!(at("/mnt/c/Users/db"), Some("9p"));
        assert_eq!(at("/twice/db"), Some("virtiofs"));
    }

    #[test]
    fn only_shared_types_match() {
        for kind in [
            "fuse.osxfs",
            "osxfs",
            "virtiofs",
            "AppleVirtIOFS",
            "fuse.virtiofs",
        ] {
            assert!(classify(kind).is_some(), "{kind}");
        }
        for kind in ["ext4", "apfs", "overlay", "fuse", "fuse.sshfs", "tmpfs", ""] {
            assert_eq!(classify(kind), None, "{kind}");
        }
    }

    #[test]
    fn a_file_that_does_not_exist_yet_is_looked_up_by_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("a/b/new.sqlite");
        assert_eq!(
            existing_ancestor(&missing),
            Some(dir.path().canonicalize().unwrap())
        );
    }
}
