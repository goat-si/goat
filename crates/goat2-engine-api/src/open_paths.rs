//! Which paths this user's processes have open, run from, or work in.
//!
//! Used by both storage reclaim (`goat2-host-diagnostics`) and Antigravity disposable-session
//! cleanup (`goat2-engine-acp`) so an idle file or folder still held open is never removed:
//! reading or executing a file changes neither its mtime nor its ctime.

use std::collections::BTreeSet;
use std::ops::Bound;
use std::path::{Path, PathBuf};

/// A set of open or mounted paths.
pub type OpenPaths = BTreeSet<PathBuf>;

/// A path in use and the process that uses it (`None` for a mount point).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: Option<u32>,
    pub path: PathBuf,
}

/// Everything this user's processes use, one entry per process and path, plus every mount point.
/// Returns `None` when the platform cannot report open paths or the probe fails/truncates.
pub fn holders() -> Option<Vec<Holder>> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return None;
    }
    let mut found = Vec::new();
    each_open(&mut |pid, path| found.push(Holder { pid, path }))?;
    Some(found)
}

/// The first holder at or inside `root`. This process's own handles on exactly `own` (lock files
/// the caller took itself) do not count; any other process on the same files does.
pub fn holder_within<'a>(
    holders: &'a [Holder],
    root: &Path,
    own: &[PathBuf],
) -> Option<&'a Holder> {
    let real = std::fs::canonicalize(root);
    let root = real.as_deref().unwrap_or(root);
    let me = std::process::id();
    holders.iter().find(|holder| {
        holder.path.starts_with(root) && !(holder.pid == Some(me) && own.contains(&holder.path))
    })
}

/// All paths currently held open (or mounted) by this user's processes, or `None` when that
/// cannot be determined (on unsupported platforms, including Windows, or on probe failure).
pub fn open_paths() -> Option<OpenPaths> {
    let mut open = OpenPaths::new();
    each_open(&mut |_, path| {
        open.insert(path);
    })?;
    Some(open)
}

/// Whether some open path is `entry` or lies inside it.
pub fn holds(open: &OpenPaths, entry: &Path) -> bool {
    let real = std::fs::canonicalize(entry);
    let entry = real.as_deref().unwrap_or(entry);
    // Paths order by component, so everything inside an entry follows it directly.
    open.range::<Path, _>((Bound::Included(entry), Bound::Unbounded))
        .next()
        .is_some_and(|path| path.starts_with(entry))
}

/// `/proc`: working folder, program, open files and mapped files of each own process, plus mount
/// points from `/proc/self/mountinfo`. A process that ended meanwhile, or that hides its files
/// even from its owner (an SSH agent), is left out.
#[cfg(target_os = "linux")]
fn each_open(found: &mut dyn FnMut(Option<u32>, PathBuf)) -> Option<()> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let mut saw_self = false;
    for process in std::fs::read_dir("/proc").ok()?.flatten() {
        let pid = process
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok());
        if pid.is_none() || !process.metadata().is_ok_and(|meta| meta.uid() == uid) {
            continue;
        }
        let dir = process.path();
        for link in ["cwd", "exe", "root"] {
            if let Ok(target) = std::fs::read_link(dir.join(link)) {
                found(pid, target);
            }
        }
        if let Ok(files) = std::fs::read_dir(dir.join("fd")) {
            for target in files
                .flatten()
                .filter_map(|fd| std::fs::read_link(fd.path()).ok())
            {
                found(pid, target);
            }
            saw_self |= pid == Some(std::process::id());
        }
        if let Ok(maps) = std::fs::read_to_string(dir.join("maps")) {
            for path in maps
                .lines()
                .filter_map(|line| line.find('/').map(|at| PathBuf::from(&line[at..])))
            {
                found(pid, path);
            }
        }
    }
    // A folder something is mounted on is in use, also when it is the same file system again.
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    for line in mounts.lines() {
        if let Some(at) = line.split(' ').nth(4) {
            found(None, PathBuf::from(at.replace("\\040", " ")));
        }
    }
    saw_self.then_some(())
}

/// `lsof` (part of macOS) for the same: `n` lines hold the paths, never a command line.
#[cfg(target_os = "macos")]
fn each_open(found: &mut dyn FnMut(Option<u32>, PathBuf)) -> Option<()> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    const TIMEOUT: Duration = Duration::from_secs(60);
    const MAX_OUTPUT: u64 = 256 * 1024 * 1024;

    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() }.to_string();
    let mut child = crate::spawn_guard::spawn_locked(|| {
        Command::new("/usr/sbin/lsof")
            .args(["-n", "-P", "-l", "-w", "-b", "-u", &uid, "-Fpn"])
            .env_clear()
            .env("LC_ALL", "en_US.UTF-8")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    })
    .ok()?;
    let pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        pipe.take(MAX_OUTPUT).read_to_end(&mut out).map(|_| out)
    });
    let started = Instant::now();
    let finished = loop {
        match child.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) if started.elapsed() < TIMEOUT => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => break false,
        }
    };
    if !finished {
        let _ = child.kill();
        let _ = child.wait();
    }
    let out = reader.join().ok()?.ok()?;
    if !finished || out.len() as u64 >= MAX_OUTPUT {
        return None;
    }
    each_listed(&String::from_utf8_lossy(&out), std::process::id(), found)
}

/// Platforms without `/proc` or macOS `lsof` fail closed (`None`).
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn each_open(_found: &mut dyn FnMut(Option<u32>, PathBuf)) -> Option<()> {
    None
}

/// Walk each path in an `lsof -Fpn` listing together with the preceding `p<pid>` line.
/// Returns `None` when `own_pid` does not appear in the listing.
pub fn each_listed(
    out: &str,
    own_pid: u32,
    found: &mut dyn FnMut(Option<u32>, PathBuf),
) -> Option<()> {
    let mut saw_self = false;
    let mut pid = None;
    for line in out.lines() {
        if let Some(path) = line.strip_prefix('n').filter(|p| p.starts_with('/')) {
            found(pid, PathBuf::from(unescape(path)));
        } else if let Some(listed) = line.strip_prefix('p') {
            pid = listed.parse().ok();
            saw_self |= pid == Some(own_pid);
        }
    }
    saw_self.then_some(())
}

/// `lsof` writes a backslash and control characters of a name as escapes.
fn unescape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut chars = path.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next() {
            Some('b') => '\u{8}',
            Some('f') => '\u{c}',
            Some('n') => '\n',
            Some('r') => '\r',
            Some('t') => '\t',
            Some(other) => other,
            None => '\\',
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_listed(out: &str, own_pid: u32) -> Option<OpenPaths> {
        let mut open = OpenPaths::new();
        each_listed(out, own_pid, &mut |_, path| {
            open.insert(path);
        })?;
        Some(open)
    }

    #[test]
    fn each_listed_unescapes_and_requires_own_pid() {
        let out = "p7\nfcwd\nn/tmp/a b\np42\nf3\nn/tmp/tab\\there/back\\\\slash\nnTCP *:80\n";
        let open = collect_listed(out, 42).unwrap();
        assert!(holds(&open, Path::new("/tmp/a b")));
        assert!(holds(&open, Path::new("/tmp/tab\there")));
        assert!(holds(&open, Path::new("/tmp/tab\there/back\\slash")));
        assert!(!holds(&open, Path::new("/tmp/a")));
        assert_eq!(collect_listed(out, 99), None);
    }

    #[test]
    fn each_listed_associates_paths_with_their_pid() {
        let mut found = Vec::new();
        let ok = each_listed("p7\nn/a\np9\nn/b\\nc\nnpipe\n", 9, &mut |pid, path| {
            found.push((pid, path));
        });
        assert_eq!(ok, Some(()));
        assert_eq!(
            found,
            [
                (Some(7), PathBuf::from("/a")),
                (Some(9), PathBuf::from("/b\nc")),
            ]
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn live_open_paths_detects_open_file_and_releases_after_drop() {
        let dir = tempfile::tempdir().unwrap();
        let busy = dir.path().join("busy");
        let idle = dir.path().join("idle");
        std::fs::write(&idle, b"x").unwrap();
        let open_handle = std::fs::File::create(&busy).unwrap();

        let open = open_paths().expect("supported platform lists open paths");
        assert!(holds(&open, &busy));
        assert!(!holds(&open, &idle));

        let all = holders().expect("holders");
        let h = holder_within(&all, dir.path(), &[]).expect("holder");
        assert_eq!(h.pid, Some(std::process::id()));
        let canonical = std::fs::canonicalize(&busy).unwrap();
        assert_eq!(holder_within(&all, dir.path(), &[canonical]), None);

        drop(open_handle);
        assert_eq!(holder_within(&holders().unwrap(), dir.path(), &[]), None);
    }
}
