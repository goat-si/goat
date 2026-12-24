//! Which paths the person's own processes have open, run from or work in. An old file can still be
//! in use: reading or executing it changes neither its write nor its change time.

use std::collections::BTreeSet;
use std::ops::Bound;
use std::path::{Path, PathBuf};

/// The open paths, or None when that cannot be told (then nothing is removed).
pub(super) type OpenPaths = Option<BTreeSet<PathBuf>>;

/// Whether some open path is `entry` or lies inside it.
pub(super) fn holds(open: &BTreeSet<PathBuf>, entry: &Path) -> bool {
    let real = std::fs::canonicalize(entry);
    let entry = real.as_deref().unwrap_or(entry);
    // Paths order by component, so everything inside an entry follows it directly.
    open.range::<Path, _>((Bound::Included(entry), Bound::Unbounded))
        .next()
        .is_some_and(|path| path.starts_with(entry))
}

/// `/proc`: working folder, program, open files and mapped files of each own process. A process
/// that ended meanwhile, or that hides its files even from its owner (an SSH agent), is left out.
#[cfg(target_os = "linux")]
pub(super) fn open_paths() -> OpenPaths {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let mut open = BTreeSet::new();
    let mut saw_self = false;
    for process in std::fs::read_dir("/proc").ok()?.flatten() {
        let is_pid = process
            .file_name()
            .to_str()
            .is_some_and(|name| name.bytes().all(|b| b.is_ascii_digit()));
        if !is_pid || !process.metadata().is_ok_and(|meta| meta.uid() == uid) {
            continue;
        }
        let dir = process.path();
        for link in ["cwd", "exe", "root"] {
            if let Ok(target) = std::fs::read_link(dir.join(link)) {
                open.insert(target);
            }
        }
        if let Ok(files) = std::fs::read_dir(dir.join("fd")) {
            open.extend(
                files
                    .flatten()
                    .filter_map(|fd| std::fs::read_link(fd.path()).ok()),
            );
            saw_self |= dir.ends_with(std::process::id().to_string());
        }
        if let Ok(maps) = std::fs::read_to_string(dir.join("maps")) {
            open.extend(
                maps.lines()
                    .filter_map(|line| line.find('/').map(|at| PathBuf::from(&line[at..]))),
            );
        }
    }
    // A folder something is mounted on is in use, also when it is the same file system again.
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    for line in mounts.lines() {
        if let Some(at) = line.split(' ').nth(4) {
            open.insert(PathBuf::from(at.replace("\\040", " ")));
        }
    }
    saw_self.then_some(open)
}

/// `lsof` (part of macOS) for the same: `n` lines hold the paths, never a command line.
#[cfg(target_os = "macos")]
pub(super) fn open_paths() -> OpenPaths {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    const TIMEOUT: Duration = Duration::from_secs(60);
    const MAX_OUTPUT: u64 = 256 * 1024 * 1024;

    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() }.to_string();
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| {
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
    parse_lsof(&String::from_utf8_lossy(&out), std::process::id())
}

/// The paths of an `lsof -Fpn` listing, None when it does not even list this process.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) fn parse_lsof(out: &str, own_pid: u32) -> OpenPaths {
    let own = format!("p{own_pid}");
    let mut saw_self = false;
    let mut open = BTreeSet::new();
    for line in out.lines() {
        if let Some(path) = line.strip_prefix('n').filter(|p| p.starts_with('/')) {
            open.insert(PathBuf::from(unescape(path)));
        } else {
            saw_self |= line == own;
        }
    }
    saw_self.then_some(open)
}

/// `lsof` writes a backslash and control characters of a name as escapes.
#[cfg(any(target_os = "macos", all(test, unix)))]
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

/// Windows refuses to rename a folder with an open file in it, which the removal does first.
#[cfg(windows)]
pub(super) fn open_paths() -> OpenPaths {
    Some(BTreeSet::new())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn open_paths() -> OpenPaths {
    None
}
