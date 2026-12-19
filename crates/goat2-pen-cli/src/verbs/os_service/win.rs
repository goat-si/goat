//! The Windows-only parts of the logon task's supervisor and of the detached start (pen/internal/cli/console_windows.go,
//! proc_windows.go). These are the only FFI calls of the service code; every other OS gets the no-ops Go has.

/// `detachConsole`: closes the console window Windows opened for this process when nobody else shares it (Task Scheduler
/// starting a console program). A console a person started pen from has its shell attached too and stays.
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

/// `killChildrenWithMe`: puts this process in a job that kills every process in it when its last handle closes, which is
/// when this process ends, so a daemon the supervisor started dies with it (schtasks /End) and goat2-pen down cannot
/// leave one behind. The handle is not inherited and stays open for this process's lifetime.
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

/// The creation flags of a detached daemon on Windows (`startDetachedCmd`): no console, a process group of its own, and out
/// of the caller's job when the job allows it (the retry without breakaway is the caller's, on ERROR_ACCESS_DENIED).
#[cfg(windows)]
pub(super) const DETACHED: u32 = windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
#[cfg(windows)]
pub(super) const BREAKAWAY: u32 = windows_sys::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB;
