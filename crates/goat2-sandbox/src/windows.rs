//! Windows AppContainer + JobObject policy planner and runtime enforcer.
//!
//! All plan structures and [`build_windows_plan`] compile on every OS so unit
//! tests and tooling can validate Windows sandbox configurations on macOS,
//! Linux, and Windows. Runtime JobObject enforcement via [`apply_windows_job`]
//! is compiled on Windows only.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::credentials::{is_sensitive_credential_env_key, windows_credential_targets_for_profile};
use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy, is_dangerous_env_key};
use crate::safety_gate::ImmutableSafetyGate;

/// Windows-specific code-injection and profiler environment keys (matched ASCII case-insensitively).
const WINDOWS_FORBIDDEN_ENV_KEYS: &[&str] = &[
    "COR_ENABLE_PROFILING",
    "COR_PROFILER",
    "COR_PROFILER_PATH",
    "COR_PROFILER_PATH_32",
    "COR_PROFILER_PATH_64",
    "CORECLR_ENABLE_PROFILING",
    "CORECLR_PROFILER",
    "CORECLR_PROFILER_PATH",
    "CORECLR_PROFILER_PATH_32",
    "CORECLR_PROFILER_PATH_64",
    "DOTNET_STARTUP_HOOKS",
    "COMPLUS_STARTUP_HOOKS",
    "APPINIT_DLLS",
];

/// Returns `true` if `key` is a dangerous Windows loader/CLR/runtime injection variable.
pub fn is_dangerous_windows_env_key(key: &str) -> bool {
    if is_dangerous_env_key(key) {
        return true;
    }
    let upper = key.to_ascii_uppercase();
    WINDOWS_FORBIDDEN_ENV_KEYS.contains(&upper.as_str())
}

/// Planned Windows environment isolation result (ASCII case-insensitively deduplicated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsEnvIsolationPlan {
    pub scrub_all: bool,
    pub effective_env: BTreeMap<String, String>,
    pub stripped_keys: Vec<String>,
}

/// Scrub inherited Windows environment variables according to `policy`.
///
/// Security invariants:
/// - Deduplicates keys ASCII case-insensitively (matching Windows `CreateProcessW` semantics).
/// - Always strips dangerous loader/profiler/CLR/sandbox-bypass keys.
/// - When `policy.mask_credentials` is `true`, always strips credential/token keys from inherited
///   variables even if `scrub_all` is `false`.
/// - When `policy.env.scrub_all` is `true`, keeps only keys explicitly named in `allow_keys`
///   (matched ASCII case-insensitively) plus explicit `policy.env.set` overrides.
pub fn scrub_windows_environment(
    policy: &SandboxPolicy,
    inherited: &[(String, String)],
) -> Result<WindowsEnvIsolationPlan, SandboxError> {
    policy.validate()?;
    ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;

    // Track canonical key casing by uppercase key so later entries replace earlier case variants.
    let mut by_upper: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut stripped_keys: Vec<String> = Vec::new();

    for (key, value) in inherited {
        if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
            continue;
        }
        let upper = key.to_ascii_uppercase();
        if is_dangerous_windows_env_key(key) {
            stripped_keys.push(key.clone());
            continue;
        }
        if policy.mask_credentials && is_sensitive_credential_env_key(key) {
            stripped_keys.push(key.clone());
            continue;
        }
        if policy.env.scrub_all
            && !policy
                .env
                .allow_keys
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(key))
        {
            stripped_keys.push(key.clone());
            continue;
        }
        by_upper.insert(upper, (key.clone(), value.clone()));
    }

    for (key, value) in &policy.env.set {
        if is_dangerous_windows_env_key(key) {
            return Err(SandboxError::InvalidEnvKey {
                key: key.clone(),
                reason: "dangerous Windows loader or profiler environment key is forbidden",
            });
        }
        let upper = key.to_ascii_uppercase();
        by_upper.insert(upper, (key.clone(), value.clone()));
    }

    let mut effective_env = BTreeMap::new();
    for (_upper, (k, v)) in by_upper {
        effective_env.insert(k, v);
    }

    Ok(WindowsEnvIsolationPlan {
        scrub_all: policy.env.scrub_all,
        effective_env,
        stripped_keys,
    })
}

/// Build a `CREATE_UNICODE_ENVIRONMENT` UTF-16LE environment block sorted ASCII case-insensitively.
///
/// Always returns a valid double-NUL-terminated block (`[0, 0]` when `env` is empty, never empty)
/// so callers never pass `null()` to `CreateProcessW` (which would inherit the host environment).
pub fn build_windows_env_block(env: &BTreeMap<String, String>) -> Vec<u16> {
    let mut entries: Vec<(&str, &str)> = env
        .iter()
        .filter(|(k, v)| {
            !k.is_empty() && !k.contains('\0') && !k.contains('=') && !v.contains('\0')
        })
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    if entries.is_empty() {
        return vec![0u16, 0u16];
    }
    entries.sort_by_key(|(a, _)| a.to_ascii_uppercase());

    let mut block = Vec::new();
    for (k, v) in entries {
        block.extend(k.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(v.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

/// Well-known Windows AppContainer capability SID descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilitySid {
    pub sid: &'static str,
    pub name: &'static str,
}

/// Outbound internet client capability (`S-1-15-3-1`).
pub const CAPABILITY_INTERNET_CLIENT: CapabilitySid = CapabilitySid {
    sid: "S-1-15-3-1",
    name: "internetClient",
};

/// Private/loopback network client & server capability (`S-1-15-3-3`).
pub const CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER: CapabilitySid = CapabilitySid {
    sid: "S-1-15-3-3",
    name: "privateNetworkClientServer",
};

/// Filesystem access mask granted to an AppContainer SID on a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathAccessMask {
    ReadOnly,
    ReadWrite,
}

/// Explicit filesystem ACL entry to apply for the AppContainer security identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathAclEntry {
    pub path: PathBuf,
    pub access: PathAccessMask,
}

/// Planned Windows AppContainer capability & filesystem ACL configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppContainerPlan {
    pub capabilities: Vec<CapabilitySid>,
    pub path_acls: Vec<PathAclEntry>,
}

/// Planned Windows JobObject enforcement limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobObjectLimitsPlan {
    pub kill_on_job_close: bool,
    pub die_on_unhandled_exception: bool,
    pub ui_restrictions_all: bool,
    pub active_process_limit: Option<u32>,
    pub process_memory_limit: Option<u64>,
    pub per_job_user_time_limit_100ns: Option<i64>,
}

/// Complete Windows sandbox plan combining AppContainer, JobObject, and credential masks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsSandboxPlan {
    pub app_container: AppContainerPlan,
    pub job_limits: JobObjectLimitsPlan,
    /// Windows credential paths that must never be granted ACL access.
    pub credential_masks: Vec<PathBuf>,
}

/// Compile a validated [`SandboxPolicy`] into a [`WindowsSandboxPlan`].
pub fn build_windows_plan(policy: &SandboxPolicy) -> Result<WindowsSandboxPlan, SandboxError> {
    let profile = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    build_windows_plan_for_profile(policy, profile.as_deref())
}

/// Compile a validated [`SandboxPolicy`] into a [`WindowsSandboxPlan`] for an explicit user profile.
pub fn build_windows_plan_for_profile(
    policy: &SandboxPolicy,
    user_profile: Option<&Path>,
) -> Result<WindowsSandboxPlan, SandboxError> {
    policy.validate()?;
    ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;

    let capabilities = match &policy.network {
        NetworkPolicy::Deny => Vec::new(),
        NetworkPolicy::LoopbackOnly => {
            return Err(SandboxError::EnforcementFailed {
                stage: "windows_network",
                detail: "Windows AppContainer capability `privateNetworkClientServer` grants \
                         LAN access rather than loopback-only isolation; use network mode `deny`"
                    .to_string(),
            });
        }
        NetworkPolicy::ProxyOnly { .. } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "windows_network",
                detail: "Windows AppContainer/JobObject cannot enforce proxy-only network routing \
                         without leaking LAN access; use network mode `deny`"
                    .to_string(),
            });
        }
        NetworkPolicy::Allowlist { .. } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "windows_network",
                detail: "Windows AppContainer capability `internetClient` cannot enforce \
                         host/port egress allowlists; use network mode `deny` or an enforcing egress proxy"
                    .to_string(),
            });
        }
    };

    let credential_masks: Vec<PathBuf> = if policy.mask_credentials {
        let mut masks = Vec::new();
        if let Some(profile) = user_profile {
            masks.extend(
                windows_credential_targets_for_profile(profile)
                    .into_iter()
                    .map(|t| t.path),
            );
        }
        masks.extend(policy.masked_paths.iter().cloned());
        masks
    } else {
        Vec::new()
    };

    let write_set: BTreeSet<PathBuf> = policy.write_paths.iter().cloned().collect();
    let mut path_acls = Vec::new();
    let mut seen = BTreeSet::new();

    for path in &policy.read_paths {
        if seen.insert(path.clone()) {
            let access = if write_set.contains(path) {
                PathAccessMask::ReadWrite
            } else {
                PathAccessMask::ReadOnly
            };
            path_acls.push(PathAclEntry {
                path: path.clone(),
                access,
            });
        }
    }

    for path in &policy.write_paths {
        if seen.insert(path.clone()) {
            path_acls.push(PathAclEntry {
                path: path.clone(),
                access: PathAccessMask::ReadWrite,
            });
        }
    }

    // In Windows JobObjects, ActiveProcessLimit = 1 prevents the initial process
    // from spawning any child processes.
    let active_process_limit = if !policy.allow_fork {
        Some(1)
    } else if let Some(max_procs) = policy.limits.max_processes {
        let clamped = u32::try_from(max_procs).unwrap_or(u32::MAX);
        Some(clamped.max(1))
    } else {
        None
    };

    let per_job_user_time_limit_100ns = match policy.limits.max_cpu_seconds {
        Some(secs) => {
            let secs_i64 = i64::try_from(secs).map_err(|_| SandboxError::InvalidResourceLimit {
                field: "max_cpu_seconds",
                reason: "exceeds Windows JobObject 100ns time limit range",
            })?;
            let ticks =
                secs_i64
                    .checked_mul(10_000_000)
                    .ok_or(SandboxError::InvalidResourceLimit {
                        field: "max_cpu_seconds",
                        reason: "overflow converting seconds to 100ns ticks",
                    })?;
            Some(ticks)
        }
        None => None,
    };

    let app_container = AppContainerPlan {
        capabilities,
        path_acls,
    };

    let job_limits = JobObjectLimitsPlan {
        kill_on_job_close: true,
        die_on_unhandled_exception: true,
        ui_restrictions_all: true,
        active_process_limit,
        process_memory_limit: policy.limits.max_memory_bytes,
        per_job_user_time_limit_100ns,
    };

    Ok(WindowsSandboxPlan {
        app_container,
        job_limits,
        credential_masks,
    })
}

/// RAII handle owning an active Windows JobObject assigned to a sandboxed process.
///
/// Dropping the guard closes the JobObject handle (which triggers
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` if no other handle keeps it open).
#[cfg(windows)]
#[derive(Debug)]
pub struct WindowsJobGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

// SAFETY: A Windows JobObject HANDLE is a kernel object handle safe to transfer and reference
// across threads; CloseHandle is invoked exactly once in Drop.
#[cfg(windows)]
unsafe impl Send for WindowsJobGuard {}
#[cfg(windows)]
unsafe impl Sync for WindowsJobGuard {}

/// Kernel-queried JobObject limits returned by [`query_windows_job_limits`].
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowsJobObservedLimits {
    pub limit_flags: u32,
    pub active_process_limit: u32,
    pub process_memory_limit: usize,
    pub per_job_user_time_limit_100ns: i64,
    pub ui_restrictions_class: u32,
}

/// Query active kernel-enforced limits directly from a live [`WindowsJobGuard`].
#[cfg(windows)]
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
#[cfg(windows)]
pub struct IsolatedWindowsProcess {
    pid: u32,
    process_handle: windows_sys::Win32::Foundation::HANDLE,
    job_guard: WindowsJobGuard,
}

#[cfg(windows)]
unsafe impl Send for IsolatedWindowsProcess {}
#[cfg(windows)]
unsafe impl Sync for IsolatedWindowsProcess {}

#[cfg(windows)]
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

#[cfg(windows)]
impl Drop for IsolatedWindowsProcess {
    fn drop(&mut self) {
        if !self.process_handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.process_handle);
            }
        }
    }
}

/// Spawn a Windows process suspended (`CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT`),
/// attach it to a fail-closed JobObject BEFORE its main thread runs, and resume it.
///
/// If JobObject assignment or thread resumption fails, terminates the suspended process immediately
/// (`TerminateProcess`) before closing handles so no orphaned process can leak.
#[cfg(windows)]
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
    if let Some(dir) = cwd
        && dir.as_os_str().encode_wide().any(|u| u == 0)
    {
        return Err(SandboxError::InvalidPath {
            field: "working_dir",
            path: dir.to_string_lossy().into_owned(),
            reason: "Windows working_dir must not contain NUL bytes",
        });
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
#[cfg(windows)]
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

#[cfg(windows)]
impl Drop for WindowsJobGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

/// Create and apply a fail-closed Windows JobObject to the process identified by `process_handle`.
///
/// Fails closed if `process_handle` is null, if the policy is invalid, or if any JobObject
/// kernel call fails.
#[cfg(windows)]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn apply_windows_job_to_process(
    policy: &SandboxPolicy,
    process_handle: *mut std::ffi::c_void,
) -> Result<WindowsJobGuard, SandboxError> {
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::ptr::null;

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_JOB_TIME,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
        JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
        JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_BASIC_UI_RESTRICTIONS,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    if process_handle.is_null() {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_assign_process_to_job",
            detail: "process handle must not be null".to_string(),
        });
    }

    let plan = build_windows_plan(policy)?;
    let limits = &plan.job_limits;

    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(SandboxError::Io {
            stage: "windows_create_job_object",
            source: io::Error::last_os_error(),
        });
    }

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
        let mem_usize = usize::try_from(mem).map_err(|_| {
            unsafe { CloseHandle(handle) };
            SandboxError::InvalidResourceLimit {
                field: "max_memory_bytes",
                reason: "exceeds platform address-space width",
            }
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
        unsafe { CloseHandle(handle) };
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
            unsafe { CloseHandle(handle) };
            return Err(SandboxError::Io {
                stage: "windows_set_job_ui_restrictions",
                source: err,
            });
        }
    }

    let ok_assign = unsafe { AssignProcessToJobObject(handle, process_handle) };
    if ok_assign == 0 {
        let err = io::Error::last_os_error();
        unsafe { CloseHandle(handle) };
        return Err(SandboxError::Io {
            stage: "windows_assign_process_to_job",
            source: err,
        });
    }

    Ok(WindowsJobGuard { handle })
}

/// Create and apply a fail-closed Windows JobObject to the current process.
#[cfg(windows)]
pub fn apply_windows_job(policy: &SandboxPolicy) -> Result<WindowsJobGuard, SandboxError> {
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    apply_windows_job_to_process(policy, unsafe { GetCurrentProcess() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_network_capabilities_fail_closed() {
        let deny = build_windows_plan(&SandboxPolicy::default()).unwrap();
        assert!(deny.app_container.capabilities.is_empty());

        let loopback = SandboxPolicy {
            network: NetworkPolicy::LoopbackOnly,
            ..Default::default()
        };
        assert!(matches!(
            build_windows_plan(&loopback),
            Err(SandboxError::EnforcementFailed {
                stage: "windows_network",
                ..
            })
        ));

        let allowlist = SandboxPolicy {
            network: NetworkPolicy::Allowlist {
                hosts: vec!["api.example.com".to_string()],
                ports: vec![443],
            },
            ..Default::default()
        };
        assert!(matches!(
            build_windows_plan(&allowlist),
            Err(SandboxError::EnforcementFailed {
                stage: "windows_network",
                ..
            })
        ));

        let proxy_only = SandboxPolicy {
            network: NetworkPolicy::ProxyOnly {
                proxy_port: Some(8080),
                proxy_socket: None,
            },
            ..Default::default()
        };
        assert!(matches!(
            build_windows_plan(&proxy_only),
            Err(SandboxError::EnforcementFailed {
                stage: "windows_network",
                ..
            })
        ));
    }

    #[test]
    fn windows_env_isolation_strips_profilers_credentials_and_builds_sorted_utf16_block() {
        let mut policy = SandboxPolicy::default();
        policy.env.allow_keys.push("SystemRoot".to_string());
        policy.env.allow_keys.push("PATH".to_string());
        policy
            .env
            .set
            .insert("GOAT_ISOLATED".to_string(), "1".to_string());

        let inherited = vec![
            ("systemroot".to_string(), r"C:\Windows".to_string()),
            ("Path".to_string(), r"C:\Windows\System32".to_string()),
            ("OPENAI_API_KEY".to_string(), "sk-secret".to_string()),
            ("GOAT2_HOST_TOKEN".to_string(), "tok-secret".to_string()),
            (
                "DOTNET_STARTUP_HOOKS".to_string(),
                r"C:\evil.dll".to_string(),
            ),
            ("COR_ENABLE_PROFILING".to_string(), "1".to_string()),
            ("NODE_OPTIONS".to_string(), "--require evil.js".to_string()),
        ];

        let plan = scrub_windows_environment(&policy, &inherited).unwrap();
        assert_eq!(
            plan.effective_env.get("systemroot").map(String::as_str),
            Some(r"C:\Windows")
        );
        assert_eq!(
            plan.effective_env.get("Path").map(String::as_str),
            Some(r"C:\Windows\System32")
        );
        assert_eq!(
            plan.effective_env.get("GOAT_ISOLATED").map(String::as_str),
            Some("1")
        );
        assert!(!plan.effective_env.contains_key("OPENAI_API_KEY"));
        assert!(!plan.effective_env.contains_key("GOAT2_HOST_TOKEN"));
        assert!(!plan.effective_env.contains_key("DOTNET_STARTUP_HOOKS"));
        assert!(!plan.effective_env.contains_key("COR_ENABLE_PROFILING"));
        assert!(!plan.effective_env.contains_key("NODE_OPTIONS"));

        // Empty env block is `[0, 0]`, never empty/null.
        assert_eq!(build_windows_env_block(&BTreeMap::new()), vec![0u16, 0u16]);
        let block = build_windows_env_block(&plan.effective_env);
        assert!(block.ends_with(&[0u16, 0u16]));

        // Credential masks populate for explicit Windows profile.
        // Joined with the host's separator so the plan check also runs on macOS/Linux CI;
        // on Windows these equal `C:\Users\alice\.ssh` and the sealed OAuth file exactly.
        let profile = Path::new(r"C:\Users\alice");
        let win_plan = build_windows_plan_for_profile(&policy, Some(profile)).unwrap();
        assert!(win_plan.credential_masks.contains(&profile.join(".ssh")));
        assert!(
            win_plan
                .credential_masks
                .contains(&profile.join(r".goat2\secrets\mcp-oauth.sealed"))
        );
    }

    #[test]
    fn maps_acls_and_job_object_limits() {
        let mut policy = SandboxPolicy::default();
        policy.read_paths.push(PathBuf::from(r"C:\read_only"));
        policy.read_paths.push(PathBuf::from(r"C:\shared"));
        policy.write_paths.push(PathBuf::from(r"C:\shared"));
        policy.write_paths.push(PathBuf::from(r"C:\output"));
        policy.limits.max_cpu_seconds = Some(30);
        policy.limits.max_memory_bytes = Some(256 * 1024 * 1024);
        policy.allow_fork = false;

        let plan = build_windows_plan(&policy).unwrap();

        assert_eq!(plan.app_container.path_acls.len(), 3);
        assert_eq!(
            plan.app_container.path_acls[0],
            PathAclEntry {
                path: PathBuf::from(r"C:\read_only"),
                access: PathAccessMask::ReadOnly,
            }
        );
        assert_eq!(
            plan.app_container.path_acls[1],
            PathAclEntry {
                path: PathBuf::from(r"C:\shared"),
                access: PathAccessMask::ReadWrite,
            }
        );
        assert_eq!(
            plan.app_container.path_acls[2],
            PathAclEntry {
                path: PathBuf::from(r"C:\output"),
                access: PathAccessMask::ReadWrite,
            }
        );

        assert!(plan.job_limits.kill_on_job_close);
        assert!(plan.job_limits.die_on_unhandled_exception);
        assert!(plan.job_limits.ui_restrictions_all);
        assert_eq!(plan.job_limits.active_process_limit, Some(1));
        assert_eq!(
            plan.job_limits.process_memory_limit,
            Some(256 * 1024 * 1024)
        );
        assert_eq!(
            plan.job_limits.per_job_user_time_limit_100ns,
            Some(300_000_000)
        );
    }

    #[test]
    fn allows_multiple_processes_when_fork_enabled() {
        let mut policy = SandboxPolicy {
            allow_fork: true,
            ..Default::default()
        };
        policy.limits.max_processes = Some(8);
        let plan = build_windows_plan(&policy).unwrap();
        assert_eq!(plan.job_limits.active_process_limit, Some(8));
    }
}
