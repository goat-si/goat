//! Older Windows versions ignore the detached console-allocation manifest.
use std::fs::OpenOptions;
use std::io;
use std::os::windows::io::{AsRawHandle, IntoRawHandle};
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
