//! Per-session process isolation guardrail for Antigravity ACP sessions.
//!
//! GOAT 2 enforces one dedicated OS process (and process group) per Antigravity session by
//! default. Sharing a single `agy` process across sessions couples cancellation, stream-EOF
//! recovery restarts, and session state across unrelated threads, so any experimental
//! shared-process mode is strictly opt-in behind [`EXPERIMENTAL_SHARED_PROCESS_ENV`].

use std::fmt;

/// Opt-in environment flag required to allow experimental shared-process execution for
/// Antigravity ACP sessions. Unset, empty, or any non-truthy value enforces per-session isolation.
pub const EXPERIMENTAL_SHARED_PROCESS_ENV: &str = "GOAT2_ANTIGRAVITY_EXPERIMENTAL_SHARED_PROCESS";

/// Process isolation mode for Antigravity ACP sessions.
///
/// Defaults to [`ProcessIsolationMode::PerSession`], guaranteeing each session runs in its own
/// OS process and process group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProcessIsolationMode {
    /// Mandatory default: every Antigravity session spawns its own dedicated OS process.
    #[default]
    PerSession,
    /// Experimental shared-process mode; permitted only when [`EXPERIMENTAL_SHARED_PROCESS_ENV`]
    /// is explicitly set to a truthy value (`1` or `true`).
    ExperimentalSharedProcess,
}

/// Refusal returned when a caller requests shared-process execution without the explicit opt-in
/// environment flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedProcessDenied {
    pub env_flag: &'static str,
    pub reason: String,
}

impl fmt::Display for SharedProcessDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for SharedProcessDenied {}

/// Strict truthy check for [`EXPERIMENTAL_SHARED_PROCESS_ENV`] (`"1"` or `"true"`, case-insensitive).
pub fn is_shared_process_opt_in_value(value: Option<&str>) -> bool {
    value
        .map(str::trim)
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Resolve the active process isolation policy using a custom environment lookup (for tests).
pub fn resolve_process_isolation_with<F>(get_env: F) -> ProcessIsolationMode
where
    F: Fn(&str) -> Option<String>,
{
    if is_shared_process_opt_in_value(get_env(EXPERIMENTAL_SHARED_PROCESS_ENV).as_deref()) {
        ProcessIsolationMode::ExperimentalSharedProcess
    } else {
        ProcessIsolationMode::PerSession
    }
}

/// Resolve the active process isolation policy from the current process environment.
pub fn resolve_process_isolation_from_env() -> ProcessIsolationMode {
    resolve_process_isolation_with(|key| std::env::var(key).ok())
}

/// Enforce per-session process isolation unless `requested` is `PerSession` or the explicit
/// experimental env flag opts into shared-process mode.
pub fn enforce_process_isolation_with<F>(
    requested: ProcessIsolationMode,
    get_env: F,
) -> Result<ProcessIsolationMode, SharedProcessDenied>
where
    F: Fn(&str) -> Option<String>,
{
    match requested {
        ProcessIsolationMode::PerSession => Ok(ProcessIsolationMode::PerSession),
        ProcessIsolationMode::ExperimentalSharedProcess => {
            if resolve_process_isolation_with(get_env)
                == ProcessIsolationMode::ExperimentalSharedProcess
            {
                Ok(ProcessIsolationMode::ExperimentalSharedProcess)
            } else {
                Err(SharedProcessDenied {
                    env_flag: EXPERIMENTAL_SHARED_PROCESS_ENV,
                    reason: format!(
                        "Antigravity defaults to per-session process isolation; set {}=1 to opt into experimental shared-process mode.",
                        EXPERIMENTAL_SHARED_PROCESS_ENV
                    ),
                })
            }
        }
    }
}

/// Enforce per-session process isolation against the current process environment.
pub fn enforce_process_isolation(
    requested: ProcessIsolationMode,
) -> Result<ProcessIsolationMode, SharedProcessDenied> {
    enforce_process_isolation_with(requested, |key| std::env::var(key).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_isolation_defaults_to_per_session_and_gates_experimental_shared_mode() {
        assert_eq!(
            ProcessIsolationMode::default(),
            ProcessIsolationMode::PerSession
        );
        assert_eq!(
            resolve_process_isolation_with(|_| None),
            ProcessIsolationMode::PerSession
        );
        for disabled in ["", "0", "false", "no", "shared"] {
            assert_eq!(
                resolve_process_isolation_with(|_| Some(disabled.to_owned())),
                ProcessIsolationMode::PerSession
            );
            let denied = enforce_process_isolation_with(
                ProcessIsolationMode::ExperimentalSharedProcess,
                |_| Some(disabled.to_owned()),
            )
            .expect_err("shared process must be refused without opt-in");
            assert_eq!(denied.env_flag, EXPERIMENTAL_SHARED_PROCESS_ENV);
        }
        for enabled in ["1", "true", "TRUE"] {
            let env = |k: &str| (k == EXPERIMENTAL_SHARED_PROCESS_ENV).then(|| enabled.to_owned());
            assert_eq!(
                resolve_process_isolation_with(env),
                ProcessIsolationMode::ExperimentalSharedProcess
            );
            assert_eq!(
                enforce_process_isolation_with(
                    ProcessIsolationMode::ExperimentalSharedProcess,
                    env,
                ),
                Ok(ProcessIsolationMode::ExperimentalSharedProcess)
            );
        }
    }
}
