//! Capture `ScreenContext` consistency verification (dimensions, 180-degree rotation,
//! foreground app, active window) and per-caller isolated screenshot cache with immediate
//! security eviction on pause, lock, privacy curtain, or protected-app transition.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use goat2_contracts::{RunId, ThreadId};
use goat2_phone::CurtainSnapshot;
use serde_json::Value;

use super::AppImage;

/// Maximum cached screenshots retained across all callers and devices.
pub const MAX_CACHED_SCREENSHOTS: usize = 64;

/// Canonical 4-way phone display orientation distinguishing 180-degree flips even when
/// `(width, height)` stay identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenOrientation {
    Portrait,
    LandscapeRight,
    PortraitUpsideDown,
    LandscapeLeft,
}

impl ScreenOrientation {
    /// Returns `true` when `self` and `other` represent an exact 180-degree rotation
    /// (`Portrait <-> PortraitUpsideDown` or `LandscapeLeft <-> LandscapeRight`).
    pub const fn is_180_degree_rotation(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Portrait, Self::PortraitUpsideDown)
                | (Self::PortraitUpsideDown, Self::Portrait)
                | (Self::LandscapeLeft, Self::LandscapeRight)
                | (Self::LandscapeRight, Self::LandscapeLeft)
        )
    }

    /// Returns `true` for portrait orientations (`0°` / `180°`).
    pub const fn is_portrait(self) -> bool {
        matches!(self, Self::Portrait | Self::PortraitUpsideDown)
    }

    /// Parses orientation from string names or rotation degrees (`0`, `90`, `180`, `270`).
    pub fn from_value(value: &Value) -> Option<Self> {
        if let Some(raw) = value.as_str() {
            return match raw.trim().to_ascii_lowercase().as_str() {
                "portrait" | "0" | "rot_0" | "rotation_0" => Some(Self::Portrait),
                "landscape_right" | "landscaperight" | "90" | "rot_90" | "rotation_90" => {
                    Some(Self::LandscapeRight)
                }
                "portrait_upside_down"
                | "portraitupsidedown"
                | "upside_down"
                | "upsidedown"
                | "180"
                | "rot_180"
                | "rotation_180" => Some(Self::PortraitUpsideDown),
                "landscape_left" | "landscapeleft" | "270" | "rot_270" | "rotation_270" => {
                    Some(Self::LandscapeLeft)
                }
                _ => None,
            };
        }
        if let Some(deg) = value.as_i64() {
            return match deg.rem_euclid(360) {
                0 => Some(Self::Portrait),
                90 => Some(Self::LandscapeRight),
                180 => Some(Self::PortraitUpsideDown),
                270 => Some(Self::LandscapeLeft),
                _ => None,
            };
        }
        None
    }
}

/// Screen geometry and surface identity snapshot used to verify pre/post-capture consistency.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenContext {
    pub width_px: Option<u32>,
    pub height_px: Option<u32>,
    pub orientation: Option<ScreenOrientation>,
    pub foreground_bundle: Option<String>,
    pub active_window: Option<String>,
}

impl ScreenContext {
    /// Returns `true` when at least one context field is populated.
    pub fn is_populated(&self) -> bool {
        self.width_px.is_some()
            || self.height_px.is_some()
            || self.orientation.is_some()
            || self.foreground_bundle.is_some()
            || self.active_window.is_some()
    }
}

/// Specific reason pre/post-capture `ScreenContext` validation rejected a screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenContextMismatch {
    DimensionsChanged,
    Rotation180Detected,
    OrientationChanged,
    ForegroundAppChanged,
    ActiveWindowChanged,
    ImageDimensionsMismatch,
    MalformedPreCaptureContext,
}

impl ScreenContextMismatch {
    /// Stable static diagnostic reason code recorded on withheld replies.
    pub const fn reason_code(self) -> &'static str {
        match self {
            Self::DimensionsChanged => "dimensions_changed",
            Self::Rotation180Detected => "rotation_180_detected",
            Self::OrientationChanged => "orientation_changed",
            Self::ForegroundAppChanged => "foreground_app_changed",
            Self::ActiveWindowChanged => "active_window_changed",
            Self::ImageDimensionsMismatch => "image_dimensions_mismatch",
            Self::MalformedPreCaptureContext => "malformed_pre_capture_context",
        }
    }
}

fn non_empty_trimmed(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = value
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_owned());
        }
    }
    None
}

fn positive_u32(value: &Value, keys: &[&str]) -> Option<u32> {
    for key in keys {
        if let Some(n) = value.get(*key).and_then(Value::as_u64)
            && n > 0
            && let Ok(v) = u32::try_from(n)
        {
            return Some(v);
        }
    }
    None
}

fn extract_declared_pixel_dims(value: &Value) -> (Option<u32>, Option<u32>) {
    let direct_w = positive_u32(
        value,
        &[
            "pixelWidth",
            "pixel_width",
            "screenWidthPx",
            "screen_width_px",
            "widthPx",
            "width_px",
        ],
    );
    let direct_h = positive_u32(
        value,
        &[
            "pixelHeight",
            "pixel_height",
            "screenHeightPx",
            "screen_height_px",
            "heightPx",
            "height_px",
        ],
    );
    if direct_w.is_some() && direct_h.is_some() {
        return (direct_w, direct_h);
    }
    for container in ["screenContext", "screen_context", "geometry", "display"] {
        if let Some(obj) = value.get(container) {
            let w = positive_u32(
                obj,
                &[
                    "pixelWidth",
                    "pixel_width",
                    "screenWidthPx",
                    "screen_width_px",
                    "widthPx",
                    "width_px",
                    "width",
                ],
            );
            let h = positive_u32(
                obj,
                &[
                    "pixelHeight",
                    "pixel_height",
                    "screenHeightPx",
                    "screen_height_px",
                    "heightPx",
                    "height_px",
                    "height",
                ],
            );
            if w.is_some() && h.is_some() {
                return (w, h);
            }
        }
    }
    (None, None)
}

/// Extracts [`ScreenContext`] from an observation/context JSON payload and optional decoded
/// image pixel dimensions.
pub fn extract_screen_context(value: &Value, image_dims: Option<(u32, u32)>) -> ScreenContext {
    let (decl_w, decl_h) = extract_declared_pixel_dims(value);
    let (width_px, height_px) = match (decl_w, decl_h, image_dims) {
        (Some(w), Some(h), _) => (Some(w), Some(h)),
        (_, _, Some((w, h))) if w > 0 && h > 0 => (Some(w), Some(h)),
        _ => (None, None),
    };
    let orientation = [
        "orientation",
        "rotationDegrees",
        "rotation_degrees",
        "rotation",
    ]
    .iter()
    .find_map(|k| value.get(*k).and_then(ScreenOrientation::from_value));
    let foreground_bundle = non_empty_trimmed(
        value,
        &[
            "foregroundBundle",
            "foreground_bundle",
            "bundleId",
            "bundle_id",
            "packageName",
            "package_name",
        ],
    );
    let active_window = non_empty_trimmed(
        value,
        &[
            "activeWindow",
            "active_window",
            "activeWindowId",
            "active_window_id",
            "windowId",
            "window_id",
            "activityName",
            "activity_name",
        ],
    );
    ScreenContext {
        width_px,
        height_px,
        orientation,
        foreground_bundle,
        active_window,
    }
}

/// Extracts an embedded `preCaptureContext` / `pre_capture_context` object from an observe reply.
/// Fails closed with [`ScreenContextMismatch::MalformedPreCaptureContext`] when the field is
/// present and non-null, yet not a populated JSON object.
pub fn extract_pre_capture_context(
    value: &Value,
) -> Result<Option<ScreenContext>, ScreenContextMismatch> {
    let Some(raw) = value
        .get("preCaptureContext")
        .or_else(|| value.get("pre_capture_context"))
    else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    if !raw.is_object() {
        return Err(ScreenContextMismatch::MalformedPreCaptureContext);
    }
    let ctx = extract_screen_context(raw, None);
    if !ctx.is_populated() {
        return Err(ScreenContextMismatch::MalformedPreCaptureContext);
    }
    Ok(Some(ctx))
}

/// Validates that `pre` and `post` [`ScreenContext`] snapshots (and optional decoded `image_dims`)
/// agree on foreground app, active window, orientation (including 180-degree flips), and pixel
/// dimensions. Any discrepancy fails closed with a [`ScreenContextMismatch`].
pub fn validate_screen_context_consistency(
    pre: &ScreenContext,
    post: &ScreenContext,
    image_dims: Option<(u32, u32)>,
) -> Result<(), ScreenContextMismatch> {
    match (&pre.foreground_bundle, &post.foreground_bundle) {
        (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b) => {
            return Err(ScreenContextMismatch::ForegroundAppChanged);
        }
        (Some(_), None) => {
            return Err(ScreenContextMismatch::ForegroundAppChanged);
        }
        (Some(_), Some(_)) | (None, Some(_)) | (None, None) => {}
    }

    match (&pre.active_window, &post.active_window) {
        (Some(a), Some(b)) if a != b => {
            return Err(ScreenContextMismatch::ActiveWindowChanged);
        }
        (Some(_), None) => {
            return Err(ScreenContextMismatch::ActiveWindowChanged);
        }
        (Some(_), Some(_)) | (None, Some(_)) | (None, None) => {}
    }

    match (pre.orientation, post.orientation) {
        (Some(pre_o), Some(post_o)) if pre_o != post_o => {
            if pre_o.is_180_degree_rotation(post_o) {
                return Err(ScreenContextMismatch::Rotation180Detected);
            }
            return Err(ScreenContextMismatch::OrientationChanged);
        }
        (Some(_), None) => {
            return Err(ScreenContextMismatch::OrientationChanged);
        }
        (Some(_), Some(_)) | (None, Some(_)) | (None, None) => {}
    }

    match (pre.width_px, pre.height_px, post.width_px, post.height_px) {
        (Some(pw), Some(ph), Some(qw), Some(qh)) if pw != qw || ph != qh => {
            return Err(ScreenContextMismatch::DimensionsChanged);
        }
        (Some(_), Some(_), None, _) | (Some(_), Some(_), _, None) => {
            return Err(ScreenContextMismatch::DimensionsChanged);
        }
        _ => {}
    }

    validate_post_image_consistency(post, image_dims)
}

/// Validates that decoded screenshot pixel dimensions match `post`'s declared dimensions and
/// orientation aspect ratio.
pub fn validate_post_image_consistency(
    post: &ScreenContext,
    image_dims: Option<(u32, u32)>,
) -> Result<(), ScreenContextMismatch> {
    let Some((iw, ih)) = image_dims else {
        return Ok(());
    };
    if iw == 0 || ih == 0 {
        return Err(ScreenContextMismatch::ImageDimensionsMismatch);
    }
    if let (Some(pw), Some(ph)) = (post.width_px, post.height_px)
        && (pw != iw || ph != ih)
    {
        return Err(ScreenContextMismatch::ImageDimensionsMismatch);
    }
    if let Some(orient) = post.orientation
        && iw != ih
    {
        let image_is_portrait = ih > iw;
        if orient.is_portrait() != image_is_portrait {
            return Err(ScreenContextMismatch::ImageDimensionsMismatch);
        }
    }
    Ok(())
}

/// Per-caller isolation identity (`thread_id`, `run_id`) preventing cross-caller cache leakage.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScreenshotCallerKey {
    pub thread_id: String,
    pub run_id: String,
}

impl ScreenshotCallerKey {
    pub fn from_ids(thread: &ThreadId, run_id: &RunId) -> Self {
        Self {
            thread_id: thread.as_str().to_owned(),
            run_id: run_id.as_str().to_owned(),
        }
    }
}

/// Cached verified screenshot bound to a single caller, device, curtain epoch, and [`ScreenContext`].
#[derive(Debug, Clone)]
pub struct CachedPhoneScreenshot {
    pub image: AppImage,
    pub context: ScreenContext,
    pub snapshot_id: Option<String>,
    pub curtain_epoch: goat2_phone::CurtainEpoch,
    pub image_dims: (u32, u32),
}

/// How long a caller's last screenshot may still be named by `unchangedFromImageRef`.
const LAST_SHOT_TTL: std::time::Duration = std::time::Duration::from_secs(600);
/// How often records past that time are looked for.
const LAST_SHOT_SWEEP: std::time::Duration = std::time::Duration::from_secs(60);

/// The last screenshot a caller got of a device, for `phone.observe({ skipUnchanged: true })`: a
/// fingerprint of the admitted, redacted picture and never the picture. In memory only, never
/// logged, dropped on every privacy refusal and pause ([CallerScreenshotCache::evict_device]) and when the
/// run ends ([CallerScreenshotCache::forget_run]).
#[derive(Debug, Clone, PartialEq)]
pub struct LastPhoneShot {
    pub hash: u64,
    pub image_ref: String,
    /// Pixel size of the picture the caller got, which its screenshot points count in.
    pub image_dims: Option<(u32, u32)>,
    /// The scale of a picture made smaller to fit the cell's image budget.
    pub scale: Option<f64>,
    pub taken_at: std::time::Instant,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CacheKey {
    caller: ScreenshotCallerKey,
    device_id: String,
}

fn norm_device(device_id: &str) -> String {
    device_id.trim().to_ascii_lowercase()
}

#[derive(Debug, Default)]
struct CacheInner {
    entries: BTreeMap<CacheKey, CachedPhoneScreenshot>,
    order: VecDeque<CacheKey>,
    global_eviction_gen: u64,
    device_eviction_gen: BTreeMap<String, u64>,
    last_shots: BTreeMap<CacheKey, LastPhoneShot>,
    /// Counts the evictions that also dropped `last_shots` of a device.
    device_shot_gen: BTreeMap<String, u64>,
    /// Counts the finished runs, so a capture still under way when its run ends leaves no record.
    runs_finished: u64,
    /// Whether the timer that drops records past their time runs.
    shot_sweep: bool,
}

impl CacheInner {
    fn evict_images(&mut self, dev: &str) {
        let counter = self.device_eviction_gen.entry(dev.to_owned()).or_insert(0);
        *counter = counter.saturating_add(1);
        self.entries.retain(|k, _| k.device_id != dev);
        self.order.retain(|k| k.device_id != dev);
    }

    fn shot_gen(&self, dev: &str) -> CacheEvictionGen {
        let dev_gen = self.device_shot_gen.get(dev).copied().unwrap_or(0);
        // Both only grow, so an equal sum means neither moved.
        let global = self.global_eviction_gen.saturating_add(self.runs_finished);
        (global, dev_gen)
    }

    /// Drops records past their time, and those of the same thread's other runs: their turn is over.
    fn drop_old_shots(&mut self, caller: &ScreenshotCallerKey) {
        self.last_shots.retain(|k, shot| {
            shot.taken_at.elapsed() < LAST_SHOT_TTL
                && (k.caller.thread_id != caller.thread_id || k.caller.run_id == caller.run_id)
        });
    }
}

/// Monotonic eviction generation token (`global_gen`, `device_gen`) used to close concurrent
/// eviction-vs-`put` races when a capture is in flight.
pub type CacheEvictionGen = (u64, u64);

/// Bounded per-caller isolated screenshot cache with strict [`ScreenContext`] validation and
/// immediate eviction hooks for pause, lock, privacy curtain, and protected-app transitions.
#[derive(Debug, Default)]
pub struct CallerScreenshotCache {
    inner: Mutex<CacheInner>,
}

impl CallerScreenshotCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshots the current `(global_gen, device_gen)` eviction generation for `device_id`.
    pub fn device_generation(&self, device_id: &str) -> CacheEvictionGen {
        let dev = norm_device(device_id);
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let dev_gen = guard.device_eviction_gen.get(&dev).copied().unwrap_or(0);
        (guard.global_eviction_gen, dev_gen)
    }

    /// Stores a verified screenshot scoped strictly to `(caller, device_id)`.
    pub fn put(&self, caller: &ScreenshotCallerKey, device_id: &str, entry: CachedPhoneScreenshot) {
        let current_gen = self.device_generation(device_id);
        let _ = self.put_if_generation(caller, device_id, current_gen, entry);
    }

    /// Stores a verified screenshot ONLY if no eviction occurred for `device_id` (or globally)
    /// since `expected_gen` was snapshotted before capture began. Returns `true` if stored.
    pub fn put_if_generation(
        &self,
        caller: &ScreenshotCallerKey,
        device_id: &str,
        expected_gen: CacheEvictionGen,
        entry: CachedPhoneScreenshot,
    ) -> bool {
        let dev = norm_device(device_id);
        if dev.is_empty() {
            return false;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let current_gen = (
            guard.global_eviction_gen,
            guard.device_eviction_gen.get(&dev).copied().unwrap_or(0),
        );
        if current_gen != expected_gen {
            return false;
        }
        let key = CacheKey {
            caller: caller.clone(),
            device_id: dev,
        };
        if let Some(pos) = guard.order.iter().position(|k| k == &key) {
            guard.order.remove(pos);
        }
        guard.order.push_back(key.clone());
        guard.entries.insert(key, entry);
        while guard.entries.len() > MAX_CACHED_SCREENSHOTS {
            if let Some(oldest) = guard.order.pop_front() {
                guard.entries.remove(&oldest);
            } else {
                break;
            }
        }
        true
    }

    /// Retrieves a cached screenshot ONLY if owned by `caller`, curtain is clear at the exact
    /// same epoch, and [`ScreenContext`] matches `expected_context` (dimensions, 180-deg rotation,
    /// foreground app, active window). Evicts immediately on any stale/mismatched entry.
    pub fn get(
        &self,
        caller: &ScreenshotCallerKey,
        device_id: &str,
        expected_context: &ScreenContext,
        curtain: CurtainSnapshot,
    ) -> Option<AppImage> {
        let dev = norm_device(device_id);
        if dev.is_empty() {
            return None;
        }
        if curtain.active {
            self.evict_device(device_id);
            return None;
        }
        let key = CacheKey {
            caller: caller.clone(),
            device_id: dev,
        };
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let valid = match guard.entries.get(&key) {
            Some(entry) => {
                entry.curtain_epoch == curtain.epoch
                    && validate_screen_context_consistency(
                        &entry.context,
                        expected_context,
                        Some(entry.image_dims),
                    )
                    .is_ok()
            }
            None => return None,
        };
        if !valid {
            guard.entries.remove(&key);
            guard.order.retain(|k| k != &key);
            return None;
        }
        guard.entries.get(&key).map(|e| e.image.clone())
    }

    /// Evicts ALL callers' cached screenshots for `device_id` immediately (on pause, lock,
    /// privacy curtain, control revoke, human input, or transition into any protected app).
    pub fn evict_device(&self, device_id: &str) {
        let dev = norm_device(device_id);
        if dev.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.evict_images(&dev);
        guard.last_shots.retain(|k, _| k.device_id != dev);
        let counter = guard.device_shot_gen.entry(dev).or_insert(0);
        *counter = counter.saturating_add(1);
    }

    /// Evicts the cached pictures of `device_id` but keeps the fingerprints of the last screenshots.
    /// For a screen that is shown with its password field blacked out: that is no refusal, and the
    /// fingerprint covers only the redacted picture.
    pub fn evict_device_images(&self, device_id: &str) {
        let dev = norm_device(device_id);
        if dev.is_empty() {
            return;
        }
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .evict_images(&dev);
    }

    /// The eviction count to pass to [Self::note_shot], read before the capture begins.
    pub fn shot_generation(&self, device_id: &str) -> CacheEvictionGen {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shot_gen(&norm_device(device_id))
    }

    /// The last screenshot `caller` got of `device_id` in this run.
    pub fn last_shot(
        &self,
        caller: &ScreenshotCallerKey,
        device_id: &str,
    ) -> Option<LastPhoneShot> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.drop_old_shots(caller);
        let key = CacheKey {
            caller: caller.clone(),
            device_id: norm_device(device_id),
        };
        guard.last_shots.get(&key).cloned()
    }

    /// Remembers the screenshot `caller` got, unless a refusal or pause came since `expected_gen`.
    pub fn note_shot(
        &self,
        caller: &ScreenshotCallerKey,
        device_id: &str,
        expected_gen: CacheEvictionGen,
        shot: LastPhoneShot,
    ) {
        let dev = norm_device(device_id);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.drop_old_shots(caller);
        if dev.is_empty() || guard.shot_gen(&dev) != expected_gen {
            return;
        }
        let key = CacheKey {
            caller: caller.clone(),
            device_id: dev,
        };
        guard.last_shots.insert(key, shot);
        while guard.last_shots.len() > MAX_CACHED_SCREENSHOTS {
            let oldest = guard
                .last_shots
                .iter()
                .min_by_key(|(_, shot)| shot.taken_at)
                .map(|(key, _)| key.clone());
            let Some(oldest) = oldest else { break };
            guard.last_shots.remove(&oldest);
        }
    }

    #[cfg(test)]
    pub(crate) fn last_shot_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_shots
            .len()
    }

    /// Forgets the last screenshots of a finished run.
    pub fn forget_run(&self, run_id: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.runs_finished = guard.runs_finished.saturating_add(1);
        guard.last_shots.retain(|k, _| k.caller.run_id != run_id);
    }

    /// Starts the one timer that drops records past [LAST_SHOT_TTL], unless it runs already or there
    /// is nothing to drop. The end of a run on another machine is not announced here.
    pub fn watch_shot_age(self: &std::sync::Arc<Self>) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.shot_sweep || guard.last_shots.is_empty() {
                return;
            }
            guard.shot_sweep = true;
        }
        let cache = std::sync::Arc::downgrade(self);
        rt.spawn(async move {
            loop {
                tokio::time::sleep(LAST_SHOT_SWEEP).await;
                let Some(cache) = cache.upgrade() else {
                    return;
                };
                let mut guard = cache.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .last_shots
                    .retain(|_, shot| shot.taken_at.elapsed() < LAST_SHOT_TTL);
                if guard.last_shots.is_empty() {
                    guard.shot_sweep = false;
                    return;
                }
            }
        });
    }

    /// Evicts cached entries for `device_id` whose foreground bundle does not match `current_fg`.
    pub fn evict_mismatched_foreground(&self, device_id: &str, current_fg: &str) {
        let dev = norm_device(device_id);
        let fg = current_fg.trim();
        if dev.is_empty() || fg.is_empty() {
            self.evict_device(device_id);
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.retain(|k, v| {
            if k.device_id != dev {
                return true;
            }
            v.context
                .foreground_bundle
                .as_deref()
                .is_some_and(|cached_fg| cached_fg.eq_ignore_ascii_case(fg))
        });
        let remaining_keys = guard.entries.keys().cloned().collect::<Vec<_>>();
        guard.order.retain(|k| remaining_keys.contains(k));
    }

    /// Evicts every cached screenshot across all callers and devices (on global emergency stop).
    pub fn evict_all(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.global_eviction_gen = guard.global_eviction_gen.saturating_add(1);
        guard.entries.clear();
        guard.order.clear();
        guard.last_shots.clear();
    }

    /// Returns `true` when `(caller, device_id)` currently holds a cached screenshot entry.
    pub fn contains(&self, caller: &ScreenshotCallerKey, device_id: &str) -> bool {
        let key = CacheKey {
            caller: caller.clone(),
            device_id: norm_device(device_id),
        };
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .contains_key(&key)
    }

    /// Returns total cached screenshot entries across all callers and devices.
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
