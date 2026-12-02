//! Windows AppContainer + JobObject policy planner and runtime enforcer.
//!
//! All plan structures and [`build_windows_plan`] compile on every OS so unit
//! tests and tooling can validate Windows sandbox configurations on macOS,
//! Linux, and Windows. Runtime JobObject enforcement via [`apply_windows_job`]
//! is compiled on Windows only.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy};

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

/// Complete Windows sandbox plan combining AppContainer and JobObject settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsSandboxPlan {
    pub app_container: AppContainerPlan,
    pub job_limits: JobObjectLimitsPlan,
}

/// Compile a validated [`SandboxPolicy`] into a [`WindowsSandboxPlan`].
pub fn build_windows_plan(policy: &SandboxPolicy) -> Result<WindowsSandboxPlan, SandboxError> {
    policy.validate()?;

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
        NetworkPolicy::Allowlist { .. } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "windows_network",
                detail: "Windows AppContainer capability `internetClient` cannot enforce \
                         host/port egress allowlists; use network mode `deny` or an enforcing egress proxy"
                    .to_string(),
            });
        }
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
    })
}

/// RAII handle owning an active Windows JobObject assigned to the current process.
///
/// Dropping the guard closes the JobObject handle (which triggers
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` if no other handle keeps it open).
#[cfg(windows)]
pub struct WindowsJobGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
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
