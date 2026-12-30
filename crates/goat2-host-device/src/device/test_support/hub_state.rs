// discipline-allow: pr-oversized-diff Extracted verbatim from device/test_support.rs (zero net production growth).
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use serde_json::{Value, json};
use tokio::sync::watch;

use super::super::DevicePlatform;

/// One device the fake hub lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeHubDevice {
    pub id: String,
    pub name: String,
    pub version: String,
    pub platform: DevicePlatform,
    pub booted: bool,
    pub physical: bool,
}

impl FakeHubDevice {
    /// A shut-down iOS Simulator.
    pub fn ios(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            version: "iOS 26.0".to_owned(),
            platform: DevicePlatform::Ios,
            booted: false,
            physical: false,
        }
    }

    /// A shut-down Android emulator.
    pub fn android(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            version: "Android 15".to_owned(),
            platform: DevicePlatform::Android,
            booted: false,
            physical: false,
        }
    }

    pub fn booted(mut self) -> Self {
        self.booted = true;
        self
    }

    pub fn physical(mut self) -> Self {
        self.physical = true;
        self
    }

    pub(super) fn to_hub_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "version": self.version,
            "platform": self.platform.as_str(),
            "booted": self.booted,
            "physical": self.physical,
        })
    }
}

/// Requests the fake hub received, in arrival order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeHubLog {
    /// `METHOD path?query` of every request, as the hub received it.
    pub requests: Vec<String>,
    pub boots: Vec<String>,
    pub attaches: Vec<String>,
    pub shutdowns: Vec<String>,
    pub screenshots: Vec<String>,
    pub mjpeg_streams: Vec<String>,
    /// `(udid, sessionId)` of each WebRTC offer.
    pub webrtc_offers: Vec<(String, String)>,
    /// `(udid, sessionId)` of each WebRTC close.
    pub webrtc_closes: Vec<(String, String)>,
    /// Requests that reached the hub carrying `Authorization`, `Cookie` or a `wsTicket` query parameter.
    pub leaked_credentials: usize,
    /// `(path?query, message)` of every message the hub's input sockets received: text as sent,
    /// binary as `bin:<first byte hex>:<rest as UTF-8>` (serve-sim's tagged JSON).
    pub ws_inputs: Vec<(String, String)>,
}

/// State of the fake `expo-device-hub`; outlives hub restarts so tests can read what it saw.
pub struct FakeHubState {
    pub(super) devices: StdMutex<Vec<FakeHubDevice>>,
    pub(super) log: StdMutex<FakeHubLog>,
    pub(super) active_streams: AtomicUsize,
    pub(super) frames_sent: AtomicUsize,
    pub(super) stop: StdMutex<watch::Sender<bool>>,
    /// When set, an Android shutdown request is logged and then held this long before it answers.
    pub(super) android_shutdown_hold_ms: AtomicU64,
    /// When set, the screenshot routes answer these bytes instead of [fake_png].
    pub(super) screenshot: StdMutex<Option<Vec<u8>>>,
    /// The screen config (tag `0x82`) a serve-sim helper socket reports before it admits input.
    pub(super) sim_screen: StdMutex<Value>,
    pub(super) before_input_upgrade: StdMutex<Option<Box<dyn FnOnce() + Send>>>,
    /// When set, input sockets drop the connection on a close without answering it.
    pub(super) reset_on_close: AtomicBool,
    /// When set, every boot request is logged and then refused.
    pub(super) fail_boots: AtomicBool,
    /// When set, a boot request answers ok but the device stays stopped (someone stopped it at once).
    pub(super) boots_leave_stopped: AtomicBool,
    pub(super) fail_android_list: AtomicBool,
    /// When set, the hub cannot list simulators.
    pub(super) fail_simulator_list: AtomicBool,
}

impl FakeHubState {
    pub(super) fn new(devices: Vec<FakeHubDevice>) -> Arc<Self> {
        Arc::new(Self {
            devices: StdMutex::new(devices),
            log: StdMutex::new(FakeHubLog::default()),
            active_streams: AtomicUsize::new(0),
            frames_sent: AtomicUsize::new(0),
            stop: StdMutex::new(watch::channel(false).0),
            android_shutdown_hold_ms: AtomicU64::new(0),
            screenshot: StdMutex::new(None),
            sim_screen: StdMutex::new(
                json!({ "width": 390, "height": 844, "orientation": "portrait" }),
            ),
            before_input_upgrade: StdMutex::new(None),
            reset_on_close: AtomicBool::new(false),
            fail_boots: AtomicBool::new(false),
            boots_leave_stopped: AtomicBool::new(false),
            fail_android_list: AtomicBool::new(false),
            fail_simulator_list: AtomicBool::new(false),
        })
    }

    /// Every later listing answers without simulators, with the hub's simctl failure.
    pub fn fail_simulator_list(&self, fail: bool) {
        self.fail_simulator_list.store(fail, Ordering::SeqCst);
    }

    /// Every later boot request is refused (a boot that fails).
    pub fn fail_boots(&self, fail: bool) {
        self.fail_boots.store(fail, Ordering::SeqCst);
    }

    /// Every later boot answers ok while the device stays stopped.
    pub fn boots_leave_stopped(&self, stopped: bool) {
        self.boots_leave_stopped.store(stopped, Ordering::SeqCst);
    }

    /// Run once after the relay has been admitted but before its input socket can send.
    pub fn before_next_input_upgrade(&self, hook: impl FnOnce() + Send + 'static) {
        *self
            .before_input_upgrade
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(hook));
    }

    /// Input sockets drop the connection on a close without answering it (a hub that died).
    pub fn reset_input_sockets_on_close(&self, reset: bool) {
        self.reset_on_close.store(reset, Ordering::SeqCst);
    }

    /// Every later serve-sim helper socket reports this screen config (orientation,
    /// `inputUnavailable`).
    pub fn set_sim_screen(&self, config: Value) {
        *self.sim_screen.lock().unwrap_or_else(|p| p.into_inner()) = config;
    }

    /// Every later screenshot answers `bytes` (e.g. a decodable PNG from [real_png]).
    pub fn set_screenshot(&self, bytes: Vec<u8>) {
        *self.screenshot.lock().unwrap_or_else(|p| p.into_inner()) = Some(bytes);
    }

    /// Holds every later Android shutdown request for `ms` after logging it, so a test can
    /// cancel a close while its shutdown is in flight.
    pub fn hold_android_shutdowns(&self, ms: u64) {
        self.android_shutdown_hold_ms.store(ms, Ordering::SeqCst);
    }

    pub fn log(&self) -> FakeHubLog {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn devices(&self) -> Vec<FakeHubDevice> {
        self.devices
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Unplugs `id` from the fake hub's list (a phone that left adb); returns whether it was listed.
    pub fn remove_device(&self, id: &str) -> bool {
        let mut devices = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        let before = devices.len();
        devices.retain(|d| d.id != id);
        devices.len() != before
    }

    /// Plugs `device` into the fake hub's list (a phone that joined adb).
    pub fn add_device(&self, device: FakeHubDevice) {
        self.devices
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(device);
    }

    /// MJPEG responses the hub is still writing (a proxied stream that was cut drops to zero).
    pub fn active_streams(&self) -> usize {
        self.active_streams.load(Ordering::SeqCst)
    }

    /// MJPEG parts the hub has produced so far, over all streams. Each part carries `fake-jpeg-<seq>` with this
    /// hub-wide sequence number, so a part with `seq >= frames_sent()` read at some moment was produced after it.
    pub fn frames_sent(&self) -> usize {
        self.frames_sent.load(Ordering::SeqCst)
    }

    pub(super) fn record(&self, f: impl FnOnce(&mut FakeHubLog)) {
        f(&mut self.log.lock().unwrap_or_else(|p| p.into_inner()));
    }

    pub(super) fn set_booted(&self, id: &str, booted: bool) -> bool {
        let mut devices = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        let Some(dev) = devices.iter_mut().find(|d| d.id == id) else {
            return false;
        };
        dev.booted = booted;
        true
    }

    /// Simulates an Android emulator killed outside GOAT (`adb emu kill`, window closed): the running
    /// serial disappears and the AVD is listed again under its name, shut down. Nothing is logged as
    /// a GOAT shutdown.
    pub fn simulate_external_emulator_exit(&self, serial: &str) -> bool {
        let mut devices = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        let Some(dev) = devices
            .iter_mut()
            .find(|d| d.id == serial && d.platform == DevicePlatform::Android)
        else {
            return false;
        };
        dev.booted = false;
        dev.id = dev.name.clone();
        true
    }

    pub(super) fn restart_streams(&self) {
        *self.stop.lock().unwrap_or_else(|p| p.into_inner()) = watch::channel(false).0;
    }

    pub(super) fn stop_streams(&self) {
        let _ = self
            .stop
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .send(true);
    }
}

/// Smallest PNG header `operations::extract_png` accepts (IHDR + IEND).
pub fn fake_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND");
    out.extend_from_slice(&0u32.to_be_bytes());
    out
}

/// A decodable `width` x `height` PNG filled with one colour, with a `tEXt` chunk carrying
/// `text` before `IEND` (metadata a relay must not pass on).
pub fn real_png(width: u32, height: u32, text: &str) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([20, 120, 220, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode fake PNG");
    let mut png = out.into_inner();
    let iend = png.len() - 12;
    let mut chunk = Vec::new();
    let body = [b"Comment\0".as_slice(), text.as_bytes()].concat();
    chunk.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let typed = [b"tEXt".as_slice(), &body].concat();
    chunk.extend_from_slice(&typed);
    chunk.extend_from_slice(&png_crc32(&typed).to_be_bytes());
    png.splice(iend..iend, chunk);
    png
}

fn png_crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
