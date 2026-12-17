//! Cross-OS `cua-driver`-backed live preview frame capture source for non-macOS hosts.
//!
//! macOS packaged builds capture live window previews over `GOAT Computer Use.app`'s Swift helper
//! stream ([super::HelperFrameSource]). Windows and Linux hosts have no `.app` helper bundle, so
//! [DriverFrameSource] provides the same [FrameCaptureSource] contract using a dedicated,
//! strictly read-only `cua-driver` session scoped solely to `get_window_state` with
//! `include_accessibility_tree: false` and `display_only: true` (preserving agent snapshot tokens
//! and pixel frames).
//!
//! Invariants:
//! - **Zero cost when idle**: no background task or driver process is spawned until `set_targets`
//!   receives at least one active target; setting `targets: []` or calling `stop()` immediately
//!   terminates the polling loop and shuts down the capture driver.
//! - **Bounded cadence & payload**: every target obeys `interval_ms >= PREVIEW_FRAME_MIN_INTERVAL_MS`
//!   (`500ms`), `width <= target.max_width <= 480`, and `<= 256 KiB` baseline JPEG (`0xFF 0xD8`),
//!   passing through native JPEGs directly and transcoding PNG frames via [super::png_to_jpeg].
//! - **Read-only isolation**: writes its manifest in a dedicated `<state_dir>/live-frames`
//!   directory with `tools = ["get_window_state"]` and the owner-only GOAT/driver exclusion list.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use futures_util::future::BoxFuture;
use goat2_contracts::{PreviewFrameNoPicture, limits};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use super::super::driver::{
    CuaDriver, DriverCallbacks, DriverLaunch, EnvelopeReply, image_size, is_driver_connection_lost,
};
use super::super::manifest::{admitted_app_from_id, capability_manifest};
use super::png_to_jpeg::transcode_png_to_jpeg_bounded;
use super::{CaptureTarget, FrameCaptureSource, HelperFrameMessage, wall_ms};

/// Per-frame capture deadline so a wedged target window cannot stall the polling loop forever.
const CAPTURE_CALL_TIMEOUT: Duration = Duration::from_secs(4);
/// Minimum sleep floor between loop ticks to avoid busy spinning on immediate deadlines.
const MIN_TICK_SLEEP: Duration = Duration::from_millis(25);
/// Tool allowlist for the live-frames driver manifest (strictly read-only).
const LIVE_FRAMES_TOOLS: &[&str] = &["get_window_state"];

/// Outcome of a single `get_window_state` preview capture attempt.
#[derive(Debug, Clone)]
pub(super) enum RawCaptureOutcome {
    /// Raw encoded image bytes (JPEG or PNG) returned by the driver.
    Image(Vec<u8>),
    /// Capture refused or failed with a typed no-picture reason.
    Unavailable(PreviewFrameNoPicture),
    /// Privacy was inferred from a diagnostic, without a recognized privacy code.
    PrivateAndRevoke,
    /// Driver transport/process exited; caller should notify the hub with `SourceExited`.
    TransportLost,
}

/// Abstract capture session used by [DriverFrameSource] (real `CuaDriver` in production,
/// deterministic mock in unit tests).
#[async_trait]
pub(super) trait DriverCaptureBackend: Send + Sync {
    async fn capture_window(
        &self,
        manifest_text: &str,
        target: &CaptureTarget,
        timeout: Duration,
    ) -> Result<RawCaptureOutcome, String>;

    async fn shutdown(&self);
}

struct ActiveDriverSession {
    driver: CuaDriver,
    manifest_text: String,
}

type ResolveLaunchFn = Arc<dyn Fn() -> BoxFuture<'static, Option<DriverLaunch>> + Send + Sync>;
type ResolveTargetAppsFn = Arc<dyn Fn(u32, u64) -> Vec<String> + Send + Sync>;

/// Production [DriverCaptureBackend] running a dedicated read-only `CuaDriver` session.
struct LiveDriverCaptureBackend {
    resolve_launch: ResolveLaunchFn,
    session: tokio::sync::Mutex<Option<ActiveDriverSession>>,
}

impl LiveDriverCaptureBackend {
    fn new(resolve_launch: ResolveLaunchFn) -> Self {
        Self {
            resolve_launch,
            session: tokio::sync::Mutex::new(None),
        }
    }

    async fn ensure_driver<'a>(
        &self,
        guard: &'a mut Option<ActiveDriverSession>,
        manifest_text: &str,
    ) -> Result<Option<&'a CuaDriver>, String> {
        let reusable = guard
            .as_ref()
            .is_some_and(|active| active.manifest_text == manifest_text);
        if !reusable && let Some(old) = guard.take() {
            let _ = old.driver.shutdown().await;
        }
        if guard.is_none() {
            let Some(mut launch) = (self.resolve_launch)().await else {
                return Ok(None);
            };
            // Isolate the read-only live-frames manifest from the main engine's state directory.
            launch.state_dir = launch.state_dir.join("live-frames");
            let transport = launch.default_transport();
            let mask_env = super::OWNER_MASK.to_driver_env();
            let driver = CuaDriver::start_with_transport(
                &launch,
                transport,
                manifest_text,
                DriverCallbacks::default(),
                &mask_env,
            )
            .await
            .map_err(|err| format!("live-frames driver start failed: {err}"))?;
            *guard = Some(ActiveDriverSession {
                driver,
                manifest_text: manifest_text.to_owned(),
            });
        }
        Ok(guard.as_ref().map(|active| &active.driver))
    }
}

#[async_trait]
impl DriverCaptureBackend for LiveDriverCaptureBackend {
    async fn capture_window(
        &self,
        manifest_text: &str,
        target: &CaptureTarget,
        timeout: Duration,
    ) -> Result<RawCaptureOutcome, String> {
        let mut guard = self.session.lock().await;
        let Some(driver) = self.ensure_driver(&mut guard, manifest_text).await? else {
            return Ok(RawCaptureOutcome::Unavailable(
                PreviewFrameNoPicture::CaptureFailed,
            ));
        };
        let args = build_preview_capture_args(target);
        let deadline = tokio::time::Instant::now() + timeout;
        let reply = driver
            .call_envelope("get_window_state", args, deadline)
            .await;
        let timed_out = crate::cua::driver::is_driver_call_timed_out(&reply.envelope);
        let capture_stalled =
            crate::cua::driver_outcome::capture_stalled(&reply.envelope.to_string());
        if is_driver_connection_lost(&reply.envelope) || timed_out || capture_stalled {
            if let Some(old) = guard.take() {
                let _ = old.driver.shutdown().await;
            }
            return Ok(RawCaptureOutcome::TransportLost);
        }
        Ok(classify_driver_reply(&reply))
    }

    async fn shutdown(&self) {
        let old = self.session.lock().await.take();
        if let Some(active) = old {
            let _ = active.driver.shutdown().await;
        }
    }
}

/// Builds `get_window_state` arguments for a read-only live preview grab.
///
/// Omits macOS-only `screenshot_format` so Windows/Linux `additionalProperties: false` schemas
/// accept the call cleanly; `display_only: true` + `include_accessibility_tree: false` leaves
/// active agent element tokens and pixel frames untouched.
pub(super) fn build_preview_capture_args(target: &CaptureTarget) -> Value {
    json!({
        "pid": target.pid,
        "window_id": target.window_id,
        "include_accessibility_tree": false,
        "include_screenshot": true,
        "display_only": true,
        "max_image_dimension": target.max_width.clamp(
            limits::PREVIEW_FRAME_MIN_WIDTH,
            limits::PREVIEW_FRAME_MAX_WIDTH,
        ),
    })
}

/// Builds a strictly read-only capability manifest (`tools = ["get_window_state"]`) covering the
/// admitted apps for `targets`.
pub(super) fn build_preview_manifest(
    targets: &[CaptureTarget],
    resolve_target_apps: &dyn Fn(u32, u64) -> Vec<String>,
) -> String {
    let mut app_ids = BTreeSet::new();
    for target in targets {
        if let Some(apps) = target.apps.as_ref() {
            for app in apps {
                let trimmed = app.trim();
                if !trimmed.is_empty() {
                    app_ids.insert(trimmed.to_owned());
                }
            }
        } else {
            for app in resolve_target_apps(target.pid, target.window_id) {
                let trimmed = app.trim();
                if !trimmed.is_empty() {
                    app_ids.insert(trimmed.to_owned());
                }
            }
        }
    }
    let admitted: Vec<_> = app_ids.into_iter().map(admitted_app_from_id).collect();
    capability_manifest(&admitted, Some(LIVE_FRAMES_TOOLS))
}

/// Classifies a `get_window_state` [EnvelopeReply] into raw image bytes or a typed refusal reason.
pub(super) fn classify_driver_reply(reply: &EnvelopeReply) -> RawCaptureOutcome {
    if let Some(img) = reply.images.first()
        && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&img.data_base64)
        && !bytes.is_empty()
    {
        return RawCaptureOutcome::Image(bytes);
    }
    let reason = map_envelope_error_reason(&reply.envelope);
    // Diagnostic text can require a pixel wipe even on a permission failure. Only
    // an explicit privacy refusal may keep the owner's control lease.
    if reason == PreviewFrameNoPicture::Private && !is_privacy_code(&capture_code(&reply.envelope))
    {
        return RawCaptureOutcome::PrivateAndRevoke;
    }
    RawCaptureOutcome::Unavailable(reason)
}

fn capture_code(envelope: &Value) -> String {
    envelope
        .get("result")
        .and_then(|r| r.get("structuredContent"))
        .and_then(|s| {
            s.get("code")
                .or_else(|| s.get("screenshot_code"))
                .or_else(|| s.get("refused"))
                .and_then(Value::as_str)
        })
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn is_privacy_code(code: &str) -> bool {
    matches!(
        code,
        "secure_input_active"
            | "secure_field"
            | "password_field_protected"
            | "private_mode"
            | "privatemode"
            | "private"
    )
}

fn map_envelope_error_reason(envelope: &Value) -> PreviewFrameNoPicture {
    let code = capture_code(envelope);
    let detail = envelope
        .get("result")
        .and_then(|r| r.get("structuredContent"))
        .and_then(|s| {
            s.get("detail")
                .or_else(|| s.get("screenshot_error"))
                .or_else(|| s.get("message"))
                .and_then(Value::as_str)
        })
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = envelope
        .get("result")
        .and_then(|r| r.get("content"))
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find_map(|item| item.get("text").and_then(Value::as_str))
        })
        .unwrap_or("")
        .to_ascii_lowercase();
    let combined = format!("{code} {detail} {text}");

    if is_privacy_code(&code)
        || combined.contains("private")
        || combined.contains("protected")
        || combined.contains("display_mask")
        || combined.contains("excluded")
    {
        PreviewFrameNoPicture::Private
    } else if combined.contains("outside_manifest")
        || combined.contains("not_admitted")
        || combined.contains("not approved")
        || combined.contains("app_not_approved")
    {
        PreviewFrameNoPicture::AppNotApproved
    } else if combined.contains("permission") || combined.contains("screen_recording") {
        PreviewFrameNoPicture::ScreenRecordingNotGranted
    } else if combined.contains("window_gone")
        || combined.contains("window not found")
        || combined.contains("no such window")
        || combined.contains("invalid window")
        || combined.contains("process not found")
        || combined.contains("minimized")
    {
        PreviewFrameNoPicture::WindowGone
    } else {
        PreviewFrameNoPicture::CaptureFailed
    }
}

/// Normalizes captured bytes (JPEG passthrough or PNG transcode) into an admissible JPEG message.
fn encode_capture_message(
    frames_id: u64,
    target: &CaptureTarget,
    bytes: &[u8],
) -> HelperFrameMessage {
    let max_width = target.max_width.clamp(
        limits::PREVIEW_FRAME_MIN_WIDTH,
        limits::PREVIEW_FRAME_MAX_WIDTH,
    );
    // Fast path: already a valid baseline JPEG within dimension and byte caps.
    if bytes.starts_with(&[0xFF, 0xD8])
        && bytes.len() <= limits::PREVIEW_FRAME_MAX_BYTES
        && let Some((width, height)) = image_size(bytes)
        && width > 0
        && height > 0
        && width <= max_width
    {
        return HelperFrameMessage::Frame {
            frames_id,
            key: target.key.clone(),
            width,
            height,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
            captured_at: Some(wall_ms()),
        };
    }
    // Cross-OS path: Windows/Linux `cua-driver` returns PNG; transcode to bounded baseline JPEG.
    if let Some((jpeg, width, height)) =
        transcode_png_to_jpeg_bounded(bytes, max_width, limits::PREVIEW_FRAME_MAX_BYTES)
    {
        return HelperFrameMessage::Frame {
            frames_id,
            key: target.key.clone(),
            width,
            height,
            data: base64::engine::general_purpose::STANDARD.encode(&jpeg),
            captured_at: Some(wall_ms()),
        };
    }
    HelperFrameMessage::Unavailable {
        frames_id,
        key: target.key.clone(),
        reason: PreviewFrameNoPicture::CaptureFailed,
    }
}

struct RunningCaptureLoop {
    stop_notify: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl RunningCaptureLoop {
    async fn stop(self) {
        self.stop_notify.notify_waiters();
        self.task.abort();
        let _ = self.task.await;
    }
}

/// Cross-OS live desktop preview source backed by `cua-driver` `get_window_state`.
pub struct DriverFrameSource {
    backend: Arc<dyn DriverCaptureBackend>,
    resolve_target_apps: ResolveTargetAppsFn,
    runner: tokio::sync::Mutex<Option<RunningCaptureLoop>>,
    cancel_gen: Arc<AtomicU64>,
    cancel_notify: Arc<Notify>,
    supports_frames: bool,
}

impl DriverFrameSource {
    /// Creates a cross-OS `cua-driver` live preview frame source.
    pub fn new<FL, FutL, FA>(resolve_launch: FL, resolve_target_apps: FA) -> Self
    where
        FL: Fn() -> FutL + Send + Sync + 'static,
        FutL: std::future::Future<Output = Option<DriverLaunch>> + Send + 'static,
        FA: Fn(u32, u64) -> Vec<String> + Send + Sync + 'static,
    {
        let backend: Arc<dyn DriverCaptureBackend> =
            Arc::new(LiveDriverCaptureBackend::new(Arc::new(move || {
                Box::pin(resolve_launch())
            })));
        Self {
            backend,
            resolve_target_apps: Arc::new(resolve_target_apps),
            runner: tokio::sync::Mutex::new(None),
            cancel_gen: Arc::new(AtomicU64::new(0)),
            cancel_notify: Arc::new(Notify::new()),
            supports_frames: true,
        }
    }

    #[cfg(test)]
    pub(super) fn with_backend<FA>(
        backend: Arc<dyn DriverCaptureBackend>,
        resolve_target_apps: FA,
    ) -> Self
    where
        FA: Fn(u32, u64) -> Vec<String> + Send + Sync + 'static,
    {
        Self {
            backend,
            resolve_target_apps: Arc::new(resolve_target_apps),
            runner: tokio::sync::Mutex::new(None),
            cancel_gen: Arc::new(AtomicU64::new(0)),
            cancel_notify: Arc::new(Notify::new()),
            supports_frames: true,
        }
    }

    async fn stop_loop(&self) {
        if let Some(running) = self.runner.lock().await.take() {
            running.stop().await;
        }
    }
}

async fn wait_cancelled(generation: &AtomicU64, notify: &Notify, expected: u64) {
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if generation.load(Ordering::Acquire) != expected {
            return;
        }
        notified.await;
    }
}

#[async_trait]
impl FrameCaptureSource for DriverFrameSource {
    fn supports_frames(&self) -> bool {
        self.supports_frames
    }

    fn cancel_pending(&self) {
        self.cancel_gen.fetch_add(1, Ordering::AcqRel);
        self.cancel_notify.notify_waiters();
    }

    async fn set_targets(
        &self,
        frames_id: u64,
        targets: Vec<CaptureTarget>,
        _private_mode: bool,
        sink: mpsc::UnboundedSender<HelperFrameMessage>,
    ) -> Result<(), String> {
        self.stop_loop().await;
        if targets.is_empty() {
            self.backend.shutdown().await;
            return Ok(());
        }

        let manifest_text = build_preview_manifest(&targets, self.resolve_target_apps.as_ref());
        let backend = self.backend.clone();
        let stop_notify = Arc::new(Notify::new());
        let stop_for_task = stop_notify.clone();
        let cancel_notify = self.cancel_notify.clone();
        let start_cancel_gen = self.cancel_gen.load(Ordering::Acquire);
        let cancel_gen = self.cancel_gen.clone();

        let task = tokio::spawn(async move {
            let mut next_due: HashMap<String, Instant> = HashMap::new();
            let mut stopped_explicitly = false;
            'poll: loop {
                if cancel_gen.load(Ordering::Acquire) != start_cancel_gen || sink.is_closed() {
                    break 'poll;
                }
                let now = Instant::now();
                let mut earliest_next: Option<Instant> = None;

                for target in &targets {
                    if cancel_gen.load(Ordering::Acquire) != start_cancel_gen || sink.is_closed() {
                        break 'poll;
                    }
                    let due = next_due.get(&target.key).copied().unwrap_or(now);
                    if now < due {
                        earliest_next = Some(match earliest_next {
                            Some(cur) => cur.min(due),
                            None => due,
                        });
                        continue;
                    }

                    let interval = Duration::from_millis(u64::from(
                        target
                            .interval_ms
                            .max(limits::PREVIEW_FRAME_MIN_INTERVAL_MS),
                    ));
                    let capture = tokio::select! {
                        biased;
                        () = stop_for_task.notified() => {
                            stopped_explicitly = true;
                            break 'poll;
                        }
                        () = wait_cancelled(&cancel_gen, &cancel_notify, start_cancel_gen) => {
                            break 'poll;
                        }
                        () = sink.closed() => break 'poll,
                        res = backend.capture_window(&manifest_text, target, CAPTURE_CALL_TIMEOUT) => res,
                    };

                    match capture {
                        Ok(RawCaptureOutcome::Image(bytes)) => {
                            let msg = encode_capture_message(frames_id, target, &bytes);
                            if sink.send(msg).is_err() {
                                break 'poll;
                            }
                        }
                        Ok(RawCaptureOutcome::Unavailable(reason)) => {
                            if sink
                                .send(HelperFrameMessage::Unavailable {
                                    frames_id,
                                    key: target.key.clone(),
                                    reason,
                                })
                                .is_err()
                            {
                                break 'poll;
                            }
                        }
                        Ok(RawCaptureOutcome::PrivateAndRevoke) => {
                            if sink
                                .send(HelperFrameMessage::PrivateAndRevoke {
                                    frames_id,
                                    key: target.key.clone(),
                                })
                                .is_err()
                            {
                                break 'poll;
                            }
                        }
                        Ok(RawCaptureOutcome::TransportLost) => {
                            let _ = sink.send(HelperFrameMessage::SourceExited { frames_id });
                            break 'poll;
                        }
                        Err(err) => {
                            tracing::debug!(
                                target: "goat2_host::cua::live_frames",
                                error = %err,
                                pid = target.pid,
                                window_id = target.window_id,
                                "driver live-frame capture failed"
                            );
                            if sink
                                .send(HelperFrameMessage::Unavailable {
                                    frames_id,
                                    key: target.key.clone(),
                                    reason: PreviewFrameNoPicture::CaptureFailed,
                                })
                                .is_err()
                            {
                                break 'poll;
                            }
                        }
                    }

                    let next = Instant::now() + interval;
                    next_due.insert(target.key.clone(), next);
                    earliest_next = Some(match earliest_next {
                        Some(cur) => cur.min(next),
                        None => next,
                    });
                }

                let sleep_for = earliest_next
                    .map(|at| at.saturating_duration_since(Instant::now()))
                    .unwrap_or(Duration::from_millis(u64::from(
                        limits::PREVIEW_FRAME_MIN_INTERVAL_MS,
                    )))
                    .max(MIN_TICK_SLEEP);
                tokio::select! {
                    biased;
                    () = stop_for_task.notified() => {
                        stopped_explicitly = true;
                        break 'poll;
                    }
                    () = wait_cancelled(&cancel_gen, &cancel_notify, start_cancel_gen) => {
                        break 'poll;
                    }
                    () = sink.closed() => break 'poll,
                    () = tokio::time::sleep(sleep_for) => {}
                }
            }

            if sink.is_closed() {
                backend.shutdown().await;
            } else if !stopped_explicitly {
                // Capture was cancelled (e.g. reconcile or LiveFramesHub::drop); stay parked
                // with the backend warm for an immediate `set_targets` handoff, or shut down
                // cleanly if the hub drops `sink` without calling `stop()`.
                tokio::select! {
                    biased;
                    () = stop_for_task.notified() => {}
                    () = sink.closed() => {
                        backend.shutdown().await;
                    }
                }
            }
        });

        *self.runner.lock().await = Some(RunningCaptureLoop { stop_notify, task });
        Ok(())
    }

    async fn stop(&self) {
        self.cancel_pending();
        self.stop_loop().await;
        self.backend.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    use goat2_contracts::{PreviewFrameEvent, PreviewFrameMime, ThreadId};

    use super::*;
    use crate::cua::live_frames::png_to_jpeg::tests::make_test_png_rgba;
    use crate::cua::live_frames::{
        LiveControlProvider, LiveControlSnapshot, LiveFramesHub, LiveStateSignal, LiveTargetInfo,
        PreviewFrameWatch, ViewerAsk,
    };

    struct RecordedCall {
        manifest: String,
        pid: u32,
        window_id: u64,
        max_width: u32,
    }

    struct MockBackend {
        outcome: Mutex<RawCaptureOutcome>,
        calls: Mutex<Vec<RecordedCall>>,
        shutdowns: AtomicUsize,
    }

    impl MockBackend {
        fn new(outcome: RawCaptureOutcome) -> Self {
            Self {
                outcome: Mutex::new(outcome),
                calls: Mutex::new(Vec::new()),
                shutdowns: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl DriverCaptureBackend for MockBackend {
        async fn capture_window(
            &self,
            manifest_text: &str,
            target: &CaptureTarget,
            _timeout: Duration,
        ) -> Result<RawCaptureOutcome, String> {
            self.calls.lock().unwrap().push(RecordedCall {
                manifest: manifest_text.to_owned(),
                pid: target.pid,
                window_id: target.window_id,
                max_width: target.max_width,
            });
            Ok(self.outcome.lock().unwrap().clone())
        }

        async fn shutdown(&self) {
            self.shutdowns.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct StaticProvider {
        snapshot: LiveControlSnapshot,
        signal: Arc<LiveStateSignal>,
    }

    #[async_trait]
    impl LiveControlProvider for StaticProvider {
        async fn snapshot(&self, _watch: &PreviewFrameWatch) -> LiveControlSnapshot {
            self.snapshot.clone()
        }

        fn state_signal(&self) -> Arc<LiveStateSignal> {
            self.signal.clone()
        }
    }

    #[test]
    fn preview_args_and_manifest_are_strictly_read_only_and_cross_os_safe() {
        let target = CaptureTarget {
            key: "t\0\0".into(),
            pid: 42,
            window_id: 9001,
            apps: Some(vec!["/usr/bin/firefox".into()]),
            max_width: 320,
            interval_ms: 500,
        };
        let args = build_preview_capture_args(&target);
        assert_eq!(args["pid"], 42);
        assert_eq!(args["window_id"], 9001);
        assert_eq!(args["include_accessibility_tree"], false);
        assert_eq!(args["include_screenshot"], true);
        assert_eq!(args["display_only"], true);
        assert_eq!(args["max_image_dimension"], 320);
        // Must omit macOS-only `screenshot_format` so Windows/Linux `additionalProperties: false` accepts it.
        assert!(args.get("screenshot_format").is_none());

        let manifest = build_preview_manifest(&[target], &|_, _| Vec::new());
        assert!(manifest.contains("\"get_window_state\""));
        assert!(!manifest.contains("\"click\""));
        assert!(!manifest.contains("\"type_text\""));
        assert!(!manifest.contains("\"launch_app\""));
        assert!(manifest.contains("/usr/bin/firefox"));
    }

    #[tokio::test]
    async fn driver_frame_source_transcodes_png_through_live_frames_hub_and_is_idle_when_unwatched()
    {
        let png = make_test_png_rgba(160, 120, 4);
        let backend = Arc::new(MockBackend::new(RawCaptureOutcome::Image(png)));
        let source = Arc::new(DriverFrameSource::with_backend(backend.clone(), |_, _| {
            vec!["C:\\Apps\\Demo.exe".into()]
        }));
        assert!(source.supports_frames());
        // Zero driver calls before any viewer subscribes.
        assert!(backend.calls.lock().unwrap().is_empty());

        let tid = ThreadId::new("thread-win-live");
        let provider = Arc::new(StaticProvider {
            snapshot: LiveControlSnapshot {
                enabled: true,
                frames_supported: true,
                emergency_stopped: false,
                session_locked: false,
                paused: false,
                secure_input_active: false,
                private_mode_enabled: true,
                approved_apps: Some(vec!["C:\\Apps\\Demo.exe".into()]),
                target: Some(LiveTargetInfo {
                    thread_id: tid.clone(),
                    pid: 5150,
                    window_id: 77,
                    app_id: "C:\\Apps\\Demo.exe".into(),
                    bundle_id: None,
                    app_name: Some("Demo".into()),
                    window_title: Some("Main".into()),
                    updated_at_ms: 1,
                }),
                run_active: true,
            },
            signal: LiveStateSignal::new(),
        });
        let hub = LiveFramesHub::new(provider, source.clone());
        let mut sub = hub.subscribe(PreviewFrameWatch {
            thread_id: tid,
            bundle_id: None,
            target: None,
            ask: ViewerAsk::clamped(Some(160), Some(500)),
        });

        let event = tokio::time::timeout(Duration::from_secs(3), sub.next())
            .await
            .expect("frame should arrive promptly")
            .expect("subscription open");
        match event {
            PreviewFrameEvent::Frame {
                mime,
                width,
                height,
                data,
                ..
            } => {
                assert_eq!(mime, PreviewFrameMime::ImageJpeg);
                assert_eq!((width, height), (160, 120));
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(&data)
                    .unwrap();
                assert!(raw.starts_with(&[0xFF, 0xD8]));
                assert!(raw.len() <= limits::PREVIEW_FRAME_MAX_BYTES);
            }
            other => panic!("expected admitted JPEG frame, got {other:?}"),
        }

        {
            let calls = backend.calls.lock().unwrap();
            assert!(!calls.is_empty());
            assert!(!super::super::OWNER_MASK.private_mode_enabled);
            assert_eq!(
                super::super::OWNER_MASK.to_driver_env(),
                vec![(
                    crate::cua::private_mode::DRIVER_EXCLUDED_BUNDLES_ENV.into(),
                    crate::cua::manifest::GOAT_EXCLUDED_BUNDLE_IDS.join(",")
                )]
            );
            assert_eq!(
                (calls[0].pid, calls[0].window_id, calls[0].max_width),
                (5150, 77, 160)
            );
            assert!(calls[0].manifest.contains("\"get_window_state\""));
            assert!(!calls[0].manifest.contains("\"click\""));
        }

        // Dropping the last viewer stops polling and shuts down the capture backend cleanly.
        drop(sub);
        tokio::time::timeout(Duration::from_secs(2), async {
            while backend.shutdowns.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("capture backend should shut down once unwatched");
    }

    #[test]
    fn owner_privacy_frame_classifies_secure_input_as_private() {
        for code in [
            "secure_input_active",
            "private_mode",
            "password_field_protected",
        ] {
            let reply = EnvelopeReply {
                envelope: json!({"result": {"structuredContent": {"code": code}}}),
                images: vec![],
            };
            assert!(
                matches!(
                    classify_driver_reply(&reply),
                    RawCaptureOutcome::Unavailable(PreviewFrameNoPicture::Private)
                ),
                "{code}"
            );
        }
    }

    #[test]
    fn owner_privacy_diagnostics_do_not_hide_revocations() {
        for code in [
            "permission_denied",
            "outside_manifest",
            "screen_locked",
            "unknown",
        ] {
            let reply = EnvelopeReply {
                envelope: json!({"result": {"structuredContent": {
                    "code": code, "message": "private window"
                }}}),
                images: vec![],
            };
            assert!(matches!(
                classify_driver_reply(&reply),
                RawCaptureOutcome::PrivateAndRevoke
            ));
        }
    }

    #[tokio::test]
    async fn driver_frame_source_maps_refusals_and_transport_loss() {
        assert_eq!(
            map_envelope_error_reason(&json!({
                "result": {"structuredContent": {"code": "privateMode"}}
            })),
            PreviewFrameNoPicture::Private
        );
        assert_eq!(
            map_envelope_error_reason(&json!({
                "result": {"structuredContent": {"code": "window_gone"}}
            })),
            PreviewFrameNoPicture::WindowGone
        );
        assert_eq!(
            map_envelope_error_reason(&json!({
                "result": {"structuredContent": {"detail": "outside_manifest"}}
            })),
            PreviewFrameNoPicture::AppNotApproved
        );

        let backend = Arc::new(MockBackend::new(RawCaptureOutcome::TransportLost));
        let source = DriverFrameSource::with_backend(backend.clone(), |_, _| vec!["demo".into()]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        source
            .set_targets(
                9,
                vec![CaptureTarget {
                    key: "k".into(),
                    pid: 10,
                    window_id: 20,
                    apps: None,
                    max_width: 320,
                    interval_ms: 500,
                }],
                false,
                tx,
            )
            .await
            .unwrap();
        let msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("source exited should arrive")
            .expect("channel open");
        assert_eq!(msg, HelperFrameMessage::SourceExited { frames_id: 9 });
        source.stop().await;
        assert!(backend.shutdowns.load(Ordering::SeqCst) >= 1);
    }

    struct BlockingCaptureBackend {
        started: Arc<Notify>,
        dropped: Arc<Notify>,
        shutdowns: AtomicUsize,
    }

    struct DropSignal(Arc<Notify>);
    impl Drop for DropSignal {
        fn drop(&mut self) {
            self.0.notify_waiters();
        }
    }

    #[async_trait]
    impl DriverCaptureBackend for BlockingCaptureBackend {
        async fn capture_window(
            &self,
            _manifest_text: &str,
            _target: &CaptureTarget,
            _timeout: Duration,
        ) -> Result<RawCaptureOutcome, String> {
            let _guard = DropSignal(self.dropped.clone());
            self.started.notify_waiters();
            std::future::pending::<()>().await;
            unreachable!()
        }

        async fn shutdown(&self) {
            self.shutdowns.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn cancel_pending_aborts_in_flight_capture_and_closed_sink_shuts_down_backend() {
        let started = Arc::new(Notify::new());
        let dropped = Arc::new(Notify::new());
        let backend = Arc::new(BlockingCaptureBackend {
            started: started.clone(),
            dropped: dropped.clone(),
            shutdowns: AtomicUsize::new(0),
        });
        let source = DriverFrameSource::with_backend(backend.clone(), |_, _| vec!["demo".into()]);
        let target = CaptureTarget {
            key: "k".into(),
            pid: 10,
            window_id: 20,
            apps: None,
            max_width: 320,
            interval_ms: 5_000,
        };

        let (tx, rx) = mpsc::unbounded_channel();
        let started_fut = started.notified();
        tokio::pin!(started_fut);
        started_fut.as_mut().enable();
        source
            .set_targets(1, vec![target.clone()], false, tx)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), started_fut)
            .await
            .expect("capture_window should start");

        // 1. `cancel_pending()` must cancel the in-flight `capture_window` immediately while
        //    keeping the backend warm until `sink` closes or `set_targets([])`/`stop()` runs.
        let dropped_fut = dropped.notified();
        tokio::pin!(dropped_fut);
        dropped_fut.as_mut().enable();
        source.cancel_pending();
        tokio::time::timeout(Duration::from_millis(500), dropped_fut)
            .await
            .expect("cancel_pending must immediately drop in-flight capture_window");
        assert_eq!(
            backend.shutdowns.load(Ordering::SeqCst),
            0,
            "backend stays warm while sink is open for reconcile handoff"
        );

        // 2. Simulating `LiveFramesHub::drop` (receiver dropped after `cancel_pending()`) must
        //    trigger `backend.shutdown()` so no capture child process leaks.
        drop(rx);
        tokio::time::timeout(Duration::from_secs(2), async {
            while backend.shutdowns.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("closing sink after cancel_pending must shut down backend");

        // 3. Direct sink close while a capture is blocked must also abort capture and shut down.
        let (tx2, rx2) = mpsc::unbounded_channel();
        let started_fut2 = started.notified();
        tokio::pin!(started_fut2);
        started_fut2.as_mut().enable();
        source
            .set_targets(2, vec![target], false, tx2)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), started_fut2)
            .await
            .expect("second capture_window should start");

        let dropped_fut2 = dropped.notified();
        tokio::pin!(dropped_fut2);
        dropped_fut2.as_mut().enable();
        drop(rx2);
        tokio::time::timeout(Duration::from_millis(500), dropped_fut2)
            .await
            .expect("dropping sink must immediately drop in-flight capture_window");
        tokio::time::timeout(Duration::from_secs(2), async {
            while backend.shutdowns.load(Ordering::SeqCst) < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("dropping sink directly must shut down backend");
    }
}
