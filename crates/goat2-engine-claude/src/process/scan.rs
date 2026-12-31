//! Finding the processes of one Claude launch by its marker, and signalling one only while it is still that process
//! (#5694).
//!
//! A process belongs to a launch when the kernel's copy of its environment holds the exact entry
//! `GOAT2_CLAUDE_CLI_MARKER=<uuid>`, or one of its arguments holds that entry or the launch's own shell-prefix folder
//! ([super::orphans]). macOS hides the environment of SIP-protected system binaries (`/bin/sh`, `/bin/zsh`,
//! `/sbin/ping`) from other processes, not their arguments, so the shell prefix writes the entry into the first line
//! of the script it hands the shell, and Claude's own `bash -c '<prefix> ...'` names the prefix folder. Nothing here
//! parses `ps` text: an argument or value holding a newline could forge a row of it.
//!
//! A signal goes to a process only after its identity is read again right before it (macOS: the per-boot unique id
//! `proc_pidinfo` reports; Linux: the start time in `/proc/<pid>/stat`, and `pidfd_send_signal` on a pidfd opened
//! before that check). A process group is signalled only while its leader is one of the launch's processes and that
//! leader is still alive, so its group id cannot have been handed to another group.
//!
//! Carrying the marker is not enough to be ended: [super::lineage] decides that from a process's ancestors.

use super::lineage::{Scope, Tree};
use std::collections::HashMap;
use std::path::Path;

/// What identifies one launch's processes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Needle {
    /// `GOAT2_CLAUDE_CLI_MARKER=<uuid>`.
    entry: Vec<u8>,
    /// `# GOAT2_CLAUDE_CLI_MARKER=<uuid>` and a newline: the first line the shell prefix writes into the script it
    /// hands the shell.
    marker_line: Vec<u8>,
    /// `<registry root>/live/<uuid>/shell-prefix.sh`: the launch's shell prefix, when it has one.
    prefix: Option<Vec<u8>>,
}

impl Needle {
    pub(crate) fn new(marker: &str, prefix_dir: Option<&Path>) -> Self {
        let entry = format!("{}={marker}", super::CLAUDE_CLI_MARKER_ENV);
        Self {
            marker_line: format!("# {entry}\n").into_bytes(),
            entry: entry.into_bytes(),
            prefix: prefix_dir.map(|dir| {
                dir.join(super::orphans::SHELL_PREFIX_FILE)
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec()
            }),
        }
    }

    /// Whether a process with these arguments and environment belongs to the launch: its environment holds the exact
    /// marker entry, or an argument is one of the three forms a launch's command takes on its way to its shell: Claude's
    /// `bash -c "'<prefix>' '<script>'"` (the argument starts with the quoted prefix path), the prefix itself
    /// (`sh <prefix> <script>`) and the shell it starts (`<shell> -c "# GOAT2_CLAUDE_CLI_MARKER=<uuid>\n<script>"`).
    pub(crate) fn matches<A: AsRef<[u8]>, E: AsRef<[u8]>>(&self, argv: &[A], env: &[E]) -> bool {
        env.iter()
            .any(|entry| entry.as_ref() == self.entry.as_slice())
            || argv.iter().any(|arg| {
                let arg = arg.as_ref();
                arg.starts_with(&self.marker_line)
                    || self
                        .prefix
                        .as_deref()
                        .is_some_and(|prefix| names_prefix(arg, prefix))
            })
    }
}

/// One launch a scan looks for, and what a sweep of it ends.
#[derive(Debug, Clone)]
pub(crate) struct Search {
    pub(crate) needle: Needle,
    pub(crate) scope: Scope,
}

/// A process's arguments and environment entries, as the kernel holds them.
pub(crate) type ArgsAndEnv = (Vec<Vec<u8>>, Vec<Vec<u8>>);

/// `arg` is the prefix path, or starts with it as a whole word, bare or in single or double quotes.
fn names_prefix(arg: &[u8], prefix: &[u8]) -> bool {
    if arg == prefix {
        return true;
    }
    let (quote, rest) = match arg.first() {
        Some(&q @ (b'\'' | b'"')) => (Some(q), &arg[1..]),
        _ => (None, arg),
    };
    let Some(after) = rest.strip_prefix(prefix) else {
        return false;
    };
    match quote {
        Some(q) => after.first() == Some(&q),
        None => after.first() == Some(&b' '),
    }
}

/// One process of a launch, as a scan found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) pid: i32,
    pub(crate) pgid: i32,
    /// Which launch it carries the marker of (index into the scan's searches).
    pub(crate) search: usize,
    /// The kernel's identity of the process (see the module docs); a reused pid reads differently.
    pub(crate) id: u64,
}

/// What a process looks like to a scan.
pub(super) struct Info {
    pub(super) uid: u32,
    pub(super) ppid: i32,
    pub(super) pgid: i32,
    pub(super) id: u64,
    /// Launchd itself started it (macOS): an app from `open` or a launch agent. An orphan that launchd only adopted is
    /// not one, whatever it executed since.
    pub(super) by_launchd: bool,
    /// Exited and not yet reaped: it runs nothing and has no arguments to read.
    pub(super) zombie: bool,
}

/// What one pass over the process table found.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// The processes a sweep ends.
    pub(crate) found: Vec<Found>,
    /// Those that carry a launch's marker and are left alone ([Scope]).
    pub(crate) spared: Vec<Found>,
    /// False when the pass may have missed a process of this user: the process list did not fit, or a live process's
    /// arguments could not be read. A record is never removed on an incomplete pass.
    pub(crate) complete: bool,
}

/// The running processes of the current user by pid, without pid 0 and 1, this process and its parent.
fn processes() -> Option<HashMap<i32, Info>> {
    let me = std::process::id() as i32;
    // SAFETY: getppid and geteuid have no preconditions.
    let (parent, uid) = unsafe { (libc::getppid(), libc::geteuid()) };
    let procs = os::all_pids()?
        .into_iter()
        .filter(|pid| *pid > 1 && *pid != me && *pid != parent)
        .filter_map(|pid| Some((pid, os::info(pid)?)))
        .filter(|(_, info)| info.uid == uid && !info.zombie);
    Some(procs.collect())
}

/// The process `cli` and everything that descends from it now; empty when the system does not say (out of file
/// descriptors, on Linux). Reads no arguments: a few milliseconds.
pub(crate) fn tree(cli: i32) -> Tree {
    let root = identity(cli).map(|identity| Tree::of(cli, identity));
    let mut tree = root.unwrap_or_default();
    let procs = processes().unwrap_or_default();
    for pid in procs.keys() {
        tree.owns(*pid, &procs);
    }
    tree
}

/// The processes of `searches`: the members of a reclaimed tree, and every process whose arguments or environment match a
/// needle. A reclaimed tree grows by the members found.
pub(crate) fn scan(searches: &mut [Search]) -> Scan {
    let mut scan = Scan {
        complete: true,
        ..Scan::default()
    };
    if searches.is_empty() {
        return scan;
    }
    let mut reader = os::ArgsReader::new();
    let Some(procs) = processes() else {
        return Scan::default();
    };
    for (&pid, info) in &procs {
        let found = |search| Found {
            pid,
            pgid: info.pgid,
            search,
            id: info.id,
        };
        if let Some(search) = (searches.iter_mut()).position(|each| each.scope.owns(pid, &procs)) {
            scan.found.push(found(search));
            continue;
        }
        let Some((argv, env)) = reader.read(pid) else {
            // Gone meanwhile is fine; still there and unreadable is a process this pass cannot vouch for.
            if os::info(pid).is_some_and(|now| now.id == info.id && !now.zombie) {
                scan.complete = false;
            }
            continue;
        };
        let matches = |each: &Search| each.needle.matches(&argv, &env);
        if let Some(search) = searches.iter().position(matches) {
            if searches[search].scope.ends_marked(pid, &procs) {
                scan.found.push(found(search));
            } else {
                scan.spared.push(found(search));
            }
        }
    }
    scan
}

/// Sends `signal` to a found process: to its whole group when `group` is set and it leads one that is not protected, else to
/// it alone. Returns false, and sends nothing, when the process is gone or its pid now names another process.
pub(crate) fn signal(
    found: &Found,
    signal: libc::c_int,
    protected_groups: &[i32],
    group: bool,
) -> bool {
    let group = group
        && found.pgid == found.pid
        && found.pgid > 1
        && !protected_groups.contains(&found.pgid);
    os::signal_if_same(found, signal, group)
}

/// Whether the process a scan found still runs as that process (a zombie counts until it is reaped).
pub(crate) fn still_running(found: &Found) -> bool {
    os::info(found.pid).is_some_and(|info| info.id == found.id)
}

/// The kernel's identity of a running process.
pub(crate) fn identity(pid: i32) -> Option<u64> {
    os::info(pid)
        .filter(|info| !info.zombie)
        .map(|info| info.id)
}

/// This boot, which the identities of processes belong to. Empty when the system does not say.
pub(crate) fn boot() -> String {
    os::boot().unwrap_or_default()
}

/// The file name of the program a process runs, for the log: never its path or arguments.
pub(crate) fn program_name(pid: i32) -> String {
    os::program(pid)
        .and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "unknown".into())
}

/// The process group of this process: a sweep never signals it.
pub(crate) fn own_group() -> i32 {
    // SAFETY: getpgrp has no preconditions.
    unsafe { libc::getpgrp() }
}

#[cfg(target_os = "macos")]
mod os {
    use super::{Found, Info};
    use std::path::PathBuf;

    /// `PROC_PIDUNIQIDENTIFIERINFO` and its record (xnu `sys/proc_info.h`; libc does not carry them).
    const PROC_PIDUNIQIDENTIFIERINFO: libc::c_int = 17;
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct UniqueIdentifierInfo {
        uuid: [u8; 16],
        unique_id: u64,
        /// Rewritten when an orphan executes another program, so it does not name the process that started this one.
        parent_unique_id: u64,
        id_version: i32,
        /// `id_version` of the process that started this one, kept for life; 0 on a system that does not report it.
        original_parent_version: i32,
        reserved: [u64; 2],
    }

    fn started_by_launchd(info: &UniqueIdentifierInfo) -> bool {
        static LAUNCHD: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
        let launchd = *LAUNCHD.get_or_init(|| {
            pid_info::<UniqueIdentifierInfo>(1, PROC_PIDUNIQIDENTIFIERINFO)
                .map_or(0, |info| info.id_version)
        });
        launchd != 0 && info.original_parent_version == launchd
    }

    pub(super) fn boot() -> Option<String> {
        let mut uuid = [0u8; 64];
        let mut size = uuid.len();
        // SAFETY: sysctlbyname writes at most `size` bytes into the buffer and stores the length it wrote.
        let rc = unsafe {
            libc::sysctlbyname(
                c"kern.bootsessionuuid".as_ptr(),
                uuid.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        let uuid = std::ffi::CStr::from_bytes_until_nul(uuid.get(..size)?).ok()?;
        (rc == 0).then(|| uuid.to_string_lossy().into_owned())
    }

    pub(super) fn program(pid: i32) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let size = u32::try_from(path.len()).ok()?;
        // SAFETY: proc_pidpath writes at most `size` bytes into the buffer.
        let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), size) };
        path.truncate(usize::try_from(len).ok().filter(|len| *len > 0)?);
        Some(std::ffi::OsString::from_vec(path).into())
    }

    /// Every pid, or None when the list could not be read whole (a full buffer may have cut it short).
    pub(super) fn all_pids() -> Option<Vec<i32>> {
        for _ in 0..4 {
            // SAFETY: a null buffer asks for the number of pids.
            let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
            if count <= 0 {
                return None;
            }
            let mut pids = vec![0 as libc::pid_t; count as usize * 2 + 256];
            let bytes =
                libc::c_int::try_from(pids.len() * std::mem::size_of::<libc::pid_t>()).ok()?;
            // SAFETY: the buffer holds `bytes` bytes of pid_t.
            let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
            if filled > 0 && (filled as usize) < pids.len() {
                pids.truncate(filled as usize);
                return Some(pids);
            }
        }
        None
    }

    fn pid_info<T>(pid: i32, flavor: libc::c_int) -> Option<T> {
        // SAFETY: T is a plain-old-data proc_info record; all zeroes is valid.
        let mut info: T = unsafe { std::mem::zeroed() };
        let size = libc::c_int::try_from(std::mem::size_of::<T>()).ok()?;
        // SAFETY: proc_pidinfo writes at most `size` bytes into `info`.
        let read = unsafe { libc::proc_pidinfo(pid, flavor, 0, (&raw mut info).cast(), size) };
        (read == size).then_some(info)
    }

    pub(super) fn info(pid: i32) -> Option<Info> {
        let bsd: libc::proc_bsdinfo = pid_info(pid, libc::PROC_PIDTBSDINFO)?;
        // `SZOMB` (xnu sys/proc.h).
        let zombie = bsd.pbi_status == 5;
        if zombie {
            return Some(Info {
                uid: bsd.pbi_uid,
                ppid: i32::try_from(bsd.pbi_ppid).ok()?,
                pgid: i32::try_from(bsd.pbi_pgid).ok()?,
                id: 0,
                by_launchd: false,
                zombie,
            });
        }
        let unique: UniqueIdentifierInfo = pid_info(pid, PROC_PIDUNIQIDENTIFIERINFO)?;
        Some(Info {
            uid: bsd.pbi_uid,
            ppid: i32::try_from(bsd.pbi_ppid).ok()?,
            pgid: i32::try_from(bsd.pbi_pgid).ok()?,
            id: unique.unique_id,
            by_launchd: started_by_launchd(&unique),
            zombie,
        })
    }

    fn unique_id(pid: i32) -> Option<u64> {
        pid_info::<UniqueIdentifierInfo>(pid, PROC_PIDUNIQIDENTIFIERINFO).map(|info| info.unique_id)
    }

    pub(super) fn signal_if_same(found: &Found, signal: libc::c_int, group: bool) -> bool {
        // The unique id is never reused within a boot; read right before the signal so the pid (and, for a leader
        // that is still alive, its group id) still names the process the scan found.
        if unique_id(found.pid) != Some(found.id) {
            return false;
        }
        let target = if group { -found.pgid } else { found.pid };
        // SAFETY: plain syscall on a process (or the group it leads) identified just above.
        unsafe { libc::kill(target, signal) == 0 }
    }

    /// Reads a process's arguments and environment from `KERN_PROCARGS2` (the kernel omits the environment of
    /// SIP-protected binaries).
    pub(super) struct ArgsReader {
        buffer: Vec<u8>,
    }

    impl ArgsReader {
        pub(super) fn new() -> Self {
            let mut argmax: libc::c_int = 0;
            let mut size = std::mem::size_of::<libc::c_int>();
            let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
            // SAFETY: sysctl writes one c_int into argmax.
            let ok = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    2,
                    (&raw mut argmax).cast(),
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            } == 0;
            let len = if ok && argmax > 0 {
                argmax as usize
            } else {
                1 << 20
            };
            Self {
                buffer: vec![0; len],
            }
        }

        pub(super) fn read(&mut self, pid: i32) -> Option<super::ArgsAndEnv> {
            let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
            let mut len = self.buffer.len();
            // SAFETY: sysctl writes at most `len` bytes into the buffer and stores the length it wrote.
            let rc = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    3,
                    self.buffer.as_mut_ptr().cast(),
                    &mut len,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if rc != 0 {
                return None;
            }
            Some(super::parse_procargs2(self.buffer.get(..len)?))
        }
    }
}

/// Splits a `KERN_PROCARGS2` record: argc, the executable path, NUL padding, argc arguments, then the environment up
/// to an empty string.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_procargs2(record: &[u8]) -> ArgsAndEnv {
    let Some((count, rest)) = record.split_first_chunk::<4>() else {
        return (Vec::new(), Vec::new());
    };
    let argc = usize::try_from(i32::from_ne_bytes(*count)).unwrap_or(0);
    let mut words = rest.split(|byte| *byte == 0);
    // The executable path, then the padding NULs before argv[0].
    let _exec_path = words.next();
    let mut words = words.skip_while(|word| word.is_empty()).peekable();
    let argv: Vec<Vec<u8>> = words.by_ref().take(argc).map(<[u8]>::to_vec).collect();
    let env = words
        .take_while(|word| !word.is_empty())
        .map(<[u8]>::to_vec)
        .collect();
    (argv, env)
}

/// `/proc/<pid>/stat`: the state (field 3), the parent (field 4), the process group (field 5) and the start time since
/// boot (field 22). Bytes, because the kernel cuts the name in field 2 at 15 of them, in the middle of a character too.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_stat(stat: &[u8]) -> Option<(u8, i32, i32, u64)> {
    let name_end = stat.iter().rposition(|byte| *byte == b')')?;
    let fields: Vec<&str> = std::str::from_utf8(stat.get(name_end + 1..)?)
        .ok()?
        .split_whitespace()
        .collect();
    Some((
        *fields.first()?.as_bytes().first()?,
        fields.get(1)?.parse().ok()?,
        fields.get(2)?.parse().ok()?,
        fields.get(19)?.parse().ok()?,
    ))
}

#[cfg(target_os = "linux")]
mod os {
    use super::{Found, Info};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;

    pub(super) fn all_pids() -> Option<Vec<i32>> {
        let entries = std::fs::read_dir("/proc").ok()?;
        let mut pids = Vec::new();
        for entry in entries {
            let entry = entry.ok()?;
            if let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<i32>().ok())
            {
                pids.push(pid);
            }
        }
        Some(pids)
    }

    fn stat(pid: i32) -> Option<(u8, i32, i32, u64)> {
        super::parse_stat(&std::fs::read(format!("/proc/{pid}/stat")).ok()?)
    }

    pub(super) fn info(pid: i32) -> Option<Info> {
        let uid = std::fs::metadata(format!("/proc/{pid}")).ok()?.uid();
        let (state, ppid, pgid, id) = stat(pid)?;
        Some(Info {
            uid,
            ppid,
            pgid,
            id,
            by_launchd: false,
            zombie: matches!(state, b'Z' | b'X'),
        })
    }

    pub(super) fn boot() -> Option<String> {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        Some(id.trim().to_owned())
    }

    pub(super) fn program(pid: i32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok()
    }

    fn pidfd_open(pid: i32) -> std::io::Result<OwnedFd> {
        // SAFETY: plain syscall; a non-negative result is a new file descriptor this function owns.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: fd is a fresh, owned descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    pub(super) fn signal_if_same(found: &Found, signal: libc::c_int, group: bool) -> bool {
        // The pidfd pins the process the pid named when it was opened; the start time read after it proves that
        // process is the one the scan found (a reused pid starts later).
        let pidfd = pidfd_open(found.pid);
        if stat(found.pid).map(|(_, _, _, start)| start) != Some(found.id) {
            return false;
        }
        match pidfd {
            Ok(pidfd) if !group => {
                // SAFETY: plain syscall on an owned pidfd; no siginfo.
                unsafe {
                    libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        pidfd.as_raw_fd(),
                        signal,
                        std::ptr::null::<libc::siginfo_t>(),
                        0,
                    ) == 0
                }
            }
            Ok(pidfd) => {
                // A group has no pidfd: signal it while its leader, pinned and checked above, is still alive.
                // SAFETY: signal 0 only checks that the pinned leader still runs.
                let alive = unsafe {
                    libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        pidfd.as_raw_fd(),
                        0,
                        std::ptr::null::<libc::siginfo_t>(),
                        0,
                    ) == 0
                };
                // SAFETY: plain syscall on the group the live leader leads.
                alive && unsafe { libc::kill(-found.pgid, signal) == 0 }
            }
            // Kernels before 5.3 have no pidfd: the start time just read is the identity check.
            Err(_) => {
                let target = if group { -found.pgid } else { found.pid };
                // SAFETY: plain syscall on a process (or the group it leads) identified just above.
                unsafe { libc::kill(target, signal) == 0 }
            }
        }
    }

    /// Reads `/proc/<pid>/cmdline` and `environ` (the environment is unreadable for a process that is not dumpable).
    pub(super) struct ArgsReader;

    impl ArgsReader {
        pub(super) fn new() -> Self {
            Self
        }

        pub(super) fn read(&mut self, pid: i32) -> Option<super::ArgsAndEnv> {
            let split = |bytes: Vec<u8>| -> Vec<Vec<u8>> {
                bytes
                    .split(|byte| *byte == 0)
                    .filter(|word| !word.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect()
            };
            let argv = split(std::fs::read(format!("/proc/{pid}/cmdline")).ok()?);
            let env = std::fs::read(format!("/proc/{pid}/environ"))
                .map(split)
                .unwrap_or_default();
            Some((argv, env))
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod os {
    use super::{Found, Info};
    use std::path::PathBuf;

    /// Other Unix systems: no process table reader, so no pass is complete and no record is ever removed.
    pub(super) fn all_pids() -> Option<Vec<i32>> {
        None
    }

    pub(super) fn info(_pid: i32) -> Option<Info> {
        None
    }

    pub(super) fn boot() -> Option<String> {
        None
    }

    pub(super) fn program(_pid: i32) -> Option<PathBuf> {
        None
    }

    pub(super) fn signal_if_same(_found: &Found, _signal: libc::c_int, _group: bool) -> bool {
        false
    }

    pub(super) struct ArgsReader;

    impl ArgsReader {
        pub(super) fn new() -> Self {
            Self
        }

        pub(super) fn read(&mut self, _pid: i32) -> Option<super::ArgsAndEnv> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Found, Needle, Scope, Search, parse_procargs2, signal};
    use std::path::Path;
    use std::process::Command;

    const MARKER: &str = "0f0e0d0c-aaaa-4bbb-8ccc-123456789abc";

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    fn found(pid: i32, pgid: i32) -> Found {
        let info = super::os::info(pid).expect("a running test child");
        Found {
            pid,
            pgid,
            search: 0,
            id: info.id,
        }
    }

    /// A pass over the real process table finds a launch's processes by their environment entry or their marker line,
    /// and nothing else.
    #[test]
    fn a_scan_finds_the_launchs_processes_and_nothing_else() {
        let marker = crate::util::uuid();
        let entry = format!("GOAT2_CLAUDE_CLI_MARKER={marker}");
        let quiet = |command: &mut Command| {
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        // python3, not sleep: macOS hides the environment of SIP binaries such as /bin/sleep.
        let mut by_env = quiet(
            Command::new("/usr/bin/env")
                .args(["python3", "-c", "import time; time.sleep(60)"]) // discipline-allow: test-fixed-sleep the marked child idles until the test kills it
                .env("GOAT2_CLAUDE_CLI_MARKER", &marker),
        );
        let mut by_line = quiet(
            Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("# {entry}\nsleep 60; exit 0")),
        );
        let mut mention = quiet(
            Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("sleep 60; exit 0 # {entry}")),
        );
        let mut expected = vec![by_env.id() as i32, by_line.id() as i32];
        expected.sort_unstable();
        // Let the children exec (bounded): their arguments are read once they run their own image, and until the shell's
        // sleep does it still has the shell's.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut searches = [Search {
            needle: Needle::new(&marker, None),
            scope: Scope::Launch,
        }];
        let mut pids = Vec::new();
        while std::time::Instant::now() < deadline {
            let pass = super::scan(&mut searches);
            pids = pass.found.iter().map(|found| found.pid).collect::<Vec<_>>();
            pids.sort_unstable();
            if pids == expected {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
        }
        for child in [&mut by_env, &mut by_line, &mut mention] {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert_eq!(
            pids, expected,
            "the scan must find exactly the two marked children"
        );
    }

    /// A pid that now names another process (another unique id or start time) gets no signal.
    #[test]
    fn a_signal_goes_only_to_the_process_the_scan_found() {
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id() as i32;
        let mut stale = found(pid, -1);
        stale.id = stale.id.wrapping_add(1);
        assert!(!signal(&stale, libc::SIGKILL, &[], true));
        assert!(alive(pid));
        assert!(signal(&found(pid, -1), libc::SIGKILL, &[], true));
        let _ = child.wait();
    }

    /// A group is signalled only through its own leader, never one the sweeper protects.
    #[test]
    fn a_group_is_signalled_only_through_its_unprotected_leader() {
        use std::os::unix::process::CommandExt;
        let mut leader = Command::new("/bin/sh")
            .args(["-c", "sleep 60 & echo $!; wait"])
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let group = leader.id() as i32;
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(leader.stdout.take().unwrap()),
            &mut line,
        )
        .unwrap();
        let member: i32 = line.trim().parse().unwrap();
        // A member that matched: only it is signalled.
        assert!(signal(&found(member, group), libc::SIGKILL, &[], true));
        // The leader's `wait` returns once its only child is gone: the leader was not signalled, it finished.
        assert!(
            leader.wait().unwrap().code().is_some(),
            "the leader was signalled"
        );
        assert!(!alive(member));

        let mut leader = Command::new("/bin/sh")
            .args(["-c", "sleep 60 & echo $!; wait"])
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let group = leader.id() as i32;
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(leader.stdout.take().unwrap()),
            &mut line,
        )
        .unwrap();
        let member: i32 = line.trim().parse().unwrap();
        // The leader of a protected group: the leader alone, the member stays.
        assert!(signal(&found(group, group), libc::SIGKILL, &[group], true));
        let _ = leader.wait();
        assert!(alive(member));
        // SAFETY: the member this test started, left running on purpose above.
        unsafe {
            libc::kill(member, libc::SIGKILL);
        }
    }

    #[test]
    fn a_launch_is_its_exact_env_entry_its_marker_line_or_its_prefix_folder() {
        let needle = Needle::new(
            MARKER,
            Some(Path::new(
                "/data/claude-processes/live/0f0e0d0c-aaaa-4bbb-8ccc-123456789abc",
            )),
        );
        let env_entry = format!("GOAT2_CLAUDE_CLI_MARKER={MARKER}");
        assert!(needle.matches::<&str, _>(&[], &[env_entry.as_str()]));
        let script = format!("# GOAT2_CLAUDE_CLI_MARKER={MARKER}\nping -c 120 localhost");
        assert!(needle.matches(&["/bin/zsh", "-c", script.as_str()], &[] as &[&str]));
        let bash = "'/data/claude-processes/live/0f0e0d0c-aaaa-4bbb-8ccc-123456789abc/shell-prefix.sh' 'ls'";
        assert!(needle.matches(&["/bin/bash", "-c", bash], &[] as &[&str]));
        let wrapper =
            "/data/claude-processes/live/0f0e0d0c-aaaa-4bbb-8ccc-123456789abc/shell-prefix.sh";
        assert!(needle.matches(&["/bin/sh", wrapper, "ls"], &[] as &[&str]));
    }

    #[test]
    fn look_alikes_of_a_launch_do_not_match() {
        let needle = Needle::new(
            MARKER,
            Some(Path::new(
                "/data/claude-processes/live/0f0e0d0c-aaaa-4bbb-8ccc-123456789abc",
            )),
        );
        let other = "GOAT2_CLAUDE_CLI_MARKER=0f0e0d0c-aaaa-4bbb-8ccc-123456789abd";
        assert!(!needle.matches(&["/bin/sh", other], &[other]));
        // An environment entry counts only whole: a value that merely contains it is another variable.
        let wrapped = format!("OTHER=GOAT2_CLAUDE_CLI_MARKER={MARKER}");
        assert!(!needle.matches::<&str, _>(&[], &[wrapped.as_str()]));
        let prefix = format!("GOAT2_CLAUDE_CLI_MARKER={MARKER}-more");
        assert!(!needle.matches::<&str, _>(&[], &[prefix.as_str()]));
        // Another data dir's launch with the same marker folder name is not this registry's.
        let elsewhere =
            "/elsewhere/claude-processes/live/0f0e0d0c-aaaa-4bbb-8ccc-123456789abc/shell-prefix.sh";
        assert!(!needle.matches(&["/bin/sh", elsewhere], &[] as &[&str]));
        // A command that only mentions the launch (a grep, a log line, an editor) is not one of its processes.
        let mention = format!("grep -r 'GOAT2_CLAUDE_CLI_MARKER={MARKER}' .");
        assert!(!needle.matches(&["/bin/sh", "-c", mention.as_str()], &[] as &[&str]));
        let quoted_line = format!("echo '# GOAT2_CLAUDE_CLI_MARKER={MARKER}\n'");
        assert!(!needle.matches(&["/bin/sh", "-c", quoted_line.as_str()], &[] as &[&str]));
        let tail = "tail -f /data/claude-processes/live/0f0e0d0c-aaaa-4bbb-8ccc-123456789abc/shell-prefix.sh";
        assert!(!needle.matches(&["/bin/sh", "-c", tail], &[] as &[&str]));
        let longer =
            "/data/claude-processes/live/0f0e0d0c-aaaa-4bbb-8ccc-123456789abc/shell-prefix.sh.bak";
        assert!(!needle.matches(&["/bin/cat", longer], &[] as &[&str]));
        // Without a registry only the marker entry names the launch.
        let bare = Needle::new(MARKER, None);
        let wrapper =
            "/data/claude-processes/live/0f0e0d0c-aaaa-4bbb-8ccc-123456789abc/shell-prefix.sh";
        assert!(!bare.matches(&["/bin/sh", wrapper], &[] as &[&str]));
    }

    #[test]
    fn a_stat_record_is_read_past_a_name_cut_inside_a_character() {
        let mut stat = b"42 (a) R (".to_vec();
        stat.extend_from_slice(&"\u{ac00}".as_bytes()[..2]);
        stat.extend_from_slice(b") S 7 40 40 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 98765 0 0\n");
        assert_eq!(super::parse_stat(&stat), Some((b'S', 7, 40, 98765)));
        assert_eq!(super::parse_stat(b"42 (cut"), None);
    }

    #[test]
    fn procargs2_records_split_into_arguments_and_environment() {
        let mut record = 2i32.to_ne_bytes().to_vec();
        record.extend_from_slice(b"/bin/zsh\0\0\0\0/bin/zsh\0-c\0A=1\0B=2\0\0junk\0");
        let (argv, env) = parse_procargs2(&record);
        assert_eq!(argv, vec![b"/bin/zsh".to_vec(), b"-c".to_vec()]);
        assert_eq!(env, vec![b"A=1".to_vec(), b"B=2".to_vec()]);
        // A SIP binary's record has no environment.
        let mut sip = 1i32.to_ne_bytes().to_vec();
        sip.extend_from_slice(b"/sbin/ping\0\0/sbin/ping\0");
        assert_eq!(
            parse_procargs2(&sip),
            (vec![b"/sbin/ping".to_vec()], Vec::new())
        );
        assert_eq!(parse_procargs2(b"\x01"), (Vec::new(), Vec::new()));
    }
}
