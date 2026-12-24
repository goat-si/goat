//! Captured-stdio sandbox command builder for H-28 dynamic workflows.
//!
//! Kept alongside `sandbox.rs` so `sandbox.rs` stays under the 1,000-line file budget while
//! re-exporting [`prepare_sandboxed_captured_tokio_command`] from `crate::sandbox`.

use std::ffi::OsStr;
use std::path::Path;

#[cfg(unix)]
use std::collections::BTreeMap;

#[cfg(windows)]
use goat2_sandbox::SandboxError;
#[cfg(unix)]
use goat2_sandbox::is_dangerous_env_key;
use goat2_sandbox::{SandboxPolicy, StreamingPipeRedactor};

#[cfg(unix)]
use crate::sandbox::{
    DEFAULT_SANDBOX_ENV_ALLOW_KEYS, create_unlinked_policy_file, resolve_launcher_binary,
};
use crate::sandbox::{HostSandboxError, validate_platform_plan};

/// Prepare a sandboxed [`tokio::process::Command`] executing `program` with `args` under `policy`
/// while preserving piped `stdout` and `stderr` for bounded streaming capture (H-28 dynamic
/// workflows).
///
/// Security invariants:
/// - Eagerly validates the platform sandbox plan and resolves `goat2-sandbox-exec` fail-closed.
/// - Applies `policy.block_exec_hijacking` (`validate_posix_exec_target`) before spawning.
/// - Never uses `CommandExt::pre_exec` (zero macOS fork hazard, passes `production-pre-exec`).
/// - Clears inherited host secrets before `/bin/sh` while preserving `HOME` (needed by
///   `goat2-sandbox-exec` step-3 `$HOME` validation before it clears env again) and safe baseline
///   keys plus non-dangerous `env_overrides`.
/// - Delivers the serialized policy over a sealed unlinked fd moved to `--policy-fd 3`, sets
///   child stdin to `/dev/null`, and leaves `stdout` and `stderr` piped for bounded capture.
pub fn prepare_sandboxed_captured_tokio_command<S, I>(
    program: &Path,
    args: I,
    cwd: &Path,
    env_overrides: &[(String, String)],
    policy: &SandboxPolicy,
    launcher_bin: Option<&Path>,
) -> Result<tokio::process::Command, HostSandboxError>
where
    S: AsRef<OsStr>,
    I: IntoIterator<Item = S>,
{
    validate_platform_plan(policy)?;

    #[cfg(unix)]
    {
        if policy.block_exec_hijacking {
            let mut check_env: BTreeMap<String, String> = policy.env.set.clone();
            for (k, v) in env_overrides {
                if !is_dangerous_env_key(k) {
                    check_env.insert(k.clone(), v.clone());
                }
            }
            if !check_env.contains_key("PATH")
                && let Ok(host_path) = std::env::var("PATH")
            {
                check_env.insert("PATH".to_owned(), host_path);
            }
            goat2_sandbox::validate_posix_exec_target(program, &check_env)?;
        }
        let launcher = resolve_launcher_binary(launcher_bin)?;
        let payload = serde_json::to_vec(policy)
            .map_err(|err| HostSandboxError::SerializePolicy(err.to_string()))?;
        let policy_file = create_unlinked_policy_file(&payload)?;
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", r#"exec "$0" "$@" 3<&0 0</dev/null"#])
            .arg(launcher)
            .args(["--policy-fd", "3", "--"])
            .arg(program)
            .args(args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::from(policy_file))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .env_clear();
        // Preserve only non-dangerous safe baseline keys (including HOME so goat2-sandbox-exec
        // step-3 $HOME write-root protection validates before clearing env again).
        for key in DEFAULT_SANDBOX_ENV_ALLOW_KEYS {
            if !goat2_sandbox::policy::is_dangerous_inherited_env_key(key)
                && let Some(val) = std::env::var_os(key)
            {
                cmd.env(key, val);
            }
        }
        for (k, v) in env_overrides {
            if !is_dangerous_env_key(k) {
                cmd.env(k, v);
            }
        }
        goat2_sandbox::scrub_loader_env(&mut cmd);
        Ok(tokio::process::Command::from(cmd))
    }

    #[cfg(windows)]
    {
        let _ = (program, args, cwd, env_overrides, launcher_bin);
        Err(HostSandboxError::Policy(SandboxError::PlatformUnsupported(
            "Windows filesystem/network sandbox enforcement is not yet implemented; dynamic workflow execution fails closed",
        )))
    }
}

/// The redactor for one output pipe of a sandboxed child: the shared rules with every live secret,
/// and the values of `env_overrides` whose names say they are secret.
pub fn captured_output_redactor(env_overrides: &[(String, String)]) -> StreamingPipeRedactor {
    use goat2_secret_redaction::live::{MIN_LIVE_SECRET_BYTES, max_live_secret_len};

    let secrets = env_overrides
        .iter()
        .filter(|(name, value)| {
            value.len() >= MIN_LIVE_SECRET_BYTES
                && (goat2_secret_redaction::is_secret_name(name)
                    || goat2_sandbox::is_sensitive_credential_env_key(name))
        })
        .map(|(_, value)| value.clone().into_bytes());
    StreamingPipeRedactor::new(
        secrets,
        max_live_secret_len(),
        Box::new(goat2_secret_redaction::redact_text),
    )
}

#[cfg(all(test, unix))]
#[test]
fn captured_command_keeps_only_the_host_search_path() {
    // Exercise the real host PATH lookup without mutating the parallel test process.
    const SAFE: &str = "/usr/bin:/bin";
    const UNSAFE: &str = "/tmp:/usr/bin:/bin";
    if std::env::var_os("CAPTURE_PATH_CASE").is_none() {
        for path in [SAFE, UNSAFE] {
            let output = std::process::Command::new(crate::test_self_exe())
                .args([
                    "--exact",
                    "sandbox_capture::captured_command_keeps_only_the_host_search_path",
                ])
                .env_clear()
                .env("CAPTURE_PATH_CASE", path)
                .env("PATH", path)
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{output:?}"
            );
        }
        return;
    }
    let path = std::env::var("CAPTURE_PATH_CASE").unwrap();
    assert_eq!(std::env::var("PATH").unwrap(), path);
    let policy = SandboxPolicy::default();
    let exe = std::env::current_exe().unwrap();
    let command = prepare_sandboxed_captured_tokio_command(
        &exe,
        ["arg"],
        exe.parent().unwrap(),
        &[
            ("PATH".into(), "/override".into()),
            ("Path".into(), "/override".into()),
            ("LD_DEBUG".into(), "value".into()),
            ("GIT_SSH_COMMAND".into(), "value".into()),
            ("APP_PATH".into(), "kept".into()),
        ],
        &policy,
        Some(&exe),
    );
    if path == UNSAFE {
        assert!(matches!(
            command,
            Err(HostSandboxError::Policy(
                goat2_sandbox::SandboxError::ExecHijackBlocked { .. }
            ))
        ));
        return;
    }
    assert_eq!(path, SAFE);
    let command = command.unwrap();
    let value = |name: &str| {
        command
            .as_std()
            .get_envs()
            .find_map(|(k, v)| (k == name).then_some(v))
            .flatten()
    };
    assert!(value("PATH") == std::env::var_os("PATH").as_deref());
    for key in ["Path", "LD_DEBUG", "GIT_SSH_COMMAND"] {
        assert!(value(key).is_none(), "{key}");
    }
    assert_eq!(value("APP_PATH"), Some(OsStr::new("kept")));
}
