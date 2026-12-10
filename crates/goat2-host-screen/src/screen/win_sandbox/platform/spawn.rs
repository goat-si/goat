//! Spawning the sandboxed cell child: attribute lists, pipes, the Job Object and the pre-resume verification.
use super::*;

pub(super) struct AttrListGuard {
    buf: Vec<u8>,
    initialized: bool,
}

impl AttrListGuard {
    pub(super) fn new(count: u32) -> io::Result<Self> {
        let mut size = 0usize;
        // SAFETY: querying required buffer size.
        unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &mut size);
        }
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; size];
        // SAFETY: buffer has the exact size returned by Windows.
        let ok = unsafe {
            InitializeProcThreadAttributeList(
                buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST,
                count,
                0,
                &mut size,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            buf,
            initialized: true,
        })
    }

    pub(super) fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
    }
}

impl Drop for AttrListGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: list was initialized above.
            unsafe {
                DeleteProcThreadAttributeList(self.as_mut_ptr());
            }
        }
    }
}

/// Sandboxed Windows `goat2-screen-cell` child process with stdio pipes and Job guard.
pub struct SandboxedWinChild {
    pub process: OwnedHandle,
    pub job: WinJobGuard,
    pub stdin: tokio::fs::File,
    pub stdout: tokio::fs::File,
}

impl SandboxedWinChild {
    pub fn is_alive(&self) -> io::Result<bool> {
        // SAFETY: valid process handle.
        let wait = unsafe { WaitForSingleObject(self.process.raw(), 0) };
        process_alive_from_wait(wait)
    }

    pub fn kill_sync(&self) {
        self.job.terminate();
        // SAFETY: valid process handle.
        unsafe {
            TerminateProcess(self.process.raw(), 1);
        }
    }
}

pub(super) fn to_wide_nul(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Reads a zero-timeout `WaitForSingleObject` on the cell's process handle: running on
/// `WAIT_TIMEOUT`, exited on `WAIT_OBJECT_0`. Any other answer (`WAIT_FAILED`) is an error, as
/// `try_wait` errors on Unix, so a failed check is never mistaken for an exited cell.
pub fn process_alive_from_wait(wait: u32) -> io::Result<bool> {
    match wait {
        WAIT_TIMEOUT => Ok(true),
        WAIT_OBJECT_0 => Ok(false),
        other => {
            let os = io::Error::last_os_error();
            Err(io::Error::other(format!(
                "waiting on the screen cell process failed (wait result {other:#x}): {os}"
            )))
        }
    }
}

pub(super) fn create_non_inheritable_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: ptr::null_mut(),
        bInheritHandle: FALSE,
    };
    let mut r: HANDLE = ptr::null_mut();
    let mut w: HANDLE = ptr::null_mut();
    // SAFETY: valid pointers.
    let ok = unsafe { CreatePipe(&mut r, &mut w, &sa, 0) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((OwnedHandle(r), OwnedHandle(w)))
}

pub(super) fn create_job_object() -> io::Result<WinJobGuard> {
    // SAFETY: anonymous job object with default security.
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    let guard = WinJobGuard {
        handle: job,
        profile: None,
        child: None,
    };

    // Strictly NO `JOB_OBJECT_LIMIT_BREAKAWAY_OK` or `SILENT_BREAKAWAY_OK`.
    let mut extended: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    extended.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_PROCESS_TIME;
    extended.BasicLimitInformation.ActiveProcessLimit = 1;
    extended.BasicLimitInformation.PerProcessUserTimeLimit = JOB_PROCESS_TIME_100NS;
    extended.ProcessMemoryLimit = JOB_MEMORY_LIMIT_BYTES;

    // SAFETY: valid job handle and matching struct size.
    let ok = unsafe {
        SetInformationJobObject(
            guard.raw(),
            JobObjectExtendedLimitInformation,
            &extended as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }

    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_ALL,
    };
    let ok = unsafe {
        SetInformationJobObject(
            guard.raw(),
            JobObjectBasicUIRestrictions,
            &ui as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(guard)
}

/// Host-side fail-closed pre-flight verification BEFORE sending the first protocol frame (W6).
/// Verifies `TokenIsAppContainer == 1`, `TokenCapabilities.GroupCount == 0`,
/// `IsProcessInJob == TRUE`, and Dynamic Code + Child Process mitigation policies.
///
/// # Safety
///
/// `process_handle` must be a valid Windows process handle with `PROCESS_QUERY_LIMITED_INFORMATION`
/// (or `PROCESS_QUERY_INFORMATION`) access, and `job_handle` must be a valid Windows Job Object
/// handle for the duration of this call.
pub unsafe fn verify_child_sandbox(process_handle: HANDLE, job_handle: HANDLE) -> io::Result<()> {
    let mut token_raw: HANDLE = ptr::null_mut();
    // SAFETY: querying token of child process we just created.
    if unsafe { OpenProcessToken(process_handle, TOKEN_QUERY, &mut token_raw) } == 0 {
        return Err(io::Error::other(format!(
            "sandbox verify failed: OpenProcessToken: {}",
            io::Error::last_os_error()
        )));
    }
    let token = OwnedHandle(token_raw);

    // 1. TokenIsAppContainer == 1
    let mut is_app_container: u32 = 0;
    let mut ret_len: u32 = 0;
    if unsafe {
        GetTokenInformation(
            token.raw(),
            TokenIsAppContainer,
            &mut is_app_container as *mut _ as *mut _,
            std::mem::size_of::<u32>() as u32,
            &mut ret_len,
        )
    } == 0
        || is_app_container != 1
    {
        return Err(io::Error::other(
            "sandbox verify failed: child token is not an AppContainer",
        ));
    }

    // 2. TokenCapabilities.GroupCount == 0 (0-capability AppContainer)
    let mut cap_len: u32 = 0;
    unsafe {
        GetTokenInformation(
            token.raw(),
            TokenCapabilities,
            ptr::null_mut(),
            0,
            &mut cap_len,
        );
    }
    if cap_len < std::mem::size_of::<u32>() as u32 {
        return Err(io::Error::other(
            "sandbox verify failed: TokenCapabilities query failed",
        ));
    }
    let mut cap_buf = vec![0u8; cap_len as usize];
    if unsafe {
        GetTokenInformation(
            token.raw(),
            TokenCapabilities,
            cap_buf.as_mut_ptr() as *mut _,
            cap_len,
            &mut cap_len,
        )
    } == 0
    {
        return Err(io::Error::other(format!(
            "sandbox verify failed: GetTokenInformation(TokenCapabilities): {}",
            io::Error::last_os_error()
        )));
    }
    // SAFETY: buffer is sized per Windows and starts with `TOKEN_GROUPS::GroupCount`.
    let group_count = unsafe { (*(cap_buf.as_ptr() as *const TOKEN_GROUPS)).GroupCount };
    if group_count != 0 {
        return Err(io::Error::other(format!(
            "sandbox verify failed: expected 0 AppContainer capabilities, got {group_count}"
        )));
    }

    // 3. IsProcessInJob == TRUE
    let mut in_job: i32 = 0;
    if unsafe { IsProcessInJob(process_handle, job_handle, &mut in_job) } == 0 || in_job == 0 {
        return Err(io::Error::other(
            "sandbox verify failed: child is not assigned to the sandbox Job Object",
        ));
    }

    // 4. ProcessDynamicCodePolicy: ProhibitDynamicCode (bit 0) must be active.
    let mut dyn_code = ProcessMitigationDynamicCodePolicy { flags: 0 };
    if unsafe {
        GetProcessMitigationPolicy(
            process_handle,
            PROCESS_DYNAMIC_CODE_POLICY,
            &mut dyn_code as *mut _ as *mut _,
            std::mem::size_of::<ProcessMitigationDynamicCodePolicy>(),
        )
    } == 0
        || (dyn_code.flags & 0x1) == 0
    {
        return Err(io::Error::other(
            "sandbox verify failed: ProhibitDynamicCode mitigation not active",
        ));
    }

    // 5. ProcessChildProcessPolicy: NoChildProcessCreation (bit 0) must be active.
    let mut child_proc = ProcessMitigationChildProcessPolicy { flags: 0 };
    if unsafe {
        GetProcessMitigationPolicy(
            process_handle,
            PROCESS_CHILD_PROCESS_POLICY,
            &mut child_proc as *mut _ as *mut _,
            std::mem::size_of::<ProcessMitigationChildProcessPolicy>(),
        )
    } == 0
        || (child_proc.flags & 0x1) == 0
    {
        return Err(io::Error::other(
            "sandbox verify failed: NoChildProcessCreation mitigation not active",
        ));
    }

    Ok(())
}

/// Spawn `goat2-screen-cell` inside a per-spawn random 0-capability AppContainer profile with an
/// atomic Job Object, strict Process Mitigation Policies, minimal `{SystemRoot}` environment,
/// `%SystemRoot%\System32` CWD, and host-side pre-flight verification before resuming execution.
pub fn spawn_sandboxed(path: &Path) -> io::Result<SandboxedWinChild> {
    let win32k_disable = std::env::var("GOAT2_WIN_SANDBOX_DISABLE_WIN32K_MITIGATION")
        .ok()
        .as_deref()
        != Some("1");
    let mitigations = WinMitigationFlags::strict().with_win32k_disable(win32k_disable);

    // 1. Per-spawn random 0-capability AppContainer profile (fail-closed, NO fixed profile
    //    fallback). It is deleted when the job guard drops, after the child was terminated.
    let profile = AppContainerProfile::create()?;
    let sid = profile.sid();

    // 2. Atomic Job Object (no BREAKAWAY_OK); it owns the profile from here on.
    let mut job = create_job_object()?;
    job.profile = Some(profile);

    // 3. Minimal environment (`SystemRoot`, and `LOCALAPPDATA`/`TEMP`/`TMP` inside the cell's
    //    own container folder) and CWD `%SystemRoot%\System32`.
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let container_folder = container_folder_path(sid)?;
    let mut env_block = build_cell_env_block(&system_root, &container_folder);
    let cwd_w = to_wide_nul(OsStr::new(&format!(r"{system_root}\System32")));
    let app_w = to_wide_nul(path.as_os_str());
    let mut cmdline_w = to_wide_nul(OsStr::new(&format!("\"{}\"", path.display())));

    // 4. Global spawn critical section protecting inheritable handles.
    let (stdin_w, stdout_r, process_handle, thread_handle) = {
        let _guard = SPAWN_LOCK.lock().unwrap();
        let (stdin_r, stdin_w) = create_non_inheritable_pipe()?;
        let (stdout_r, stdout_w) = create_non_inheritable_pipe()?;

        let nul_w_name = to_wide_nul(OsStr::new("NUL"));
        let sa_nul = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: TRUE,
        };
        // SAFETY: opening Windows NUL device for stderr.
        let nul_raw = unsafe {
            CreateFileW(
                nul_w_name.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &sa_nul,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if nul_raw == INVALID_HANDLE_VALUE || nul_raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let nul_w = OwnedHandle(nul_raw);

        // Mark ONLY the three child stdio handles inheritable while holding SPAWN_LOCK.
        for h in [stdin_r.raw(), stdout_w.raw(), nul_w.raw()] {
            if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }

        let mut attr_list = AttrListGuard::new(5)?;

        let mut sec_caps = SECURITY_CAPABILITIES {
            AppContainerSid: sid,
            Capabilities: ptr::null_mut(),
            CapabilityCount: 0,
            Reserved: 0,
        };
        if unsafe {
            UpdateProcThreadAttribute(
                attr_list.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                &mut sec_caps as *mut _ as *mut _,
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        let mut job_handles = [job.raw()];
        if unsafe {
            UpdateProcThreadAttribute(
                attr_list.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                job_handles.as_mut_ptr() as *mut _,
                std::mem::size_of_val(&job_handles),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        let mut inherit_handles = [stdin_r.raw(), stdout_w.raw(), nul_w.raw()];
        if unsafe {
            UpdateProcThreadAttribute(
                attr_list.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                inherit_handles.as_mut_ptr() as *mut _,
                std::mem::size_of_val(&inherit_handles),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        let mut policy_pair = mitigations.to_dword64_pair();
        let mut single_policy = policy_pair[0];
        let mitigation_ok = unsafe {
            UpdateProcThreadAttribute(
                attr_list.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
                policy_pair.as_mut_ptr() as *mut _,
                std::mem::size_of_val(&policy_pair),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if mitigation_ok == 0 {
            // Fallback to single DWORD64 mitigation policy on older Windows builds.
            if unsafe {
                UpdateProcThreadAttribute(
                    attr_list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
                    &mut single_policy as *mut _ as *mut _,
                    std::mem::size_of::<u64>(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
        }

        let mut child_policy: u32 = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
        if unsafe {
            UpdateProcThreadAttribute(
                attr_list.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
                &mut child_policy as *mut _ as *mut _,
                std::mem::size_of::<u32>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = stdin_r.raw();
        startup.StartupInfo.hStdOutput = stdout_w.raw();
        startup.StartupInfo.hStdError = nul_w.raw();
        startup.lpAttributeList = attr_list.as_mut_ptr();

        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // DETACHED_PROCESS: no console. With CREATE_NO_WINDOW Windows still starts a
        // conhost.exe for the console app inside the job, which the one-process job limit and
        // the no-child-process policy refuse, so the child died in DLL init (0xC0000142) before
        // its first frame. Its stdio are the pipes in STARTUPINFO, so it needs no console.
        let flags = EXTENDED_STARTUPINFO_PRESENT
            | DETACHED_PROCESS
            | CREATE_UNICODE_ENVIRONMENT
            | BELOW_NORMAL_PRIORITY_CLASS
            | CREATE_SUSPENDED;

        // SAFETY: all pointers and buffers stay live for the duration of `CreateProcessW`.
        let created = unsafe {
            CreateProcessW(
                app_w.as_ptr(),
                cmdline_w.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                TRUE,
                flags,
                env_block.as_mut_ptr() as *const _,
                cwd_w.as_ptr(),
                &startup.StartupInfo as *const STARTUPINFOW,
                &mut pi,
            )
        };
        // Drop child-side handles immediately before unlocking SPAWN_LOCK.
        drop(stdin_r);
        drop(stdout_w);
        drop(nul_w);

        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        (
            stdin_w,
            stdout_r,
            OwnedHandle(pi.hProcess),
            OwnedHandle(pi.hThread),
        )
    };

    // The job guard waits for this child's exit before it deletes the profile.
    if let Err(err) = job.watch_child(process_handle.raw()) {
        job.terminate();
        return Err(err);
    }

    // 5. Pre-flight verification BEFORE resuming the child or sending any frame (fail-closed).
    // SAFETY: `process_handle` and `job` are live owned handles created above.
    if let Err(err) = unsafe { verify_child_sandbox(process_handle.raw(), job.raw()) } {
        job.terminate();
        return Err(err);
    }

    // 6. Verification passed — resume the sandboxed child.
    if unsafe { ResumeThread(thread_handle.raw()) } == u32::MAX {
        let err = io::Error::last_os_error();
        job.terminate();
        return Err(err);
    }
    drop(thread_handle);

    // SAFETY: transfer ownership of the raw Win32 pipe handles into `std::fs::File` -> `tokio::fs::File`.
    let stdin_std = unsafe { std::fs::File::from_raw_handle(stdin_w.into_raw() as RawHandle) };
    let stdout_std = unsafe { std::fs::File::from_raw_handle(stdout_r.into_raw() as RawHandle) };

    Ok(SandboxedWinChild {
        process: process_handle,
        job,
        stdin: tokio::fs::File::from_std(stdin_std),
        stdout: tokio::fs::File::from_std(stdout_std),
    })
}
