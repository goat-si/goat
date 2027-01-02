//! Turning a pixel of a delivered screenshot back into a point of the page.
//!
//! The picture an agent reads a point from may be a crop, may be smaller than the capture, and may
//! be older than the newest capture of the same tab. The host keeps one [ShotMap] per delivered
//! picture and converts each screenshot-space point once, before the request is built: delivered
//! pixel, then CSS point, then a pixel of the newest capture the backend holds a scale for. The
//! backend keeps its own check that the page is still the one it captured.

use super::args::{invalid_arg, refused};
use crate::screen::child::Bindings;
use goat2_contracts::screen_relay::{ScreenTabRef, ScreenTabScreenshotRegion};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;

/// Pictures of one tab binding whose points still resolve.
const KEPT_SHOTS: usize = 8;

/// The scale a backend recorded with its newest capture of a tab.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::screen) enum TabScale {
    Known {
        generation: u64,
        /// Capture pixels per CSS pixel.
        per_css: (f64, f64),
        /// Size of the whole capture, for the cursor overlay.
        whole: (f64, f64),
    },
    /// A capture was sent and its reply did not say: the backend may hold any scale.
    Unknown,
}

/// Where one capture sits on the page, read from its backend's reply.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CaptureFrame {
    /// Capture pixels per CSS pixel.
    pub per_css: (f64, f64),
    /// The CSS point (visual viewport) of the capture's first pixel.
    pub origin: (f64, f64),
    /// The whole capture this one is part of; None when the backend recorded no scale for it.
    pub whole: Option<(f64, f64)>,
    pub clickable: bool,
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64().filter(|n| n.is_finite())
}

fn pair(value: &Value, x: &str, y: &str) -> Option<(f64, f64)> {
    let (x, y) = (number(value, x)?, number(value, y)?);
    (x > 0.0 && y > 0.0).then_some((x, y))
}

/// The size of the captured picture: as its backend reported it, else as its bytes say.
pub(super) fn captured_size(value: &Value, bytes: Option<(u32, u32)>) -> Option<(f64, f64)> {
    pair(value, "pixelWidth", "pixelHeight")
        .or_else(|| bytes.map(|(width, height)| (f64::from(width), f64::from(height))))
        .or_else(|| pair(value, "width", "height"))
}

/// The CSS size a reply gives for its picture, on a page that is not pinch zoomed.
fn css_size(value: &Value, size: (f64, f64)) -> Option<(f64, f64)> {
    pair(value, "cssWidth", "cssHeight")
        .or_else(|| pair(value, "width", "height").filter(|css| *css != size))
}

fn zoomed_viewport(value: &Value) -> Option<(f64, f64)> {
    let viewport = value.get("visualViewport")?;
    let scale = number(viewport, "scale")?;
    ((scale - 1.0).abs() > 1e-4)
        .then(|| pair(viewport, "width", "height"))
        .flatten()
}

impl CaptureFrame {
    pub(super) fn read(
        value: &Value,
        region: Option<&ScreenTabScreenshotRegion>,
        size: (f64, f64),
    ) -> Self {
        let per = |css: (f64, f64)| (size.0 / css.0, size.1 / css.1);
        let Some(region) = region else {
            let per_css = zoomed_viewport(value)
                .or_else(|| css_size(value, size))
                .map(per)
                .or_else(|| {
                    number(value, "scale")
                        .filter(|scale| *scale > 0.0)
                        .map(|scale| (scale, scale))
                })
                .unwrap_or((1.0, 1.0));
            return Self {
                per_css,
                origin: (0.0, 0.0),
                whole: Some(size),
                clickable: true,
            };
        };
        if let (Some(whole), Some(css), Some(x), Some(y)) = (
            pair(value, "sourceWidth", "sourceHeight"),
            pair(value, "sourceCssWidth", "sourceCssHeight"),
            number(value, "cropX"),
            number(value, "cropY"),
        ) {
            let per_css = (whole.0 / css.0, whole.1 / css.1);
            return Self {
                per_css,
                origin: (x / per_css.0, y / per_css.1),
                whole: Some(whole),
                clickable: true,
            };
        }
        // A desktop app from before these fields: it keeps the scale of its last whole capture.
        // The rectangle itself places the picture, unless the page is pinch zoomed.
        let css =
            css_size(value, size).unwrap_or((f64::from(region.width), f64::from(region.height)));
        Self {
            per_css: per(css),
            origin: (f64::from(region.x), f64::from(region.y)),
            whole: None,
            clickable: zoomed_viewport(value).is_none(),
        }
    }

    /// The scale to remember for the tab after this capture; None leaves the earlier one.
    pub(super) fn tab_scale(&self, generation: u64) -> Option<TabScale> {
        self.whole.map(|whole| TabScale::Known {
            generation,
            per_css: self.per_css,
            whole,
        })
    }
}

/// One delivered picture.
#[derive(Clone, Debug)]
pub(super) struct ShotMap {
    pub region_id: String,
    pub generation: u64,
    pub frame: CaptureFrame,
    /// Size of the captured picture and of the delivered one.
    pub source: (f64, f64),
    pub image: (f64, f64),
}

impl ShotMap {
    /// CSS pixels one delivered pixel covers.
    pub(super) fn css_per_pixel(&self) -> (f64, f64) {
        (
            self.source.0 / self.image.0 / self.frame.per_css.0,
            self.source.1 / self.image.1 / self.frame.per_css.1,
        )
    }

    fn to_css(&self, x: f64, y: f64) -> Result<(f64, f64), Value> {
        if !self.frame.clickable {
            return Err(refused(
                "stale_reference",
                "This crop was taken on a pinch zoomed page by an app that does not report where it lies; nothing was sent.",
                "Take tab.screenshot() without crop, or use an element or an { x, y } viewport point.",
            ));
        }
        if x < 0.0 || y < 0.0 || x >= self.image.0 || y >= self.image.1 {
            return Err(invalid_arg(
                &format!(
                    "[{x}, {y}] is outside the {}x{} screenshot it was read from; nothing was sent.",
                    self.image.0, self.image.1
                ),
                "Use a pixel of the latest screenshot, or { x, y } for a viewport point.",
            ));
        }
        let per_pixel = self.css_per_pixel();
        Ok((
            self.frame.origin.0 + x * per_pixel.0,
            self.frame.origin.1 + y * per_pixel.1,
        ))
    }
}

pub(super) fn keep_shot(shots: &mut VecDeque<ShotMap>, shot: ShotMap) {
    shots.push_back(shot);
    while shots.len() > KEPT_SHOTS {
        shots.pop_front();
    }
}

fn names(point: &Value, key: &str) -> Option<String> {
    point
        .get(key)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// Whether an object is a point in screenshot pixels, as [super::args::parse_point] reads it.
fn is_shot_point(value: &Value) -> bool {
    if value.get("x").and_then(Value::as_f64).is_none()
        || value.get("y").and_then(Value::as_f64).is_none()
    {
        return false;
    }
    match value.get("coordinateSpace") {
        Some(Value::String(space)) => space == "screenshot",
        Some(_) => false,
        None => names(value, "regionId").is_some(),
    }
}

/// Whether any argument holds a point in screenshot pixels.
fn has_shot_point(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            is_shot_point(value)
                || map
                    .iter()
                    .any(|(key, each)| key != "targetRef" && has_shot_point(each))
        }
        Value::Array(items) => items.iter().any(has_shot_point),
        _ => false,
    }
}

fn stale(message: &str) -> Value {
    refused(
        "stale_reference",
        message,
        "Take tab.screenshot() again and use its pixels.",
    )
}

fn convert(
    point: &mut Value,
    tab: &ScreenTabRef,
    shots: &VecDeque<ShotMap>,
    scale: Option<&TabScale>,
) -> Result<(), Value> {
    let (Some(x), Some(y)) = (number(point, "x"), number(point, "y")) else {
        return Err(invalid_arg(
            "A screenshot point needs finite x and y; nothing was sent.",
            "Pass [x, y] pixels of the latest screenshot.",
        ));
    };
    let shot = match names(point, "regionId") {
        Some(id) => shots.iter().rev().find(|shot| shot.region_id == id),
        None => shots.back(),
    };
    let Some(shot) = shot.filter(|shot| shot.generation == tab.generation) else {
        return Err(stale(
            "This point names no current screenshot of the tab; nothing was sent.",
        ));
    };
    let css = shot.to_css(x, y)?;
    let (space, (x, y)) = match scale {
        // The backend never recorded a scale for this tab: it takes the CSS point as it is.
        None => ("css", css),
        Some(TabScale::Known {
            generation,
            per_css,
            ..
        }) if *generation == tab.generation => {
            ("screenshot", (css.0 * per_css.0, css.1 * per_css.1))
        }
        Some(_) => {
            return Err(stale(
                "The latest screenshot of this tab did not arrive, so earlier pixels cannot be placed; nothing was sent.",
            ));
        }
    };
    if let Some(object) = point.as_object_mut() {
        object.remove("observationId");
        object.remove("regionId");
        object.insert("x".into(), json!(x));
        object.insert("y".into(), json!(y));
        object.insert("coordinateSpace".into(), json!(space));
    }
    Ok(())
}

fn walk(
    value: &mut Value,
    tab: &ScreenTabRef,
    shots: &VecDeque<ShotMap>,
    scale: Option<&TabScale>,
) -> Result<(), Value> {
    if is_shot_point(value) {
        convert(value, tab, shots, scale)?;
    }
    match value {
        Value::Object(map) => {
            for (key, each) in map.iter_mut() {
                if key != "targetRef" {
                    walk(each, tab, shots, scale)?;
                }
            }
        }
        Value::Array(items) => {
            for each in items {
                walk(each, tab, shots, scale)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The arguments with every screenshot pixel converted, or None when they hold none. The error is
/// the refusal to answer with: nothing was sent.
pub(super) fn mapped_args(
    args: &Value,
    tab: &ScreenTabRef,
    shots: &VecDeque<ShotMap>,
    scale: Option<&TabScale>,
) -> Result<Option<Value>, Value> {
    if !has_shot_point(args) {
        return Ok(None);
    }
    let mut mapped = args.clone();
    walk(&mut mapped, tab, shots, scale)?;
    Ok(Some(mapped))
}

/// [mapped_args] for a call on a bound tab. The cursor overlay then counts in the same capture.
pub(super) fn map_call_points(
    args: &Value,
    tabs: &Mutex<Bindings>,
    minted: &Value,
    tab: &ScreenTabRef,
) -> Result<Option<Value>, Value> {
    let mut table = tabs.lock().unwrap_or_else(|e| e.into_inner());
    let scale = table.tab_scales.get(tab.tab_id.as_str()).copied();
    let Some(stored) = minted
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| table.tabs.get_mut(id))
    else {
        return Ok(None);
    };
    let mapped = mapped_args(args, tab, &stored.shots, scale.as_ref())?;
    if let (true, Some(TabScale::Known { whole, .. })) = (mapped.is_some(), scale) {
        stored.screenshot_viewport = Some((tab.generation, whole.0, whole.1));
    }
    Ok(mapped)
}

/// A capture that was sent. Until its reply is read the backend may hold any scale, also when the
/// call is dropped by a stop.
pub(super) struct SentCapture {
    tab_id: String,
    generation: u64,
    before: Option<TabScale>,
}

impl SentCapture {
    pub(super) fn begin(tabs: &Mutex<Bindings>, tab: &ScreenTabRef) -> Self {
        let tab_id = tab.tab_id.as_str().to_owned();
        let mut table = tabs.lock().unwrap_or_else(|e| e.into_inner());
        let before = table.tab_scales.insert(tab_id.clone(), TabScale::Unknown);
        Self {
            tab_id,
            generation: tab.generation,
            before,
        }
    }

    fn settle(self, tabs: &Mutex<Bindings>, scale: Option<TabScale>) {
        let mut table = tabs.lock().unwrap_or_else(|e| e.into_inner());
        match scale {
            Some(scale) => table.tab_scales.insert(self.tab_id, scale),
            None => table.tab_scales.remove(&self.tab_id),
        };
    }

    /// Records the scale a reply says its backend holds now.
    pub(super) fn replied(
        self,
        tabs: &Mutex<Bindings>,
        reply: &Value,
        region: Option<&ScreenTabScreenshotRegion>,
    ) {
        let scale = match captured_size(reply, None) {
            None => Some(TabScale::Unknown),
            // An older desktop app keeps its scale when it cuts a region.
            Some(size) => CaptureFrame::read(reply, region, size)
                .tab_scale(self.generation)
                .or(self.before),
        };
        self.settle(tabs, scale);
    }

    /// Puts the scale back when the refusal says that nothing was captured.
    pub(super) fn failed(self, tabs: &Mutex<Bindings>, body: &Value) {
        let before_capture = matches!(
            body.pointer("/error/code").and_then(Value::as_str),
            Some(
                "user_in_control"
                    | "browser_control_paused"
                    | "browser_page_used"
                    | "not_sent"
                    | "browser_unavailable"
                    | "helper_unavailable"
                    | "browser_not_installed"
                    | "not_in_control"
                    | "params_not_allowed"
                    | "invalid_argument"
                    | "redaction_refused"
                    | "transient_frame_navigation"
            )
        );
        let scale = if before_capture {
            self.before
        } else {
            Some(TabScale::Unknown)
        };
        self.settle(tabs, scale);
    }
}

/// Keeps a delivered picture's mapping with the binding it was delivered to.
pub(super) fn keep_delivered(tabs: &Mutex<Bindings>, minted_id: Option<&str>, shot: ShotMap) {
    let mut table = tabs.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(stored) = minted_id.and_then(|id| table.tabs.get_mut(id)) {
        keep_shot(&mut stored.shots, shot);
    }
}

#[cfg(test)]
#[path = "shot_map_tests.rs"]
mod tests;
