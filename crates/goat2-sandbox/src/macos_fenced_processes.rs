//! Which processes run behind the Vault fence, asked from the kernel (macOS).
//!
//! A program that an agent leaves running keeps its profile, whoever its parent is. So the kernel knows it when no list of
//! GOAT does, also after the host has started again. Each fence profile denies the lookup of a service that does not exist
//! ([FENCE_MARKER]). A process that may look up other names and not this one is behind the fence of a GOAT.

use std::collections::BTreeSet;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::macos_vault_fence::FENCE_MARKER;

/// A name that no fence denies. Other sandboxes deny both.
const OTHER_NAME: &CStr = c"si.goat.vault-fence.other";

/// Looks at all processes before the answer is that it cannot be told.
const TRIES: usize = 20;
/// How often one file is asked about. See [FencedProcess::may].
const ROUNDS: usize = 3;

/// Parents followed for one process.
const MAX_DEPTH: usize = 256;

// From <sandbox/private.h>, unchanged since macOS 10.7.
const FILTER_PATH: c_int = 1;
const FILTER_GLOBAL_NAME: c_int = 2;
const NOFOLLOW: c_int = 0x1000_0000;
const NO_REPORT: c_int = 0x4000_0000;
/// From <sys/proc_info.h>.
const PROC_UID_ONLY: u32 = 4;

type Check = unsafe extern "C" fn(libc::pid_t, *const c_char, c_int, ...) -> c_int;

/// The kernel gave no answer that can be relied on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("macOS did not say which programs run behind the Vault fence")]
pub struct Unanswered;

/// A process of this user behind the fence of a GOAT.
#[derive(Clone, Copy)]
pub struct FencedProcess {
    pid: libc::pid_t,
    check: Check,
}

impl std::fmt::Debug for FencedProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FencedProcess").field(&self.pid).finish()
    }
}

fn check() -> Result<Check, Unanswered> {
    // SAFETY: the name ends with a zero byte. The function belongs to the system library that every process has loaded.
    let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sandbox_check".as_ptr()) };
    if found.is_null() {
        return Err(Unanswered);
    }
    // SAFETY: the function has had this form since it exists.
    Ok(unsafe { std::mem::transmute::<*mut c_void, Check>(found) })
}

/// All processes of this user that run behind the fence of a GOAT, of this host or another one.
pub fn fenced_processes() -> Result<Vec<FencedProcess>, Unanswered> {
    let check = check()?;
    let marker = CString::new(FENCE_MARKER).map_err(|_| Unanswered)?;
    // A process that ends while this looks may have left a child that is not on the list. So look again until no process on
    // the list has ended that was still there the time before.
    let mut ended_before = BTreeSet::new();
    for _ in 0..TRIES {
        let mut found = Vec::new();
        let mut ended = BTreeSet::new();
        for pid in processes_of_this_user()? {
            let denies = |name: &CStr| {
                // SAFETY: both strings end with a zero byte and outlive the call, and this filter takes one string.
                unsafe {
                    check(
                        pid,
                        c"mach-lookup".as_ptr(),
                        FILTER_GLOBAL_NAME | NO_REPORT,
                        name.as_ptr(),
                    ) != 0
                }
            };
            if !denies(&marker) {
                continue;
            }
            if !denies(OTHER_NAME) {
                found.push(FencedProcess { pid, check });
            } else if parent_of(pid).is_none() {
                // Everything is denied to one that has ended.
                ended.insert(pid);
            }
        }
        if ended.is_subset(&ended_before) {
            return Ok(found);
        }
        ended_before = ended;
    }
    Err(Unanswered)
}

fn processes_of_this_user() -> Result<Vec<libc::pid_t>, Unanswered> {
    // SAFETY: infallible query.
    let user = unsafe { libc::geteuid() };
    let size = std::mem::size_of::<libc::pid_t>();
    // SAFETY: without a buffer the call only says how much room it needs.
    let needed = unsafe { libc::proc_listpids(PROC_UID_ONLY, user, std::ptr::null_mut(), 0) };
    let mut room = usize::try_from(needed).map_err(|_| Unanswered)? / size + 64;
    for _ in 0..TRIES {
        let mut pids: Vec<libc::pid_t> = vec![0; room];
        let bytes = c_int::try_from(room * size).map_err(|_| Unanswered)?;
        // SAFETY: the buffer has exactly this many bytes.
        let written =
            unsafe { libc::proc_listpids(PROC_UID_ONLY, user, pids.as_mut_ptr().cast(), bytes) };
        let count = usize::try_from(written).map_err(|_| Unanswered)? / size;
        if count == 0 {
            return Err(Unanswered);
        }
        // A full buffer may have left some out.
        if count < room {
            pids.truncate(count);
            pids.retain(|pid| *pid > 0);
            return Ok(pids);
        }
        room *= 2;
    }
    Err(Unanswered)
}

/// The process that started this one, while it still runs. None for one that ended and that nobody has looked after.
fn parent_of(pid: libc::pid_t) -> Option<libc::pid_t> {
    // SAFETY: the structure is plain numbers, for which zeros are valid.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as c_int;
    // SAFETY: the buffer has exactly this many bytes.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            std::ptr::from_mut(&mut info).cast(),
            size,
        )
    };
    (written == size && info.pbi_status != libc::SZOMB)
        .then(|| libc::pid_t::try_from(info.pbi_ppid).ok())
        .flatten()
}

impl FencedProcess {
    pub fn pid(&self) -> libc::pid_t {
        self.pid
    }

    /// Whether this process started it, or something that this process started did. One whose parent has ended is not.
    pub fn is_from_here(&self) -> bool {
        // SAFETY: infallible query.
        let own = unsafe { libc::getpid() };
        std::iter::successors(Some(self.pid), |pid| parent_of(*pid))
            .take(MAX_DEPTH)
            .any(|pid| pid == own)
    }

    /// Whether its fence lets it write to what is at `path`. A link is not followed.
    pub fn may_write(&self, path: &Path) -> bool {
        self.may(c"file-write-data", path)
    }

    /// Whether its fence lets it take the name `path` away.
    pub fn may_replace(&self, path: &Path) -> bool {
        self.may(c"file-write-unlink", path)
    }

    /// The kernel says "denied" as well when nothing is at `path`, so this process, which no fence holds back, asks for
    /// itself before and after. More than one round, because the other process could take the name away for a moment.
    fn may(&self, operation: &CStr, path: &Path) -> bool {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return true;
        };
        let denied = |pid: libc::pid_t| {
            // SAFETY: both strings end with a zero byte and outlive the call, and this filter takes one string.
            unsafe {
                (self.check)(
                    pid,
                    operation.as_ptr(),
                    FILTER_PATH | NOFOLLOW | NO_REPORT,
                    path.as_ptr(),
                ) != 0
            }
        };
        // SAFETY: infallible query.
        let own = unsafe { libc::getpid() };
        (0..ROUNDS).any(|_| denied(own) || !denied(self.pid) || denied(own))
    }
}
