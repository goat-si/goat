//! [crate::host_process::process_identity] from the kernel (P4-B): start time (seconds since the
//! epoch) and `comm` as `ps -o lstart= -o comm=` prints them, without starting `ps`.

/// `ps` lstart in locale C and UTC: `%a %b %e %H:%M:%S %Y`.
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
    // SAFETY: proc_bsdinfo is plain old data; all zeroes is a valid value.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: proc_pidinfo writes at most `size` bytes into `info`.
    let read =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if read != size {
        return None;
    }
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

#[cfg(test)]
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
            let _ = read_tx.send(process_identity(std::process::id()));
        });
        let read = read_rx.recv_timeout(std::time::Duration::from_secs(10));
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        reader.join().unwrap();
        assert!(
            read.as_ref().is_ok_and(Option::is_some),
            "the identity read waited for the spawn lock (it spawned a child): {read:?}"
        );
    }
}
