//! [crate::host_process::process_identity] from the kernel (P4-B): start time (seconds since the
//! epoch) and `comm` as `ps -o lstart= -o comm=` prints them, without starting `ps`.

/// `ps` lstart in locale C and UTC: `%a %b %e %H:%M:%S %Y`.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(crate) fn lstart_utc(secs: i64) -> String {
    // 1970-01-01 was a Thursday.
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since the epoch (H. Hinnant, `civil_from_days`).
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{} {} {day:>2} {:02}:{:02}:{:02} {year}",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[(month - 1) as usize],
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// macOS `ps`: the start time of `proc_pidinfo` (answered for zombies too) and `argv[0]`
/// from `KERN_PROCARGS2`, or `(p_comm)` where those arguments cannot be read.
#[cfg(target_os = "macos")]
pub(crate) fn read(pid: u32) -> Option<(i64, String)> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let info: libc::proc_bsdinfo = pid_info(pid, libc::PROC_PIDTBSDINFO)?;
    let comm = argv0(pid).unwrap_or_else(|| {
        let name: Vec<u8> = info
            .pbi_comm
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8)
            .collect();
        format!("({})", String::from_utf8_lossy(&name))
    });
    Some((i64::try_from(info.pbi_start_tvsec).ok()?, comm))
}

/// One `proc_pidinfo` record of `pid` (`flavor` names the struct `T`); `None` when the kernel does
/// not answer it in full (no such process, or another account's for task info).
#[cfg(target_os = "macos")]
fn pid_info<T>(pid: libc::c_int, flavor: libc::c_int) -> Option<T> {
    // SAFETY: T is one of libc's proc_* records, plain old data; all zeroes is a valid value.
    let mut info: T = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<T>()).ok()?;
    // SAFETY: proc_pidinfo writes at most `size` bytes into `info`.
    let read = unsafe { libc::proc_pidinfo(pid, flavor, 0, (&raw mut info).cast(), size) };
    (read == size).then_some(info)
}

/// Whether `pid` has exited and waits for its parent to reap it (`ps -o stat=` starts with Z):
/// `p_stat` of the `kinfo_proc` that `sysctl(KERN_PROC_PID)` answers, as adv_cmds `ps` reads it
/// (`proc_pidinfo` refuses a zombie). Unreadable: [reaped].
#[cfg(target_os = "macos")]
pub(crate) fn zombie(pid: u32) -> Option<bool> {
    // libc has no Darwin `kinfo_proc`: its LP64 size, and `kp_proc.p_stat` after the 16-byte
    // `p_un` union, `p_vmspace`, `p_sigacts` and `p_flag` (sys/sysctl.h, sys/proc.h).
    const KINFO_PROC_SIZE: usize = 648;
    const P_STAT_OFFSET: usize = 36;
    let mut mib = [
        libc::CTL_KERN,
        libc::KERN_PROC,
        libc::KERN_PROC_PID,
        libc::c_int::try_from(pid).ok()?,
    ];
    let mut info = [0u8; KINFO_PROC_SIZE];
    let mut size = info.len();
    // SAFETY: sysctl writes at most `size` bytes into `info` and stores the length it wrote.
    let got = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            info.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    match (got, size) {
        // No such process: it was reaped since the caller's probe.
        (0, 0) => reaped(pid),
        (0, KINFO_PROC_SIZE) => Some(u32::from(info[P_STAT_OFFSET]) == libc::SZOMB),
        _ => None,
    }
}

/// For a state that could not be read: gone (`Some(true)`) when the pid no longer exists (it was
/// reaped since the caller's probe), else `None` (cannot tell).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn reaped(pid: u32) -> Option<bool> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: kill with signal 0 only checks that the pid exists.
    let rc = unsafe { libc::kill(pid, 0) };
    (rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)).then_some(true)
}

/// The parent of `pid`; None when it cannot be read.
#[cfg(target_os = "macos")]
fn parent(pid: u32) -> Option<u32> {
    let info: libc::proc_bsdinfo =
        pid_info(libc::c_int::try_from(pid).ok()?, libc::PROC_PIDTBSDINFO)?;
    Some(info.pbi_ppid)
}

#[cfg(target_os = "linux")]
fn parent(pid: u32) -> Option<u32> {
    stat_fields(&pid.to_string())?
        .split_ascii_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[cfg(windows)]
fn parent(pid: u32) -> Option<u32> {
    windows_processes::all()
        .into_iter()
        .find_map(|(child, parent)| (child == pid).then_some(parent))
}

/// The process table and the program of a process on Windows.
#[cfg(windows)]
mod windows_processes {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    /// Every process and its parent.
    pub(super) fn all() -> Vec<(u32, u32)> {
        let mut found = Vec::new();
        // SAFETY: a snapshot handle is returned or INVALID_HANDLE_VALUE.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        // SAFETY: PROCESSENTRY32W is plain data; all zeroes with its size set is what the call expects.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: the snapshot is open and `entry` is writable for each call.
        let mut more = unsafe { Process32FirstW(snapshot, &mut entry) };
        while more != 0 {
            found.push((entry.th32ProcessID, entry.th32ParentProcessID));
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        // SAFETY: this function opened the snapshot.
        unsafe { CloseHandle(snapshot) };
        found
    }

    /// The program `pid` runs; None for a process this account may not ask about.
    pub(super) fn program(pid: u32) -> Option<std::path::PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        // SAFETY: OpenProcess returns a handle this function closes, or null.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut path = vec![0u16; 32 * 1024];
        let mut len = path.len() as u32;
        // SAFETY: `path` holds `len` UTF-16 units and the handle is open.
        let read = unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len) };
        // SAFETY: this function opened the handle.
        unsafe { CloseHandle(handle) };
        (read != 0).then(|| std::ffi::OsString::from_wide(&path[..len as usize]).into())
    }
}

/// Whether `ancestor` is a parent of `pid`, at any depth.
pub(crate) fn descends_from(pid: u32, ancestor: u32) -> bool {
    let mut at = pid;
    // A chain is never this long; the bound only ends a loop made by reused pids.
    for _ in 0..256 {
        match parent(at) {
            Some(up) if up == ancestor => return true,
            Some(up) if up > 1 => at = up,
            _ => return false,
        }
    }
    false
}

/// The program each process of this user runs. Linux hides it for a host (it turns core dumps off), so there the
/// first word of its command line stands in, links resolved.
#[cfg(target_os = "linux")]
pub(crate) fn executables() -> Vec<(u32, std::path::PathBuf)> {
    use std::os::unix::ffi::OsStrExt;
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| crate::keepalive::is_ours(*pid))
        .filter_map(|pid| {
            let exe = std::fs::read_link(format!("/proc/{pid}/exe")).or_else(|_| {
                let line = std::fs::read(format!("/proc/{pid}/cmdline"))?;
                let first = line.split(|b| *b == 0).next().unwrap_or_default();
                std::fs::canonicalize(std::ffi::OsStr::from_bytes(first))
            });
            Some((pid, exe.ok()?))
        })
        .collect()
}

#[cfg(target_os = "macos")]
pub(crate) fn executables() -> Vec<(u32, std::path::PathBuf)> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: a null buffer asks only for the number of pids.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut pids: Vec<libc::c_int> = vec![0; usize::try_from(count).unwrap_or(0) + 64];
    let Ok(bytes) = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice())) else {
        return Vec::new();
    };
    // SAFETY: proc_listallpids writes at most `bytes` bytes into `pids` and returns the count.
    let listed = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(listed).unwrap_or(0));
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    pids.into_iter()
        .filter_map(|pid| {
            let info: libc::proc_bsdinfo = pid_info(pid, libc::PROC_PIDTBSDINFO)?;
            if info.pbi_uid != me {
                return None;
            }
            let mut path = vec![0u8; 4096];
            // SAFETY: proc_pidpath writes at most the given size into `path` and returns the length.
            let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), 4096) };
            path.truncate(usize::try_from(len).ok().filter(|len| *len > 0)?);
            Some((
                u32::try_from(pid).ok()?,
                std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&path)),
            ))
        })
        .collect()
}

#[cfg(windows)]
pub(crate) fn executables() -> Vec<(u32, std::path::PathBuf)> {
    windows_processes::all()
        .into_iter()
        .filter_map(|(pid, _)| Some((pid, windows_processes::program(pid)?)))
        .collect()
}

/// Resident memory (bytes) summed per process group, what `ps -A -o pgid=,rss=` adds up:
/// `proc_listallpids`, then each process's group and task resident size. Processes of other
/// accounts, whose task info is refused, are left out (the host only asks for its engines' groups).
#[cfg(target_os = "macos")]
pub(crate) fn group_rss() -> Option<std::collections::HashMap<u32, u64>> {
    // SAFETY: a null buffer asks only for the number of pids.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    // Room for processes started between the two calls.
    let mut pids: Vec<libc::c_int> = vec![0; usize::try_from(count).ok()? + 64];
    let bytes = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice())).ok()?;
    // SAFETY: proc_listallpids writes at most `bytes` bytes into `pids` and returns the count.
    let listed = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(listed).ok()?);
    let mut totals = std::collections::HashMap::new();
    for pid in pids {
        let Some(bsd) = pid_info::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO) else {
            continue;
        };
        let Some(task) = pid_info::<libc::proc_taskinfo>(pid, libc::PROC_PIDTASKINFO) else {
            continue;
        };
        if bsd.pbi_pgid != 0 {
            let total: &mut u64 = totals.entry(bsd.pbi_pgid).or_default();
            *total = total.saturating_add(task.pti_resident_size);
        }
    }
    Some(totals)
}

/// `argv[0]` as adv_cmds `ps` (`getproclline`) reads it: after argc and the saved exec path
/// with its padding, up to the first NUL; `None` where `ps` falls back to `(p_comm)`.
#[cfg(target_os = "macos")]
fn argv0(pid: libc::c_int) -> Option<String> {
    let mut argmax: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: sysctl writes at most `size` bytes into `argmax`.
    let got = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&raw mut argmax).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if got != 0 {
        return None;
    }
    let mut args = vec![0u8; usize::try_from(argmax).ok()?];
    let mut size = args.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // SAFETY: sysctl writes at most `size` bytes into `args`.
    let got = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            args.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if got != 0 {
        return None;
    }
    let args = args.get(..size)?;
    let argc = i32::from_ne_bytes(args.get(..4)?.try_into().ok()?);
    if argc < 1 {
        return None;
    }
    let rest = args.get(4..)?;
    let rest = rest.get(rest.iter().position(|b| *b == 0)?..)?;
    let rest = rest.get(rest.iter().position(|b| *b != 0)?..)?;
    let end = rest.iter().position(|b| *b == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// procps `ps`: `btime` plus the start tick over `CLK_TCK`, and the task's `comm` with what C
/// locale cannot print as `?`.
#[cfg(target_os = "linux")]
pub(crate) fn read(pid: u32) -> Option<(i64, String)> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let open = stat.iter().position(|b| *b == b'(')?;
    let close = stat.iter().rposition(|b| *b == b')')?;
    let comm = stat
        .get(open + 1..close)?
        .iter()
        .map(|b| {
            if (0x20..0x7f).contains(b) {
                char::from(*b)
            } else {
                '?'
            }
        })
        .collect();
    let fields = std::str::from_utf8(stat.get(close + 2..)?).ok()?;
    let ticks: u64 = fields.split_ascii_whitespace().nth(19)?.parse().ok()?;
    // SAFETY: sysconf has no preconditions.
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|hz| *hz > 0)?;
    let btime: i64 = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    Some((btime + i64::try_from(ticks / hz).ok()?, comm))
}

/// The fields of `/proc/<pid>/stat` after the parenthesized `comm` (which may hold `)` and
/// spaces), starting with field 3, the state.
#[cfg(target_os = "linux")]
fn stat_fields(pid: &str) -> Option<String> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let close = stat.iter().rposition(|b| *b == b')')?;
    String::from_utf8(stat.get(close + 2..)?.to_vec()).ok()
}

/// Whether `pid` has exited and waits for its parent to reap it (`ps -o stat=` starts with Z).
/// Unreadable: [reaped].
#[cfg(target_os = "linux")]
pub(crate) fn zombie(pid: u32) -> Option<bool> {
    match stat_fields(&pid.to_string()) {
        Some(fields) => Some(fields.starts_with('Z')),
        None => reaped(pid),
    }
}

/// Resident memory (bytes) summed per process group, what procps `ps -A -o pgid=,rss=` adds up:
/// every process's `pgrp` (`/proc/<pid>/stat` field 5) and `VmRSS` (`/proc/<pid>/status`, the
/// exact sum procps reads; the `rss` field of `stat` is the kernel's approximate per-CPU count).
#[cfg(target_os = "linux")]
pub(crate) fn group_rss() -> Option<std::collections::HashMap<u32, u64>> {
    let mut totals = std::collections::HashMap::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        // A process that exits between the listing and the reads is left out, as `ps` does.
        let Some(pgid) = stat_fields(pid)
            .and_then(|fields| fields.split_ascii_whitespace().nth(2)?.parse::<u32>().ok())
            .filter(|pgid| *pgid != 0)
        else {
            continue;
        };
        // Kernel threads have no VmRSS line (ps prints 0 for them).
        let Some(rss_kib) = std::fs::read_to_string(format!("/proc/{pid}/status"))
            .ok()
            .and_then(|status| {
                let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
                line.trim()
                    .trim_end_matches("kB")
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
        else {
            continue;
        };
        let total: &mut u64 = totals.entry(pgid).or_default();
        *total = total.saturating_add(rss_kib.saturating_mul(1024));
    }
    Some(totals)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::host_process::process_identity;

    /// What `ps` prints for `pid`, as the identity was read before P4-B.
    fn ps_identity(pid: u32) -> Option<String> {
        let out = std::process::Command::new("ps")
            .args(["-o", "lstart=", "-o", "comm=", "-p", &pid.to_string()])
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .output()
            .ok()?;
        let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!line.is_empty()).then_some(line)
    }

    #[test]
    fn lstart_is_ps_lstart_in_utc() {
        assert_eq!(lstart_utc(0), "Thu Jan  1 00:00:00 1970");
        assert_eq!(lstart_utc(951_782_400), "Tue Feb 29 00:00:00 2000");
        assert_eq!(lstart_utc(1_796_786_510), "Wed Dec  9 03:21:50 2026");
        assert_eq!(lstart_utc(4_107_542_399), "Sun Feb 28 23:59:59 2100");
    }

    /// P4-B (c): the native identity is byte for byte what `ps` prints, for this process and for a
    /// child whose `argv[0]` is not its executable, and `None` once a child is gone.
    #[test]
    fn the_native_identity_is_what_ps_prints() {
        let me = std::process::id();
        assert_eq!(process_identity(me), ps_identity(me));
        assert!(process_identity(me).is_some());

        let mut command = std::process::Command::new("sleep");
        std::os::unix::process::CommandExt::arg0(&mut command, "p4b-renamed-argv0");
        let mut child = command.arg("30").spawn().expect("sleep");
        let pid = child.id();
        // Bounded wait for the child to run `sleep` (its argv[0] shows once it has exec'd).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let expected_comm = if cfg!(target_os = "macos") {
            "p4b-renamed-argv0"
        } else {
            "sleep"
        };
        while !process_identity(pid).is_some_and(|id| id.ends_with(expected_comm)) {
            assert!(
                std::time::Instant::now() < deadline,
                "the child never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let native = process_identity(pid);
        assert_eq!(native, ps_identity(pid));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(
            process_identity(pid),
            None,
            "a reaped child has no identity"
        );
        assert_eq!(ps_identity(pid), None);
    }

    /// P4-B (c): reading an identity starts no child. Every spawn in the host takes the process-wide
    /// spawn lock (goat2_engine_api::spawn_guard); with that lock held elsewhere, a `ps` read waits
    /// for it, the native read does not.
    #[test]
    fn reading_an_identity_never_waits_for_the_spawn_lock() {
        let read = with_spawn_lock_held(|| process_identity(std::process::id()));
        assert!(
            read.as_ref().is_ok_and(Option::is_some),
            "the identity read waited for the spawn lock (it spawned a child): {read:?}"
        );
    }

    /// P4-B follow-up: a liveness check of a live pid (the zombie probe) and an engine memory sample
    /// start no `ps` child either.
    #[test]
    fn liveness_checks_and_memory_samples_never_wait_for_the_spawn_lock() {
        let me = std::process::id();
        let gone = with_spawn_lock_held(move || crate::host_process::process_gone(me));
        assert_eq!(gone, Ok(Some(false)), "process_gone spawned a child");
        let sample = with_spawn_lock_held(crate::host_process::group_rss_snapshot);
        assert!(
            sample.as_ref().is_ok_and(Option::is_some),
            "group_rss_snapshot spawned a child: {sample:?}"
        );
    }

    /// The native group RSS is what `ps -A -o pgid=,rss=` adds up, for a child that leads its own
    /// process group and holds still (`sleep`).
    #[test]
    fn the_native_group_rss_is_what_ps_adds_up() {
        let mut command = std::process::Command::new("sleep");
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.arg("30").spawn().expect("sleep");
        let pgid = child.id();
        let ps_kib = || -> Option<u64> {
            let out = std::process::Command::new("ps")
                .args(["-A", "-o", "pgid=,rss="])
                .output()
                .ok()?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let rows: Vec<u64> = text
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    let group = fields.next()?.parse::<u32>().ok()?;
                    (group == pgid).then(|| fields.next()?.parse().ok())?
                })
                .collect();
            (!rows.is_empty()).then(|| rows.iter().sum())
        };
        // Bounded wait for the child to run `sleep` (its memory settles once it has exec'd).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let matched = loop {
            let native = crate::host_process::group_rss_snapshot()
                .and_then(|table| table.get(&pgid).copied());
            let ps = ps_kib();
            if native.is_some() && native.map(|bytes| bytes / 1024) == ps {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(
            matched,
            "native group RSS never matched ps for group {pgid}"
        );
    }

    /// Runs `read` on another thread while this one holds the process-wide spawn lock.
    fn with_spawn_lock_held<T: Send + 'static>(
        read: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, std::sync::mpsc::RecvTimeoutError> {
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            goat2_engine_api::spawn_guard::spawn_locked(|| {
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
            });
        });
        held_rx.recv().unwrap();
        let (read_tx, read_rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let _ = read_tx.send(read());
        });
        let read = read_rx.recv_timeout(std::time::Duration::from_secs(10));
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        reader.join().unwrap();
        read
    }
}
