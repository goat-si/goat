//! Cross-platform OS sandbox policy compiler and fail-closed runtime enforcement.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod broker;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod confinement;
pub mod container_mounts;
mod credential_scan;
pub mod credentials;
pub mod egress_fence;
pub mod egress_proxy;
pub mod error;
pub mod exec_approval;
pub mod exec_guard;
pub mod exec_reviewer;
pub mod launch;
pub mod limits;
pub mod linux;
mod login_shell_script;
pub mod macos;
pub mod macos_compiled_profile;
#[cfg(target_os = "macos")]
mod macos_fenced_processes;
pub mod macos_vault_fence;
pub mod permission_ceiling;
pub mod policy;
pub mod process_hardening;
pub mod safety_gate;
pub mod shell_policy;
pub mod stream_redact;
mod unix_paths;
pub mod vault_fence;
pub mod windows;
#[cfg(windows)]
mod windows_acl;
#[cfg(windows)]
mod windows_launch;
#[cfg(any(windows, test))]
mod windows_links;
mod windows_paths;
#[cfg(windows)]
mod windows_runtime;
mod windows_token;
mod windows_wfp;
pub mod workspace_protect;

pub use container_mounts::{
    ContainerBindMountSpec, ContainerLifecycleGate, ContainerMountError, ContainerStartGuard,
    VerifiedBindMount,
};
pub use credentials::{
    CredentialMaskKind, CredentialMaskTarget, is_sensitive_credential_env_key,
    is_sensitive_credential_file_name, unix_credential_targets_for_home,
    unix_credential_targets_for_home_os, windows_credential_targets_for_profile,
};
pub use egress_fence::{
    MANAGED_EGRESS_NO_PROXY_KEYS, MANAGED_EGRESS_PROXY_KEYS, apply_managed_egress_env_fence,
    is_no_proxy_env_key, is_proxy_env_key, managed_egress_proxy_url, validate_managed_egress_env,
};
pub use egress_proxy::{EgressProxy, EgressRules};
pub use error::SandboxError;
pub use exec_approval::{
    AllowOnceGrant, AllowOnceRegistry, ApprovalDecision, DEFAULT_MAX_ALLOW_ONCE_ENTRIES,
    DecoupledExecDeadline, ExecExecutionMode, FilesystemAskGrant, FilesystemAskOutcome,
    compute_script_bytes_sha256, evaluate_filesystem_access, extract_login_shell_single_script,
};
pub use exec_guard::{
    ParsedDirectExec, ResolvedExecTarget, is_posix_env_assignment_token, parse_direct_exec_target,
    resolve_exec_target_preserving_argv0, sanitize_posix_path_env, unsafe_posix_path_entry_reason,
    validate_posix_exec_target, validate_posix_path_env,
};
pub use exec_reviewer::{
    AUTO_ESCALATE_ON_REJECT, DEFAULT_MAX_REJECTION_TRACKER_KEYS, ExecRejectionTracker,
    ReviewerDecision, ReviewerExecMetadata, SanitizedReviewerInput, is_raw_transcript_field_key,
    sanitize_reviewer_payload,
};
#[cfg(unix)]
pub use linux::bwrap::open_pinned_mount_fd;
pub use linux::bwrap::{
    AncestorIdentity, BubblewrapPlan, BwrapBindMode, BwrapFdBinding, BwrapFdKind,
    BwrapFileMaskCache, FileMaskCacheEntry, ParentDirIdentity, TRUSTED_BWRAP_PATHS,
    build_bwrap_plan, build_bwrap_plan_for_homes, build_bwrap_plan_for_homes_with_avoid,
    build_bwrap_plan_for_homes_with_options, build_vault_fence_bwrap_args,
    bwrap_binary_supports_bind_fd, bwrap_help_supports_bind_fd, capture_ancestor_chain,
    encode_bwrap_args_fd, encode_seccomp_bpf_bytes, probe_bwrap_bind_fd_support, proc_self_fd_path,
    resolve_trusted_bwrap_binary, stat_parent_dir_identity, verify_ancestor_chain,
    verify_file_mask_parent_identity,
};
pub use linux::vault_fence::build_vault_fence_seccomp;
pub use linux::{
    BpfInstruction, LandlockNetPortRule, LandlockPathRule, LandlockRulesetPlan, LinuxSandboxPlan,
    SeccompArch, SeccompFilterPlan, build_linux_plan,
};
pub use macos::{
    SeatbeltCredentialRule, compile_seatbelt_profile, compile_seatbelt_profile_for_homes,
    escape_sbpl_string, seatbelt_credential_files,
};
pub use macos_compiled_profile::{MAX_COMPILED_PROFILE_BYTES, ProfileForm};
pub use macos_vault_fence::compile_vault_fence_profile;
pub use permission_ceiling::{
    ERR_EXEC_APPROVAL_ALREADY_CONSUMED, ERR_EXEC_APPROVAL_CWD_MISMATCH,
    ERR_EXEC_APPROVAL_SCRIPT_HASH_MISMATCH, ERR_EXEC_APPROVAL_UNSANDBOXED_RETRY_NEW_ID,
    ERR_EXEC_APPROVAL_WAIT_TIMED_OUT, ERR_EXEC_REVIEWER_PAYLOAD_INVALID, ERR_FILESYSTEM_ASK_DENIED,
    ERR_TURN_CEILING_ESCALATION_DENIED, ExecApprovalError, ImmutableExecGrant, PermissionCeiling,
    TurnPermissionState,
};
pub use policy::{
    EnvPolicy, FilesystemAskAccess, FilesystemAskRule, MAX_ALLOW_LOCAL_PORTS,
    MAX_FILESYSTEM_ASK_RULES, MAX_POLICY_BYTES, NetworkPolicy, POLICY_VERSION, ResourceLimits,
    SandboxPolicy, is_dangerous_env_key,
};
pub use process_hardening::{
    DEFAULT_HELPER_OOM_SCORE_ADJ, HelperHardeningReport, MAX_OOM_SCORE_ADJ, MIN_OOM_SCORE_ADJ,
    OomScoreOutcome, apply_helper_oom_score_adj, apply_helper_startup_hardening,
    is_process_secret_env_key, mask_environ_buffer_in_place, mask_process_environ_secrets_in_place,
};
#[cfg(unix)]
pub use process_hardening::{restore_default_sigpipe, suppress_sigpipe};
pub use safety_gate::{
    ERR_IMMUTABLE_SAFETY_GATE_DENIED, ImmutableSafetyGate, SafetyGateViolation,
    is_prohibited_bypass_env_key,
};
pub use stream_redact::{RedactText, StreamingPipeRedactor};
pub use unix_paths::candidate_home_dirs_with_policy;
pub use vault_fence::{
    FENCE_CONTROL_NAMES, FENCE_READ_ONLY_DIRS, FENCE_RUNTIME_NAMES, FENCE_SECRET_NAMES,
    FENCE_THREAD_WRITABLE_DIRS, FENCE_WRITABLE_DIRS, FenceDataDir, FenceInputs, FenceMount,
    FencePlan, FenceRefusal, FenceStatus, FenceUnavailable, FolderIdentity, HiddenKind, HiddenPath,
    SandboxMode, ToolEnv, VAULT_FENCE_POLICY_VERSION, VaultFencePolicy, display_sockets,
    system_tool_paths, tmux_folders,
};
#[cfg(unix)]
pub use vault_fence::{
    InstallInputs, MachineProbe, if_there, install_paths, prepare_terminal_folders,
    terminal_folders,
};
pub use windows::{
    AppContainerPlan, CAPABILITY_INTERNET_CLIENT, CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER,
    CapabilitySid, DEFAULT_PLANNING_APP_CONTAINER_SID, JobObjectLimitsPlan, PathAccessMask,
    PathAclEntry, WFP_BLOCK_RULE_WEIGHT, WFP_ERROR_ACCESS_DENIED, WFP_ERROR_BFE_NOT_RUNNING,
    WFP_PERMIT_RULE_WEIGHT, WFP_SANDBOX_SUBLAYER_NAME, WIN32_ERROR_ACCESS_DENIED,
    WINDOWS_DENY_DELETE_RIGHTS, WINDOWS_DENY_WRITE_RIGHTS, WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED,
    WfpApplyOutcome, WfpEnforcementMode, WfpFilterRule, WfpIpProtocol, WfpLayer, WfpRemoteAddr,
    WfpRuleAction, WfpSessionGuard, WindowsEnvIsolationPlan, WindowsRestrictedTokenPlan,
    WindowsSandboxPlan, WindowsTokenMode, WindowsWfpEgressPlan, apply_windows_wfp_egress_plan,
    build_windows_env_block, build_windows_plan, build_windows_plan_for_profile,
    build_windows_plan_with_wfp, build_windows_restricted_token_plan,
    build_windows_wfp_egress_plan, classify_wfp_open_error, is_dangerous_windows_env_key,
    is_dangerous_windows_link_target, is_windows_reserved_device_segment,
    scrub_windows_environment, validate_app_container_sid, validate_windows_file_link_target,
    validate_windows_token_flags_for_deny_reads,
};

#[cfg(unix)]
pub use launch::LaunchStatus;
pub use launch::{
    INHERITED_AGY_ENV_KEYS, INHERITED_AGY_ENV_PREFIXES, NON_INTERACTIVE_GIT_SHELL_ENV,
    apply_non_interactive_git_env, is_default_stripped_inherited_agent_env_key,
    is_inherited_agy_env_key, is_otel_env_key, scrub_inherited_agent_env, scrub_loader_env,
};
#[cfg(unix)]
pub use limits::{
    apply_open_files_limit, apply_rlimits, apply_rlimits_but_open_files, clear_process_environment,
    close_extra_fds, read_policy_bytes_from_fd, read_policy_from_fd,
};
#[cfg(target_os = "linux")]
pub use linux::bwrap::exec_bwrap_sandbox;
#[cfg(target_os = "linux")]
pub use linux::vault_fence::{enter_vault_fence, hide_launcher_from_other_processes};
#[cfg(target_os = "linux")]
pub use linux::{apply_linux, apply_linux_in_private_network};
#[cfg(target_os = "macos")]
pub use macos::{apply_seatbelt, apply_seatbelt_for_homes};
#[cfg(target_os = "macos")]
pub use macos_compiled_profile::compile_vault_fence;
#[cfg(target_os = "macos")]
pub use macos_fenced_processes::{FencedProcess, Unanswered, fenced_processes};
#[cfg(target_os = "macos")]
pub use macos_vault_fence::{enter_vault_fence, enter_vault_fence_with};
#[cfg(windows)]
pub use windows::{
    IsolatedWindowsProcess, WindowsJobGuard, WindowsJobObservedLimits, apply_windows_job,
    apply_windows_job_to_process, is_windows_process_elevated, query_windows_job_limits,
    resume_windows_process_threads, spawn_isolated_windows_process,
};
#[cfg(windows)]
pub use windows_launch::{check_windows_launch, run_windows_launch};

/// Pre-validate and compile the native OS sandbox plan for the current Unix
/// platform without applying kernel restrictions yet.
///
/// Called by `goat2-sandbox-exec` before `clear_process_environment()` so
/// environment-aware checks (such as `$HOME` forbidden-write-root protection)
/// run with the inherited environment still intact, while [`apply_os_sandbox`]
/// re-validates post-clear with `getpwuid_r` defense-in-depth right before
/// kernel enforcement.
#[cfg(unix)]
pub fn validate_os_sandbox_plan(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    #[cfg(target_os = "macos")]
    {
        let _ = macos::compile_seatbelt_profile(policy)?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        #[cfg(target_arch = "x86_64")]
        let arch = linux::SeccompArch::X86_64;
        #[cfg(target_arch = "aarch64")]
        let arch = linux::SeccompArch::Aarch64;
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            let _ = policy;
            return Err(SandboxError::PlatformUnsupported(
                "seccomp filter is only supported on x86_64 and aarch64 Linux",
            ));
        }
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            let _ = linux::build_linux_plan_for_pid(policy, arch, Some(std::process::id()))?;
            Ok(())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = policy;
        Err(SandboxError::PlatformUnsupported(
            "OS sandbox enforcement is only implemented for macOS, Linux, and Windows",
        ))
    }
}

/// Apply the native OS sandbox restriction to the current Unix process.
///
/// Fails closed on unsupported platforms or any kernel error.
#[cfg(unix)]
pub fn apply_os_sandbox(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    #[cfg(target_os = "macos")]
    {
        macos::apply_seatbelt(policy)
    }
    #[cfg(target_os = "linux")]
    {
        linux::apply_linux(policy)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = policy;
        Err(SandboxError::PlatformUnsupported(
            "OS sandbox enforcement is only implemented for macOS, Linux, and Windows",
        ))
    }
}
