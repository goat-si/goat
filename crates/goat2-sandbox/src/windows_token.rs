//! Windows restricted-token (`WRITE_RESTRICTED`) fail-closed policy validation.
//!
//! On Windows, `CreateRestrictedToken(..., WRITE_RESTRICTED, ...)` evaluates restricting SIDs
//! ONLY for write access checks; read access checks bypass restricting SIDs. Consequently, a
//! `WRITE_RESTRICTED` token CANNOT enforce deny-read or credential-mask paths. Any attempt to
//! use `WRITE_RESTRICTED` when deny-read or masked paths are configured MUST fail closed cleanly.

use std::path::{Path, PathBuf};

use crate::credentials::windows_credential_targets_for_profile;
use crate::error::SandboxError;
use crate::policy::SandboxPolicy;
use crate::safety_gate::ImmutableSafetyGate;
use crate::windows::{WindowsSandboxPlan, build_windows_plan_for_profile};
use crate::windows_paths::validate_windows_file_link_target;

/// Win32 `CreateRestrictedToken` `WRITE_RESTRICTED` flag (`0x0008`).
pub const WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED: u32 = 0x0008;

/// Windows token isolation backend selected for sandbox enforcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsTokenMode {
    /// Full AppContainer isolation (supports explicit ACL grants and credential masking).
    AppContainer,
    /// Restricted token with `WRITE_RESTRICTED` (write-only restriction; cannot enforce deny-read).
    WriteRestricted,
}

/// Validated Windows token plan produced by [`build_windows_restricted_token_plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsRestrictedTokenPlan {
    pub mode: WindowsTokenMode,
    pub flags: u32,
    pub deny_read_paths: Vec<PathBuf>,
    pub sandbox_plan: Option<WindowsSandboxPlan>,
}

/// Fail closed when `flags` includes [`WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED`] while any deny-read
/// path must be enforced.
pub fn validate_windows_token_flags_for_deny_reads(
    flags: u32,
    deny_read_paths: &[PathBuf],
) -> Result<(), SandboxError> {
    if (flags & WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED) != 0 && !deny_read_paths.is_empty() {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_write_restricted_token",
            detail: format!(
                "Windows WRITE_RESTRICTED token cannot enforce {} deny-read path(s); failing closed instead of allowing read bypass",
                deny_read_paths.len()
            ),
        });
    }
    Ok(())
}

/// Compile and validate a Windows token plan for `policy`, `explicit_deny_read_paths`, and `mode`.
///
/// Security invariants:
/// - Validates every explicit deny-read path against cross-OS dangerous Windows link targets.
/// - Fails closed with `stage: "windows_write_restricted_token"` whenever `WriteRestricted` mode
///   is requested alongside ANY deny-read path (`explicit_deny_read_paths`, `policy.masked_paths`,
///   or `policy.mask_credentials == true`), because `WRITE_RESTRICTED` tokens only restrict writes
///   and cannot enforce read denials.
/// - Enforces [`ImmutableSafetyGate`] before returning a plan.
pub fn build_windows_restricted_token_plan(
    policy: &SandboxPolicy,
    user_profile: Option<&Path>,
    explicit_deny_read_paths: &[PathBuf],
    mode: WindowsTokenMode,
) -> Result<WindowsRestrictedTokenPlan, SandboxError> {
    policy.validate()?;

    let mut deny_read_paths = Vec::new();
    for path in explicit_deny_read_paths {
        let Some(raw) = path.to_str() else {
            return Err(SandboxError::InvalidPath {
                field: "deny_read_paths",
                path: path.to_string_lossy().into_owned(),
                reason: "path must be valid UTF-8",
            });
        };
        validate_windows_file_link_target("deny_read_paths", raw)?;
        deny_read_paths.push(path.clone());
    }
    deny_read_paths.extend(policy.masked_paths.iter().cloned());
    if policy.mask_credentials
        && let Some(profile) = user_profile
    {
        let granted = [policy.read_paths.as_slice(), &policy.write_paths].concat();
        deny_read_paths.extend(
            windows_credential_targets_for_profile(profile, &granted)
                .into_iter()
                .map(|t| t.path),
        );
    }

    match mode {
        WindowsTokenMode::WriteRestricted => {
            validate_windows_token_flags_for_deny_reads(
                WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED,
                &deny_read_paths,
            )?;
            if policy.mask_credentials {
                return Err(SandboxError::EnforcementFailed {
                    stage: "windows_write_restricted_token",
                    detail: "Windows WRITE_RESTRICTED token cannot enforce credential read masking; use AppContainer isolation"
                        .to_string(),
                });
            }
            ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;
            Ok(WindowsRestrictedTokenPlan {
                mode,
                flags: WINDOWS_TOKEN_FLAG_WRITE_RESTRICTED,
                deny_read_paths,
                sandbox_plan: None,
            })
        }
        WindowsTokenMode::AppContainer => {
            let sandbox_plan = build_windows_plan_for_profile(policy, user_profile)?;
            Ok(WindowsRestrictedTokenPlan {
                mode,
                flags: 0,
                deny_read_paths,
                sandbox_plan: Some(sandbox_plan),
            })
        }
    }
}
