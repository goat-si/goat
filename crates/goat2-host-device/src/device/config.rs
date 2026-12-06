//! Atomic persistence for local device support settings (`<dataDir>/device/config.json`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::DeviceError;

/// Whether agents of `project_id` (or the host default when `None`) may drive devices.
pub(super) fn config_allows_project(cfg: &PersistedDeviceConfig, project_id: Option<&str>) -> bool {
    if let Some(pid) = project_id
        && let Some(&allowed) = cfg.project_agent_access.get(pid)
    {
        return allowed;
    }
    cfg.enable_agent_device_access
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PersistedDeviceConfig {
    #[serde(default)]
    pub(super) enable_device_support: bool,
    #[serde(default)]
    pub(super) enable_agent_device_access: bool,
    #[serde(default, alias = "deviceOnboardingCompleted")]
    pub(super) onboarding_completed: bool,
    /// Opt-in sensitive-app blocking for physical phone control (default false for hands-free).
    #[serde(default)]
    pub(super) block_sensitive_apps: bool,
    /// Per-project override for agent device access (v1 `resolveProjectSettings` parity).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) project_agent_access: BTreeMap<String, bool>,
}

pub(super) fn config_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("device").join("config.json")
}

pub(super) fn load_persisted_config(data_dir: &Path) -> PersistedDeviceConfig {
    std::fs::read_to_string(config_file_path(data_dir))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub(super) async fn save_persisted_config(
    data_dir: &Path,
    config: &PersistedDeviceConfig,
) -> Result<(), DeviceError> {
    let path = config_file_path(data_dir);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|err| {
            DeviceError::operation_failed(
                "configure",
                "settings_failed",
                format!("Could not create device config dir: {err}"),
                true,
            )
        })?;
    }
    let bytes = serde_json::to_vec_pretty(config).map_err(|err| {
        DeviceError::operation_failed(
            "configure",
            "settings_failed",
            format!("Could not encode device config: {err}"),
            false,
        )
    })?;
    let tmp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&tmp, bytes).await.map_err(|err| {
        DeviceError::operation_failed(
            "configure",
            "settings_failed",
            format!("Could not write temp device config: {err}"),
            true,
        )
    })?;
    if let Err(err) = tokio::fs::rename(&tmp, &path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(DeviceError::operation_failed(
            "configure",
            "settings_failed",
            format!("Could not save device config: {err}"),
            true,
        ));
    }
    Ok(())
}
