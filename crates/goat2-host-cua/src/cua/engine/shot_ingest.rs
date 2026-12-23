//! Sizing and encoding a window capture for the agent, after redaction.
//!
//! The capture keeps its own pixel size in [ScreenshotBasis]; the delivered size and part are kept
//! beside it, so a pixel of the picture maps back (desktop/shot_delivery.rs).

use super::*;
use crate::cua::desktop::observations::js_number;
use crate::cua::desktop::observe::CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT;
use crate::cua::desktop::shot_delivery::{Delivered, ShotPlan};
use crate::screen::app_port::AppImage;
use crate::screen::image_ingest::{
    ImageCodec, IngestOptions, PixelRect, delivered_size, ingest_or_keep, picture_fingerprint,
};
use crate::screen::shot_options::ShotOptions;

/// What a screenshot call asks for.
#[derive(Debug, Clone, Default)]
pub(super) struct WindowShot {
    pub(super) options: ShotOptions,
    /// Answer unchanged instead of a picture when the window still looks like the last one handed out.
    pub(super) skip_unchanged: bool,
    /// The one picture the caller may be referred to. The cell host names the last picture of this
    /// window that the agent has (screen/child/shot_dedupe.rs).
    pub(super) unchanged_from: Option<String>,
}

/// The screenshot options of a call, checked before the driver is asked.
pub(super) fn window_shot(
    capture: bool,
    args: &Map<String, Value>,
) -> Result<WindowShot, Box<AppError>> {
    if !capture {
        return Ok(WindowShot::default());
    }
    let options = ShotOptions::parse(&Value::Object(args.clone()))
        .map_err(|e| Box::new(not_sent("invalid_argument", e.message, e.next_step)))?;
    let skip_unchanged = match args.get("skipUnchanged") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(skip)) => *skip,
        Some(_) => {
            return Err(Box::new(not_sent(
                "invalid_argument",
                "skipUnchanged must be a boolean; nothing was sent.",
                "Pass skipUnchanged: true to get no picture while the window looks the same.",
            )));
        }
    };
    Ok(WindowShot {
        options,
        skip_unchanged,
        unchanged_from: args
            .get("unchangedFromImageRef")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64().filter(|n| n.is_finite())
}

/// The crop, given in window points, as pixels of the capture that cover it.
fn crop_pixels(
    options: &ShotOptions,
    per_point: (f64, f64),
    size: (u32, u32),
) -> Option<PixelRect> {
    let crop = options.region.as_ref()?;
    let span = |start: u32, length: u32, per_point: f64, whole: u32| {
        let from = (f64::from(start) * per_point).floor().min(f64::from(whole)) as u32;
        let end = ((f64::from(start) + f64::from(length)) * per_point)
            .ceil()
            .min(f64::from(whole)) as u32;
        (from, end.saturating_sub(from))
    };
    let (x, width) = span(crop.x, crop.width, per_point.0, size.0);
    let (y, height) = span(crop.y, crop.height, per_point.1, size.1);
    Some(PixelRect {
        x,
        y,
        width,
        height,
    })
}

/// Hands a redacted capture to the cell, or answers that the window still looks like the last
/// picture handed out. A capture that is not delivered is forgotten.
///
/// Runs after the privacy verdict, redaction and the last stop check, so the fingerprint made here
/// never covers a refused or unredacted picture. An ephemeral capture is compared with nothing and
/// leaves nothing behind.
pub(super) fn deliver(
    mut bound: Option<&mut BoundWindow>,
    value: &mut Value,
    image: Option<AppImage>,
    shot: &WindowShot,
    ephemeral: bool,
    ctx: &AppCallCtx,
) -> Result<Option<AppImage>, Box<AppError>> {
    let Some(image) = image else {
        return Ok(None);
    };
    let remote = goat2_contracts::is_remote_app_thread(&ctx.thread);
    let kept = if ephemeral {
        None
    } else {
        bound.as_deref_mut()
    };
    let shown = deliver_screenshot(kept, value, image, shot, remote);
    if let (Ok(Some(_)), false, Some(bound)) = (&shown, ephemeral, bound.as_deref_mut()) {
        bound.last_screenshot_by =
            Some((ctx.run_id.as_str().to_owned(), std::time::Instant::now()));
    }
    if shown.is_err()
        && let Some(bound) = bound
    {
        // The agent has no picture of this capture, so nothing may count in it. An ephemeral
        // capture was never recorded, and an earlier picture stays.
        if let Some(region_id) = value.get("regionId").and_then(Value::as_str) {
            bound.screenshots.remove(region_id);
            bound
                .latest_screenshot
                .take_if(|shot| shot.region_id == region_id);
        }
        if !ephemeral {
            bound.forget_last_screenshot();
        }
    }
    shown
}

/// How a capture lies in its window and what picture is made of it.
struct Layout {
    /// The capture's own pixel size.
    size: (u32, u32),
    /// Capture pixels per window point.
    per_point: (f64, f64),
    wanted: IngestOptions,
    plan: ShotPlan,
}

/// The layout of the picture a call asks for, from the capture's metadata alone. None when the
/// metadata names no size.
fn lay_out(
    value: &Value,
    options: &ShotOptions,
    remote: bool,
) -> Result<Option<Layout>, Box<AppError>> {
    let (Some(width), Some(height)) = (number(value, "pixelWidth"), number(value, "pixelHeight"))
    else {
        return Ok(None);
    };
    let region = value.get("region").unwrap_or(&Value::Null);
    let side = |key: &str, pixels: f64| number(region, key).filter(|n| *n > 0.0).unwrap_or(pixels);
    let per_point = (
        width / side("width", width),
        height / side("height", height),
    );
    let size = (width.round() as u32, height.round() as u32);
    let mut wanted = options.ingest(per_point.0);
    wanted.crop = crop_pixels(options, per_point, size);
    if wanted.crop.is_some_and(|c| c.width == 0 || c.height == 0) {
        return Err(Box::new(not_sent(
            "invalid_argument",
            "That crop lies outside the window.",
            "Pass crop: { x, y, width, height } in window points, inside the window.",
        )));
    }
    if remote {
        wanted.codec = Some(ImageCodec::Jpeg);
        wanted.max_edge = Some(REMOTE_SCREENSHOT_MAX_EDGE);
    }
    let part = wanted.crop.map_or(size, |c| (c.width, c.height));
    let (shown_width, shown_height) = delivered_size(part.0, part.1, &wanted);
    Ok(Some(Layout {
        size,
        per_point,
        wanted,
        plan: ShotPlan {
            crop: wanted.crop,
            width: shown_width,
            height: shown_height,
            codec: wanted.codec,
            quality: wanted.quality,
        },
    }))
}

/// Cuts, shrinks and encodes a redacted capture, and records in `bound` and `value` how its
/// pixels lie in the window. A picture that cannot be read is delivered as it is, unless the call
/// asked for a part or a size of it. None when the call asked to skip an unchanged picture and this
/// one is: then nothing is decoded, sized or encoded.
fn deliver_screenshot(
    mut bound: Option<&mut BoundWindow>,
    value: &mut Value,
    image: AppImage,
    shot: &WindowShot,
    remote: bool,
) -> Result<Option<AppImage>, Box<AppError>> {
    let fingerprint = picture_fingerprint(&image.bytes);
    if let Some(bound) = bound.as_deref_mut() {
        note_paint_freeze(bound, fingerprint, value);
    }
    let Some(layout) = lay_out(value, &shot.options, remote)? else {
        if let Some(bound) = bound {
            bound.last_screenshot_hash = Some((fingerprint, image.image_ref.clone()));
            bound.last_screenshot_plan = None;
        }
        return Ok(Some(image));
    };
    if shot.skip_unchanged
        && let Some(bound) = bound.as_deref_mut()
        && let Some(from) = unchanged_from(bound, fingerprint, &layout.plan, shot)
    {
        describe(
            Some(bound),
            value,
            &layout,
            (layout.plan.width, layout.plan.height),
        );
        if let Some(map) = value.as_object_mut() {
            for key in ["imageRef", "mimeType", "hash"] {
                map.remove(key);
            }
            map.insert("unchanged".into(), json!(true));
            map.insert("unchangedFromImageRef".into(), json!(from));
        }
        return Ok(None);
    }
    let AppImage {
        image_ref,
        mime_type,
        bytes,
    } = image;
    let shown = ingest_or_keep(bytes, mime_type, layout.size, &layout.wanted).map_err(|_| {
        Box::new(not_sent(
            "invalid_image",
            "The screenshot could not be cut or resized.",
            "Take the screenshot again without crop and scale.",
        ))
    })?;
    let shown_size = (shown.width, shown.height);
    if let Some(bound) = bound.as_deref_mut() {
        bound.last_screenshot_hash = Some((fingerprint, image_ref.clone()));
        bound.last_screenshot_plan =
            (shown_size == (layout.plan.width, layout.plan.height)).then_some(layout.plan);
    }
    describe(bound, value, &layout, shown_size);
    if let Some(map) = value.as_object_mut() {
        map.insert("mimeType".into(), json!(shown.mime_type));
        map.insert("hash".into(), json!(shown.hash));
    }
    Ok(Some(AppImage {
        image_ref,
        mime_type: shown.mime_type,
        bytes: shown.bytes,
    }))
}

/// The imageRef of the last picture of this window when a capture with this fingerprint and plan
/// gives the same picture, and it is one the caller may be referred to.
fn unchanged_from(
    bound: &BoundWindow,
    fingerprint: u64,
    plan: &ShotPlan,
    shot: &WindowShot,
) -> Option<String> {
    let (last, image_ref) = bound.last_screenshot_hash.as_ref()?;
    let known = shot
        .unchanged_from
        .as_ref()
        .is_none_or(|from| from == image_ref);
    (*last == fingerprint && bound.last_screenshot_plan.as_ref() == Some(plan) && known)
        .then(|| image_ref.clone())
}

/// Flags the same picture again after input on a Chromium/Electron window: it may have paused
/// painting. Uses up the input it was waiting for, so a later look without new input says nothing.
fn note_paint_freeze(bound: &mut BoundWindow, fingerprint: u64, value: &mut Value) {
    let had_unconsumed_input = std::mem::take(&mut bound.pending_paint_freeze_check)
        || bound.input_driven_at.take().is_some();
    let same = bound
        .last_screenshot_hash
        .as_ref()
        .is_some_and(|(last, _)| *last == fingerprint);
    if bound.has_ax_web_area
        && had_unconsumed_input
        && same
        && let Some(map) = value.as_object_mut()
    {
        map.insert("hint".into(), json!(CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT));
    }
}

/// Records in `bound` and `value` how the pixels of the shown picture lie in the window.
fn describe(
    bound: Option<&mut BoundWindow>,
    value: &mut Value,
    layout: &Layout,
    shown: (u32, u32),
) {
    let (size, per_point) = (layout.size, layout.per_point);
    let cut = layout.wanted.crop.unwrap_or(PixelRect {
        x: 0,
        y: 0,
        width: size.0,
        height: size.1,
    });
    let delivered = Delivered {
        width: f64::from(shown.0),
        height: f64::from(shown.1),
        crop_x: f64::from(cut.x),
        crop_y: f64::from(cut.y),
        crop_width: f64::from(cut.width),
        crop_height: f64::from(cut.height),
    };
    let one_to_one = layout.wanted.crop.is_none() && shown == size;
    if let Some(bound) = bound
        && let Some(region_id) = value.get("regionId").and_then(Value::as_str)
    {
        let kept = (!one_to_one).then_some(delivered);
        if let Some(shot) = bound.screenshots.get_mut(region_id) {
            shot.delivered = kept;
        }
        if let Some(shot) = bound
            .latest_screenshot
            .as_mut()
            .filter(|s| s.region_id == region_id)
        {
            shot.delivered = kept;
        }
    }
    let part = (
        delivered.crop_width / per_point.0,
        delivered.crop_height / per_point.1,
    );
    let origin = (
        delivered.crop_x / per_point.0,
        delivered.crop_y / per_point.1,
    );
    let source = (number(value, "pixelWidth"), number(value, "pixelHeight"));
    if let Some(map) = value.as_object_mut() {
        for (key, n) in [
            ("pixelWidth", delivered.width),
            ("pixelHeight", delivered.height),
            ("imageWidth", delivered.width),
            ("imageHeight", delivered.height),
            ("sourceWidth", source.0.unwrap_or(f64::from(size.0))),
            ("sourceHeight", source.1.unwrap_or(f64::from(size.1))),
            ("scale", delivered.width / part.0),
        ] {
            map.insert(key.into(), js_number(n));
        }
        map.insert(
            "pointsPerPixel".into(),
            json!({"x": js_number(part.0 / delivered.width), "y": js_number(part.1 / delivered.height)}),
        );
        if layout.wanted.crop.is_some() {
            // The part of the window shown, in window points.
            map.insert(
                "crop".into(),
                json!({"x": js_number(origin.0), "y": js_number(origin.1), "width": js_number(part.0), "height": js_number(part.1)}),
            );
        }
    }
}

/// How long the record of another machine's screenshot is kept. That machine does not tell this one
/// when its run ends.
const REMOTE_SHOT_TTL: Duration = Duration::from_secs(600);
/// How often records past that time are looked for.
const REMOTE_SHOT_SWEEP: Duration = Duration::from_secs(60);

impl CuaAppEngine {
    /// Forgets the pictures of a finished run, after a capture that is still under way.
    pub(super) fn forget_run_screenshots(&self, run_id: &str) {
        if let Ok(mut inner) = self.inner.try_lock() {
            inner.forget_run_screenshots(run_id);
            return;
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let (inner, run_id) = (self.inner.clone(), run_id.to_owned());
            rt.spawn(async move { inner.lock().await.forget_run_screenshots(&run_id) });
        }
    }

    /// Starts the one timer that forgets old records of other machines, unless it runs already.
    pub(super) fn watch_remote_screenshots(&self, inner: &mut Inner, thread: &ThreadId) {
        if inner.remote_shot_sweep || !goat2_contracts::is_remote_app_thread(thread) {
            return;
        }
        inner.remote_shot_sweep = true;
        let engine = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REMOTE_SHOT_SWEEP).await;
                let Some(inner) = engine.upgrade() else {
                    return;
                };
                let mut inner = inner.lock().await;
                if !inner.expire_remote_screenshots() {
                    inner.remote_shot_sweep = false;
                    return;
                }
            }
        });
    }
}

impl Inner {
    /// Forgets the last picture of a window under every target of the thread bound to it.
    pub(super) fn forget_window_screenshots(
        &mut self,
        thread: &ThreadId,
        pid: u64,
        window_id: u64,
    ) {
        for ((owner, _), bound) in &mut self.bound {
            if owner == thread && bound.pid == pid && bound.window_id == window_id {
                bound.forget_last_screenshot();
            }
        }
    }

    /// Forgets the last pictures a finished run took.
    pub(super) fn forget_run_screenshots(&mut self, run_id: &str) {
        for bound in self.bound.values_mut() {
            if bound
                .last_screenshot_by
                .as_ref()
                .is_some_and(|(run, _)| run == run_id)
            {
                bound.forget_last_screenshot();
            }
        }
    }

    /// Forgets the pictures other machines took longer than [REMOTE_SHOT_TTL] ago, and says whether
    /// newer ones are left.
    pub(super) fn expire_remote_screenshots(&mut self) -> bool {
        let mut left = false;
        for ((owner, _), bound) in &mut self.bound {
            if !goat2_contracts::is_remote_app_thread(owner) {
                continue;
            }
            match bound.last_screenshot_by {
                Some((_, at)) if at.elapsed() < REMOTE_SHOT_TTL => left = true,
                _ => bound.forget_last_screenshot(),
            }
        }
        left
    }

    /// Forgets the last picture of every window of a thread whose turn ended.
    pub(super) fn forget_thread_screenshots(&mut self, thread: &ThreadId) {
        for ((owner, _), bound) in &mut self.bound {
            if owner == thread {
                bound.forget_last_screenshot();
            }
        }
    }

    /// Leaves the record of a window's last picture with the target that took it: every cell binds
    /// the window again, and the next target takes the record over ([Self::adopt_last_screenshot]).
    pub(super) fn keep_newest_screenshot(&mut self, key: &(ThreadId, String)) {
        let Some((pid, window_id)) = self
            .bound
            .get(key)
            .filter(|b| b.last_screenshot_hash.is_some())
            .map(|b| (b.pid, b.window_id))
        else {
            return;
        };
        for (other, bound) in &mut self.bound {
            if other != key && other.0 == key.0 && bound.pid == pid && bound.window_id == window_id
            {
                bound.forget_last_screenshot();
            }
        }
    }

    /// Gives a new target of a window the record of the last picture its thread took of it.
    pub(super) fn adopt_last_screenshot(&self, thread: &ThreadId, bound: &mut BoundWindow) {
        if let Some((_, last)) = self.bound.iter().find(|((owner, _), b)| {
            owner == thread
                && b.pid == bound.pid
                && b.window_id == bound.window_id
                && b.last_screenshot_hash.is_some()
        }) {
            bound
                .last_screenshot_hash
                .clone_from(&last.last_screenshot_hash);
            bound.last_screenshot_plan = last.last_screenshot_plan;
            bound
                .last_screenshot_by
                .clone_from(&last.last_screenshot_by);
        }
    }
}

#[cfg(test)]
#[path = "shot_ingest_tests.rs"]
mod tests;
