//! Local `goat2 service` CLI subcommands (`install`, `uninstall`, `status`).
//!
//! Renders and manages user-level launchd plists and systemd units by reusing the host's
//! `crate::service` renderers and marker checks, with an injectable unit directory for pure
//! deterministic testing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::CliOutcome;
use super::args::CliCommand;

/// Marker embedded in every service definition written by GOAT 2.
const SERVICE_MARKER: &str = "GOAT 2 server (goat2-host service)";

/// Supported user service manager platforms for `goat2 service`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServicePlatform {
    Launchd,
    Systemd,
}

impl ServicePlatform {
    /// Detects the native platform for this OS.
    pub fn detect_default() -> Option<Self> {
        match std::env::consts::OS {
            "macos" => Some(Self::Launchd),
            "linux" => Some(Self::Systemd),
            _ => None,
        }
    }

    /// Parses a `--platform` flag value.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "launchd" | "macos" | "darwin" => Some(Self::Launchd),
            "systemd" | "linux" => Some(Self::Systemd),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Launchd => "launchd",
            Self::Systemd => "systemd",
        }
    }
}

/// Validates a custom `--label` value to prevent path traversal or injection.
pub fn validate_label(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("service label must be 1..=128 ASCII characters".into());
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains("..") {
        return Err("service label must not contain '..'".into());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(
            "service label may only contain ASCII letters, digits, '.', '-', and '_'".into(),
        );
    }
    Ok(trimmed.to_owned())
}

/// Executes a `goat2 service` subcommand against the native OS service manager (for live
/// managed invocations) or renders/validates dry-run and non-colliding custom definitions.
pub async fn execute(data_dir: &Path, command: &CliCommand) -> CliOutcome {
    execute_internal(data_dir, command, None).await
}

/// Executes a `goat2 service` subcommand, optionally overriding the target unit directory
/// for deterministic tests.
pub async fn execute_in_dir(
    data_dir: &Path,
    command: &CliCommand,
    unit_dir_override: Option<&Path>,
) -> CliOutcome {
    execute_internal(data_dir, command, unit_dir_override).await
}

fn is_native_platform_match(platform: Option<ServicePlatform>) -> bool {
    match (platform, ServicePlatform::detect_default()) {
        (None, Some(_)) => true,
        (Some(explicit), Some(native)) => explicit == native,
        _ => false,
    }
}

fn is_live_managed_label(data_dir: &Path, platform: ServicePlatform, label: &str) -> bool {
    let abs_dir = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    match platform {
        ServicePlatform::Launchd => {
            let clean = label.strip_suffix(".plist").unwrap_or(label);
            clean == crate::service::label(data_dir) || clean == crate::service::label(&abs_dir)
        }
        ServicePlatform::Systemd => {
            let clean = label.strip_suffix(".service").unwrap_or(label);
            clean == crate::service::unit_base(data_dir)
                || clean == crate::service::unit_base(&abs_dir)
        }
    }
}

const HOST_SERVICE_DISPATCH_TIMEOUT: Duration = Duration::from_secs(30);

async fn dispatch_via_host_binary(
    verb: &str,
    data_dir: &Path,
    explicit_host_bin: Option<&Path>,
) -> CliOutcome {
    let host_bin = match resolve_host_bin(explicit_host_bin) {
        Ok(path) => path,
        Err(outcome) => return outcome,
    };
    let abs_dir = match std::path::absolute(data_dir) {
        Ok(dir) => dir,
        Err(err) => {
            return CliOutcome::error("invalid_data_dir", format!("invalid data directory: {err}"));
        }
    };
    dispatch_via_host_binary_exe(&host_bin, verb, &abs_dir).await
}

async fn dispatch_via_host_binary_exe(host_bin: &Path, verb: &str, abs_dir: &Path) -> CliOutcome {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let unit = native_unit(abs_dir);
    let unit_existed = unit.as_ref().map(|(_, _, path)| path.exists());
    let mut cmd = tokio::process::Command::new(host_bin);
    cmd.no_console_window();
    cmd.args(["service", verb, "--data-dir"])
        .arg(abs_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let output = match tokio::time::timeout(
        HOST_SERVICE_DISPATCH_TIMEOUT,
        goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
    )
    .await
    {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => {
            return CliOutcome::error(
                "service_dispatch_failed",
                format!(
                    "failed to launch host service command via {}: {err}",
                    host_bin.display()
                ),
            );
        }
        Err(_) => {
            return CliOutcome::error(
                "service_dispatch_failed",
                format!(
                    "host service {verb} timed out after {}s",
                    HOST_SERVICE_DISPATCH_TIMEOUT.as_secs()
                ),
            );
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();

    if output.status.success() {
        let payload = if stdout.is_empty() {
            json!({
                "action": verb,
                "ok": true,
                "dataDir": abs_dir.display().to_string(),
            })
        } else {
            serde_json::from_str::<Value>(&stdout).unwrap_or_else(|_| {
                json!({
                    "action": verb,
                    "ok": true,
                    "output": stdout,
                })
            })
        };
        return CliOutcome::Applied(with_unit_fields(payload, verb, unit, unit_existed));
    }

    let code = output.status.code().unwrap_or(1);
    let err_code = if code == 2 {
        "unsupported_platform"
    } else {
        "service_dispatch_failed"
    };
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("goat2-host service {verb} exited with status {code}")
    };
    CliOutcome::error(err_code, detail)
}

/// The native service unit of `abs_dir` on this OS: its platform, label and unit file.
fn native_unit(abs_dir: &Path) -> Option<(ServicePlatform, String, PathBuf)> {
    let platform = ServicePlatform::detect_default()?;
    let (label, filename) = resolve_label_and_filename(abs_dir, platform, None).ok()?;
    let dir = default_unit_dir(platform).ok()?;
    Some((platform, label, dir.join(filename)))
}

/// `goat2-host service` reports its manager (`manager`), unit (`name`), the service's state
/// (`running`) and the host's own status (`server`); `goat2 service` reports and prints the platform,
/// label, unit file and host state (#5517: every field printed "-" and a running host read
/// "stopped"). Fields the host's report already has are kept; an uninstall also says whether the
/// unit file was there and is gone.
fn with_unit_fields(
    mut payload: Value,
    verb: &str,
    unit: Option<(ServicePlatform, String, PathBuf)>,
    unit_existed: Option<bool>,
) -> Value {
    let Some(obj) = payload.as_object_mut() else {
        return payload;
    };
    obj.entry("action").or_insert_with(|| json!(verb));
    if let Some((platform, label, path)) = unit {
        let reported = obj
            .get("manager")
            .and_then(Value::as_str)
            .map(str::to_owned);
        obj.entry("platform")
            .or_insert_with(|| json!(reported.unwrap_or_else(|| platform.as_str().to_owned())));
        let named = obj
            .get("name")
            .and_then(Value::as_str)
            .map(|n| n.trim_end_matches(".service").trim_end_matches(".plist").to_owned());
        obj.entry("label")
            .or_insert_with(|| json!(named.unwrap_or(label)));
        obj.entry("unitPath")
            .or_insert_with(|| json!(path.to_string_lossy()));
        if verb == "uninstall"
            && let Some(existed) = unit_existed
        {
            obj.entry("existed").or_insert_with(|| json!(existed));
            obj.entry("removed")
                .or_insert_with(|| json!(existed && !path.exists()));
        }
    }
    let server = obj.get("server").cloned();
    if let Some(server) = server.as_ref().filter(|s| s.is_object()) {
        obj.entry("hostRunning")
            .or_insert_with(|| json!(server["running"].as_bool().unwrap_or(false)));
        obj.entry("hostPid").or_insert_with(|| server["pid"].clone());
        obj.entry("hostVersion")
            .or_insert_with(|| server["version"].clone());
    }
    payload
}

async fn execute_internal(
    data_dir: &Path,
    command: &CliCommand,
    unit_dir_override: Option<&Path>,
) -> CliOutcome {
    if unit_dir_override.is_none() {
        match command {
            CliCommand::ServiceInstall {
                dry_run: false,
                platform,
                host_bin,
                label: None,
            } if is_native_platform_match(*platform) => {
                return dispatch_via_host_binary("install", data_dir, host_bin.as_deref()).await;
            }
            CliCommand::ServiceUninstall {
                dry_run: false,
                platform,
                label: None,
            } if is_native_platform_match(*platform) => {
                return dispatch_via_host_binary("uninstall", data_dir, None).await;
            }
            CliCommand::ServiceStatus {
                platform,
                label: None,
            } if is_native_platform_match(*platform) => {
                return dispatch_via_host_binary("status", data_dir, None).await;
            }
            _ => {}
        }
    }

    match command {
        CliCommand::ServiceInstall {
            dry_run,
            platform,
            host_bin,
            label,
        } => execute_install(
            data_dir,
            *dry_run,
            *platform,
            host_bin.as_deref(),
            label.as_deref(),
            unit_dir_override,
        ),
        CliCommand::ServiceUninstall {
            dry_run,
            platform,
            label,
        } => execute_uninstall(
            data_dir,
            *dry_run,
            *platform,
            label.as_deref(),
            unit_dir_override,
        ),
        CliCommand::ServiceStatus { platform, label } => {
            execute_status(data_dir, *platform, label.as_deref(), unit_dir_override)
        }
        _ => CliOutcome::error("invalid_command", "not a service command"),
    }
}

fn resolve_platform(explicit: Option<ServicePlatform>) -> Result<ServicePlatform, CliOutcome> {
    explicit
        .or_else(ServicePlatform::detect_default)
        .ok_or_else(|| {
            CliOutcome::error(
                "unsupported_platform",
                "could not detect service platform for this OS; pass --platform launchd|systemd",
            )
        })
}

fn default_unit_dir(platform: ServicePlatform) -> Result<PathBuf, CliOutcome> {
    let home = crate::config::home_dir().ok_or_else(|| {
        CliOutcome::error(
            "missing_home",
            "cannot determine user home directory for service unit path",
        )
    })?;
    Ok(match platform {
        ServicePlatform::Launchd => home.join("Library/LaunchAgents"),
        ServicePlatform::Systemd => std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("systemd/user"),
    })
}

fn resolve_label_and_filename(
    data_dir: &Path,
    platform: ServicePlatform,
    custom_label: Option<&str>,
) -> Result<(String, String), CliOutcome> {
    let label = match custom_label {
        Some(raw) => validate_label(raw).map_err(|msg| CliOutcome::error("invalid_label", msg))?,
        None => match platform {
            ServicePlatform::Launchd => crate::service::label(data_dir),
            ServicePlatform::Systemd => crate::service::unit_base(data_dir),
        },
    };
    let filename = match platform {
        ServicePlatform::Launchd => {
            if label.ends_with(".plist") {
                label.clone()
            } else {
                format!("{label}.plist")
            }
        }
        ServicePlatform::Systemd => {
            if label.ends_with(".service") {
                label.clone()
            } else {
                format!("{label}.service")
            }
        }
    };
    Ok((label, filename))
}

fn host_bin_filename() -> &'static str {
    if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    }
}

fn resolve_host_bin_with(
    explicit: Option<&Path>,
    env_override: Option<&Path>,
    current_exe: Option<&Path>,
) -> Result<PathBuf, CliOutcome> {
    if let Some(path) = explicit {
        return std::path::absolute(path).map_err(|err| {
            CliOutcome::error(
                "invalid_host_bin",
                format!("invalid --host-bin path: {err}"),
            )
        });
    }
    if let Some(env_path) = env_override
        && !env_path.as_os_str().is_empty()
    {
        return std::path::absolute(env_path).map_err(|err| {
            CliOutcome::error(
                "invalid_host_bin",
                format!("invalid GOAT2_HOST_BIN path: {err}"),
            )
        });
    }
    if let Some(exe) = current_exe {
        let candidate = exe.with_file_name(host_bin_filename());
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(CliOutcome::error(
        "missing_host_bin",
        "Could not locate the goat2-host binary; pass --host-bin <path> or set GOAT2_HOST_BIN.",
    ))
}

fn resolve_host_bin(explicit: Option<&Path>) -> Result<PathBuf, CliOutcome> {
    let env_override = std::env::var_os("GOAT2_HOST_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let current_exe = std::env::current_exe().ok();
    resolve_host_bin_with(explicit, env_override.as_deref(), current_exe.as_deref())
}

fn render_definition(
    data_dir: &Path,
    platform: ServicePlatform,
    host_bin: &Path,
    label: &str,
) -> Result<String, CliOutcome> {
    let abs_data_dir = std::path::absolute(data_dir).map_err(|err| {
        CliOutcome::error("invalid_data_dir", format!("invalid data directory: {err}"))
    })?;
    let abs_exe = std::path::absolute(host_bin).map_err(|err| {
        CliOutcome::error("invalid_host_bin", format!("invalid host binary: {err}"))
    })?;
    let path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
    let spec = crate::service::Spec {
        exe: abs_exe,
        data_dir: abs_data_dir.clone(),
        port: 0,
        path_env,
    };

    match platform {
        ServicePlatform::Launchd => {
            let mut rendered = crate::service::render_plist(&spec)
                .map_err(|err| CliOutcome::error("render_failed", err))?;
            let default_label = crate::service::label(&abs_data_dir);
            let clean_label = label.strip_suffix(".plist").unwrap_or(label);
            if clean_label != default_label {
                rendered = rendered
                    .replace(
                        &format!("<string>{default_label}</string>"),
                        &format!("<string>{clean_label}</string>"),
                    )
                    .replace(
                        &format!("<string>{default_label}.plist</string>"),
                        &format!("<string>{clean_label}.plist</string>"),
                    );
            }
            Ok(rendered)
        }
        ServicePlatform::Systemd => {
            let mut rendered = crate::service::render_unit(&spec)
                .map_err(|err| CliOutcome::error("render_failed", err))?;
            let default_unit = format!("{}.service", crate::service::unit_base(&abs_data_dir));
            let clean_unit = if label.ends_with(".service") {
                label.to_owned()
            } else {
                format!("{label}.service")
            };
            if clean_unit != default_unit {
                rendered = rendered.replace(
                    &format!("Environment=GOAT2_SERVICE_UNIT={default_unit}"),
                    &format!("Environment=GOAT2_SERVICE_UNIT={clean_unit}"),
                );
            }
            Ok(rendered)
        }
    }
}

fn check_existing_unit(path: &Path) -> Result<Option<bool>, CliOutcome> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(CliOutcome::error(
            "io_error",
            format!("unable to inspect {}: {err}", path.display()),
        )),
        Ok(meta) => {
            if !meta.is_file() || meta.file_type().is_symlink() {
                return Err(CliOutcome::error(
                    "foreign_service_unit",
                    format!(
                        "{} is not a regular file; refusing to modify it",
                        path.display()
                    ),
                ));
            }
            let body = fs::read_to_string(path).map_err(|err| {
                CliOutcome::error(
                    "io_error",
                    format!("unable to read {}: {err}", path.display()),
                )
            })?;
            Ok(Some(body.contains(SERVICE_MARKER)))
        }
    }
}

fn execute_install(
    data_dir: &Path,
    dry_run: bool,
    platform: Option<ServicePlatform>,
    host_bin: Option<&Path>,
    custom_label: Option<&str>,
    unit_dir_override: Option<&Path>,
) -> CliOutcome {
    let platform = match resolve_platform(platform) {
        Ok(p) => p,
        Err(err) => return err,
    };
    let (label, filename) = match resolve_label_and_filename(data_dir, platform, custom_label) {
        Ok(pair) => pair,
        Err(err) => return err,
    };
    if !dry_run && unit_dir_override.is_none() && is_live_managed_label(data_dir, platform, &label)
    {
        return CliOutcome::error(
            "managed_service_bypass_refused",
            "Refusing to write the live managed service unit directly; omit --label/--host-bin/--platform to use the native service manager, or pass --dry-run to preview.",
        );
    }
    let unit_dir = match unit_dir_override {
        Some(dir) => dir.to_path_buf(),
        None => match default_unit_dir(platform) {
            Ok(dir) => dir,
            Err(err) => return err,
        },
    };
    let unit_path = unit_dir.join(&filename);
    let host_bin = match resolve_host_bin(host_bin) {
        Ok(p) => p,
        Err(err) => return err,
    };
    let definition = match render_definition(data_dir, platform, &host_bin, &label) {
        Ok(def) => def,
        Err(err) => return err,
    };

    if !dry_run {
        match check_existing_unit(&unit_path) {
            Ok(Some(false)) => {
                return CliOutcome::error(
                    "foreign_service_unit",
                    format!(
                        "{} exists and was not created by GOAT 2; refusing to overwrite",
                        unit_path.display()
                    ),
                );
            }
            Err(err) => return err,
            Ok(None | Some(true)) => {}
        }

        if let Err(err) = fs::create_dir_all(&unit_dir) {
            return CliOutcome::error(
                "io_error",
                format!(
                    "failed to create service directory {}: {err}",
                    unit_dir.display()
                ),
            );
        }
        if let Err(err) = fs::write(&unit_path, &definition) {
            return CliOutcome::error(
                "io_error",
                format!(
                    "failed to write service unit {}: {err}",
                    unit_path.display()
                ),
            );
        }
    }

    CliOutcome::Applied(json!({
        "action": "install",
        "platform": platform.as_str(),
        "label": label,
        "unitPath": unit_path.to_string_lossy(),
        "hostBin": host_bin.to_string_lossy(),
        "dataDir": data_dir.to_string_lossy(),
        "dryRun": dry_run,
        "installed": !dry_run,
        "definition": definition,
    }))
}

fn execute_uninstall(
    data_dir: &Path,
    dry_run: bool,
    platform: Option<ServicePlatform>,
    custom_label: Option<&str>,
    unit_dir_override: Option<&Path>,
) -> CliOutcome {
    let platform = match resolve_platform(platform) {
        Ok(p) => p,
        Err(err) => return err,
    };
    let (label, filename) = match resolve_label_and_filename(data_dir, platform, custom_label) {
        Ok(pair) => pair,
        Err(err) => return err,
    };
    if !dry_run && unit_dir_override.is_none() && is_live_managed_label(data_dir, platform, &label)
    {
        return CliOutcome::error(
            "managed_service_bypass_refused",
            "Refusing to remove the live managed service unit directly; omit --label/--platform to use the native service manager, or pass --dry-run to preview.",
        );
    }
    let unit_dir = match unit_dir_override {
        Some(dir) => dir.to_path_buf(),
        None => match default_unit_dir(platform) {
            Ok(dir) => dir,
            Err(err) => return err,
        },
    };
    let unit_path = unit_dir.join(&filename);

    let existed = match check_existing_unit(&unit_path) {
        Ok(None) => false,
        Ok(Some(true)) => true,
        Ok(Some(false)) => {
            return CliOutcome::error(
                "foreign_service_unit",
                format!(
                    "{} exists and was not created by GOAT 2; refusing to remove",
                    unit_path.display()
                ),
            );
        }
        Err(err) => return err,
    };

    let mut removed = false;
    if existed && !dry_run {
        if let Err(err) = fs::remove_file(&unit_path) {
            return CliOutcome::error(
                "io_error",
                format!("failed to remove {}: {err}", unit_path.display()),
            );
        }
        removed = true;
    }

    CliOutcome::Applied(json!({
        "action": "uninstall",
        "platform": platform.as_str(),
        "label": label,
        "unitPath": unit_path.to_string_lossy(),
        "dryRun": dry_run,
        "existed": existed,
        "removed": removed,
    }))
}

fn execute_status(
    data_dir: &Path,
    platform: Option<ServicePlatform>,
    custom_label: Option<&str>,
    unit_dir_override: Option<&Path>,
) -> CliOutcome {
    let platform = match resolve_platform(platform) {
        Ok(p) => p,
        Err(err) => return err,
    };
    let (label, filename) = match resolve_label_and_filename(data_dir, platform, custom_label) {
        Ok(pair) => pair,
        Err(err) => return err,
    };
    let unit_dir = match unit_dir_override {
        Some(dir) => dir.to_path_buf(),
        None => match default_unit_dir(platform) {
            Ok(dir) => dir,
            Err(err) => return err,
        },
    };
    let unit_path = unit_dir.join(&filename);

    let (installed, managed) = match check_existing_unit(&unit_path) {
        Ok(None) => (false, false),
        Ok(Some(is_managed)) => (true, is_managed),
        Err(_) => (true, false),
    };

    let host_status: Value = crate::server::status(data_dir);
    let host_running = host_status["running"].as_bool().unwrap_or(false);
    let host_pid = host_status["pid"].as_u64();
    let host_version = host_status["version"].as_str().map(str::to_owned);

    CliOutcome::Applied(json!({
        "action": "status",
        "platform": platform.as_str(),
        "label": label,
        "unitPath": unit_path.to_string_lossy(),
        "installed": installed,
        "managed": managed,
        "hostRunning": host_running,
        "hostPid": host_pid,
        "hostVersion": host_version,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn service_install_dry_run_status_and_uninstall_systemd_and_launchd() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let unit_dir = dir.path().join("units");
        let fake_bin = dir.path().join("goat2-host");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(&fake_bin, b"#!/bin/sh\n").unwrap();

        // 1. Dry-run systemd install renders unit without writing disk.
        let dry_cmd = CliCommand::ServiceInstall {
            dry_run: true,
            platform: Some(ServicePlatform::Systemd),
            host_bin: Some(fake_bin.clone()),
            label: Some("goat2-custom".into()),
        };
        let dry_out = execute_in_dir(&data_dir, &dry_cmd, Some(&unit_dir)).await;
        let CliOutcome::Applied(val) = dry_out else {
            panic!("expected Applied, got {dry_out:?}");
        };
        assert_eq!(val["dryRun"], true);
        assert_eq!(val["installed"], false);
        assert_eq!(val["platform"], "systemd");
        assert!(
            val["definition"]
                .as_str()
                .unwrap()
                .contains("GOAT2_SERVICE_UNIT=goat2-custom.service")
        );
        assert!(!unit_dir.join("goat2-custom.service").exists());

        // 2. Real install writes unit file.
        let install_cmd = CliCommand::ServiceInstall {
            dry_run: false,
            platform: Some(ServicePlatform::Systemd),
            host_bin: Some(fake_bin.clone()),
            label: Some("goat2-custom".into()),
        };
        let install_out = execute_in_dir(&data_dir, &install_cmd, Some(&unit_dir)).await;
        assert!(matches!(install_out, CliOutcome::Applied(_)));
        assert!(unit_dir.join("goat2-custom.service").is_file());

        // 3. Status reports installed + managed.
        let status_cmd = CliCommand::ServiceStatus {
            platform: Some(ServicePlatform::Systemd),
            label: Some("goat2-custom".into()),
        };
        let status_out = execute_in_dir(&data_dir, &status_cmd, Some(&unit_dir)).await;
        let CliOutcome::Applied(status) = status_out else {
            panic!("expected Applied, got {status_out:?}");
        };
        assert_eq!(status["installed"], true);
        assert_eq!(status["managed"], true);
        assert_eq!(status["hostRunning"], false);

        // 4. Uninstall dry-run preserves file; real uninstall removes it.
        let uninstall_dry = CliCommand::ServiceUninstall {
            dry_run: true,
            platform: Some(ServicePlatform::Systemd),
            label: Some("goat2-custom".into()),
        };
        let CliOutcome::Applied(u_dry) =
            execute_in_dir(&data_dir, &uninstall_dry, Some(&unit_dir)).await
        else {
            panic!("expected Applied");
        };
        assert_eq!(u_dry["existed"], true);
        assert_eq!(u_dry["removed"], false);
        assert!(unit_dir.join("goat2-custom.service").is_file());

        let uninstall_real = CliCommand::ServiceUninstall {
            dry_run: false,
            platform: Some(ServicePlatform::Systemd),
            label: Some("goat2-custom".into()),
        };
        let CliOutcome::Applied(u_real) =
            execute_in_dir(&data_dir, &uninstall_real, Some(&unit_dir)).await
        else {
            panic!("expected Applied");
        };
        assert_eq!(u_real["existed"], true);
        assert_eq!(u_real["removed"], true);
        assert!(!unit_dir.join("goat2-custom.service").exists());

        // 5. Launchd install dry-run renders plist cleanly with custom label.
        let launchd_cmd = CliCommand::ServiceInstall {
            dry_run: true,
            platform: Some(ServicePlatform::Launchd),
            host_bin: Some(fake_bin),
            label: Some("si.goat.custom".into()),
        };
        let CliOutcome::Applied(plist_val) =
            execute_in_dir(&data_dir, &launchd_cmd, Some(&unit_dir)).await
        else {
            panic!("expected Applied for launchd dry-run");
        };
        let def = plist_val["definition"].as_str().unwrap();
        assert!(def.contains("<string>si.goat.custom</string>"));
        assert!(def.contains("<string>si.goat.custom.plist</string>"));
        assert!(def.contains(SERVICE_MARKER));
    }

    #[tokio::test]
    async fn service_refuses_to_overwrite_or_remove_foreign_unit_file() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let unit_dir = dir.path().join("units");
        let fake_bin = dir.path().join("goat2-host");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&unit_dir).unwrap();
        fs::write(&fake_bin, b"#!/bin/sh\n").unwrap();
        fs::write(
            unit_dir.join("foreign.service"),
            b"[Unit]\nDescription=Other\n",
        )
        .unwrap();

        let install_cmd = CliCommand::ServiceInstall {
            dry_run: false,
            platform: Some(ServicePlatform::Systemd),
            host_bin: Some(fake_bin),
            label: Some("foreign".into()),
        };
        let out = execute_in_dir(&data_dir, &install_cmd, Some(&unit_dir)).await;
        assert!(matches!(
            out,
            CliOutcome::Error { ref code, .. } if code == "foreign_service_unit"
        ));

        let uninstall_cmd = CliCommand::ServiceUninstall {
            dry_run: false,
            platform: Some(ServicePlatform::Systemd),
            label: Some("foreign".into()),
        };
        let out = execute_in_dir(&data_dir, &uninstall_cmd, Some(&unit_dir)).await;
        assert!(matches!(
            out,
            CliOutcome::Error { ref code, .. } if code == "foreign_service_unit"
        ));
        assert!(unit_dir.join("foreign.service").is_file());
    }

    #[test]
    fn resolve_host_bin_returns_missing_host_bin_instead_of_current_exe_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let fake_cli = dir.path().join("goat2");
        fs::write(&fake_cli, b"#!/bin/sh\n").unwrap();

        // Missing sibling goat2-host, no --host-bin, no GOAT2_HOST_BIN -> missing_host_bin.
        let err = resolve_host_bin_with(None, None, Some(&fake_cli)).unwrap_err();
        assert!(matches!(
            err,
            CliOutcome::Error { ref code, ref message }
                if code == "missing_host_bin" && message.contains("GOAT2_HOST_BIN")
        ));

        // GOAT2_HOST_BIN env override resolves cleanly.
        let env_bin = dir.path().join("custom-goat2-host");
        let resolved_env = resolve_host_bin_with(None, Some(&env_bin), Some(&fake_cli)).unwrap();
        assert_eq!(resolved_env, std::path::absolute(&env_bin).unwrap());

        // Sibling goat2-host next to current_exe resolves cleanly.
        let sibling_host = dir.path().join(host_bin_filename());
        fs::write(&sibling_host, b"#!/bin/sh\n").unwrap();
        let resolved_sibling = resolve_host_bin_with(None, None, Some(&fake_cli)).unwrap();
        assert_eq!(resolved_sibling, sibling_host);

        // Explicit --host-bin takes priority over GOAT2_HOST_BIN and sibling.
        let explicit_bin = dir.path().join("explicit-host");
        let resolved_explicit =
            resolve_host_bin_with(Some(&explicit_bin), Some(&env_bin), Some(&fake_cli)).unwrap();
        assert_eq!(
            resolved_explicit,
            std::path::absolute(&explicit_bin).unwrap()
        );
    }

    /// Writes the executable script `path` so this process never holds the target inode open for
    /// writing. On Linux, `execve` fails with `ETXTBSY` if any sibling test thread forks while
    /// this process holds a writable fd to the executable inode; copying via `cp` creates a fresh
    /// inode in a child process that exits and closes it before returning.
    #[cfg(unix)]
    fn write_executable_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;

        let source = path.with_extension("src");
        let staged = path.with_extension("staged");
        fs::write(&source, body).unwrap();
        let status = std::process::Command::new("cp")
            .arg(&source)
            .arg(&staged)
            .status()
            .unwrap();
        assert!(status.success(), "cp failed with {status}");
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(&staged, path).unwrap();
        let _ = fs::remove_file(&source);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_service_dispatches_via_resolved_host_binary_executable() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let fake_host = dir.path().join("goat2-host");
        let args_log = dir.path().join("args.log");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"{}\"\nprintf '{{\"verb\":\"%s\",\"ok\":true}}\\n' \"$2\"\n",
            args_log.display()
        );
        write_executable_script(&fake_host, &script);

        // `goat2 service install --host-bin <fake_host>` dispatches through the host binary
        // instead of running `crate::service::dispatch` under `goat2`'s own `current_exe()`.
        let install_cmd = CliCommand::ServiceInstall {
            dry_run: false,
            platform: ServicePlatform::detect_default(),
            host_bin: Some(fake_host.clone()),
            label: None,
        };
        let out = execute(&data_dir, &install_cmd).await;
        match out {
            CliOutcome::Applied(val) => {
                assert_eq!(val["verb"], "install");
                assert_eq!(val["ok"], true);
            }
            other => panic!("expected Applied from fake host binary, got {other:?}"),
        }
        let logged = fs::read_to_string(&args_log).unwrap();
        let abs_data = std::path::absolute(&data_dir).unwrap();
        assert_eq!(
            logged.trim(),
            format!("service install --data-dir {}", abs_data.display())
        );

        // Direct helper check for status and uninstall verbs.
        let status_out = dispatch_via_host_binary_exe(&fake_host, "status", &abs_data).await;
        assert!(matches!(status_out, CliOutcome::Applied(ref v) if v["verb"] == "status"));
        let uninstall_out = dispatch_via_host_binary_exe(&fake_host, "uninstall", &abs_data).await;
        assert!(matches!(uninstall_out, CliOutcome::Applied(ref v) if v["verb"] == "uninstall"));
    }

    #[tokio::test]
    async fn direct_install_and_uninstall_refuse_to_bypass_managed_service_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let fake_bin = dir.path().join("goat2-host");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(&fake_bin, b"#!/bin/sh\n").unwrap();

        let managed_systemd = crate::service::unit_base(&data_dir);
        let managed_launchd = crate::service::label(&data_dir);

        // Explicitly passing the managed systemd label refuses direct-write bypass on install and uninstall.
        let install_managed_label = CliCommand::ServiceInstall {
            dry_run: false,
            platform: Some(ServicePlatform::Systemd),
            host_bin: Some(fake_bin.clone()),
            label: Some(managed_systemd.clone()),
        };
        let out = execute(&data_dir, &install_managed_label).await;
        assert!(matches!(
            out,
            CliOutcome::Error { ref code, .. } if code == "managed_service_bypass_refused"
        ));

        let uninstall_managed_systemd = CliCommand::ServiceUninstall {
            dry_run: false,
            platform: Some(ServicePlatform::Systemd),
            label: Some(managed_systemd),
        };
        let out = execute(&data_dir, &uninstall_managed_systemd).await;
        assert!(matches!(
            out,
            CliOutcome::Error { ref code, .. } if code == "managed_service_bypass_refused"
        ));

        // Launchd managed label is also protected from direct file bypass.
        let uninstall_managed_launchd = CliCommand::ServiceUninstall {
            dry_run: false,
            platform: Some(ServicePlatform::Launchd),
            label: Some(managed_launchd),
        };
        let out = execute(&data_dir, &uninstall_managed_launchd).await;
        assert!(matches!(
            out,
            CliOutcome::Error { ref code, .. } if code == "managed_service_bypass_refused"
        ));

        // Dry-run remains permitted even on the managed label.
        let dry_install = CliCommand::ServiceInstall {
            dry_run: true,
            platform: Some(ServicePlatform::Systemd),
            host_bin: Some(fake_bin),
            label: None,
        };
        assert!(matches!(
            execute(&data_dir, &dry_install).await,
            CliOutcome::Applied(_)
        ));
    }

    /// #5517: `goat2-host service status` and `install` report `manager`, `name`, `running` and `server`; the
    /// person read "Service - (-): installed, host stopped (-)" and "Installed - service at -." while the
    /// service-owned host ran. The output names the platform, label and unit file, and the host's real state.
    #[cfg(unix)]
    #[tokio::test]
    async fn native_service_output_names_the_unit_and_the_running_host() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let fake_host = dir.path().join("goat2-host");
        let report = r#"{"installed":true,"running":true,"state":"running","manager":"launchd","registeredExe":"/x/current/si.goat.goat2.host.t1/goat2-host","name":"si.goat.goat2.host.t1","mainPid":4242,"enabled":true,"problems":[],"server":{"running":true,"pid":4242,"owner":"service","version":"goat2-v0.1.0-nightly.20261212.2"}}"#;
        write_executable_script(
            &fake_host,
            &format!("#!/bin/sh\nprintf '%s\\n' '{report}'\n"),
        );
        let abs_data = std::path::absolute(&data_dir).unwrap();
        let (_, _, unit_path) = native_unit(&abs_data).expect("a native service platform");
        let unit_path = unit_path.display().to_string();

        let status = dispatch_via_host_binary_exe(&fake_host, "status", &abs_data).await;
        let CliOutcome::Applied(value) = &status else {
            panic!("expected Applied, got {status:?}");
        };
        assert_eq!(value["hostRunning"], true, "{value}");
        assert_eq!(value["hostPid"], 4242, "{value}");
        let printed = crate::cli::output::format_outcome(
            &status,
            Some(&CliCommand::ServiceStatus {
                platform: None,
                label: None,
            }),
            false,
        );
        assert_eq!(
            printed.stdout.trim(),
            format!(
                "Service si.goat.goat2.host.t1 (launchd): installed, host running ({unit_path})"
            )
        );

        let install = dispatch_via_host_binary_exe(&fake_host, "install", &abs_data).await;
        let printed = crate::cli::output::format_outcome(
            &install,
            Some(&CliCommand::ServiceInstall {
                dry_run: false,
                platform: None,
                host_bin: Some(fake_host.clone()),
                label: None,
            }),
            false,
        );
        assert_eq!(
            printed.stdout.trim(),
            format!("Installed launchd service at {unit_path}.")
        );
    }
}
