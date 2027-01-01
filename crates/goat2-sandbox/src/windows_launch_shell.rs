//! Git Bash env-var command transport and WindowsApps stub guard for Windows sandbox launches.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use super::{SandboxError, failed};

pub(super) const GIT_BASH_CMD_ENV_VAR: &str = "GOAT2_BASH_CMD";
const GIT_BASH_ENV_TRANSPORT_THRESHOLD: usize = 4_096;
pub(super) const GIT_BASH_ENV_EVAL_TRAMPOLINE: &str =
    r#"__goat2_cmd="$GOAT2_BASH_CMD"; unset GOAT2_BASH_CMD; eval -- "$__goat2_cmd""#;

/// Returns true for the Microsoft Store WSL App Execution Alias stub (`...\WindowsApps\bash.exe`).
pub(super) fn is_windows_apps_bash_stub(program: &Path) -> bool {
    let raw = program.to_string_lossy();
    let mut parts = raw.rsplit(['\\', '/']).filter(|s| !s.is_empty());
    let Some(name) = parts.next() else {
        return false;
    };
    (name.eq_ignore_ascii_case("bash.exe") || name.eq_ignore_ascii_case("bash"))
        && parts.any(|s| s.eq_ignore_ascii_case("windowsapps"))
}

/// Rewritten Git Bash launch arguments and optional env-var command transport entry.
pub(super) struct PreparedGitBashLaunch {
    pub(super) args: Vec<OsString>,
    pub(super) env_var: Option<(&'static str, String)>,
}

/// Transport long or backslash-bearing Git Bash `-c <cmd>` commands via env var (unset before eval).
pub(super) fn prepare_git_bash_launch(
    program: &Path,
    args: &[OsString],
) -> Result<PreparedGitBashLaunch, SandboxError> {
    let is_bash = program
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|n| n.eq_ignore_ascii_case("bash.exe") || n.eq_ignore_ascii_case("sh.exe"));
    let Some(idx) = is_bash
        .then(|| {
            args.iter()
                .position(|a| a == "-c" || a == "-lc")
                .map(|i| i + 1)
        })
        .flatten()
        .filter(|&i| i < args.len())
    else {
        return Ok(PreparedGitBashLaunch {
            args: args.to_vec(),
            env_var: None,
        });
    };
    let Some(cmd) = args[idx]
        .to_str()
        .filter(|c| c.len() >= GIT_BASH_ENV_TRANSPORT_THRESHOLD || c.contains(['\\', '\n', '\r']))
    else {
        return Ok(PreparedGitBashLaunch {
            args: args.to_vec(),
            env_var: None,
        });
    };
    if cmd.contains('\0') {
        return Err(failed("a Git Bash command holds a NUL"));
    }
    let mut rewritten = args.to_vec();
    rewritten[idx] = OsString::from(GIT_BASH_ENV_EVAL_TRAMPOLINE);
    Ok(PreparedGitBashLaunch {
        args: rewritten,
        env_var: Some((GIT_BASH_CMD_ENV_VAR, cmd.to_owned())),
    })
}
