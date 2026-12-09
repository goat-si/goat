//! Test-only fake capture source and control provider for real-host Playwright E2E
//! (`GOAT2_TEST_FAKE_PREVIEW_FRAMES=1`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::{PreviewFrameNoPicture, limits};
use tokio::sync::mpsc;

use super::{
    CaptureTarget, FrameCaptureSource, HelperFrameMessage, LiveControlProvider,
    LiveControlSnapshot, LiveFramesHub, LiveStateSignal, LiveTargetInfo, PreviewFrameWatch,
    wall_ms,
};

/// Test-only fake capture source for real-host Playwright E2E (`GOAT2_TEST_FAKE_PREVIEW_FRAMES=1`).
/// Emits valid tiny alternating JPEGs at the requested `interval_ms` while targets are active and
/// stops immediately when `targets` is emptied.
pub struct FakeE2eFrameSource {
    emergency_stopped: Arc<AtomicBool>,
    private_mode: Arc<AtomicBool>,
    task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Two valid minimal 1x1 JPEG images (distinct colors so E2E proves live frame updates).
pub(super) const FAKE_JPEG_A: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
    0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02, 0x02, 0x03,
    0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04, 0x05, 0x0A, 0x07,
    0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C, 0x0C, 0x0B, 0x0A, 0x0B, 0x0B, 0x0D, 0x0E, 0x12, 0x10, 0x0D,
    0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14, 0x15, 0x15, 0x15, 0x0C, 0x0F,
    0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01,
    0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xC4, 0x00, 0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x09, 0xFF, 0xC4, 0x00, 0x14,
    0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x7F, 0x00, 0xFF, 0xD9,
];

const FAKE_JPEG_B: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
    0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02, 0x02, 0x03,
    0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04, 0x05, 0x0A, 0x07,
    0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C, 0x0C, 0x0B, 0x0A, 0x0B, 0x0B, 0x0D, 0x0E, 0x12, 0x10, 0x0D,
    0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14, 0x15, 0x15, 0x15, 0x0C, 0x0F,
    0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01,
    0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xC4, 0x00, 0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x09, 0xFF, 0xC4, 0x00, 0x14,
    0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0xBF, 0x00, 0xFF, 0xD9,
];

/// Test-only fake `LiveControlProvider` for real-host Playwright E2E (`GOAT2_TEST_FAKE_PREVIEW_FRAMES=1`).
pub struct FakeE2eControlProvider {
    pub emergency_stopped: Arc<AtomicBool>,
    pub private_mode: Arc<AtomicBool>,
    pub signal: Arc<LiveStateSignal>,
}

#[async_trait]
impl LiveControlProvider for FakeE2eControlProvider {
    async fn snapshot(&self, watch: &PreviewFrameWatch) -> LiveControlSnapshot {
        let bundle = watch
            .bundle_id
            .clone()
            .unwrap_or_else(|| "com.apple.Notes".to_owned());
        let app_name = watch.target.clone().unwrap_or_else(|| "Notes".to_owned());
        LiveControlSnapshot {
            enabled: true,
            frames_supported: true,
            emergency_stopped: self.emergency_stopped.load(Ordering::Acquire),
            session_locked: false,
            paused: false,
            secure_input_active: self.private_mode.load(Ordering::Acquire),
            private_mode_enabled: true,
            approved_apps: None,
            target: Some(LiveTargetInfo {
                thread_id: watch.thread_id.clone(),
                pid: 4242,
                window_id: 9001,
                app_id: bundle.clone(),
                bundle_id: Some(bundle),
                app_name: Some(app_name),
                window_title: None,
                updated_at_ms: wall_ms() as i64,
            }),
            run_active: true,
        }
    }

    fn state_signal(&self) -> Arc<LiveStateSignal> {
        self.signal.clone()
    }
}

/// What [`FakeE2eFrameSource::from_env`] hands the host: the fake preview's hub, and the emergency
/// stop flag and state signal the host wires to it.
pub type FakePreviewWiring = (
    Arc<super::LiveFramesHub>,
    (Arc<AtomicBool>, Arc<LiveStateSignal>),
);

impl FakeE2eFrameSource {
    /// The fake preview of a test host (`GOAT2_TEST_FAKE_PREVIEW_FRAMES=1`, unpackaged builds only):
    /// its hub, and the emergency stop flag and state signal the host wires to it.
    pub fn from_env() -> Option<FakePreviewWiring> {
        let enabled = std::env::var("GOAT2_TEST_FAKE_PREVIEW_FRAMES").as_deref() == Ok("1")
            && std::env::current_exe()
                .ok()
                .is_some_and(|exe| !crate::cua::driver::is_packaged_executable(&exe));
        if !enabled {
            return None;
        }
        let emergency_stopped = Arc::new(AtomicBool::new(false));
        let private_mode = Arc::new(AtomicBool::new(
            std::env::var("GOAT2_TEST_FAKE_PREVIEW_PRIVATE").as_deref() == Ok("1"),
        ));
        let signal = LiveStateSignal::new();
        let hub = Self::build_hub(emergency_stopped.clone(), private_mode, signal.clone());
        Some((hub, (emergency_stopped, signal)))
    }

    pub fn build_hub(
        emergency_stopped: Arc<AtomicBool>,
        private_mode: Arc<AtomicBool>,
        signal: Arc<LiveStateSignal>,
    ) -> Arc<LiveFramesHub> {
        let provider = Arc::new(FakeE2eControlProvider {
            emergency_stopped: emergency_stopped.clone(),
            private_mode: private_mode.clone(),
            signal,
        });
        let source = Arc::new(Self {
            emergency_stopped,
            private_mode,
            task: tokio::sync::Mutex::new(None),
        });
        LiveFramesHub::new(provider, source)
    }
}

#[async_trait]
impl FrameCaptureSource for FakeE2eFrameSource {
    fn supports_frames(&self) -> bool {
        true
    }

    async fn set_targets(
        &self,
        frames_id: u64,
        targets: Vec<CaptureTarget>,
        _private_mode: bool,
        sink: mpsc::UnboundedSender<HelperFrameMessage>,
    ) -> Result<(), String> {
        let mut guard = self.task.lock().await;
        if let Some(old) = guard.take() {
            old.abort();
        }
        if targets.is_empty() {
            return Ok(());
        }
        let emergency_stopped = self.emergency_stopped.clone();
        let private_mode = self.private_mode.clone();
        let handle = tokio::spawn(async move {
            let interval_ms = targets
                .iter()
                .map(|t| t.interval_ms)
                .min()
                .unwrap_or(limits::PREVIEW_FRAME_MIN_INTERVAL_MS)
                .max(limits::PREVIEW_FRAME_MIN_INTERVAL_MS);
            let mut ticker = tokio::time::interval(Duration::from_millis(u64::from(interval_ms)));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut flip = false;
            loop {
                ticker.tick().await;
                if emergency_stopped.load(Ordering::Acquire) {
                    continue;
                }
                if private_mode.load(Ordering::Acquire) {
                    for target in &targets {
                        let _ = sink.send(HelperFrameMessage::Unavailable {
                            frames_id,
                            key: target.key.clone(),
                            reason: PreviewFrameNoPicture::Private,
                        });
                    }
                    continue;
                }
                let raw = if flip { FAKE_JPEG_B } else { FAKE_JPEG_A };
                flip = !flip;
                let data = base64::engine::general_purpose::STANDARD.encode(raw);
                let captured_at = wall_ms();
                for target in &targets {
                    let _ = sink.send(HelperFrameMessage::Frame {
                        frames_id,
                        key: target.key.clone(),
                        width: target.max_width.min(320),
                        height: 200,
                        data: data.clone(),
                        captured_at: Some(captured_at),
                    });
                }
            }
        });
        *guard = Some(handle);
        Ok(())
    }

    async fn stop(&self) {
        let mut guard = self.task.lock().await;
        if let Some(old) = guard.take() {
            old.abort();
        }
    }
}
