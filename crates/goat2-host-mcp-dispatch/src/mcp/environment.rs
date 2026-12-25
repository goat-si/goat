//! `environment.read` (`goat_environment_read`) MCP handler.
//!
//! Returns a read-only summary of host OS, runtime metadata, and bounded `--version` probes
//! for allowlisted developer toolchains. Never reads or exposes raw environment variables,
//! tokens, credentials, process command lines, or private host paths.

use std::future::Future;
use std::process::Stdio;
use std::time::Duration;

use goat2_engine_api::vault_fence::FencedCommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;

/// Allowlisted safe developer binaries probed when `includeToolchains` is enabled.
pub(crate) const ALLOWED_TOOLCHAINS: &[&str] =
    &["git", "rustc", "cargo", "node", "pnpm", "python3"];

/// Hard wall-clock timeout per toolchain `--version` probe.
const TOOLCHAIN_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Maximum characters preserved in a reported toolchain version line.
const MAX_VERSION_CHARS: usize = 120;

/// Maximum characters preserved in a sanitized hostname.
const MAX_HOSTNAME_CHARS: usize = 128;

// The `environment.read` arguments live in goat2-host-ports (the router validates with them).
pub use goat2_host_ports::mcp::environment::*;

/// Result of probing one allowlisted developer toolchain binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolchainInfo {
    pub name: String,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

fn sanitize_single_line(raw: &str, max_chars: usize) -> Option<String> {
    let first = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut out = String::new();
    for ch in first.chars() {
        if ch.is_control() {
            continue;
        }
        if out.chars().count() >= max_chars {
            break;
        }
        out.push(ch);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn safe_hostname(host: &Host) -> String {
    let raw = WsHost::this_machine(host)
        .map(|m| m.name)
        .unwrap_or_else(goat2_fleet::label::machine_label);
    sanitize_single_line(&raw, MAX_HOSTNAME_CHARS).unwrap_or_else(|| "unknown".to_owned())
}

/// Probes one allowlisted binary with `--version` under a strict 2-second timeout.
pub(crate) async fn probe_toolchain(name: &'static str) -> ToolchainInfo {
    if !ALLOWED_TOOLCHAINS.contains(&name) {
        return ToolchainInfo {
            name: name.to_owned(),
            available: false,
            version: None,
        };
    }

    let output = match toolchain_version(name).await {
        Ok(Some(out)) => out,
        _ => {
            return ToolchainInfo {
                name: name.to_owned(),
                available: false,
                version: None,
            };
        }
    };

    if !output.status.success() {
        return ToolchainInfo {
            name: name.to_owned(),
            available: false,
            version: None,
        };
    }

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    let version = sanitize_single_line(&stdout_str, MAX_VERSION_CHARS)
        .or_else(|| sanitize_single_line(&stderr_str, MAX_VERSION_CHARS));

    ToolchainInfo {
        name: name.to_owned(),
        available: true,
        version,
    }
}

/// What `name --version` says, None when it takes too long. Toolchains lie in folders agents can change, so with the Vault
/// fence they run behind it. The wait for the launcher is not part of the limit.
async fn toolchain_version(name: &'static str) -> std::io::Result<Option<std::process::Output>> {
    let logged = |error: &std::io::Error| {
        goat2_host_kit::fenced_start::log_refusal(name, error);
    };
    let found = goat2_host_kit::fenced_start::find_program(name)
        .await
        .inspect_err(logged)?;
    if let Some(request) = found.fence {
        let launcher = FencedCommand::new(request, found.path)
            .arg("--version")
            .spawn()
            .inspect_err(logged)?;
        let child = launcher.confirm().await.inspect_err(logged)?;
        let mut group = goat2_engine_api::GroupGuard::new(child.id());
        let output = child.wait_with_output();
        tokio::pin!(output);
        return match tokio::time::timeout(TOOLCHAIN_PROBE_TIMEOUT, &mut output).await {
            Ok(output) => {
                // Its number is free again.
                group.disarm();
                output.map(Some)
            }
            Err(_) => {
                group.kill_now();
                Ok(None)
            }
        };
    }
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut cmd = tokio::process::Command::new(found.path);
    cmd.no_console_window();
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = goat2_engine_api::spawn_guard::tokio_output(&mut cmd);
    let output = tokio::time::timeout(TOOLCHAIN_PROBE_TIMEOUT, output).await;
    output.ok().transpose()
}

/// Executes `environment.read` using an injectable toolchain prober for deterministic testing.
pub(crate) async fn execute_with_prober<F, Fut>(
    host: &Host,
    caller: &Caller,
    args: EnvironmentReadArgs,
    prober: F,
) -> SurfaceResult
where
    F: Fn(&'static str) -> Fut,
    Fut: Future<Output = ToolchainInfo>,
{
    let include_toolchains = args.include_toolchains.unwrap_or(true);
    let cpu_count = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    let data_dir_configured = !host.options().data_dir.as_os_str().is_empty();

    let workspace_info = host.store().card(&caller.thread_id).map(|card| {
        let mode = card
            .workspace
            .as_ref()
            .map(|ws| ws.mode.as_str().to_owned());
        let has_workspace = card.resolved_cwd_option().is_some();
        let mut obj = serde_json::Map::new();
        obj.insert("hasWorkspace".into(), json!(has_workspace));
        if let Some(m) = mode {
            obj.insert("mode".into(), json!(m));
        }
        Value::Object(obj)
    });

    let mut runtime = serde_json::Map::new();
    runtime.insert("hostVersion".into(), json!(env!("CARGO_PKG_VERSION")));
    runtime.insert("cpuCount".into(), json!(cpu_count));
    runtime.insert("dataDirConfigured".into(), json!(data_dir_configured));
    if let Some(ws) = workspace_info {
        runtime.insert("workspace".into(), ws);
    }

    let mut payload = serde_json::Map::new();
    payload.insert(
        "os".into(),
        json!({
            "family": std::env::consts::FAMILY,
            "name": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "hostname": safe_hostname(host),
        }),
    );
    payload.insert("runtime".into(), Value::Object(runtime));

    if include_toolchains {
        let futures = ALLOWED_TOOLCHAINS.iter().copied().map(&prober);
        let toolchains = futures_util::future::join_all(futures).await;
        payload.insert("toolchains".into(), json!(toolchains));
    }

    SurfaceResult::ok(Value::Object(payload))
}

/// Host entrypoint for `environment.read`.
pub(crate) async fn handle_read(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: EnvironmentReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                err.to_string(),
                false,
            );
        }
    };
    execute_with_prober(host, caller, args, probe_toolchain).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_single_line_trims_strips_controls_and_caps_length() {
        assert_eq!(
            sanitize_single_line("\n  rustc 1.95.0\x07 (abc)\nsecond line", 120),
            Some("rustc 1.95.0 (abc)".to_owned())
        );
        let long = "x".repeat(200);
        let capped = sanitize_single_line(&long, MAX_VERSION_CHARS).unwrap();
        assert_eq!(capped.chars().count(), MAX_VERSION_CHARS);
        assert_eq!(sanitize_single_line("   \n\t\n", 120), None);
    }

    #[tokio::test]
    async fn probe_toolchain_refuses_non_allowlisted_binary() {
        let info = probe_toolchain("printenv").await;
        assert!(!info.available);
        assert!(info.version.is_none());
    }

    #[tokio::test]
    async fn probe_toolchain_probes_git_when_available() {
        let info = probe_toolchain("git").await;
        assert_eq!(info.name, "git");
        if info.available {
            let ver = info.version.expect("git version string");
            assert!(ver.chars().count() <= MAX_VERSION_CHARS);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_toolchain_runs_behind_the_fence_or_not_at_all() {
        use goat2_host_kit::fenced_start::test_support::FakeFence;

        let (fence, seen) = FakeFence::working().on_this_thread();
        let info = probe_toolchain("git").await;
        assert!(info.available && info.version.is_some(), "{info:?}");
        let starts = fence.starts();
        assert_eq!(starts.len(), 1);
        assert!(starts[0].ends_with("/git --version"), "{starts:?}");
        assert_eq!(fence.asked(), ["Startup"]);
        drop(seen);

        let (fence, _seen) = FakeFence::refusing("installation_unusable").on_this_thread();
        assert!(!probe_toolchain("git").await.available);
        assert_eq!(fence.starts().len(), 0);
    }
}
