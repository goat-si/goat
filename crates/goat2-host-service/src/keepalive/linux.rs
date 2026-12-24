//! Proving, stopping and waiting out the loop ([super::stop]) with flock, /proc and pidfds.
use super::*;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::time::{Duration, Instant};

/// How long an installer may hold [INSTALL_LOCK] (it waits 30 s for it itself).
const INSTALL_WAIT: Duration = Duration::from_secs(30);
/// A loop that starts writes its pid file right after it took the lock; so long may the proof take.
const PROVE_WAIT: Duration = Duration::from_secs(3);
/// The loop ends once the goat2-host status it may be running has answered.
const TERM_WAIT: Duration = Duration::from_secs(20);
const KILL_WAIT: Duration = Duration::from_secs(5);
/// The first shipped loop had no trap and let its `sleep 30` inherit the lock, so the lock may outlive it so long.
const LOCK_WAIT: Duration = Duration::from_secs(45);
const POLL: Duration = Duration::from_millis(50);

/// A prefix whose keepalive is gone. Holds both locks, so neither an installer nor a second copy of the script can
/// start a loop until it is dropped.
#[derive(Debug)]
pub struct Stopped {
    pub prefix: PathBuf,
    /// The loop's pid, when one was running.
    pub pid: Option<u32>,
    /// The loop's own command line: a start it had forked but not yet run still carries it.
    command_line: Option<Vec<Vec<u8>>>,
    _locks: [File; 2],
}

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

/// Whether `pid` runs as this user. Read from its status: the /proc folder of a host, which turns core dumps off,
/// may belong to root.
pub(crate) fn is_ours(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/status")).is_ok_and(|status| {
        status
            .lines()
            .find_map(|line| line.strip_prefix("Uid:"))
            .and_then(|ids| ids.split_ascii_whitespace().next()?.parse::<u32>().ok())
            == Some(euid())
    })
}

/// Opens a lock file of the prefix (a regular file, never through a link).
fn open_lock(path: &Path) -> Result<File, String> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    match file.metadata() {
        Ok(meta) if meta.is_file() => Ok(file),
        _ => Err(format!("{} is not a regular file", path.display())),
    }
}

/// Takes the lock within `wait`; false while another process holds it.
fn lock_within(file: &File, path: &Path, wait: Duration) -> Result<bool, String> {
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(POLL);
            }
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("cannot lock {}: {e}", path.display()));
            }
        }
    }
}

/// The command line of `pid`; None when it is gone, empty for a process that ended and was not reaped.
fn command_line(pid: u32) -> Option<Vec<Vec<u8>>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let raw = raw.strip_suffix(&[0]).unwrap_or(&raw);
    if raw.is_empty() {
        return Some(Vec::new());
    }
    Some(raw.split(|b| *b == 0).map(<[u8]>::to_vec).collect())
}

/// A process proven to be the loop.
struct Loop {
    pid: u32,
    /// Keeps the signal on this very process even if its pid is reused. None on a kernel without pidfds.
    handle: Option<OwnedFd>,
    identity: String,
    command_line: Vec<Vec<u8>>,
}

fn pid_in(prefix: &Path) -> Result<u32, String> {
    let path = prefix.join(PID_FILE);
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if !meta.is_file() || meta.uid() != euid() || meta.len() > 32 {
        return Err(format!("{} is not this user's pid file", path.display()));
    }
    std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .trim()
        .parse()
        .ok()
        .filter(|pid| *pid > 1 && *pid != std::process::id())
        .ok_or_else(|| format!("{} holds no usable pid", path.display()))
}

impl Loop {
    /// The process the pid file names, when every check says it is the loop of `prefix`.
    fn prove(prefix: &Path, lock: &File) -> Result<Self, String> {
        let pid = pid_in(prefix)?;
        let raw = libc::pid_t::try_from(pid).map_err(|_| "the pid file holds no usable pid")?;
        // The handle comes first: everything read after it is about the process it names or about none.
        // SAFETY: pidfd_open takes a pid and flags and returns a new descriptor or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw, 0) };
        let handle = if fd >= 0 {
            let fd = i32::try_from(fd).map_err(|_| "the kernel returned no usable pidfd")?;
            // SAFETY: fd is a new descriptor this process owns.
            Some(unsafe { OwnedFd::from_raw_fd(fd) })
        } else {
            None
        };
        let not = |why: &str| {
            format!(
                "pid {pid} in {} is not proven to be the keepalive ({why}); nothing was signalled",
                prefix.join(PID_FILE).display()
            )
        };
        let identity =
            crate::host_process::process_identity(pid).ok_or_else(|| not("no such process"))?;
        let proc = PathBuf::from(format!("/proc/{pid}"));
        if !is_ours(pid) {
            return Err(not("it is not a process of this user"));
        }
        let command_line = command_line(pid).ok_or_else(|| not("no such process"))?;
        if !Self::runs_script(prefix, &proc, &command_line) {
            return Err(not("it does not run this prefix's keepalive.sh"));
        }
        let held = lock.metadata().map_err(|e| e.to_string())?;
        let has_lock = std::fs::read_dir(proc.join("fd")).is_ok_and(|fds| {
            fds.flatten().any(|fd| {
                std::fs::metadata(fd.path())
                    .is_ok_and(|m| m.dev() == held.dev() && m.ino() == held.ino())
            })
        });
        if !has_lock {
            return Err(not("it does not have keepalive.lock open"));
        }
        if crate::host_process::process_identity(pid).as_ref() != Some(&identity) {
            return Err(not("it changed while it was checked"));
        }
        Ok(Self {
            pid,
            handle,
            identity,
            command_line,
        })
    }

    /// Whether the command line is exactly `<shell> <prefix>/keepalive.sh`.
    fn runs_script(prefix: &Path, proc: &Path, command_line: &[Vec<u8>]) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let [shell, script] = command_line else {
            return false;
        };
        let shell = Path::new(std::ffi::OsStr::from_bytes(shell));
        let is_shell = shell.file_name().is_some_and(|name| {
            ["sh", "dash", "bash", "ash", "ksh", "mksh", "zsh", "busybox"]
                .iter()
                .any(|s| name == std::ffi::OsStr::new(s))
        });
        // A relative script path is relative to the loop's own folder.
        let named = proc
            .join("cwd")
            .join(Path::new(std::ffi::OsStr::from_bytes(script)));
        let same = matches!(
            (std::fs::metadata(named), std::fs::metadata(prefix.join(SCRIPT))),
            (Ok(a), Ok(b)) if a.dev() == b.dev() && a.ino() == b.ino()
        );
        is_shell && same
    }

    fn signal(&self, signal: libc::c_int) -> Result<(), String> {
        let sent = match &self.handle {
            // SAFETY: the descriptor is open for the call and a null siginfo is allowed.
            Some(fd) => unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    signal,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            },
            None => {
                // No handle: the identity is read again right before the signal.
                if crate::host_process::process_identity(self.pid).as_ref() != Some(&self.identity)
                {
                    return Ok(());
                }
                let raw = libc::pid_t::try_from(self.pid).map_err(|_| "unusable pid")?;
                // SAFETY: raw is a positive pid proven to be the loop just above.
                libc::c_long::from(unsafe { libc::kill(raw, signal) })
            }
        };
        if sent == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ESRCH) {
            return Ok(());
        }
        Err(format!("cannot stop the keepalive (pid {}): {e}", self.pid))
    }

    /// Waits until this process has ended (reaped or not); false when it still runs after `wait`.
    fn ends_within(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if crate::host_process::process_gone_since(self.pid, Some(&self.identity)) == Some(true)
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(POLL);
        }
    }
}

/// The pid of the loop that runs for `prefix`, without changing or creating anything; None when none runs. An error
/// when one runs (its lock is held) but its process cannot be proven.
pub fn running(prefix: &Path) -> Result<Option<u32>, String> {
    let path = prefix.join(LOCK);
    let lock = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot open {}: {e}", path.display())),
    };
    match Loop::prove(prefix, &lock) {
        Ok(found) => Ok(Some(found.pid)),
        // A shared lock conflicts only with a loop's own exclusive one.
        Err(why) => match lock.try_lock_shared() {
            Ok(()) => Ok(None),
            Err(_) => Err(why),
        },
    }
}

/// Ends the loop that keeps `data_dir`'s host from `prefix` and deletes its script and pid file, so neither the loop
/// nor a boot hook that runs the script starts the host again. Returns only once the loop is gone (its lock is free
/// and now held here). A loop for another data folder is left alone; one that cannot be proven is an error and nothing
/// is signalled.
pub fn stop(prefix: &Path, data_dir: &Path) -> Result<StopOutcome, String> {
    if !prefix.is_dir() {
        return Ok(StopOutcome::None);
    }
    match owner(prefix, data_dir)? {
        Owner::Other(script) => return Ok(StopOutcome::Other(script.data_dir)),
        Owner::None => {
            // A loop whose script was deleted still runs from memory, for a data folder nobody can name.
            return match running(prefix) {
                Ok(None) => Ok(StopOutcome::None),
                _ => Err(format!(
                    "a keepalive runs for {} but its {SCRIPT} is missing, so its data folder is unknown; nothing was signalled",
                    prefix.display()
                )),
            };
        }
        Owner::This(_) => {}
    }
    let install_path = prefix.join(INSTALL_LOCK);
    let install = open_lock(&install_path)?;
    if !lock_within(&install, &install_path, INSTALL_WAIT)? {
        return Err(format!(
            "an install into {} did not finish within {} s; the keepalive was not stopped",
            prefix.display(),
            INSTALL_WAIT.as_secs()
        ));
    }
    // An installer that just finished may have written another data folder's script.
    match owner(prefix, data_dir)? {
        Owner::This(_) => {}
        Owner::Other(script) => return Ok(StopOutcome::Other(script.data_dir)),
        Owner::None => return Err(format!("{SCRIPT} went away while it was being checked")),
    }
    let lock_path = prefix.join(LOCK);
    let lock = open_lock(&lock_path)?;
    let mut command_line = None;
    let mut pid = None;
    if !lock_within(&lock, &lock_path, Duration::ZERO)? {
        let deadline = Instant::now() + PROVE_WAIT;
        let found = loop {
            match Loop::prove(prefix, &lock) {
                Ok(found) => break Some(found),
                Err(_) if lock_within(&lock, &lock_path, Duration::ZERO)? => break None,
                Err(why) if Instant::now() >= deadline => return Err(why),
                Err(_) => std::thread::sleep(POLL),
            }
        };
        if let Some(found) = found {
            found.signal(libc::SIGTERM)?;
            if !found.ends_within(TERM_WAIT) {
                // The same proven process: its pidfd, or its identity read again right before the signal.
                found.signal(libc::SIGKILL)?;
                if !found.ends_within(KILL_WAIT) {
                    return Err(format!("the keepalive (pid {}) did not end", found.pid));
                }
            }
            if !lock_within(&lock, &lock_path, LOCK_WAIT)? {
                return Err(format!(
                    "the keepalive (pid {}) ended but {} is still held by another process",
                    found.pid,
                    lock_path.display()
                ));
            }
            pid = Some(found.pid);
            command_line = Some(found.command_line);
        }
    }
    for name in [SCRIPT, PID_FILE] {
        let path = prefix.join(name);
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("cannot remove {}: {e}", path.display()));
            }
            _ => {}
        }
    }
    Ok(StopOutcome::Stopped(Stopped {
        prefix: prefix.to_path_buf(),
        pid,
        command_line,
        _locks: [install, lock],
    }))
}

/// Whether `pid` runs `<program> serve`; None when its command line cannot be read.
pub(crate) fn serves_a_host(pid: u32) -> Option<bool> {
    let line = command_line(pid)?;
    Some(line.get(1).is_some_and(|verb| verb == b"serve"))
}

/// Every process of this user that `is` answers for, by pid and command line.
fn processes(is: impl Fn(&[Vec<u8>]) -> bool) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            *pid != std::process::id()
                && is_ours(*pid)
                && command_line(*pid).is_some_and(|line| is(&line))
        })
        .collect()
}

impl Stopped {
    /// Starts the loop had forked before it ended that have not become a host yet.
    #[must_use]
    pub fn pending_starts(&self) -> Vec<u32> {
        match &self.command_line {
            Some(own) => processes(|line| line == own.as_slice()),
            None => Vec::new(),
        }
    }
}

/// Processes of this user whose command line starts a host on `data_dir` (`goat2-host serve ... --data-dir <dir>`,
/// also behind one word such as setsid): a host that is coming up has no host.json and no store lock, so nothing else
/// shows it. They are only waited for, never signalled.
#[must_use]
pub fn starting_hosts(data_dir: &Path) -> Vec<u32> {
    use std::os::unix::ffi::OsStrExt;
    let path = |word: &[u8]| PathBuf::from(std::ffi::OsStr::from_bytes(word));
    processes(|line| {
        let serves = |at: usize| {
            line.get(at)
                .is_some_and(|exe| path(exe).file_name().is_some_and(|n| n == "goat2-host"))
                && line.get(at + 1).is_some_and(|verb| verb == b"serve")
        };
        (serves(0) || serves(1))
            && line.windows(2).any(|pair| {
                pair[0] == b"--data-dir" && {
                    let dir = path(&pair[1]);
                    dir == data_dir || (dir.is_absolute() && same_folder(&dir, data_dir))
                }
            })
    })
}
