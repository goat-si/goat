//! A process this host holds no handle to (left behind by a previous host): read its identity and
//! end it only while it is still that process. Every check and the termination run on one process
//! handle, so a pid reused by another process in between is never terminated.

use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess,
};

const STILL_ACTIVE: u32 = 259;
/// 100 ns intervals between 1601-01-01 (FILETIME) and 1970-01-01.
const UNIX_EPOCH_FILETIME: u64 = 116_444_736_000_000_000;

/// What identifies a running process: its executable and when it was created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub image: PathBuf,
    pub created_unix_ms: u64,
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: an open handle this struct owns.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn open(pid: u32, access: u32) -> Option<Handle> {
    if pid == 0 {
        return None;
    }
    // SAFETY: plain call; a null result means no access or no such process.
    let raw = unsafe { OpenProcess(access, 0, pid) };
    (!raw.is_null()).then_some(Handle(raw))
}

fn running(handle: &Handle) -> bool {
    let mut code = 0u32;
    // SAFETY: the handle is open with query access.
    unsafe { GetExitCodeProcess(handle.0, &mut code) != 0 && code == STILL_ACTIVE }
}

fn identity_of(handle: &Handle) -> Option<ProcessIdentity> {
    let mut buffer = vec![0u16; 32_768];
    let mut len = buffer.len() as u32;
    // SAFETY: the buffer holds len UTF-16 units; the call writes at most that many.
    if unsafe {
        QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len)
    } == 0
    {
        return None;
    }
    buffer.truncate(len as usize);
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the handle is open with query access; the four outputs are valid FILETIMEs.
    if unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) } == 0
    {
        return None;
    }
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    Some(ProcessIdentity {
        image: PathBuf::from(std::ffi::OsString::from_wide(&buffer)),
        created_unix_ms: ticks.saturating_sub(UNIX_EPOCH_FILETIME) / 10_000,
    })
}

/// Whether `pid` names a running process this user can query.
pub fn is_alive(pid: u32) -> bool {
    open(pid, PROCESS_QUERY_LIMITED_INFORMATION).is_some_and(|handle| running(&handle))
}

/// The identity of the running process `pid`, if it can be read.
pub fn identity(pid: u32) -> Option<ProcessIdentity> {
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    running(&handle).then(|| identity_of(&handle)).flatten()
}

/// Terminates `pid` only if it still runs and `matches` its identity, all on one handle.
/// True when it was terminated.
pub fn terminate_if(pid: u32, matches: impl FnOnce(&ProcessIdentity) -> bool) -> bool {
    let Some(handle) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE) else {
        return false;
    };
    if !running(&handle) || !identity_of(&handle).is_some_and(|id| matches(&id)) {
        return false;
    }
    // SAFETY: the handle is open with terminate access and still names the matched process.
    unsafe { TerminateProcess(handle.0, 1) != 0 }
}
