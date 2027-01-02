use std::ffi::c_void;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Handle = *mut c_void;

const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION_CLASS: u32 = 1;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
const PROCESS_TERMINATE: u32 = 0x0001;
const PROCESS_SET_QUOTA: u32 = 0x0100;
const SYNCHRONIZE: u32 = 0x0010_0000;
const WAIT_OBJECT_0: u32 = 0;

#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[repr(C)]
#[derive(Default)]
struct JobObjectBasicAccountingInformation {
    total_user_time: i64,
    total_kernel_time: i64,
    this_period_total_user_time: i64,
    this_period_total_kernel_time: i64,
    total_page_fault_count: u32,
    total_processes: u32,
    active_processes: u32,
    total_terminated_processes: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(lp_job_attributes: *mut c_void, lp_name: *const u16) -> Handle;
    fn SetInformationJobObject(
        h_job: Handle,
        job_object_information_class: u32,
        lp_job_object_information: *const c_void,
        cb_job_object_information_length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(h_job: Handle, h_process: Handle) -> i32;
    fn QueryInformationJobObject(
        h_job: Handle,
        job_object_information_class: u32,
        lp_job_object_information: *mut c_void,
        cb_job_object_information_length: u32,
        lp_return_length: *mut u32,
    ) -> i32;
    fn TerminateJobObject(h_job: Handle, u_exit_code: u32) -> i32;
    fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: u32) -> u32;
    fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> Handle;
    fn GetCurrentProcess() -> Handle;
    fn DuplicateHandle(
        h_source_process_handle: Handle,
        h_source_handle: Handle,
        h_target_process_handle: Handle,
        lp_target_handle: *mut Handle,
        dw_desired_access: u32,
        b_inherit_handle: i32,
        dw_options: u32,
    ) -> i32;
    fn CloseHandle(h_object: Handle) -> i32;
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// Resumes every thread of a process in one kernel call, avoiding a full-system
    /// `CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)` walk (~30 ms CPU on busy Windows hosts).
    fn NtResumeProcess(process: Handle) -> i32;
}

struct OwnedWinHandle(Handle);

// SAFETY: Windows kernel process and job handles are process-global and thread-safe.
unsafe impl Send for OwnedWinHandle {}
unsafe impl Sync for OwnedWinHandle {}

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a live kernel handle uniquely owned by this guard.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn create_kill_on_close_job() -> io::Result<OwnedWinHandle> {
    // SAFETY: anonymous Job Object with default security attributes.
    let raw = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = OwnedWinHandle(raw);
    let mut info: JobObjectExtendedLimitInformation = unsafe { std::mem::zeroed() };
    info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `job.0` is an open Job Object and `info` has exact Win32 ABI size.
    let ok = unsafe {
        SetInformationJobObject(
            job.0,
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
            (&info as *const JobObjectExtendedLimitInformation).cast::<c_void>(),
            std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

pub(super) struct WinChildLifecycle {
    job: OwnedWinHandle,
    process: OwnedWinHandle,
    liveness_stdin: Arc<Mutex<Option<tokio::process::ChildStdin>>>,
    endpoint: Option<String>,
}

impl WinChildLifecycle {
    pub(super) fn attach_raw_handle(
        raw_process: Handle,
        liveness_stdin: Arc<Mutex<Option<tokio::process::ChildStdin>>>,
        endpoint: Option<String>,
    ) -> io::Result<Arc<Self>> {
        if raw_process.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "null Windows process handle",
            ));
        }
        let mut dup: Handle = std::ptr::null_mut();
        // SAFETY: duplicates our child process handle in the current process.
        let ok = unsafe {
            let current = GetCurrentProcess();
            DuplicateHandle(
                current,
                raw_process,
                current,
                &mut dup,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 || dup.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedWinHandle(dup);
        let job = create_kill_on_close_job()?;
        // SAFETY: `job.0` and `process.0` are valid owned kernel handles.
        if unsafe { AssignProcessToJobObject(job.0, process.0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Arc::new(Self {
            job,
            process,
            liveness_stdin,
            endpoint,
        }))
    }

    pub(super) fn attach_pid(
        pid: u32,
        liveness_stdin: Arc<Mutex<Option<tokio::process::ChildStdin>>>,
        endpoint: Option<String>,
    ) -> io::Result<Arc<Self>> {
        // SAFETY: opens our own direct child process for job assignment and exit-code polling.
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION
                    | PROCESS_SUSPEND_RESUME
                    | PROCESS_TERMINATE
                    | PROCESS_SET_QUOTA
                    | SYNCHRONIZE,
                0,
                pid,
            )
        };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedWinHandle(raw);
        let job = create_kill_on_close_job()?;
        // SAFETY: `job.0` and `process.0` are valid owned kernel handles.
        if unsafe { AssignProcessToJobObject(job.0, process.0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Arc::new(Self {
            job,
            process,
            liveness_stdin,
            endpoint,
        }))
    }

    /// True while the driver process itself has not exited. Reads the process object's signal
    /// state: an exit code of 259 (`STILL_ACTIVE`) cannot be told apart from a running process.
    /// A failed wait reads as running, so an unknown state never passes for an exit.
    pub(super) fn is_leader_running(&self) -> bool {
        // SAFETY: `self.process.0` is an open owned process handle with SYNCHRONIZE access.
        let wait = unsafe { WaitForSingleObject(self.process.0, 0) };
        // Only WAIT_OBJECT_0 confirms the exit; WAIT_TIMEOUT and WAIT_FAILED read as running.
        wait != WAIT_OBJECT_0
    }

    /// True while any process in the driver's Job Object still runs: the driver and every
    /// process it started (such as its UI Automation helper). A stop is confirmed only when this
    /// is false. A failed job query reads as alive, so the stop stays unconfirmed.
    pub(super) fn is_alive(&self) -> bool {
        match self.active_processes() {
            Ok(count) => count > 0,
            Err(err) => {
                tracing::warn!(
                    target: "goat2_host::cua::driver",
                    os_error = err.raw_os_error(),
                    "querying the driver Job Object failed; treating the driver as alive"
                );
                true
            }
        }
    }

    fn active_processes(&self) -> io::Result<u32> {
        let mut info = JobObjectBasicAccountingInformation::default();
        // SAFETY: `self.job.0` is an open Job Object and `info` has the exact Win32 ABI size.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.0,
                JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION_CLASS,
                (&mut info as *mut JobObjectBasicAccountingInformation).cast::<c_void>(),
                std::mem::size_of::<JobObjectBasicAccountingInformation>() as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.active_processes)
    }

    pub(super) fn close_liveness_stdin(&self) {
        let _ = self
            .liveness_stdin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }

    pub(super) fn terminate_job(&self) {
        // SAFETY: `self.job.0` is an owned Job Object handle containing only our driver tree.
        unsafe {
            let _ = TerminateJobObject(self.job.0, 1);
        }
    }

    /// Resumes the primary thread of the driver `pid`, started with `CREATE_SUSPENDED`, once it
    /// is in this job, so nothing it starts early (`cua-driver-uia.exe`) escapes the job. `pid`
    /// must be this lifecycle's process; the caller's own child handle keeps it from being reused.
    pub(super) fn resume_suspended(&self, pid: u32) -> io::Result<()> {
        use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        };
        use windows_sys::Win32::System::Threading::{
            GetProcessId, GetProcessIdOfThread, OpenThread, ResumeThread,
            THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
        };
        // SAFETY: `self.process.0` is an open owned process handle.
        if unsafe { GetProcessId(self.process.0) } != pid {
            return Err(io::Error::other("not this driver's process id"));
        }
        // Fast path: resume all threads of the suspended child in one syscall, avoiding the ~30 ms
        // system-wide thread snapshot and thread-enumeration ordering hazards (injected threads).
        // SAFETY: `self.process.0` is an open owned process handle with `PROCESS_SUSPEND_RESUME`.
        if unsafe { NtResumeProcess(self.process.0) } >= 0 {
            return Ok(());
        }
        // SAFETY: a thread snapshot takes no input buffers; the handle is owned and closed below.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = OwnedWinHandle(raw);
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        // SAFETY: `entry` is a THREADENTRY32 with its size set, read from our own snapshot.
        let mut found = unsafe { Thread32First(snapshot.0, &mut entry) };
        let mut matched_threads = 0u32;
        let mut resumed_threads = 0u32;
        while found != 0 {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: opens one thread by id; the handle is owned and its process checked.
                let raw = unsafe {
                    OpenThread(
                        THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
                        0,
                        entry.th32ThreadID,
                    )
                };
                // A secondary thread may vanish between snapshot and OpenThread; keep scanning.
                if !raw.is_null() {
                    let thread = OwnedWinHandle(raw);
                    // SAFETY: `thread.0` is an open thread handle with query access.
                    if unsafe { GetProcessIdOfThread(thread.0) } == pid {
                        matched_threads += 1;
                        // Decrement suspend count at most once per thread so we never overwrite an
                        // external suspender's count, and skip non-suspended injected threads.
                        // SAFETY: `thread.0` is an open thread handle with suspend/resume access.
                        match unsafe { ResumeThread(thread.0) } {
                            0 => {}
                            1 => {
                                resumed_threads += 1;
                            }
                            u32::MAX => return Err(io::Error::last_os_error()),
                            _ => {
                                resumed_threads += 1;
                            }
                        }
                    }
                }
            }
            entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            // SAFETY: as for Thread32First.
            found = unsafe { Thread32Next(snapshot.0, &mut entry) };
        }
        if resumed_threads > 0 {
            return Ok(());
        }
        if matched_threads > 0 {
            return Err(io::Error::other("the driver was not started suspended"));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
            Err(io::Error::other("suspended driver thread missing"))
        } else {
            Err(error)
        }
    }

    pub(super) fn kill_with_grace(self: &Arc<Self>, grace: Duration) {
        self.close_liveness_stdin();
        if !self.is_alive() {
            return;
        }
        let lifecycle = Arc::clone(self);
        let endpoint = self.endpoint.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                if let Some(ep) = endpoint.as_deref() {
                    super::send_daemon_shutdown(ep, grace.min(Duration::from_millis(100))).await;
                }
                let deadline = tokio::time::Instant::now() + grace;
                while tokio::time::Instant::now() < deadline {
                    if !lifecycle.is_alive() {
                        return;
                    }
                    tokio::time::sleep(super::SIGTERM_POLL).await;
                }
                if lifecycle.is_alive() {
                    lifecycle.terminate_job();
                }
            });
        } else {
            let _ = std::thread::Builder::new()
                .name("cua-win-job-terminate".into())
                .spawn(move || {
                    let deadline = std::time::Instant::now() + grace;
                    while std::time::Instant::now() < deadline {
                        if !lifecycle.is_alive() {
                            return;
                        }
                        std::thread::sleep(super::SIGTERM_POLL);
                    }
                    if lifecycle.is_alive() {
                        lifecycle.terminate_job();
                    }
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[tokio::test]
    async fn attach_pid_and_resume_suspended_starts_suspended_child_and_rejects_wrong_pid() {
        let mut cmd = tokio::process::Command::new("cmd.exe");
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window_with(
            &mut cmd,
            goat2_engine_api::spawn_guard::CREATE_SUSPENDED,
        );
        cmd.args(["/C", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().expect("spawn suspended child");
        let pid = child.id().expect("child pid");
        let lifecycle =
            WinChildLifecycle::attach_pid(pid, Arc::new(Mutex::new(None)), None).expect("attach");
        assert!(
            lifecycle.resume_suspended(pid.wrapping_add(1)).is_err(),
            "mismatched pid must be rejected"
        );
        lifecycle.resume_suspended(pid).expect("resume suspended");
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("child exits after resume")
            .expect("wait status");
        assert!(status.success());
    }
}
