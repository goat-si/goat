//! What GOAT reads itself from the Android tools (`adb`, `emulator`) for one device listing, behind a trait so the
//! device service is tested without a real adb, emulator or phone.
use std::collections::HashMap;

use async_trait::async_trait;

use super::android_adb::{
    self, AdbDeviceEntry, AdbDeviceState, AdbTransportKind, avd_name, is_usb_serial,
    mark_duplicate_usb_tcp, props,
};
use super::{DevicePlatform, DeviceSummary};

/// Android tool reads behind a device listing and an emulator's identity check.
#[async_trait]
pub trait AndroidTools: Send + Sync {
    /// `adb devices -l` read once; `None` when adb could not list.
    async fn adb_devices(&self) -> Option<Vec<AdbDeviceEntry>>;
    /// Device rows for the online `entries`, with notes about duplicate transports.
    async fn describe(
        &self,
        host_id: &str,
        entries: Vec<AdbDeviceEntry>,
    ) -> (Vec<DeviceSummary>, Vec<String>);
    /// Names of the configured virtual devices, or the exit code and error text.
    async fn list_avds(&self) -> Result<Vec<String>, (Option<i32>, String)>;
    /// The AVD a running emulator serial belongs to; `None` when its console does not say.
    async fn avd_name(&self, serial: &str) -> Option<String>;
    /// The apps on the screen of a phone; `None` when the phone does not say.
    async fn apps_on_screen(&self, serial: &str) -> Option<Vec<String>>;
}

/// The real tools of this machine.
pub struct SystemAndroidTools;

#[async_trait]
impl AndroidTools for SystemAndroidTools {
    async fn adb_devices(&self) -> Option<Vec<AdbDeviceEntry>> {
        android_adb::read_adb_devices().await
    }

    async fn describe(
        &self,
        host_id: &str,
        entries: Vec<AdbDeviceEntry>,
    ) -> (Vec<DeviceSummary>, Vec<String>) {
        describe_adb_devices(host_id, entries).await
    }

    async fn list_avds(&self) -> Result<Vec<String>, (Option<i32>, String)> {
        android_adb::list_avds().await
    }

    async fn avd_name(&self, serial: &str) -> Option<String> {
        android_adb::avd_name(serial).await
    }

    async fn apps_on_screen(&self, serial: &str) -> Option<Vec<String>> {
        super::actions_android::apps_on_screen(serial).await
    }
}

async fn describe_adb_devices(
    host_id: &str,
    mut entries: Vec<AdbDeviceEntry>,
) -> (Vec<DeviceSummary>, Vec<String>) {
    let mut devices = Vec::new();
    let mut notes = Vec::new();
    let mut props_by_serial = HashMap::new();
    for e in entries
        .iter_mut()
        .filter(|e| e.state == AdbDeviceState::Device)
    {
        let p = props(&e.serial).await;
        e.hardware_serial = p.get("ro.serialno").cloned();
        props_by_serial.insert(e.serial.clone(), p);
    }
    mark_duplicate_usb_tcp(&mut entries);
    for e in entries.iter().filter(|e| e.state == AdbDeviceState::Device) {
        let p = props_by_serial.remove(&e.serial).unwrap_or_default();
        let emulator = e.transport == AdbTransportKind::Emulator
            || p.get("ro.kernel.qemu").is_some_and(|v| v == "1")
            || p.get("ro.boot.qemu").is_some_and(|v| v == "1");
        let name = if emulator {
            avd_name(&e.serial)
                .await
                .unwrap_or_else(|| e.serial.clone())
        } else if let Some(model) = p.get("ro.product.model").filter(|s| !s.is_empty()) {
            [
                p.get("ro.product.manufacturer")
                    .map(String::as_str)
                    .unwrap_or(""),
                model,
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
        } else {
            e.serial.clone()
        };
        let version = p
            .get("ro.build.version.release")
            .filter(|s| !s.is_empty())
            .map(|s| {
                format!(
                    "Android {}",
                    if s.bytes().all(|b| b.is_ascii_digit()) {
                        format!("{s}.0")
                    } else {
                        s.clone()
                    }
                )
            })
            .unwrap_or_else(|| "Android".into());
        let physical = !emulator;
        let transport = physical.then(|| {
            if is_usb_serial(&e.serial) {
                "usb".to_owned()
            } else {
                "wifi".to_owned()
            }
        });
        devices.push(DeviceSummary {
            host_id: host_id.into(),
            id: e.serial.clone(),
            platform: DevicePlatform::Android,
            name,
            version,
            booted: true,
            physical,
            transport,
            paused: None,
            allow_control: None,
            locked: None,
            wait_auth: None,
        });
        if e.duplicate_usb_tcp {
            notes.push(format!(
                "Android device {} has both USB and TCP transports.",
                e.serial
            ));
        }
    }
    (devices, notes)
}
