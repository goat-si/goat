//! Git Bash env-var command transport and WindowsApps stub guard for Windows sandbox launches.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use super::{SandboxError, failed};

pub(super) const GIT_BASH_CMD_ENV_VAR: &str = "GOAT2_BASH_CMD";
pub(super) const GIT_BASH_TMP_VAR: &str = "__goat2_cmd";
const GIT_BASH_ENV_TRANSPORT_THRESHOLD: usize = 4_096;
pub(super) const GIT_BASH_ENV_EVAL_TRAMPOLINE: &str = r#"__goat2_cmd="$GOAT2_BASH_CMD"; unset GOAT2_BASH_CMD; export -n __goat2_cmd 2>/dev/null || true; eval -- "$__goat2_cmd""#;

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

/// Locate the index of the command string operand for a POSIX/bash `-c` option before `--` or
/// any script operand, handling combined short flags (`-lc`, `-ec`) and `-c -- <cmd>`.
fn find_bash_c_command_index(args: &[OsString]) -> Option<usize> {
    let mut i = 0usize;
    while i < args.len() {
        let token = args[i].to_str()?;
        if token == "--" {
            return None;
        }
        if token == "-o" || token == "+o" {
            i += 2;
            continue;
        }
        if token.starts_with("--") {
            i += 1;
            continue;
        }
        if let Some(flags) = token.strip_prefix('-').filter(|f| !f.is_empty()) {
            if flags.contains('c') {
                let mut cmd_idx = i + 1;
                if args.get(cmd_idx).and_then(|a| a.to_str()) == Some("--") {
                    cmd_idx += 1;
                }
                return (cmd_idx < args.len()).then_some(cmd_idx);
            }
            i += 1;
            continue;
        }
        if token.starts_with('+') && token.len() > 1 {
            i += 1;
            continue;
        }
        return None;
    }
    None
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
    let Some(idx) = is_bash.then(|| find_bash_c_command_index(args)).flatten() else {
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
