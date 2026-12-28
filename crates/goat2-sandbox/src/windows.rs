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
use crate::workspace_protect::resolve_workspace_protection;

pub use crate::windows_paths::{
    is_dangerous_windows_link_target, is_windows_reserved_device_segment,
    validate_windows_file_link_target,
};
#[cfg(windows)]
pub use crate::windows_runtime::{
    IsolatedWindowsProcess, WindowsJobGuard, WindowsJobObservedLimits, apply_windows_job,
    apply_windows_job_to_process, query_windows_job_limits, resume_windows_process_threads,
    spawn_isolated_windows_process,
};
pub use crate::windows_token::{
    WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED, WindowsRestrictedTokenPlan, WindowsTokenMode,
    build_windows_restricted_token_plan, validate_windows_token_flags_for_deny_reads,
};
#[cfg(windows)]
pub use crate::windows_wfp::is_windows_process_elevated;
pub use crate::windows_wfp::{
    DEFAULT_PLANNING_APP_CONTAINER_SID, WFP_BLOCK_RULE_WEIGHT, WFP_ERROR_ACCESS_DENIED,
    WFP_ERROR_BFE_NOT_RUNNING, WFP_PERMIT_RULE_WEIGHT, WFP_SANDBOX_SUBLAYER_NAME,
    WIN32_ERROR_ACCESS_DENIED, WfpApplyOutcome, WfpEnforcementMode, WfpFilterRule, WfpIpProtocol,
    WfpLayer, WfpRemoteAddr, WfpRuleAction, WfpSessionGuard, WindowsWfpEgressPlan,
    apply_windows_wfp_egress_plan, build_windows_wfp_egress_plan, classify_wfp_open_error,
    validate_app_container_sid,
};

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

/// Command overrides additionally exclude Windows loader and profiling hooks.
pub fn is_dangerous_windows_env_key(key: &str) -> bool {
    is_dangerous_env_key(key)
        || WINDOWS_FORBIDDEN_ENV_KEYS.contains(&key.to_ascii_uppercase().as_str())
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
        let allowed = !policy.env.scrub_all
            || policy
                .env
                .allow_keys
                .iter()
                .any(|k| k.eq_ignore_ascii_case(key));
        if !allowed
            || crate::policy::is_dangerous_inherited_env_key(key)
            || WINDOWS_FORBIDDEN_ENV_KEYS.contains(&upper.as_str())
            || (policy.mask_credentials && is_sensitive_credential_env_key(key))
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

    Ok(WindowsEnvIsolationPlan {
        scrub_all: policy.env.scrub_all,
        effective_env: by_upper.into_values().collect(),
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
    /// Refuse every change to the path and what is in it ([WINDOWS_DENY_WRITE_RIGHTS]). Windows ignores deny
    /// entries for containers, so the launcher leaves the rights out of the path's own list instead.
    DenyWrite,
    /// Refuse only removing or renaming the folder itself ([WINDOWS_DENY_DELETE_RIGHTS]).
    DenyDelete,
}

/// Rights a [PathAccessMask::DenyWrite] entry denies: FILE_WRITE_DATA, FILE_APPEND_DATA,
/// FILE_WRITE_EA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, DELETE, WRITE_DAC and WRITE_OWNER.
pub const WINDOWS_DENY_WRITE_RIGHTS: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x1_0000 | 0x4_0000 | 0x8_0000;
/// Rights a [PathAccessMask::DenyDelete] entry denies, not inherited: DELETE, WRITE_DAC, WRITE_OWNER.
pub const WINDOWS_DENY_DELETE_RIGHTS: u32 = 0x1_0000 | 0x4_0000 | 0x8_0000;

impl PathAccessMask {
    /// The rights a deny entry denies, and `None` for an entry that grants access.
    pub const fn denied_rights(self) -> Option<u32> {
        match self {
            Self::ReadOnly | Self::ReadWrite => None,
            Self::DenyWrite => Some(WINDOWS_DENY_WRITE_RIGHTS),
            Self::DenyDelete => Some(WINDOWS_DENY_DELETE_RIGHTS),
        }
    }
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

/// Complete Windows sandbox plan combining AppContainer, JobObject, WFP egress, and credential masks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsSandboxPlan {
    pub app_container: AppContainerPlan,
    pub job_limits: JobObjectLimitsPlan,
    /// Loopback-safe, AppContainer-scoped WFP egress filter plan.
    pub wfp_egress: WindowsWfpEgressPlan,
    /// Windows credential paths that must never be granted ACL access.
    pub credential_masks: Vec<PathBuf>,
}

fn ensure_windows_utf8_paths(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    let check = |field: &'static str, path: &Path| -> Result<(), SandboxError> {
        if path.to_str().is_none() {
            return Err(SandboxError::InvalidPath {
                field,
                path: path.to_string_lossy().into_owned(),
                reason: "path must be valid UTF-8",
            });
        }
        Ok(())
    };
    for p in &policy.read_paths {
        check("read_paths", p)?;
    }
    for p in &policy.write_paths {
        check("write_paths", p)?;
    }
    if let Some(wd) = &policy.working_dir {
        check("working_dir", wd)?;
    }
    for p in &policy.masked_paths {
        check("masked_paths", p)?;
    }
    Ok(())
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
    crate::policy::verify_approved_paths(policy)?;
    ensure_windows_utf8_paths(policy)?;
    ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;

    let capabilities = match &policy.network {
        NetworkPolicy::Deny => Vec::new(),
        NetworkPolicy::LoopbackOnly { .. } => {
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

    let wfp_egress = build_windows_wfp_egress_plan(
        policy,
        DEFAULT_PLANNING_APP_CONTAINER_SID,
        &[],
        WfpEnforcementMode::CleanDegradeWhenUnprivileged,
    )?;

    assemble_windows_plan(policy, user_profile, capabilities, wfp_egress)
}

/// Compile a [`WindowsSandboxPlan`] paired with an explicit AppContainer-scoped WFP egress filter
/// plan (supporting `Deny`, `LoopbackOnly`, and `ProxyOnly { proxy_port: Some(p) }` when enforced
/// with [`WfpEnforcementMode::StrictFailClosed`] installed before `ResumeThread`).
pub fn build_windows_plan_with_wfp(
    policy: &SandboxPolicy,
    user_profile: Option<&Path>,
    app_container_sid: &str,
    loopback_ipc_ports: &[u16],
    wfp_mode: WfpEnforcementMode,
) -> Result<WindowsSandboxPlan, SandboxError> {
    policy.validate()?;
    ensure_windows_utf8_paths(policy)?;
    ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;

    let wfp_egress =
        build_windows_wfp_egress_plan(policy, app_container_sid, loopback_ipc_ports, wfp_mode)?;

    let capabilities = match &policy.network {
        NetworkPolicy::Deny => {
            if loopback_ipc_ports.is_empty() {
                Vec::new()
            } else {
                vec![CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER]
            }
        }
        NetworkPolicy::LoopbackOnly { .. } | NetworkPolicy::ProxyOnly { .. } => {
            // WFP StrictFailClosed (validated above) fences LAN egress before ResumeThread so
            // `privateNetworkClientServer` can only reach approved loopback endpoints.
            vec![CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER]
        }
        NetworkPolicy::Allowlist { .. } => unreachable!("rejected fail-closed by WFP planner"),
    };

    assemble_windows_plan(policy, user_profile, capabilities, wfp_egress)
}

fn assemble_windows_plan(
    policy: &SandboxPolicy,
    user_profile: Option<&Path>,
    capabilities: Vec<CapabilitySid>,
    wfp_egress: WindowsWfpEgressPlan,
) -> Result<WindowsSandboxPlan, SandboxError> {
    #[cfg(windows)]
    let filtered = {
        let mut grants = policy.clone();
        crate::windows_paths::skip_locked_grants(&mut grants);
        grants
    };
    #[cfg(windows)]
    let policy = &filtered;
    let credential_masks: Vec<PathBuf> = if policy.mask_credentials {
        let mut masks = Vec::new();
        if let Some(profile) = user_profile {
            let Some(raw_profile) = profile.to_str() else {
                return Err(SandboxError::InvalidPath {
                    field: "user_profile",
                    path: profile.to_string_lossy().into_owned(),
                    reason: "path must be valid UTF-8",
                });
            };
            validate_windows_file_link_target("user_profile", raw_profile)?;
            let granted = [policy.read_paths.as_slice(), &policy.write_paths].concat();
            masks.extend(
                windows_credential_targets_for_profile(profile, &granted)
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
    // Deny entries first: Windows reads an ACL in order, and the canonical order puts denies first.
    let protection = resolve_workspace_protection(policy)?;
    let mut path_acls: Vec<PathAclEntry> = protection
        .read_only
        .into_iter()
        .map(|entry| (entry.path, PathAccessMask::DenyWrite))
        .chain(
            protection
                .pinned_dirs
                .into_iter()
                .map(|dir| (dir, PathAccessMask::DenyDelete)),
        )
        .map(|(path, access)| PathAclEntry { path, access })
        .collect();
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
        wfp_egress,
        credential_masks,
    })
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
