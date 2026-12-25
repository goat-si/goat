//! Atomic persistence for local device support settings (`<dataDir>/device/config.json`).

use std::collections::{BTreeMap, BTreeSet};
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

/// The persisted key of a physical iPhone or iPad's control choice.
pub(super) fn ios_control_key(udid: &str) -> String {
    format!("ios:{}", udid.to_ascii_uppercase())
}

/// The persisted key of a physical Android phone's control choice (its adb USB serial).
pub(super) fn android_control_key(serial: &str) -> String {
    format!("android:{serial}")
}

/// The persisted key of a physical Android phone's control choice by its hardware serial (`ro.serialno`):
/// a revoke through one transport (Wi-Fi) then also holds for the phone's other transports (USB).
pub(super) fn android_hardware_key(hardware_serial: &str) -> String {
    format!("android-hw:{hardware_serial}")
}

/// Prefix of [android_unidentified_key].
pub(super) const ANDROID_UNIDENTIFIED_PREFIX: &str = "android-unidentified:";

/// A person revoked this Android serial before its hardware serial could be read: a fail-closed fence that
/// holds every automatic Android grant (it could be the same phone on another transport) until the identity
/// is read or a person enables that phone. Persisted, so it survives restarts and cancelled requests.
pub(super) fn android_unidentified_key(serial: &str) -> String {
    format!("{ANDROID_UNIDENTIFIED_PREFIX}{serial}")
}

/// Whether a physical phone on USB may be controlled by agents without a person's grant: on by
/// default (owner 2026-12-09), never for a phone a person disabled or revoked.
pub(super) fn usb_control_allowed(cfg: &PersistedDeviceConfig, key: &str) -> bool {
    cfg.enable_device_support
        && cfg.usb_control_default
        && !cfg.physical_control_revoked.contains(key)
}

fn default_true() -> bool {
    true
}

/// Phone Use is on by default (owner 2026-12-08): a fresh install lists and drives simulators and emulators
/// right away. A missing field reads as `true`, an explicit `false` a person saved stays `false`.
/// Physical phones on USB start with agent control (owner 2026-12-09); Wi-Fi transports start read-only
/// until a person enables control per phone, and a person's Disable/Revoke is kept here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PersistedDeviceConfig {
    #[serde(default = "default_true")]
    pub(super) enable_device_support: bool,
    #[serde(default = "default_true")]
    pub(super) enable_agent_device_access: bool,
    #[serde(default, alias = "deviceOnboardingCompleted")]
    pub(super) onboarding_completed: bool,
    /// Opt-in sensitive-app blocking for physical phone control (default false for hands-free).
    #[serde(default)]
    pub(super) block_sensitive_apps: bool,
    /// Opt-in privacy curtain on Android `FLAG_SECURE` screens during Phone Use (default false).
    #[serde(default)]
    pub(super) phone_secure_screen_curtain: bool,
    /// The person's own additions to and exclusions from the protected apps.
    #[serde(
        default,
        skip_serializing_if = "goat2_contracts::PhoneProtectedApps::is_empty"
    )]
    pub(super) protected_apps: goat2_contracts::PhoneProtectedApps,
    /// Per-project override for agent device access (v1 `resolveProjectSettings` parity).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) project_agent_access: BTreeMap<String, bool>,
    /// Physical phones on USB get agent control without a grant. False only after a config file that
    /// could not be read ([PersistedDeviceConfig::fail_closed]), so a revoke it may have held is never undone.
    #[serde(default = "default_true")]
    pub(super) usb_control_default: bool,
    /// Phones a person disabled or revoked ([ios_control_key], [android_control_key]): read-only across
    /// restart, replug and rediscovery until the person enables control again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) physical_control_revoked: BTreeSet<String>,
    /// Agents on other machines may use this machine's physical phones (`screen.phone({ host })`,
    /// S6). Off by default and after an unreadable file: remote agents get simulators and emulators
    /// only. Set only by this machine's own UI ([super::DeviceService::set_remote_agent_physical_devices]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) remote_agent_physical_devices: bool,
}

impl Default for PersistedDeviceConfig {
    fn default() -> Self {
        Self {
            enable_device_support: true,
            enable_agent_device_access: true,
            onboarding_completed: false,
            block_sensitive_apps: false,
            phone_secure_screen_curtain: false,
            protected_apps: Default::default(),
            project_agent_access: BTreeMap::new(),
            usb_control_default: true,
            physical_control_revoked: BTreeSet::new(),
            remote_agent_physical_devices: false,
        }
    }
}

impl PersistedDeviceConfig {
    /// Used when `config.json` exists but cannot be read or parsed: it may hold a person's opt-out, so the
    /// on-by-default values must not replace it.
    fn fail_closed() -> Self {
        Self {
            enable_device_support: false,
            enable_agent_device_access: false,
            usb_control_default: false,
            ..Self::default()
        }
    }
}

pub(super) fn config_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("device").join("config.json")
}

/// A missing file is a fresh install (defaults on); a file that exists but cannot be read or parsed fails closed.
pub(super) fn load_persisted_config(data_dir: &Path) -> PersistedDeviceConfig {
    match std::fs::read_to_string(config_file_path(data_dir)) {
        Ok(raw) => {
            serde_json::from_str(&raw).unwrap_or_else(|_| PersistedDeviceConfig::fail_closed())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => PersistedDeviceConfig::default(),
        Err(_) => PersistedDeviceConfig::fail_closed(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn write_raw(data_dir: &Path, raw: &str) {
        let path = config_file_path(data_dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, raw).unwrap();
    }

    #[test]
    fn fresh_install_defaults_phone_use_on() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = load_persisted_config(tmp.path());
        assert_eq!(cfg, PersistedDeviceConfig::default());
        assert!(cfg.enable_device_support);
        assert!(cfg.enable_agent_device_access);
        assert!(!cfg.onboarding_completed);
        assert!(!cfg.block_sensitive_apps);
        assert!(config_allows_project(&cfg, None));
    }

    #[test]
    fn missing_fields_read_as_on_and_explicit_false_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        write_raw(tmp.path(), r#"{"onboardingCompleted":true}"#);
        let cfg = load_persisted_config(tmp.path());
        assert!(cfg.enable_device_support && cfg.enable_agent_device_access);
        assert!(cfg.onboarding_completed);

        for (raw, support, agent) in [
            (r#"{"enableDeviceSupport":false}"#, false, true),
            (r#"{"enableAgentDeviceAccess":false}"#, true, false),
            (
                r#"{"enableDeviceSupport":false,"enableAgentDeviceAccess":false,"onboardingCompleted":false}"#,
                false,
                false,
            ),
        ] {
            write_raw(tmp.path(), raw);
            let cfg = load_persisted_config(tmp.path());
            assert_eq!(cfg.enable_device_support, support, "{raw}");
            assert_eq!(cfg.enable_agent_device_access, agent, "{raw}");
        }
    }

    #[tokio::test]
    async fn saved_opt_out_survives_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let opted_out = PersistedDeviceConfig {
            enable_device_support: false,
            enable_agent_device_access: false,
            ..PersistedDeviceConfig::default()
        };
        save_persisted_config(tmp.path(), &opted_out).await.unwrap();
        let raw = std::fs::read_to_string(config_file_path(tmp.path())).unwrap();
        assert!(raw.contains(r#""enableDeviceSupport": false"#), "{raw}");
        assert!(raw.contains(r#""enableAgentDeviceAccess": false"#), "{raw}");
        assert_eq!(load_persisted_config(tmp.path()), opted_out);
    }

    #[test]
    fn unreadable_config_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        write_raw(tmp.path(), "{not json");
        let cfg = load_persisted_config(tmp.path());
        assert!(!cfg.enable_device_support);
        assert!(!cfg.enable_agent_device_access);
        // A revoke the unreadable file may have held is never undone by the USB default.
        assert!(!cfg.usb_control_default);
        assert!(!usb_control_allowed(&cfg, &ios_control_key("u1")));
    }

    /// Plan 2026-12-09 S12: USB phones default to agent control; a person's revoke is saved and read back.
    #[tokio::test]
    async fn usb_control_defaults_on_and_revokes_persist() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = load_persisted_config(tmp.path());
        assert!(cfg.usb_control_default);
        assert!(usb_control_allowed(&cfg, &ios_control_key("00008140-abc")));
        assert!(usb_control_allowed(&cfg, &android_control_key("R5CT1")));

        write_raw(tmp.path(), r#"{"onboardingCompleted":true}"#);
        assert!(load_persisted_config(tmp.path()).usb_control_default);

        let mut revoked = PersistedDeviceConfig::default();
        revoked
            .physical_control_revoked
            .insert(ios_control_key("00008140-abc"));
        revoked
            .physical_control_revoked
            .insert(android_control_key("R5CT1"));
        save_persisted_config(tmp.path(), &revoked).await.unwrap();
        let back = load_persisted_config(tmp.path());
        assert_eq!(back, revoked);
        assert!(!usb_control_allowed(
            &back,
            &ios_control_key("00008140-ABC")
        ));
        assert!(!usb_control_allowed(&back, &android_control_key("R5CT1")));
        assert!(usb_control_allowed(&back, &android_control_key("OTHER")));

        let off = PersistedDeviceConfig {
            enable_device_support: false,
            ..PersistedDeviceConfig::default()
        };
        assert!(!usb_control_allowed(&off, &android_control_key("OTHER")));
    }
}
