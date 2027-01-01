//! Windows and Linux implement [FrameCaptureSource] with a dedicated read-only driver. Packaged
//! macOS uses [super::HelperFrameSource]. Isolate the manifest under `<state_dir>/live-frames`,
//! keep GOAT/driver exclusions and allow only `get_window_state`.
//!
//! Start polling and the driver only for active targets. Empty targets or `stop()` shut both down.
//! Limit each target to one frame per 500 ms, its requested width up to 480 px and 256 KiB
//! baseline JPEG. Pass through JPEG and transcode PNG via [super::png_to_jpeg].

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

use super::super::desktop::frames::{Rect, bounds_of};
use super::super::driver::{
    CuaDriver, DriverCallbacks, DriverLaunch, EnvelopeReply, image_size, is_driver_connection_lost,
};
use super::super::manifest::{admitted_app_from_id, capability_manifest};
use super::png_to_jpeg::{clear_transcode_memo, transcode_png_to_jpeg_bounded};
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
type NoteBoundsFn = Box<dyn Fn(u32, u64, Rect) + Send + Sync>;

/// Production [DriverCaptureBackend] running a dedicated read-only `CuaDriver` session.
struct LiveDriverCaptureBackend {
    resolve_launch: ResolveLaunchFn,
    note_bounds: NoteBoundsFn,
    session: tokio::sync::Mutex<Option<ActiveDriverSession>>,
}

impl LiveDriverCaptureBackend {
    fn new(resolve_launch: ResolveLaunchFn, note_bounds: NoteBoundsFn) -> Self {
        Self {
            resolve_launch,
            note_bounds,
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
        // The apps this target was opened for, when another conversation has bound the window since.
        let still_shown = || {
            let now = crate::cua::windows_hosted::resolve_hosted_window(
                u64::from(target.pid),
                target.window_id,
            );
            let apps = target.apps.as_deref().unwrap_or_default();
            target.apps.is_none() || crate::cua::windows_hosted::shows_one_of(now.as_ref(), apps)
        };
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
        let outcome = classify_driver_reply(&reply);
        if !still_shown() {
            return Ok(RawCaptureOutcome::Unavailable(
                PreviewFrameNoPicture::CaptureFailed,
            ));
        }
        if matches!(outcome, RawCaptureOutcome::Image(_))
            && let Some(bounds) =
                bounds_of(&reply.envelope["result"]["structuredContent"]["window_bounds"])
        {
            (self.note_bounds)(target.pid, target.window_id, bounds);
        }
        Ok(outcome)
    }

    async fn shutdown(&self) {
        let old = self.session.lock().await.take();
        if let Some(active) = old {
            let _ = active.driver.shutdown().await;
        }
    }
}

/// Omit macOS-only `screenshot_format` for strict Windows/Linux schemas. `display_only: true` and
/// `include_accessibility_tree: false` preserve agent tokens and pixel frames.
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
        if let Some(window) =
            crate::cua::windows_hosted::bound_frame_window_key(target.pid, target.window_id)
        {
            app_ids.insert(window);
        }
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
    if reason == PreviewFrameNoPicture::Private {
        let mut codes = capture_codes(&reply.envelope).peekable();
        if codes.peek().is_none() || !codes.all(|code| is_privacy_code(&code)) {
            return RawCaptureOutcome::PrivateAndRevoke;
        }
    }
    RawCaptureOutcome::Unavailable(reason)
}

fn capture_codes(envelope: &Value) -> impl Iterator<Item = String> {
    let s = &envelope["result"]["structuredContent"];
    [
        &s["refusal"]["code"],
        &s["code"],
        &s["screenshot_code"],
        &s["refused"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .map(str::to_ascii_lowercase)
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
    let codes: Vec<_> = capture_codes(envelope).collect();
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
    let combined = format!("{} {detail} {text}", codes.join(" "));

    if codes.iter().any(|code| is_privacy_code(code))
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
    } else if combined.contains("minimized") {
        // Still open, whatever else the reply says: only a window that no longer exists is gone.
        PreviewFrameNoPicture::WindowUnknown
    } else if combined.contains("window_gone")
        || combined.contains("window not found")
        || combined.contains("no such window")
        || combined.contains("invalid window")
        || combined.contains("process not found")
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
    /// Creates a cross-OS `cua-driver` live preview frame source. `note_bounds` gets the bounds
    /// each picture was taken at, before the picture goes out.
    pub fn new<FL, FutL, FA>(
        resolve_launch: FL,
        resolve_target_apps: FA,
        note_bounds: impl Fn(u32, u64, Rect) + Send + Sync + 'static,
    ) -> Self
    where
        FL: Fn() -> FutL + Send + Sync + 'static,
        FutL: std::future::Future<Output = Option<DriverLaunch>> + Send + 'static,
        FA: Fn(u32, u64) -> Vec<String> + Send + Sync + 'static,
    {
        let backend: Arc<dyn DriverCaptureBackend> = Arc::new(LiveDriverCaptureBackend::new(
            Arc::new(move || Box::pin(resolve_launch())),
            Box::new(note_bounds),
        ));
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
            clear_transcode_memo();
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
                            let target_clone = target.clone();
                            let msg = tokio::task::spawn_blocking(move || {
                                encode_capture_message(frames_id, &target_clone, &bytes)
                            })
                            .await
                            .unwrap_or_else(|_| {
                                HelperFrameMessage::Unavailable {
                                    frames_id,
                                    key: target.key.clone(),
                                    reason: PreviewFrameNoPicture::CaptureFailed,
                                }
                            });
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
        clear_transcode_memo();
        self.backend.shutdown().await;
    }
}
