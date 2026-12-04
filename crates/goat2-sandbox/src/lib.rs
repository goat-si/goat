//! Cross-platform OS sandbox policy compiler and fail-closed runtime enforcement.

pub mod error;
#[cfg(unix)]
pub mod launch;
pub mod limits;
pub mod linux;
pub mod macos;
pub mod policy;
pub mod windows;

pub use error::SandboxError;
pub use linux::{
    BpfInstruction, LandlockNetPortRule, LandlockPathRule, LandlockRulesetPlan, LinuxSandboxPlan,
    SeccompArch, SeccompFilterPlan, build_linux_plan,
};
pub use macos::{compile_seatbelt_profile, escape_sbpl_string};
pub use policy::{
    EnvPolicy, MAX_POLICY_BYTES, NetworkPolicy, POLICY_VERSION, ResourceLimits, SandboxPolicy,
    is_dangerous_env_key,
};
pub use windows::{
    AppContainerPlan, CAPABILITY_INTERNET_CLIENT, CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER,
    CapabilitySid, JobObjectLimitsPlan, PathAccessMask, PathAclEntry, WindowsSandboxPlan,
    build_windows_plan,
};

#[cfg(unix)]
pub use launch::LaunchStatus;
#[cfg(unix)]
pub use limits::{apply_rlimits, clear_process_environment, close_extra_fds, read_policy_from_fd};
#[cfg(target_os = "linux")]
pub use linux::apply_linux;
#[cfg(target_os = "macos")]
pub use macos::apply_seatbelt;
#[cfg(windows)]
pub use windows::{WindowsJobGuard, apply_windows_job, apply_windows_job_to_process};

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
