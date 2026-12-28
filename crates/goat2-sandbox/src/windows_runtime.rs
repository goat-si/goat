//! Native Windows JobObject and suspended-process runtime enforcement (`cfg(windows)`).

#![cfg(windows)]

use std::path::Path;

use crate::error::SandboxError;
use crate::policy::SandboxPolicy;
use crate::windows::{
    JobObjectLimitsPlan, build_windows_env_block, build_windows_plan, scrub_windows_environment,
};
use crate::windows_links::{Leads, PROGRAM, leads};

/// Take over a handle that a call just answered.
pub(crate) fn own(
    handle: windows_sys::Win32::Foundation::HANDLE,
    stage: &'static str,
) -> Result<std::os::windows::io::OwnedHandle, SandboxError> {
    use std::os::windows::io::FromRawHandle;

    if handle.is_null() {
        let source = std::io::Error::last_os_error();
        return Err(SandboxError::Io { stage, source });
    }
    // SAFETY: a new handle that belongs to nobody else.
    Ok(unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) })
}

/// RAII handle owning an active Windows JobObject assigned to a sandboxed process.
///
/// Dropping the guard closes the JobObject handle (which triggers
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` if no other handle keeps it open).
#[derive(Debug)]
pub struct WindowsJobGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

// SAFETY: A Windows JobObject HANDLE is a kernel object handle safe to transfer and reference
// across threads; CloseHandle is invoked exactly once in Drop.
unsafe impl Send for WindowsJobGuard {}
unsafe impl Sync for WindowsJobGuard {}

impl WindowsJobGuard {
    pub(crate) fn raw(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.handle
    }
}

/// Kernel-queried JobObject limits returned by [`query_windows_job_limits`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowsJobObservedLimits {
    pub limit_flags: u32,
    pub active_process_limit: u32,
    pub process_memory_limit: usize,
    pub per_job_user_time_limit_100ns: i64,
    pub ui_restrictions_class: u32,
}

/// Query active kernel-enforced limits directly from a live [`WindowsJobGuard`].
pub fn query_windows_job_limits(
    guard: &WindowsJobGuard,
) -> Result<WindowsJobObservedLimits, SandboxError> {
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;

    use windows_sys::Win32::System::JobObjects::{
        JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    };

    let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    let ok_ext = unsafe {
        QueryInformationJobObject(
            guard.handle,
            JobObjectExtendedLimitInformation,
            (&mut ext as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            null_mut(),
        )
    };
    if ok_ext == 0 {
        return Err(SandboxError::Io {
            stage: "windows_query_job_extended_limits",
            source: io::Error::last_os_error(),
        });
    }

    let mut ui: JOBOBJECT_BASIC_UI_RESTRICTIONS = unsafe { zeroed() };
    let ok_ui = unsafe {
        QueryInformationJobObject(
            guard.handle,
            JobObjectBasicUIRestrictions,
            (&mut ui as *mut JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
            size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            null_mut(),
        )
    };
    if ok_ui == 0 {
        return Err(SandboxError::Io {
            stage: "windows_query_job_ui_restrictions",
            source: io::Error::last_os_error(),
        });
    }

    Ok(WindowsJobObservedLimits {
        limit_flags: ext.BasicLimitInformation.LimitFlags,
        active_process_limit: ext.BasicLimitInformation.ActiveProcessLimit,
        process_memory_limit: ext.ProcessMemoryLimit,
        per_job_user_time_limit_100ns: ext.BasicLimitInformation.PerJobUserTimeLimit,
        ui_restrictions_class: ui.UIRestrictionsClass,
    })
}

/// A Windows child process spawned suspended, assigned to a fail-closed JobObject with a scrubbed
/// environment block, and resumed without a TOCTOU window.
pub struct IsolatedWindowsProcess {
    pid: u32,
    process_handle: windows_sys::Win32::Foundation::HANDLE,
    job_guard: WindowsJobGuard,
}

unsafe impl Send for IsolatedWindowsProcess {}
unsafe impl Sync for IsolatedWindowsProcess {}

impl IsolatedWindowsProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn job_guard(&self) -> &WindowsJobGuard {
        &self.job_guard
    }

    /// Wait for the process up to `timeout_ms` milliseconds and return its exit code (`Some(code)`)
    /// or `None` if it timed out.
    pub fn wait_exit_code(&self, timeout_ms: u32) -> Result<Option<u32>, SandboxError> {
        use std::io;
        use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

        let rc = unsafe { WaitForSingleObject(self.process_handle, timeout_ms) };
        if rc == WAIT_TIMEOUT {
            return Ok(None);
        }
        if rc != WAIT_OBJECT_0 {
            return Err(SandboxError::Io {
                stage: "windows_wait_process",
                source: io::Error::last_os_error(),
            });
        }
        let mut code: u32 = 0;
        if unsafe { GetExitCodeProcess(self.process_handle, &mut code) } == 0 {
            return Err(SandboxError::Io {
                stage: "windows_get_exit_code",
                source: io::Error::last_os_error(),
            });
        }
        Ok(Some(code))
    }
}

impl Drop for IsolatedWindowsProcess {
    fn drop(&mut self) {
        if !self.process_handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.process_handle);
            }
        }
    }
}

/// Refuse a command line whose program lies on another computer. CreateProcessW takes the name up to the closing quote.
/// Without quotes it tries the name up to the first blank, then up to the next one, until it finds a file. It also adds
/// ".exe". Where it looks for a bare name is a matter of the host's own PATH.
fn check_program(line: &str) -> Result<(), SandboxError> {
    let blank = [' ', '\t'];
    let line = line.trim_start_matches(blank);
    let names: Vec<&str> = match line.strip_prefix('"') {
        Some(quoted) => vec![quoted.split('"').next().unwrap_or(quoted)],
        None => {
            let ends = line.match_indices(blank).map(|(end, _)| end);
            ends.chain([line.len()]).map(|end| &line[..end]).collect()
        }
    };
    for name in names {
        let mut found = !name.contains(['/', '\\', ':']);
        // Windows adds the ending only to a name without a dot. Both are checked, and in doubt the longer names are too.
        let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
        for (tried, counts) in [
            (name.to_owned(), true),
            (format!("{name}.exe"), !last.contains('.')),
        ] {
            crate::windows_paths::validate_windows_file_link_target(PROGRAM, &tried)?;
            if let Ok(Leads::Here(real)) = leads(&tried) {
                found |= counts && Path::new(&real).is_file();
            }
        }
        if found {
            return Ok(());
        }
    }
    Ok(())
}

/// Spawn a Windows process suspended (`CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT`),
/// attach it to a fail-closed JobObject BEFORE its main thread runs, and resume it.
///
/// If JobObject assignment or thread resumption fails, terminates the suspended process immediately
/// (`TerminateProcess`) before closing handles so no orphaned process can leak.
pub fn spawn_isolated_windows_process(
    policy: &SandboxPolicy,
    command_line: &str,
    cwd: Option<&Path>,
    inherited_env: &[(String, String)],
) -> Result<IsolatedWindowsProcess, SandboxError> {
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null;

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
        PROCESS_INFORMATION, ResumeThread, STARTUPINFOW, TerminateProcess,
    };

    if command_line.is_empty() || command_line.contains('\0') {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_command_line",
            detail: "Windows command_line must be non-empty and must not contain NUL bytes"
                .to_string(),
        });
    }
    check_program(command_line)?;
    if let Some(dir) = cwd {
        if dir.as_os_str().encode_wide().any(|u| u == 0) {
            return Err(SandboxError::InvalidPath {
                field: "working_dir",
                path: dir.to_string_lossy().into_owned(),
                reason: "Windows working_dir must not contain NUL bytes",
            });
        }
        let Some(raw) = dir.to_str() else {
            return Err(SandboxError::InvalidPath {
                field: "working_dir",
                path: dir.to_string_lossy().into_owned(),
                reason: "path must be valid UTF-8",
            });
        };
        crate::windows_paths::validate_windows_file_link_target("working_dir", raw)?;
    }

    let env_plan = scrub_windows_environment(policy, inherited_env)?;
    let env_block = build_windows_env_block(&env_plan.effective_env);

    let mut cmd_wide: Vec<u16> = command_line
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let cwd_wide: Option<Vec<u16>> = cwd.map(|p| {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    });

    let mut si: STARTUPINFOW = unsafe { zeroed() };
    si.cb = size_of::<STARTUPINFOW>() as u32;
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };

    let flags = CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT;
    let ok = unsafe {
        CreateProcessW(
            null(),
            cmd_wide.as_mut_ptr(),
            null(),
            null(),
            0,
            flags,
            env_block.as_ptr().cast(),
            cwd_wide.as_ref().map_or(null(), |v| v.as_ptr()),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(SandboxError::Io {
            stage: "windows_create_process_suspended",
            source: io::Error::last_os_error(),
        });
    }

    let job_guard = match apply_windows_job_to_process(policy, pi.hProcess) {
        Ok(guard) => guard,
        Err(err) => {
            unsafe {
                TerminateProcess(pi.hProcess, 1);
                CloseHandle(pi.hThread);
                CloseHandle(pi.hProcess);
            }
            return Err(err);
        }
    };

    let prev_suspend = unsafe { ResumeThread(pi.hThread) };
    unsafe {
        CloseHandle(pi.hThread);
    }
    if prev_suspend == u32::MAX {
        let err = io::Error::last_os_error();
        unsafe {
            TerminateProcess(pi.hProcess, 1);
            CloseHandle(pi.hProcess);
        }
        return Err(SandboxError::Io {
            stage: "windows_resume_thread",
            source: err,
        });
    }

    Ok(IsolatedWindowsProcess {
        pid: pi.dwProcessId,
        process_handle: pi.hProcess,
        job_guard,
    })
}

/// Resume all suspended threads belonging to Windows process `pid` (e.g. after spawning with
/// `CREATE_SUSPENDED` and attaching a fail-closed Job Object via [`apply_windows_job_to_process`]).
///
/// Fails closed if the thread snapshot fails or zero threads belonging to `pid` are resumed.
pub fn resume_windows_process_threads(pid: u32) -> Result<(), SandboxError> {
    use std::io;
    use std::mem::{size_of, zeroed};

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(SandboxError::Io {
            stage: "windows_thread_snapshot",
            source: io::Error::last_os_error(),
        });
    }

    let mut entry: THREADENTRY32 = unsafe { zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;

    let mut resumed = 0usize;
    let mut first_err: Option<io::Error> = None;

    if unsafe { Thread32First(snapshot, &mut entry) } != 0 {
        loop {
            if entry.th32OwnerProcessID == pid {
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    let prev = unsafe { ResumeThread(thread) };
                    unsafe {
                        CloseHandle(thread);
                    }
                    if prev == u32::MAX {
                        if first_err.is_none() {
                            first_err = Some(io::Error::last_os_error());
                        }
                    } else {
                        resumed += 1;
                    }
                } else if first_err.is_none() {
                    first_err = Some(io::Error::last_os_error());
                }
            }
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            if unsafe { Thread32Next(snapshot, &mut entry) } == 0 {
                break;
            }
        }
    } else {
        first_err = Some(io::Error::last_os_error());
    }

    unsafe {
        CloseHandle(snapshot);
    }

    if resumed == 0 {
        return Err(match first_err {
            Some(source) => SandboxError::Io {
                stage: "windows_resume_process_threads",
                source,
            },
            None => SandboxError::EnforcementFailed {
                stage: "windows_resume_process_threads",
                detail: format!("no suspended threads found to resume for pid {pid}"),
            },
        });
    }
    Ok(())
}

impl Drop for WindowsJobGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

/// A job with "limits" and no process in it yet.
pub(crate) fn create_job(limits: &JobObjectLimitsPlan) -> Result<WindowsJobGuard, SandboxError> {
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::ptr::null;

    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_JOB_TIME,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
        JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
        JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_BASIC_UI_RESTRICTIONS,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(SandboxError::Io {
            stage: "windows_create_job_object",
            source: io::Error::last_os_error(),
        });
    }
    // Closes the job on every way out.
    let guard = WindowsJobGuard { handle };

    let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    let mut flags = 0u32;
    if limits.kill_on_job_close {
        flags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    }
    if limits.die_on_unhandled_exception {
        flags |= JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    }
    if let Some(procs) = limits.active_process_limit {
        flags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        ext.BasicLimitInformation.ActiveProcessLimit = procs;
    }
    if let Some(mem) = limits.process_memory_limit {
        let mem_usize = usize::try_from(mem).map_err(|_| SandboxError::InvalidResourceLimit {
            field: "max_memory_bytes",
            reason: "exceeds platform address-space width",
        })?;
        flags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        ext.ProcessMemoryLimit = mem_usize;
    }
    if let Some(time_100ns) = limits.per_job_user_time_limit_100ns {
        flags |= JOB_OBJECT_LIMIT_JOB_TIME;
        ext.BasicLimitInformation.PerJobUserTimeLimit = time_100ns;
    }
    ext.BasicLimitInformation.LimitFlags = flags;

    let ok_ext = unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&ext as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok_ext == 0 {
        let err = io::Error::last_os_error();
        return Err(SandboxError::Io {
            stage: "windows_set_job_extended_limits",
            source: err,
        });
    }

    if limits.ui_restrictions_all {
        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        };
        let ok_ui = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectBasicUIRestrictions,
                (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
                size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            )
        };
        if ok_ui == 0 {
            let err = io::Error::last_os_error();
            return Err(SandboxError::Io {
                stage: "windows_set_job_ui_restrictions",
                source: err,
            });
        }
    }

    Ok(guard)
}

/// Create and apply a fail-closed Windows JobObject to the process identified by `process_handle`.
///
/// Fails closed if `process_handle` is null, if the policy is invalid, or if any JobObject
/// kernel call fails.
// discipline-allow: suppression-reason Win32 HANDLE arrives as raw pointer from std::os::windows::io::AsRawHandle
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn apply_windows_job_to_process(
    policy: &SandboxPolicy,
    process_handle: *mut std::ffi::c_void,
) -> Result<WindowsJobGuard, SandboxError> {
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

    if process_handle.is_null() {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_assign_process_to_job",
            detail: "process handle must not be null".to_string(),
        });
    }

    let guard = create_job(&build_windows_plan(policy)?.job_limits)?;
    if unsafe { AssignProcessToJobObject(guard.handle, process_handle) } == 0 {
        return Err(SandboxError::Io {
            stage: "windows_assign_process_to_job",
            source: std::io::Error::last_os_error(),
        });
    }
    Ok(guard)
}

/// Create and apply a fail-closed Windows JobObject to the current process.
pub fn apply_windows_job(policy: &SandboxPolicy) -> Result<WindowsJobGuard, SandboxError> {
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    apply_windows_job_to_process(policy, unsafe { GetCurrentProcess() })
}
