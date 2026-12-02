//! Local `goat2 service` CLI subcommands (`install`, `uninstall`, `status`).
//!
//! Renders and manages user-level launchd plists and systemd units by reusing the host's
//! `crate::service` renderers and marker checks, with an injectable unit directory for pure
//! deterministic testing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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

/// Executes a `goat2 service` subcommand against the default platform unit directory.
pub async fn execute(data_dir: &Path, command: &CliCommand) -> CliOutcome {
    execute_in_dir(data_dir, command, None).await
}

/// Executes a `goat2 service` subcommand, optionally overriding the target unit directory
/// for deterministic tests.
pub async fn execute_in_dir(
    data_dir: &Path,
    command: &CliCommand,
    unit_dir_override: Option<&Path>,
) -> CliOutcome {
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

fn resolve_host_binary(explicit: Option<&Path>) -> Result<PathBuf, CliOutcome> {
    if let Some(path) = explicit {
        return std::path::absolute(path).map_err(|err| {
            CliOutcome::error(
                "invalid_host_bin",
                format!("invalid --host-bin path: {err}"),
            )
        });
    }
    if let Ok(current) = std::env::current_exe() {
        let candidate = current.with_file_name(if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        });
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Ok(current);
    }
    Err(CliOutcome::error(
        "missing_host_bin",
        "could not locate goat2-host executable; pass --host-bin <path>",
    ))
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
    let unit_dir = match unit_dir_override {
        Some(dir) => dir.to_path_buf(),
        None => match default_unit_dir(platform) {
            Ok(dir) => dir,
            Err(err) => return err,
        },
    };
    let unit_path = unit_dir.join(&filename);
    let host_bin = match resolve_host_binary(host_bin) {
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
}
