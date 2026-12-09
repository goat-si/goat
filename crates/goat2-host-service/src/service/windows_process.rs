//! Another process's executable and liveness through Win32 (#4763), in place of PowerShell
//! `(Get-Process -Id N).Path` and `Get-CimInstance Win32_Process`: those printed through the console's
//! OEM code page (a non-ASCII path came back undecodable), started a cold PowerShell on every poll,
//! and `Get-Process` needs a handle a standard token cannot open on an elevated host, so an unelevated
//! updater read an empty path. PROCESS_QUERY_LIMITED_INFORMATION is granted across that boundary.

use std::path::PathBuf;

/// ERROR_INVALID_PARAMETER: what OpenProcess answers for a pid no process has.
pub const ERROR_INVALID_PARAMETER: i32 = 87;
/// STILL_ACTIVE: the exit code of a process that has not ended.
pub const STILL_ACTIVE: u32 = 259;

/// Whether the process ended, from what OpenProcess and GetExitCodeProcess answered: no such pid
/// (os error 87) has ended; any other open failure (access denied among them) is unknown and an
/// error; an open process has ended unless its exit code is STILL_ACTIVE (a process that ended
/// with 259 reads as running, which only makes the caller wait longer). Pure, tested on every OS.
pub fn exited_from(opened: Result<u32, i32>) -> Result<bool, String> {
    match opened {
        Ok(code) => Ok(code != STILL_ACTIVE),
        Err(ERROR_INVALID_PARAMETER) => Ok(true),
        Err(code) => Err(format!(
            "cannot inspect old process existence (os error {code})"
        )),
    }
}

/// The full path of the executable `pid` runs.
pub fn executable(pid: u32) -> Result<PathBuf, String> {
    imp::executable(pid).map_err(|e| format!("cannot inspect running task executable: {e}"))
}

/// Whether `pid` has ended (see [exited_from]).
pub fn exited(pid: u32) -> Result<bool, String> {
    exited_from(imp::exit_code(pid))
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use std::path::PathBuf;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    fn open(pid: u32) -> io::Result<OwnedHandle> {
        // SAFETY: plain call; a null result is an error, any other result a handle we own.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a valid process handle that nothing else owns; OwnedHandle closes it.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    pub fn executable(pid: u32) -> io::Result<PathBuf> {
        let handle = open(pid)?;
        let mut buffer = vec![0u16; 32 * 1024];
        let mut len = buffer.len() as u32;
        // SAFETY: the buffer is writable for `len` UTF-16 units; the handle is open.
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle.as_raw_handle(),
                PROCESS_NAME_WIN32,
                buffer.as_mut_ptr(),
                &mut len,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if len == 0 {
            return Err(io::Error::other("empty executable path"));
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(
            &buffer[..len as usize],
        )))
    }

    pub fn exit_code(pid: u32) -> Result<u32, i32> {
        let handle = open(pid).map_err(|e| e.raw_os_error().unwrap_or(-1))?;
        let mut code = 0u32;
        // SAFETY: `code` is writable; the handle is open.
        if unsafe { GetExitCodeProcess(handle.as_raw_handle(), &mut code) } == 0 {
            return Err(io::Error::last_os_error().raw_os_error().unwrap_or(-1));
        }
        Ok(code)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::PathBuf;

    pub fn executable(_: u32) -> std::io::Result<PathBuf> {
        Err(std::io::Error::other(
            "Windows processes are read on Windows only",
        ))
    }
    pub fn exit_code(_: u32) -> Result<u32, i32> {
        Err(-1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_pid_or_a_final_exit_code_means_exited() {
        assert_eq!(exited_from(Err(ERROR_INVALID_PARAMETER)), Ok(true));
        assert_eq!(exited_from(Ok(0)), Ok(true));
        assert_eq!(exited_from(Ok(1)), Ok(true));
        assert_eq!(exited_from(Ok(STILL_ACTIVE)), Ok(false));
        // Access denied (5) and anything else stay unknown.
        assert!(exited_from(Err(5)).is_err());
        assert!(exited_from(Err(-1)).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn reads_this_process_and_a_child_that_ended() {
        let exe = executable(std::process::id()).unwrap();
        assert_eq!(
            std::fs::canonicalize(exe).unwrap(),
            std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap()
        );
        assert_eq!(exited(std::process::id()), Ok(false));
        let mut child =
            std::process::Command::new(crate::windows_system::system_tool("schtasks.exe"))
                .arg("/?")
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
        let pid = child.id();
        // The handle in `child` keeps the ended process object, so its pid is not reused yet.
        child.wait().unwrap();
        assert_eq!(exited(pid), Ok(true));
    }
}
