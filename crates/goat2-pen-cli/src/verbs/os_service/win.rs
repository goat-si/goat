//! Windows console and job control for supervised and detached starts.

/// Detach only from a private console. An interactive console still has the shell attached.
#[cfg(windows)]
pub(super) fn detach_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pids = [0u32; 2];
    // SAFETY: pids is a valid buffer of the length passed for the call's duration; FreeConsole takes no arguments.
    unsafe {
        if GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) == 1 {
            FreeConsole();
        }
    }
}

#[cfg(not(windows))]
pub(super) fn detach_console() {}

/// Keep the non-inherited job handle open until supervisor exit so /End also kills the daemon.
#[cfg(windows)]
pub(super) fn kill_children_with_me() -> Result<(), String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let last = || std::io::Error::last_os_error().to_string();
    // SAFETY: plain Win32 calls; info outlives SetInformationJobObject, which reads exactly its size, and the job
    // handle is closed on every failure and otherwise kept for the life of the process on purpose.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(last());
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size,
        );
        if set == 0 {
            let e = last();
            CloseHandle(job);
            return Err(e);
        }
        if AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
            let e = last();
            CloseHandle(job);
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn kill_children_with_me() -> Result<(), String> {
    Ok(())
}

/// Request a windowless process group. Retry without job breakaway on ERROR_ACCESS_DENIED.
#[cfg(windows)]
pub(super) const DETACHED: u32 = windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
#[cfg(windows)]
pub(super) const BREAKAWAY: u32 = windows_sys::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB;
