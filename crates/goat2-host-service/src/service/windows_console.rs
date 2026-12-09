//! The console of a `goat2-host` that Task Scheduler starts: older Windows versions ignore the detached
//! console-allocation manifest, so the service and one-shot tasks leave the console they were given.
use std::fs::OpenOptions;
use std::io;
use std::os::windows::io::{AsRawHandle, IntoRawHandle};
use std::path::Path;
use windows_sys::Win32::System::Console::{
    FreeConsole, GetConsoleProcessList, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    SetStdHandle,
};

pub fn detach_private_console() -> io::Result<()> {
    let mut pids = [0; 2];
    // SAFETY: the buffer holds two DWORDs. No attached console returns zero.
    if unsafe { GetConsoleProcessList(pids.as_mut_ptr(), 2) } != 1 || pids[0] != std::process::id()
    {
        return Ok(());
    }
    let nul = OpenOptions::new().read(true).write(true).open("NUL")?;
    // SAFETY: called before starting the service runtime. The handle outlives all stdio users.
    unsafe {
        if FreeConsole() == 0 {
            return Err(io::Error::last_os_error());
        }
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            if SetStdHandle(id, nul.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    let _ = nul.into_raw_handle();
    Ok(())
}

/// `goat2-host --detached-log <file>`: a one-shot scheduled task inherits no handles, so the process
/// it runs leaves any private console and appends its stdout and stderr to `log` (stdin reads NUL).
/// Rust's stdio and every child started with inherited stdio read the standard handles at use.
pub fn redirect_to_log(log: &Path) -> io::Result<()> {
    // Opened first, while the console still shows an error (#4763): after FreeConsole a failed
    // open would be reported to nowhere.
    let file = OpenOptions::new().create(true).append(true).open(log)?;
    let nul = OpenOptions::new().read(true).open("NUL")?;
    detach_private_console()?;
    // SAFETY: called before any other thread or runtime starts. Both handles outlive all stdio users.
    unsafe {
        for (id, handle) in [
            (STD_INPUT_HANDLE, nul.as_raw_handle()),
            (STD_OUTPUT_HANDLE, file.as_raw_handle()),
            (STD_ERROR_HANDLE, file.as_raw_handle()),
        ] {
            if SetStdHandle(id, handle) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    let _ = file.into_raw_handle();
    let _ = nul.into_raw_handle();
    Ok(())
}
