//! Keeping the vault's keys out of core dumps, debuggers and swap.
//!
//! [harden_process] runs once per process, when the first vault key is loaded. A step the system
//! refuses is logged and reported and does not stop the host. In a release build on macOS a
//! process that is already being debugged at that moment ends: that is what `PT_DENY_ATTACH` does.
//!
//! What a child inherits: the core dump limit is only the soft one, so a shell can raise it again,
//! and `exec` resets Linux's dumpable flag.

use zeroize::Zeroize;

/// What [harden_process] achieved. `None` means the step does not exist on this system or build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardeningReport {
    pub core_dumps_disabled: Option<bool>,
    pub not_dumpable: Option<bool>,
    pub debugger_denied: Option<bool>,
}

/// Turns off core dumps, reading this process's memory from `/proc` (Linux) and attaching a
/// debugger (macOS release builds). Later calls return the first report.
pub fn harden_process() -> HardeningReport {
    static REPORT: std::sync::OnceLock<HardeningReport> = std::sync::OnceLock::new();
    *REPORT.get_or_init(|| {
        let report = HardeningReport {
            core_dumps_disabled: disable_core_dumps(),
            not_dumpable: set_not_dumpable(),
            debugger_denied: deny_debugger(),
        };
        if [
            report.core_dumps_disabled,
            report.not_dumpable,
            report.debugger_denied,
        ]
        .contains(&Some(false))
        {
            tracing::warn!(?report, "a process memory protection could not be applied");
        }
        report
    })
}

#[cfg(unix)]
fn disable_core_dumps() -> Option<bool> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a live, writable rlimit for both calls.
    let done = unsafe {
        if libc::getrlimit(libc::RLIMIT_CORE, &mut limit) != 0 {
            return Some(false);
        }
        limit.rlim_cur = 0;
        libc::setrlimit(libc::RLIMIT_CORE, &limit) == 0
    };
    Some(done)
}

#[cfg(not(unix))]
fn disable_core_dumps() -> Option<bool> {
    None
}

#[cfg(target_os = "linux")]
fn set_not_dumpable() -> Option<bool> {
    // SAFETY: PR_SET_DUMPABLE takes one integer and touches no memory of ours.
    Some(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } == 0)
}

#[cfg(not(target_os = "linux"))]
fn set_not_dumpable() -> Option<bool> {
    None
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn deny_debugger() -> Option<bool> {
    // SAFETY: PT_DENY_ATTACH ignores the pid, address and data arguments.
    Some(unsafe { libc::ptrace(libc::PT_DENY_ATTACH, 0, std::ptr::null_mut(), 0) } == 0)
}

#[cfg(not(all(target_os = "macos", not(debug_assertions))))]
fn deny_debugger() -> Option<bool> {
    None
}

/// 32 key bytes in memory pages of their own: locked out of swap, left out of core dumps on Linux,
/// and wiped before they are released. Own pages matter because locking works on whole pages, so
/// releasing one key must not unlock another.
pub(crate) struct LockedKey {
    #[cfg(unix)]
    page: std::ptr::NonNull<[u8; 32]>,
    #[cfg(unix)]
    len: usize,
    #[cfg(not(unix))]
    bytes: Box<[u8; 32]>,
}

// SAFETY: the pages belong to this value alone and are only written in `new` and `drop`.
#[cfg(unix)]
unsafe impl Send for LockedKey {}
// SAFETY: as above; shared access only reads.
#[cfg(unix)]
unsafe impl Sync for LockedKey {}

impl LockedKey {
    /// Moves `source` into locked memory and wipes it. `None` when the system has no page to give.
    #[cfg(unix)]
    pub(crate) fn new(source: &mut [u8; 32]) -> Option<Self> {
        // SAFETY: sysconf reads a constant. The mapping is private, anonymous and at least one
        // page long, so it holds 32 bytes at its (page aligned) start; it stays mapped until drop.
        let key = unsafe {
            let len = usize::try_from(libc::sysconf(libc::_SC_PAGESIZE)).ok()?;
            let page = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            if page == libc::MAP_FAILED {
                source.zeroize();
                return None;
            }
            if libc::mlock(page, len) != 0 {
                // A low RLIMIT_MEMLOCK (containers): the key still works, it may reach swap.
                tracing::warn!("a vault key could not be locked in memory");
            }
            #[cfg(target_os = "linux")]
            libc::madvise(page, len, libc::MADV_DONTDUMP);
            let page = std::ptr::NonNull::new(page.cast::<[u8; 32]>())?;
            page.as_ptr().write(*source);
            Self { page, len }
        };
        source.zeroize();
        Some(key)
    }

    #[cfg(not(unix))]
    pub(crate) fn new(source: &mut [u8; 32]) -> Option<Self> {
        let bytes = Box::new(*source);
        source.zeroize();
        Some(Self { bytes })
    }

    pub(crate) fn bytes(&self) -> &[u8; 32] {
        #[cfg(unix)]
        // SAFETY: the page is mapped, initialized in `new` and never written until drop.
        unsafe {
            self.page.as_ref()
        }
        #[cfg(not(unix))]
        &self.bytes
    }
}

impl Drop for LockedKey {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: this value owns the mapping; nothing borrows it any more. munmap also unlocks.
        unsafe {
            self.page.as_mut().zeroize();
            libc::munmap(self.page.as_ptr().cast(), self.len);
        }
        #[cfg(not(unix))]
        self.bytes.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_key_keeps_its_bytes_and_wipes_the_source() {
        let mut source = [7u8; 32];
        let key = LockedKey::new(&mut source).unwrap();
        assert_eq!(source, [0u8; 32]);
        assert_eq!(key.bytes(), &[7u8; 32]);
    }

    #[cfg(unix)]
    #[test]
    fn hardening_turns_off_core_dumps_and_leaves_the_host_able_to_work() {
        let report = harden_process();
        assert_eq!(report.core_dumps_disabled, Some(true));
        let mut limit = libc::rlimit {
            rlim_cur: 1,
            rlim_max: 1,
        };
        // SAFETY: `limit` is a live, writable rlimit.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut limit) }, 0);
        assert_eq!(limit.rlim_cur, 0);
        assert_eq!(harden_process(), report, "one run per process");

        let out = std::process::Command::new("/bin/sh")
            .args(["-c", "echo ok"])
            .output()
            .unwrap();
        assert_eq!(out.stdout, b"ok\n");
    }

    // What the host reads from /proc must keep working: its own entries, and its children's, whose
    // dumpable flag exec resets.
    #[cfg(target_os = "linux")]
    #[test]
    fn proc_entries_the_host_reads_stay_readable() {
        assert_eq!(harden_process().not_dumpable, Some(true));
        let file = std::fs::File::open("/proc/self/exe").unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        assert!(std::fs::read_link(format!("/proc/self/fd/{fd}")).is_ok());
        assert!(std::fs::read_dir("/proc/self/fd").unwrap().count() > 0);
        assert!(std::fs::read_to_string("/proc/self/cgroup").is_ok());
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        // Until exec has run, the child is still a copy of this process.
        let mut readable = false;
        for _ in 0..500 {
            readable = std::fs::read_link(format!("/proc/{}/cwd", child.id())).is_ok();
            if readable {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        assert!(readable);
    }
}
