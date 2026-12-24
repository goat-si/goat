//! Process ownership for Windows children which must exit when their owner disappears.

use std::os::windows::io::{AsRawHandle, OwnedHandle, RawHandle};

use crate::windows_process::Watch;

/// Keep the returned handle for the lifetime of the child. Callers set kill_on_drop
/// before spawning so assignment failure also terminates the new process.
pub fn own(child: &tokio::process::Child) -> std::io::Result<OwnedHandle> {
    let process = child
        .raw_handle()
        .ok_or_else(|| std::io::Error::other("child has no process handle"))?;
    own_process(process)
}

/// [own] for the live process handle of a child its caller keeps for the whole call.
fn own_process(process: RawHandle) -> std::io::Result<OwnedHandle> {
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    let job = new_kill_on_close_job()?;
    // SAFETY: the job is owned here and the caller keeps the process handle open.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(job)
}

/// A new unnamed job whose processes are killed when its last handle closes.
pub fn new_kill_on_close_job() -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // SAFETY: null security/name select an unnamed job with default security.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a new owned handle.
    let job = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw) };
    set_limit_flags(&job, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
    Ok(job)
}

/// Closes a job of [new_kill_on_close_job] and lets the processes still in it go on. When Windows
/// refuses to clear the limit, closing ends them: a job is never left open for them.
pub(crate) fn release(job: OwnedHandle) {
    let _ = set_limit_flags(&job, 0);
}

/// Watches on the processes in the job now. One that cannot be watched is left out.
pub(crate) fn watch_members(job: &OwnedHandle) -> Vec<Watch> {
    use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
    use windows_sys::Win32::System::JobObjects::{
        IsProcessInJob, JobObjectBasicProcessIdList, QueryInformationJobObject,
    };
    // JOBOBJECT_BASIC_PROCESS_ID_LIST: two u32 counts, assigned and listed, then the ids as usize.
    const COUNTS: usize = 8 / size_of::<usize>();
    let mut list = vec![0usize; COUNTS + 64];
    loop {
        // SAFETY: the buffer is writable for the size passed and aligned for the structure.
        let ok = unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                list.as_mut_ptr().cast(),
                size_of_val(list.as_slice()) as u32,
                std::ptr::null_mut(),
            )
        } != 0;
        if ok {
            break;
        }
        let more = std::io::Error::last_os_error().raw_os_error() == Some(ERROR_MORE_DATA as i32);
        if !more || list.len() > 1 << 16 {
            return Vec::new();
        }
        list = vec![0; list.len() * 2];
    }
    // SAFETY: the buffer starts with the two counts, which the call filled in.
    let listed = unsafe { *list.as_ptr().cast::<u32>().add(1) } as usize;
    list[COUNTS..]
        .iter()
        .take(listed)
        .filter_map(|pid| Watch::open(*pid as u32))
        .filter(|watch| {
            // The id may name another process by now: watch only what is in this job.
            let mut member = 0;
            // SAFETY: both handles are open and the answer is writable.
            let asked = unsafe { IsProcessInJob(watch.raw(), job.as_raw_handle(), &mut member) };
            asked != 0 && member != 0
        })
        .collect()
}

fn set_limit_flags(job: &OwnedHandle, flags: u32) -> std::io::Result<()> {
    use windows_sys::Win32::System::JobObjects::{
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    // SAFETY: plain data, for which all zeroes means no limits.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = flags;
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
    Ok(())
}

/// The primary thread is still suspended by CreateProcess. Resume it only after assigning
/// the job. On any error the job and kill-on-drop child unwind together.
pub(crate) fn own_before_resume(child: &tokio::process::Child) -> std::io::Result<OwnedHandle> {
    let job = own(child)?;
    resume_suspended(child)?;
    Ok(job)
}

/// [own_before_resume] for a std child, which its caller must end on an error: std has no
/// kill-on-drop.
pub(crate) fn own_std_before_resume(child: &std::process::Child) -> std::io::Result<OwnedHandle> {
    let job = own_process(child.as_raw_handle())?;
    resume(child.as_raw_handle(), child.id())?;
    Ok(job)
}

/// Resume the primary thread of a child started with `CREATE_SUSPENDED`, once the caller has
/// put it in its job (a caller with its own job type, such as the cua-driver lifecycle, assigns
/// first and then calls this, so nothing the child starts can escape the job).
pub fn resume_suspended(child: &tokio::process::Child) -> std::io::Result<()> {
    let exited = || std::io::Error::other("child exited before resume");
    let pid = child.id().ok_or_else(exited)?;
    resume(child.raw_handle().ok_or_else(exited)?, pid)
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// Resumes every thread of a process. Not in the Win32 headers, but exported by every Windows
    /// since XP, and one system call where the documented way walks every thread of the machine.
    fn NtResumeProcess(process: RawHandle) -> i32;
}

/// Resumes a process that has only its suspended primary thread. The snapshot costs about 30 ms of
/// CPU on a desktop with 6,000 threads, more than a whole short git call, so it is only the fallback.
fn resume(process: RawHandle, pid: u32) -> std::io::Result<()> {
    // SAFETY: the caller's child keeps this handle, with full access, open for the call.
    if unsafe { NtResumeProcess(process) } >= 0 {
        return Ok(());
    }
    resume_primary_thread(pid)
}

fn resume_primary_thread(pid: u32) -> std::io::Result<()> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
        THREAD_SUSPEND_RESUME,
    };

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
