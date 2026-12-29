//! Device discovery, stale-lease reclaim check, and Developer Mode readiness probes for
//! [`NativeRustIosBackend`].

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use goat2_phone::Platform;
use serde_json::{Value, json};

use super::super::native_backend_map::descriptor_to_info;
use super::super::native_backend_uds::LOCK_STATE_TIMEOUT;
use super::super::service_lease;
use super::super::{PhysicalDeviceInfo, PhysicalIosError};
use super::{DaemonLink, NativeRustIosBackend};

enum DevModeProbe {
    Confirmed,
    Missing,
    Failed,
}

fn developer_mode_from_status(val: &Value, dev_id: &str) -> Option<bool> {
    if let Some(flag) = goat2_phone::parse_developer_mode_value(val) {
        return Some(flag);
    }
    val.get("devices")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| {
            row.get("deviceId")
                .or_else(|| row.get("device_id"))
                .or_else(|| row.get("udid"))
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(dev_id))
        })
        .and_then(goat2_phone::parse_developer_mode_value)
}

impl NativeRustIosBackend {
    /// Without an attached device, a supervised daemon that is not running yet stays down:
    /// listing must not provision (download) or spawn agent-iphone on hosts with no iPhone.
    /// An unreachable usbmuxd is an error, not "no iPhone"; on Linux it names the usbmuxd step.
    async fn should_list_from_daemon(&self) -> Result<bool, PhysicalIosError> {
        match &self.link {
            Some(DaemonLink::Supervised(daemon)) if daemon.current().await.is_none() => {
                (self.usbmuxd_probe)()
                    .await
                    .ok_or_else(|| PhysicalIosError::usbmuxd_unreachable(std::env::consts::OS))
            }
            _ => Ok(true),
        }
    }

    fn check_cached_developer_mode(
        &self,
        udid: &str,
        dev_id: &str,
    ) -> Result<(), PhysicalIosError> {
        if self.is_developer_mode_disabled(udid)
            || self.adapter.cached_developer_mode(dev_id) == Some(false)
        {
            self.record_developer_mode(udid, false);
            return Err(PhysicalIosError::DeveloperModeDisabled);
        }
        Ok(())
    }

    fn evaluate_developer_mode_probe(
        &self,
        udid: &str,
        probe: Result<Option<Value>, PhysicalIosError>,
        parse: impl FnOnce(&Value) -> Option<bool>,
    ) -> Result<DevModeProbe, PhysicalIosError> {
        match probe {
            Err(PhysicalIosError::DeveloperModeDisabled) => {
                self.record_developer_mode(udid, false);
                Err(PhysicalIosError::DeveloperModeDisabled)
            }
            // The device list can be older than an unplug: the daemon's answer wins.
            Err(PhysicalIosError::NotFound) => Err(PhysicalIosError::NotFound),
            Ok(Some(val)) => {
                if parse(&val) == Some(false) {
                    self.record_developer_mode(udid, false);
                    return Err(PhysicalIosError::DeveloperModeDisabled);
                }
                self.record_developer_mode(udid, true);
                Ok(DevModeProbe::Confirmed)
            }
            Ok(None) => Ok(DevModeProbe::Missing),
            Err(_) => Ok(DevModeProbe::Failed),
        }
    }

    pub(super) async fn native_list_devices(
        &self,
    ) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        if !self.should_list_from_daemon().await? {
            return Ok(Vec::new());
        }
        self.ready().await?;
        let raw = if self.auto_discover {
            let report = self.adapter.discover_devices().await;
            // A daemon that cannot answer is an error, not "no iPhone attached".
            if let Some(err) = report
                .errors
                .iter()
                .find(|e| e.platform == Platform::PhysicalIos)
            {
                return Err(PhysicalIosError::SidecarUnavailable(err.error.clone()));
            }
            report
                .devices
                .into_iter()
                .filter(|d| d.platform == Platform::PhysicalIos)
                .collect::<Vec<_>>()
        } else {
            self.adapter
                .list_devices()
                .await
                .into_iter()
                .filter(|d| matches!(d.platform, Platform::PhysicalIos | Platform::Mock))
                .collect::<Vec<_>>()
        };
        self.cache_descriptors(&raw);
        let mut present_keys = HashSet::with_capacity(raw.len());
        let mut infos = Vec::with_capacity(raw.len());
        for desc in raw {
            let raw_id = desc.device_id.clone();
            let mut info = descriptor_to_info(desc);
            let canonical = info.udid.to_ascii_uppercase();
            present_keys.insert(canonical);
            match self.adapter.cached_developer_mode(&raw_id) {
                Some(flag) => {
                    self.record_developer_mode(&info.udid, flag);
                    info.developer_mode = Some(flag);
                }
                None if self.is_developer_mode_disabled(&info.udid) => {
                    info.developer_mode = Some(false);
                }
                None => {}
            }
            infos.push(info);
        }
        self.lock_state()
            .developer_mode_disabled
            .retain(|k| present_keys.contains(k));
        Ok(infos)
    }

    pub(super) async fn native_can_reclaim_stale_service_lease(&self, udid: &str) -> bool {
        if self.shutting_down.load(Ordering::Acquire) {
            return false;
        }
        let dev_id = self.resolve_device_id(udid).await;
        let Some(lock) = self.adapter.lock_state(&dev_id).await else {
            return false;
        };
        service_lease::can_reclaim_stale_service_lease(
            &self.fences,
            &dev_id,
            &lock,
            std::time::Instant::now(),
        )
    }

    pub(super) async fn native_check_open_readiness(
        &self,
        udid: &str,
    ) -> Result<(), PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        if !self.uds {
            return self.check_cached_developer_mode(udid, &dev_id);
        }
        // Always probe the live daemon so a device whose person just enabled Developer Mode
        // recovers immediately instead of staying locked out behind a stale cached flag (#6351).
        let lock_probe = self
            .uds_call_optional(
                "lock_state",
                json!({ "deviceId": dev_id }),
                LOCK_STATE_TIMEOUT,
            )
            .await;
        match self.evaluate_developer_mode_probe(
            udid,
            lock_probe,
            goat2_phone::parse_developer_mode_value,
        )? {
            DevModeProbe::Confirmed => Ok(()),
            DevModeProbe::Failed => self.check_cached_developer_mode(udid, &dev_id),
            DevModeProbe::Missing => {
                let status_probe = self
                    .uds_call_optional("status", json!({ "deviceId": dev_id }), LOCK_STATE_TIMEOUT)
                    .await;
                match self.evaluate_developer_mode_probe(udid, status_probe, |val| {
                    developer_mode_from_status(val, &dev_id)
                })? {
                    DevModeProbe::Confirmed => Ok(()),
                    DevModeProbe::Missing | DevModeProbe::Failed => {
                        self.check_cached_developer_mode(udid, &dev_id)
                    }
                }
            }
        }
    }
}
