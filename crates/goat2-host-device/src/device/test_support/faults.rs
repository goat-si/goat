//! Faults the device fakes can simulate: a hub that crashes or cannot start, devices that change outside GOAT, and
//! the answers of the Android tools (`adb`, `emulator`) and `simctl`.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use async_trait::async_trait;

use super::super::android_adb::{AdbDeviceEntry, AdbDeviceState, parse_adb_devices_l};
use super::super::android_tools::AndroidTools;
use super::super::operations::is_android_emulator_serial;
use super::super::{DevicePlatform, DeviceSummary};
use super::{FakeDeviceHost, FakeHubState};

/// What the fake `adb devices -l` answers.
#[derive(Default)]
enum FakeAdb {
    /// Every running Android device of the fake hub, online.
    #[default]
    SameAsHub,
    Output(String),
    Fails,
}

/// Android tools that answer from the fake hub's devices unless a test sets something else.
pub struct FakeAndroidTools {
    hub: Arc<FakeHubState>,
    adb: StdMutex<FakeAdb>,
    adb_reads: AtomicUsize,
    avds_fail: AtomicBool,
    avd_names_missing: AtomicBool,
}

impl FakeAndroidTools {
    pub(super) fn new(hub: Arc<FakeHubState>) -> Self {
        Self {
            hub,
            adb: StdMutex::default(),
            adb_reads: AtomicUsize::new(0),
            avds_fail: AtomicBool::new(false),
            avd_names_missing: AtomicBool::new(false),
        }
    }

    fn set_adb(&self, adb: FakeAdb) {
        *self.adb.lock().unwrap_or_else(|p| p.into_inner()) = adb;
    }

    /// Every later `adb devices -l` prints `output`.
    pub fn set_adb_output(&self, output: &str) {
        self.set_adb(FakeAdb::Output(output.to_owned()));
    }

    /// Every later `adb devices -l` fails.
    pub fn fail_adb(&self) {
        self.set_adb(FakeAdb::Fails);
    }

    /// How many times `adb devices -l` was read.
    pub fn adb_reads(&self) -> usize {
        self.adb_reads.load(Ordering::SeqCst)
    }

    /// Every later `emulator -list-avds` fails.
    pub fn fail_avds(&self) {
        self.avds_fail.store(true, Ordering::SeqCst);
    }

    /// Emulator consoles stop (or start again) naming their AVD.
    pub fn hide_avd_names(&self, hide: bool) {
        self.avd_names_missing.store(hide, Ordering::SeqCst);
    }
}

#[async_trait]
impl AndroidTools for FakeAndroidTools {
    async fn adb_devices(&self) -> Option<Vec<AdbDeviceEntry>> {
        self.adb_reads.fetch_add(1, Ordering::SeqCst);
        let output = match &*self.adb.lock().unwrap_or_else(|p| p.into_inner()) {
            FakeAdb::SameAsHub => self
                .hub
                .devices()
                .iter()
                .filter(|d| d.platform == DevicePlatform::Android && d.booted)
                .map(|d| format!("{} device\n", d.id))
                .collect(),
            FakeAdb::Output(output) => output.clone(),
            FakeAdb::Fails => return None,
        };
        Some(parse_adb_devices_l(&output))
    }

    async fn describe(
        &self,
        host_id: &str,
        entries: Vec<AdbDeviceEntry>,
    ) -> (Vec<DeviceSummary>, Vec<String>) {
        let known = self.hub.devices();
        let devices = entries
            .into_iter()
            .filter(|e| e.state == AdbDeviceState::Device)
            .map(|e| DeviceSummary {
                host_id: host_id.to_owned(),
                name: known
                    .iter()
                    .find(|d| d.id == e.serial)
                    .map_or_else(|| e.serial.clone(), |d| d.name.clone()),
                platform: DevicePlatform::Android,
                version: "Android 15".to_owned(),
                booted: true,
                physical: !is_android_emulator_serial(&e.serial),
                transport: None,
                paused: None,
                allow_control: None,
                locked: None,
                wait_auth: None,
                id: e.serial,
            })
            .collect();
        (devices, Vec::new())
    }

    async fn list_avds(&self) -> Result<Vec<String>, (Option<i32>, String)> {
        if self.avds_fail.load(Ordering::SeqCst) {
            Err((Some(1), "fake emulator failure".to_owned()))
        } else {
            Ok(Vec::new())
        }
    }

    async fn avd_name(&self, serial: &str) -> Option<String> {
        if self.avd_names_missing.load(Ordering::SeqCst) {
            return None;
        }
        self.hub
            .devices()
            .into_iter()
            .find(|d| d.id == serial && d.booted)
            .map(|d| d.name)
    }
}

impl FakeHubState {
    /// The hub drops its whole Android list and reports an error for it, as the real one does when any step fails.
    pub fn fail_android_list(&self, fail: bool) {
        self.fail_android_list.store(fail, Ordering::SeqCst);
    }

    /// Another AVD now runs on `serial` (or, with `name` equal to `serial`, its name is not known yet).
    pub fn rename_device(&self, serial: &str, name: &str) -> bool {
        let mut devices = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        let Some(dev) = devices.iter_mut().find(|d| d.id == serial) else {
            return false;
        };
        dev.name = name.to_owned();
        true
    }

    /// A Simulator shut down from Xcode or `simctl`: nothing is logged as a GOAT shutdown.
    pub fn simulate_external_simulator_shutdown(&self, udid: &str) -> bool {
        self.set_booted(udid, false)
    }
}

impl FakeDeviceHost {
    pub fn android(&self) -> &FakeAndroidTools {
        &self.android
    }

    /// The hub process dies on its own: its streams end and nothing counts it as a stop.
    pub async fn crash_hub(&self) {
        if self.hub.lock().await.take().is_some() {
            self.hub_state.stop_streams();
        }
    }

    /// Every later hub start is counted and then refused.
    pub fn fail_hub_starts(&self, fail: bool) {
        self.hub_start_fails.store(fail, Ordering::SeqCst);
    }

    /// How many hub starts were tried, refused ones included.
    pub fn hub_start_attempts(&self) -> usize {
        self.hub_start_attempts.load(Ordering::SeqCst)
    }

    /// How many times `simctl` was asked for the running Simulators.
    pub fn simctl_reads(&self) -> usize {
        self.simctl_reads.load(Ordering::SeqCst)
    }

    pub(super) fn read_booted_simulators(&self) -> BTreeSet<String> {
        self.simctl_reads.fetch_add(1, Ordering::SeqCst);
        self.hub_state
            .devices()
            .into_iter()
            .filter(|d| d.platform == DevicePlatform::Ios && !d.physical && d.booted)
            .map(|d| d.id)
            .collect()
    }
}
