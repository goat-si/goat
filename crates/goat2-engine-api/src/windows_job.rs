//! Process ownership for Windows children which must exit when their owner disappears.

use std::os::windows::io::{AsRawHandle, OwnedHandle};

/// Keep the returned handle for the lifetime of the child. Callers set kill_on_drop
/// before spawning so assignment failure also terminates the new process.
pub fn own(child: &tokio::process::Child) -> std::io::Result<OwnedHandle> {
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    let job = windows_job()?;
    let process = child
        .raw_handle()
        .ok_or_else(|| std::io::Error::other("child has no process handle"))?;
    // SAFETY: both handles are live and owned for the duration of this call.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(job)
}

fn windows_job() -> std::io::Result<std::os::windows::io::OwnedHandle> {
    new_kill_on_close_job()
}

/// A new unnamed job whose processes are killed when its last handle closes.
pub fn new_kill_on_close_job() -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    // SAFETY: null security/name select an unnamed job with default security.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a new owned handle.
    let job = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw) };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: limits points to the correctly sized job information structure.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(job)
}

/// The primary thread is still suspended by CreateProcess. Take a thread snapshot only
/// after assigning the job. On any error the job and kill-on-drop child unwind together.
pub(crate) fn own_before_resume(child: &tokio::process::Child) -> std::io::Result<OwnedHandle> {
    let job = own(child)?;
    resume_suspended(child)?;
    Ok(job)
}

/// Resume the primary thread of a child started with `CREATE_SUSPENDED`, once the caller has
/// put it in its job (a caller with its own job type, such as the cua-driver lifecycle, assigns
/// first and then calls this, so nothing the child starts can escape the job).
pub fn resume_suspended(child: &tokio::process::Child) -> std::io::Result<()> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
        THREAD_SUSPEND_RESUME,
    };

    let pid = child
        .id()
        .ok_or_else(|| std::io::Error::other("child exited before resume"))?;
    // SAFETY: the snapshot has no input buffers. Only read entries owned by this live process.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: verify the opened handle still belongs to this process before resuming.
            let raw = unsafe {
                OpenThread(
                    THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
                    0,
                    entry.th32ThreadID,
                )
            };
            if raw.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
            if unsafe { GetProcessIdOfThread(thread.as_raw_handle()) } != pid {
                return Err(std::io::Error::other(
                    "suspended child thread identity changed",
                ));
            }
            match unsafe { ResumeThread(thread.as_raw_handle()) } {
                1 => return Ok(()),
                u32::MAX => return Err(std::io::Error::last_os_error()),
                _ => {
                    return Err(std::io::Error::other(
                        "unexpected child thread suspend count",
                    ));
                }
            }
        }
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Err(std::io::Error::other("suspended child thread missing"))
    } else {
        Err(error)
    }
}
