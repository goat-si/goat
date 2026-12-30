use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tokio::sync::Mutex;

use super::super::{DeviceError, DeviceToolVersion, DeviceToolVersions};
use super::paths::{
    DeviceToolKind, DeviceToolPaths, ToolSpec, hub_spec, hub_tool_paths, is_tool_installed_at,
    staging_dir_path, tool_paths_for, version_regex,
};
use super::{InstallerSpawnError, run_installer_command};

fn hub_install_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn install_failed(package: &str, detail: impl std::fmt::Display, retryable: bool) -> DeviceError {
    DeviceError::operation_failed(
        "install_tool",
        "command_failed",
        format!("Installing {package} failed while {detail}"),
        retryable,
    )
}

/// Ensure `expo-device-hub@<pinned>` is installed lazily on demand.
pub async fn ensure_device_hub(data_dir: &Path) -> Result<DeviceToolPaths, DeviceError> {
    let _guard = hub_install_lock().lock().await;
    let spec = hub_spec();
    let paths = hub_tool_paths(data_dir);
    install_tool(&spec, &paths).await
}

async fn install_tool(
    spec: &ToolSpec,
    paths: &DeviceToolPaths,
) -> Result<DeviceToolPaths, DeviceError> {
    if is_tool_installed_at(paths, spec.version) {
        return Ok(paths.clone());
    }

    let parent_dir = paths.install_dir.parent().ok_or_else(|| {
        DeviceError::operation_failed(
            "install_tool",
            "command_failed",
            format!("Invalid install directory for {}", spec.name),
            false,
        )
    })?;

    if paths.install_dir.exists() {
        let _ = tokio::fs::remove_dir_all(&paths.install_dir).await;
    }
    tokio::fs::create_dir_all(parent_dir).await.map_err(|err| {
        install_failed(
            spec.name,
            format!("preparing the install directory: {err}"),
            true,
        )
    })?;

    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let staging_dir = staging_dir_path(&paths.install_dir, &nonce);
    tokio::fs::create_dir_all(&staging_dir)
        .await
        .map_err(|err| {
            install_failed(
                spec.name,
                format!("creating staging directory: {err}"),
                true,
            )
        })?;

    let outcome = run_staged_npm_install(spec, &staging_dir, paths).await;
    if outcome.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging_dir).await;
    }
    outcome
}

async fn run_staged_npm_install(
    spec: &ToolSpec,
    staging_dir: &Path,
    paths: &DeviceToolPaths,
) -> Result<DeviceToolPaths, DeviceError> {
    let package_spec = format!("{}@{}", spec.name, spec.version);
    let staging_str = staging_dir.to_string_lossy().into_owned();
    let install_args = [
        "install",
        "--prefix",
        &staging_str,
        "--no-fund",
        "--no-audit",
        &package_spec,
    ];

    let output = match run_installer_command("npm", &install_args).await {
        Ok(out) => out,
        Err(InstallerSpawnError::NotFound) => {
            let mut pnpm_args = vec!["--package=npm@11", "dlx", "npm"];
            pnpm_args.extend_from_slice(&install_args);
            match run_installer_command("pnpm", &pnpm_args).await {
                Ok(out) => out,
                Err(InstallerSpawnError::NotFound) => {
                    return Err(DeviceError::operation_failed(
                        "install_tool",
                        "npm_not_found",
                        "Device support needs npm, which is not on the GOAT server's PATH. \
                         Install npm (it comes with Node.js from nodejs.org), restart GOAT, then retry.",
                        false,
                    ));
                }
                Err(InstallerSpawnError::Other(msg)) => {
                    return Err(install_failed(
                        spec.name,
                        format!("running npm install: {msg}"),
                        true,
                    ));
                }
            }
        }
        Err(InstallerSpawnError::Other(msg)) => {
            return Err(install_failed(
                spec.name,
                format!("running npm install: {msg}"),
                true,
            ));
        }
    };

    if !output.status.success() {
        let code = output.status.code();
        let suffix = code.map_or_else(String::new, |c| format!(" (exit code {c})"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        let detail_msg = if detail.is_empty() {
            format!("running npm install{suffix}.")
        } else {
            let clipped: String = detail.chars().take(400).collect();
            format!("running npm install{suffix}: {clipped}")
        };
        return Err(install_failed(spec.name, detail_msg, true));
    }

    let mut staged_entry = staging_dir.join("node_modules").join(spec.name);
    for segment in spec.entry {
        staged_entry.push(segment);
    }
    if !staged_entry.is_file() {
        return Err(install_failed(
            spec.name,
            "verifying the installed entry point.",
            true,
        ));
    }

    let staged_sentinel = staging_dir.join(".install-complete");
    tokio::fs::write(&staged_sentinel, format!("{}\n", spec.version))
        .await
        .map_err(|err| {
            install_failed(
                spec.name,
                format!("recording the completed install: {err}"),
                true,
            )
        })?;

    if let Err(err) = tokio::fs::rename(staging_dir, &paths.install_dir).await {
        if is_tool_installed_at(paths, spec.version) {
            return Ok(paths.clone());
        }
        return Err(install_failed(
            spec.name,
            format!("publishing the install: {err}"),
            true,
        ));
    }

    Ok(paths.clone())
}

fn collect_installed_versions(data_dir: &Path, spec: &ToolSpec) -> Vec<(String, DeviceToolPaths)> {
    let dir = data_dir.join("tools").join(spec.name);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut completed = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(version) = name.to_str() else {
            continue;
        };
        if !version_regex().is_match(version) {
            continue;
        }
        let paths = tool_paths_for(data_dir, spec.name, version, spec.entry);
        if is_tool_installed_at(&paths, version) {
            completed.push((version.to_owned(), paths));
        }
    }
    completed
}

/// Inspect installed and running versions of `expo-device-hub`.
///
/// The `agent` slot is populated with empty/retired metadata to keep `DeviceToolVersions`
/// wire-compatible with mixed-version clients and Pen peers.
pub fn inspect_tool_versions(data_dir: &Path, running_hub: Option<&str>) -> DeviceToolVersions {
    DeviceToolVersions {
        hub: inspect_single_tool(data_dir, &hub_spec(), running_hub),
        agent: DeviceToolVersion {
            required_version: String::new(),
            installed_versions: Vec::new(),
            running_version: None,
        },
    }
}

fn inspect_single_tool(
    data_dir: &Path,
    spec: &ToolSpec,
    running_version: Option<&str>,
) -> DeviceToolVersion {
    let mut installed: Vec<String> = collect_installed_versions(data_dir, spec)
        .into_iter()
        .map(|(version, _)| version)
        .collect();
    installed.sort();
    DeviceToolVersion {
        required_version: spec.version.to_owned(),
        installed_versions: installed,
        running_version: running_version.map(str::to_owned),
    }
}

/// Keep the required version and the most recently modified previous version; prune older installs.
pub fn prune_old_tool_versions(data_dir: &Path, kind: DeviceToolKind) {
    let spec = match kind {
        DeviceToolKind::Hub => hub_spec(),
        DeviceToolKind::Agent => return,
    };
    let completed: Vec<(String, PathBuf, std::time::SystemTime)> =
        collect_installed_versions(data_dir, &spec)
            .into_iter()
            .map(|(version, paths)| {
                let modified = std::fs::metadata(&paths.sentinel_path)
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                (version, paths.install_dir, modified)
            })
            .collect();
    if !completed.iter().any(|(v, _, _)| v == spec.version) {
        return;
    }
    let mut others: Vec<&(String, PathBuf, std::time::SystemTime)> = completed
        .iter()
        .filter(|(v, _, _)| v != spec.version)
        .collect();
    others.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.0.cmp(&a.0)));
    let keep_previous = others.first().map(|(v, _, _)| v.clone());
    for (version, dir, _) in completed {
        if version == spec.version || keep_previous.as_deref() == Some(version.as_str()) {
            continue;
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
