//! Live view frames and a paired person's take control of a headless tab
//! (the retired Node helper's liveControl.ts). The human ops are host-only: the host sends them for a
//! paired person's live view (`ScreenTabRequest::Human*`), never for an agent or a screen cell.
//!
//! A live frame is what the paired person would see on their own screen: the plain viewport
//! (`Page.captureScreenshot`), scaled and encoded as JPEG. It goes only to the authenticated
//! owner's live view (the host's browser live-frames hub), never to an agent: a screen cell cannot
//! name `live_frame` (`TabMethod::route`). So it skips the agent screenshot's redaction
//! (`masked_viewport_png_with_dpr` in [super::ops]): no paused scripts or animations, no masked fields, frames
//! or text, and no `redaction_refused` that would blank the person's own sign-in page.
//! A tab of the person's own Chrome or Aside is the exception ([attached]): its frames are masked.

use super::outcome::{fits_value_budget, ok_value, refused};
use super::presence_lease::{BrowserPresenceLeaseRegistry, LeaseOwnerKind, PresenceLeaseError};
use super::tab::{Controller, DEFAULT_VIEWPORT, OpError, TabHandle};
use crate::screen::jpeg_dimensions;
use base64::Engine as _;
use goat2_contracts::{
    LiveViewHistoryDirection, LiveViewInputEvent, LiveViewKeyAction, LiveViewMouseAction,
    LiveViewMouseButton,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

mod attached;
pub(crate) mod cast;
#[cfg(test)]
mod cast_tests;
mod frame_cap;
#[cfg(test)]
mod frame_cap_tests;

pub(crate) use self::frame_cap::LIVE_FRAME_MAX_BYTES;
/// JPEG quality of the browser's own capture, before the frame is scaled and encoded again.
const LIVE_CAPTURE_QUALITY: u64 = 90;
/// Inserted text is cut to this many UTF-16 units (liveControl.ts MAX_TEXT_CHARS).
const MAX_TEXT_UTF16: usize = 10_000;

/// Whether the element at a CSS point takes typing (GOAT 1 ServerBrowserViewerInput.ts:10-25), run
/// in the isolated world.
const EDITABLE_AT_POINT_FN: &str = "(function (x, y) { var element = document.elementFromPoint(x, y); while (element && element.shadowRoot) { var inner = element.shadowRoot.elementFromPoint(x, y); if (!inner || inner === element) break; element = inner; } if (element && element.tagName === 'LABEL' && element.control) element = element.control; if (!element) return false; if (element.tagName === 'IFRAME' || element.tagName === 'FRAME') return true; if (element.isContentEditable) return true; if (element.tagName === 'TEXTAREA') return !element.disabled && !element.readOnly; if (element.tagName !== 'INPUT') return false; var nonText = ['button', 'checkbox', 'color', 'file', 'hidden', 'image', 'radio', 'range', 'reset', 'submit']; return nonText.indexOf(element.type) === -1 && !element.disabled && !element.readOnly; })";

/// A paired person's hold on a tab (liveControl.ts TakeoverState).
#[derive(Default)]
pub(crate) struct LiveState {
    /// The person holds the tab: agent ops wait.
    pub(crate) active: bool,
    /// A person asked for the tab, and waits until then for the running call to end.
    pub(crate) wanted_until: Option<tokio::time::Instant>,
    /// Frames timed up to then ([cast::now_micros]) may show the tab in a person's hands.
    held_until: u64,
    /// Pre-paint blanking admission floor (microseconds): screencast frames older than this drop.
    pub(crate) blank_since: u64,
    blank_holds: usize,
    /// Keys the person pressed and has not let go, by code (or key): (key, code).
    pressed_keys: BTreeMap<String, (String, String)>,
    /// Mouse buttons the person pressed and has not let go, with where.
    pressed_buttons: BTreeMap<&'static str, (i32, i32)>,
    /// The moving picture of the tab, while somebody watches it.
    pub(crate) cast: Option<cast::CastSlot>,
}

impl LiveState {
    pub(crate) fn is_wanted(&self) -> bool {
        self.wanted_until
            .is_some_and(|until| tokio::time::Instant::now() < until)
    }

    /// Record `blankSince` (`max(paintedTimestamp) / 1000` in Unix epoch seconds) for screencast admission.
    pub(crate) fn push_blank_since_secs(&mut self, blank_since_secs: f64) {
        self.blank_holds = self.blank_holds.saturating_add(1);
        if blank_since_secs.is_finite() && blank_since_secs > 0.0 {
            let micros = (blank_since_secs * 1_000_000.0).ceil() as u64;
            self.blank_since = self.blank_since.max(micros);
        }
    }

    pub(crate) fn pop_blank_since(&mut self) {
        self.blank_holds = self.blank_holds.saturating_sub(1);
        if self.blank_holds == 0 {
            self.blank_since = 0;
        }
    }
}

/// Whether `op` may run while a person holds the tab (tabActions.ts takeover gate).
pub(crate) fn allowed_during_takeover(op: &str, request: &Map<String, Value>) -> bool {
    matches!(
        op,
        "human_take_control" | "human_release_control" | "human_input" | "human_navigate"
    ) || (op == "live_frame" && request.get("allowHumanOwner") == Some(&Value::Bool(true)))
}

/// Lease holder of the person using live view. The live-view hub admits one viewer per tab
/// (screen/live_control.rs) and its requests carry no viewer id, so one name is enough here.
const LIVE_VIEW_HOLDER: &str = "live-view";

/// Takes or renews the person's presence lease before one of their ops runs. Taking control ends an
/// agent's lease; input and navigation renew the person's own, or take it again when it ran out while
/// they still hold the tab (`held`).
pub(crate) fn hold_presence(
    leases: &BrowserPresenceLeaseRegistry,
    thread: &str,
    tab_id: &str,
    op: &str,
    held: bool,
) -> Result<(), PresenceLeaseError> {
    let renews = held && matches!(op, "human_input" | "human_navigate");
    if op != "human_take_control" && !renews {
        return Ok(());
    }
    let now = std::time::Instant::now();
    if let Some(lease) = leases.active_lease_at(thread, tab_id, now)
        && lease.holder_id == LIVE_VIEW_HOLDER
    {
        return leases
            .renew_at(thread, tab_id, lease.lease_id, LIVE_VIEW_HOLDER, None, now)
            .map(|_| ());
    }
    leases
        .acquire_for_person_at(
            thread,
            tab_id,
            LIVE_VIEW_HOLDER,
            LeaseOwnerKind::HumanRemote,
            now,
        )
        .map(|_| ())
}

/// Ends the person's presence lease once they gave the tab back, or when taking it failed.
pub(crate) fn settle_presence(
    leases: &BrowserPresenceLeaseRegistry,
    thread: &str,
    tab_id: &str,
    op: &str,
    outcome: &Value,
) {
    let ok = outcome.get("kind").and_then(Value::as_str) == Some("ok");
    let over = (op == "human_release_control" && ok) || (op == "human_take_control" && !ok);
    if !over {
        return;
    }
    let now = std::time::Instant::now();
    if let Some(lease) = leases.active_lease_at(thread, tab_id, now)
        && lease.holder_id == LIVE_VIEW_HOLDER
    {
        let _ = leases.release_at(thread, tab_id, lease.lease_id, LIVE_VIEW_HOLDER, now);
    }
}

/// Serves live_frame and the human_* ops.
pub(crate) async fn run(handle: &TabHandle, op: &str, request: &Map<String, Value>) -> Value {
    match op {
        "live_frame" => live_frame(handle, request).await,
        "human_take_control" => take_control(handle).await,
        "human_release_control" => release_control(handle).await,
        "human_input" => human_input(handle, request).await,
        "human_navigate" => human_navigate(handle, request).await,
        _ => refused("unsupported_op"),
    }
}

/// The CSS viewport size for live frames: fails closed with `unpainted_tab` when layout metrics
/// explicitly report a collapsed zero-width or zero-height viewport instead of substituting
/// `DEFAULT_VIEWPORT`.
async fn checked_viewport(handle: &TabHandle) -> Result<(u64, u64), Value> {
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await.ok();
    if let Some((w, h)) =
        super::paint_guard::check_and_record_layout_viewport(handle, metrics.as_ref())?
    {
        return Ok((u64::from(w), u64::from(h)));
    }
    Ok((u64::from(DEFAULT_VIEWPORT.0), u64::from(DEFAULT_VIEWPORT.1)))
}

/// The CSS viewport size (the context viewport unless emulation changed it).
async fn viewport(handle: &TabHandle) -> (u64, u64) {
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await.ok();
    let size = |key: &str| {
        metrics
            .as_ref()
            .and_then(|m| m.pointer(&format!("/cssLayoutViewport/{key}")))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .map(|v| v.round() as u64)
    };
    (
        size("clientWidth").unwrap_or(u64::from(DEFAULT_VIEWPORT.0)),
        size("clientHeight").unwrap_or(u64::from(DEFAULT_VIEWPORT.1)),
    )
}

/// The plain viewport, as the browser encodes it.
async fn plain_capture(handle: &TabHandle) -> Result<Vec<u8>, Value> {
    let shot = match handle
        .cdp(
            "Page.captureScreenshot",
            json!({"format": "jpeg", "quality": LIVE_CAPTURE_QUALITY, "captureBeyondViewport": false, "fromSurface": true}),
        )
        .await
    {
        Ok(shot) => shot,
        Err(OpError::Expired) => return Err(refused("expired")),
        Err(OpError::Closed) => return Err(refused("tab_closed")),
        Err(OpError::Failed) => return Err(refused("unavailable")),
    };
    shot.get("data")
        .and_then(Value::as_str)
        .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
        .ok_or_else(|| refused("unavailable"))
}

async fn live_frame(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    take_live_frame(handle, request)
        .await
        .unwrap_or_else(|refusal| refusal)
}

async fn take_live_frame(handle: &TabHandle, request: &Map<String, Value>) -> Result<Value, Value> {
    let params =
        frame_cap::parse_live_frame_params(request).ok_or_else(|| refused("params_not_allowed"))?;
    super::paint_guard::verify_tab_painted(handle).await?;
    let captured_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let captured = if handle.external_tab_id.is_some() {
        Err(attached::picture(handle).await?)
    } else {
        Ok(plain_capture(handle).await?)
    };
    let (viewport_width, viewport_height) = checked_viewport(handle).await?;
    let (width, dpr, bytes) = (params.max_width, params.dpr, params.max_bytes);
    let fitting = match captured {
        Ok(captured) => fitting_capture(captured, viewport_width, width, dpr, bytes)
            .map_err(|captured| decode_capture(&captured)),
        Err(masked) => Err(Some(masked)),
    };
    let frame = match fitting {
        Ok(frame) => frame,
        Err(image) => {
            let image = image.ok_or_else(|| refused("unavailable"))?;
            if image.width() == 0 || image.height() == 0 {
                return Err(refused(super::paint_guard::UNPAINTED_TAB_CODE));
            }
            encode_live_jpeg_with_cap(&image, viewport_width, width, params.quality, dpr, bytes)
                .ok_or_else(|| refused("image_too_large"))?
        }
    };
    let value = json!({
        "mimeType": "image/jpeg",
        "base64": base64::engine::general_purpose::STANDARD.encode(&frame.jpeg),
        "width": frame.width,
        "height": frame.height,
        "viewportWidth": viewport_width,
        "viewportHeight": viewport_height,
        "capturedAt": captured_at,
    });
    if !fits_value_budget(&value) {
        return Err(refused("image_too_large"));
    }
    Ok(ok_value(value, false))
}

/// The browser's own JPEG capture, unless it is over the decode limits.
pub(super) fn decode_capture(captured: &[u8]) -> Option<image::DynamicImage> {
    crate::screen::bounded_image::decode_as(captured, image::ImageFormat::Jpeg).ok()
}

/// One encoded live frame.
#[derive(Debug)]
pub(crate) struct LiveJpeg {
    pub(crate) jpeg: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The limits of one frame: its bytes, and its device pixels per CSS pixel.
fn frame_limits(dpr: f64, max_bytes: usize) -> (usize, f64) {
    let byte_limit = max_bytes.clamp(frame_cap::LIVE_FRAME_MIN_BYTES, LIVE_FRAME_MAX_BYTES);
    let dpr = if dpr.is_finite() {
        dpr.clamp(1.0, 3.0)
    } else {
        1.0
    };
    (byte_limit, dpr)
}

/// The browser's own JPEG as the live frame, when it is already within the asked width and bytes:
/// its size is read from the header and nothing is decoded, scaled or encoded. Gives the capture
/// back when it has to go through [encode_live_jpeg_with_cap], which also judges a file that is cut
/// short or has no readable size.
pub(crate) fn fitting_capture(
    captured: Vec<u8>,
    css_width: u64,
    max_width: u64,
    dpr: f64,
    max_bytes: usize,
) -> Result<LiveJpeg, Vec<u8>> {
    let (byte_limit, dpr) = frame_limits(dpr, max_bytes);
    let max_width = (max_width as f64).min((css_width.max(1) as f64 * dpr).round());
    match jpeg_dimensions(&captured) {
        Some((width, height))
            if f64::from(width) <= max_width
                && captured.len() <= byte_limit
                && captured.ends_with(&[0xFF, 0xD9]) =>
        {
            Ok(LiveJpeg {
                jpeg: captured,
                width,
                height,
            })
        }
        _ => Err(captured),
    }
}

/// Scales the viewport image to at most `max_width` CSS pixels and encodes it as
/// JPEG, lowering quality (65, 55, 40, 28) and then the scale (4 steps of 3/4) until it fits
/// [LIVE_FRAME_MAX_BYTES] (pageAdapter.ts screenshotLiveFrame). None when it never fits.
#[cfg(test)]
pub(crate) fn encode_live_jpeg(
    image: &image::DynamicImage,
    css_width: u64,
    max_width: u64,
    quality: u8,
) -> Option<LiveJpeg> {
    encode_live_jpeg_with_cap(
        image,
        css_width,
        max_width,
        quality,
        1.0,
        LIVE_FRAME_MAX_BYTES,
    )
}

/// DPR-aware live JPEG encoder bounded by `max_width` (capped to native capture resolution, never
/// upscaled) and `max_bytes` (capped at [LIVE_FRAME_MAX_BYTES]).
pub(crate) fn encode_live_jpeg_with_cap(
    image: &image::DynamicImage,
    css_width: u64,
    max_width: u64,
    quality: u8,
    dpr: f64,
    max_bytes: usize,
) -> Option<LiveJpeg> {
    let rgb = image.to_rgb8();
    let css_width = css_width.max(1) as f64;
    let (byte_limit, requested_dpr) = frame_limits(dpr, max_bytes);
    // Device pixels per CSS pixel (the capture is at the page's device scale).
    let source_dpr = (f64::from(rgb.width()) / css_width).max(f64::MIN_POSITIVE);
    let css_height = f64::from(rgb.height()) / source_dpr;
    let max_scale = requested_dpr.min(source_dpr);
    let encode_at_scale = |scale: f64, qualities: &[u8], jpeg: &mut Vec<u8>| -> Option<LiveJpeg> {
        let width = ((css_width * scale).round() as u32).max(1);
        let height = ((css_height * scale).round() as u32).max(1);
        let resized;
        let surface = if (width, height) == rgb.dimensions() {
            &rgb
        } else {
            resized =
                image::imageops::resize(&rgb, width, height, image::imageops::FilterType::Triangle);
            &resized
        };
        let mut last_ok = false;
        for &q in qualities {
            jpeg.clear();
            if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut *jpeg, q)
                .encode_image(surface)
                .is_err()
            {
                return None;
            }
            last_ok = true;
            if jpeg.len() <= byte_limit {
                return Some(LiveJpeg {
                    jpeg: std::mem::take(jpeg),
                    width,
                    height,
                });
            }
        }
        last_ok.then(|| LiveJpeg {
            jpeg: std::mem::take(jpeg),
            width,
            height,
        })
    };
    let mut scale = (max_width as f64 / css_width).min(max_scale);
    let initial_quality = quality.clamp(1, 100);
    let mut quality_ladder = Vec::with_capacity(5);
    quality_ladder.push(initial_quality);
    for lower in [65, 55, 40, 28] {
        if lower < *quality_ladder.last().unwrap_or(&0) {
            quality_ladder.push(lower);
        }
    }
    let lowest_quality = *quality_ladder.last().unwrap_or(&initial_quality);
    let mut scratch = Vec::new();
    let mut frame = encode_at_scale(scale, &quality_ladder, &mut scratch)?;
    for _ in 0..4 {
        if frame.jpeg.len() <= byte_limit {
            break;
        }
        let next = (16.0 / css_width).max(scale * 0.75);
        if next >= scale {
            break;
        }
        scale = next;
        scratch = frame.jpeg;
        frame = encode_at_scale(scale, &[lowest_quality], &mut scratch)?;
    }
    (frame.jpeg.len() <= byte_limit).then_some(frame)
}

async fn take_control(handle: &TabHandle) -> Value {
    let held = handle.with_tab(|t| {
        t.live.active = true;
        t.controller = Controller::Human;
        // The person sees the real page: no mocked answers, nothing held.
        t.routes.clear();
    });
    if held.is_none() {
        return refused("tab_closed");
    }
    super::ops_routes::stop_if_unused_soon(handle);
    let (width, height) = viewport(handle).await;
    ok_value(
        json!({"viewportWidth": width, "viewportHeight": height}),
        false,
    )
}

/// Lets go of every held key and mouse button (GOAT 1 ServerBrowserViewerInput.ts:106-124). The
/// tab stays the person's until the agent claims it, and the agent must observe again first.
async fn release_control(handle: &TabHandle) -> Value {
    let Some((keys, buttons)) = handle.with_tab(|t| {
        (
            std::mem::take(&mut t.live.pressed_keys),
            std::mem::take(&mut t.live.pressed_buttons),
        )
    }) else {
        return refused("tab_closed");
    };
    for (key, code) in keys.into_values() {
        let _ = handle
            .cdp(
                "Input.dispatchKeyEvent",
                json!({"type": "keyUp", "key": key, "code": code}),
            )
            .await;
    }
    for (button, (x, y)) in buttons {
        let _ = handle
            .cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseReleased", "button": button, "x": x, "y": y, "buttons": 0, "clickCount": 1}),
            )
            .await;
    }
    handle.with_tab(|t| {
        t.live.active = false;
        t.live.held_until = cast::now_micros() + cast::DISPLAY_LEAD.as_micros() as u64;
        t.controller = Controller::Human;
        t.needs_fresh_observe = true;
        t.surface_generation = t.surface_generation.saturating_add(1);
    });
    let (width, height) = viewport(handle).await;
    ok_value(
        json!({"viewportWidth": width, "viewportHeight": height}),
        false,
    )
}

/// Opens an address in the tab the person holds, under the same address checks and host policy as an
/// agent's navigate. The tab, its browser context and the person's control stay as they are.
async fn human_navigate(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    if handle.with_tab(|t| t.live.active) != Some(true) {
        return refused("not_in_control");
    }
    let navigated = super::ops_nav::navigate(handle, request).await;
    if navigated["kind"] != "ok" {
        return navigated;
    }
    let (width, height) = viewport(handle).await;
    ok_value(
        json!({"viewportWidth": width, "viewportHeight": height}),
        false,
    )
}

async fn human_input(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    if handle.with_tab(|t| t.live.active) != Some(true) {
        return refused("not_in_control");
    }
    let Some(event) = request
        .get("event")
        .cloned()
        .and_then(|e| serde_json::from_value::<LiveViewInputEvent>(e).ok())
    else {
        return refused("params_not_allowed");
    };
    if let LiveViewInputEvent::Key {
        key,
        code,
        key_code,
        modifiers,
        ..
    } = &event
        && is_forbidden_live_key(key, *modifiers, code, *key_code)
    {
        return refused("params_not_allowed");
    }
    // Part 4-2 2.9: IME pre-edit placeholders (Process, Dead, keyCode 229) never reach the page as
    // key presses; the committed text arrives as one Text event. Down and Up are both dropped so no
    // pressed key is left behind.
    if let LiveViewInputEvent::Key { key, key_code, .. } = &event
        && is_ime_placeholder_key(key, *key_code)
    {
        return ok_value(json!({ "ignored": "ime_preedit" }), false);
    }
    // Always allow releasing held mouse buttons/keys and recovery navigation (Reload/History) even
    // on an unpainted or discarded tab; gate all other interactive input on paint readiness.
    let exempt_from_paint_guard = matches!(
        event,
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Up,
            ..
        } | LiveViewInputEvent::Key {
            action: LiveViewKeyAction::Up,
            ..
        } | LiveViewInputEvent::Reload { .. }
            | LiveViewInputEvent::History { .. }
    );
    if !exempt_from_paint_guard
        && let Err(refusal) = super::paint_guard::verify_tab_painted(handle).await
    {
        return refusal;
    }
    match dispatch_input(handle, event).await {
        Ok(value) => ok_value(value, false),
        Err(()) => refused("unavailable"),
    }
}

fn button_name(button: LiveViewMouseButton) -> &'static str {
    match button {
        LiveViewMouseButton::None => "none",
        LiveViewMouseButton::Left => "left",
        LiveViewMouseButton::Middle => "middle",
        LiveViewMouseButton::Right => "right",
    }
}

async fn dispatch_input(handle: &TabHandle, event: LiveViewInputEvent) -> Result<Value, ()> {
    let cdp = |method: &'static str, params: Value| async move {
        handle.cdp(method, params).await.map(|_| ()).map_err(|_| ())
    };
    match event {
        LiveViewInputEvent::Mouse {
            action,
            x,
            y,
            button,
            buttons,
            click_count,
            modifiers,
        } => {
            let kind = match action {
                LiveViewMouseAction::Down => "mousePressed",
                LiveViewMouseAction::Up => "mouseReleased",
                LiveViewMouseAction::Move => "mouseMoved",
            };
            let name = button_name(button);
            cdp(
                "Input.dispatchMouseEvent",
                json!({"type": kind, "x": x, "y": y, "button": name, "buttons": buttons, "clickCount": click_count, "modifiers": modifiers}),
            )
            .await?;
            if button != LiveViewMouseButton::None {
                handle.with_tab(|t| match action {
                    LiveViewMouseAction::Down => {
                        t.live.pressed_buttons.insert(name, (x, y));
                    }
                    LiveViewMouseAction::Up => {
                        t.live.pressed_buttons.remove(name);
                    }
                    LiveViewMouseAction::Move => {}
                });
            }
        }
        LiveViewInputEvent::Wheel {
            x,
            y,
            delta_x,
            delta_y,
            modifiers,
        } => {
            cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": delta_x, "deltaY": delta_y, "modifiers": modifiers}),
            )
            .await?;
        }
        LiveViewInputEvent::Key {
            action,
            key,
            code,
            key_code,
            text,
            modifiers,
        } => {
            let held = if code.is_empty() {
                key.clone()
            } else {
                code.clone()
            };
            if action == LiveViewKeyAction::Up {
                cdp(
                    "Input.dispatchKeyEvent",
                    json!({"type": "keyUp", "key": key, "code": code, "modifiers": modifiers}),
                )
                .await?;
                handle.with_tab(|t| t.live.pressed_keys.remove(&held));
                return Ok(json!({}));
            }
            let mut params = json!({
                "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
                "key": key,
                "code": code,
                "modifiers": modifiers,
                "windowsVirtualKeyCode": key_code.unwrap_or_else(|| default_key_code(&key)),
            });
            if let Some(text) = &text {
                params["text"] = json!(text.as_str());
                params["unmodifiedText"] = json!(text.as_str());
            }
            if let Some(command) = editing_command(&key, modifiers) {
                params["commands"] = json!([command]);
            }
            cdp("Input.dispatchKeyEvent", params).await?;
            handle.with_tab(|t| t.live.pressed_keys.insert(held, (key, code)));
        }
        LiveViewInputEvent::Text { text } => {
            cdp(
                "Input.insertText",
                json!({"text": utf16_prefix(text.as_str(), MAX_TEXT_UTF16)}),
            )
            .await?;
        }
        LiveViewInputEvent::Probe { x, y } => {
            let editable = handle
                .call_world(EDITABLE_AT_POINT_FN, &[json!(x), json!(y)])
                .await
                .map_err(|_| ())?;
            return Ok(json!({"editable": editable == Value::Bool(true)}));
        }
        LiveViewInputEvent::History { direction } => {
            let direction = match direction {
                LiveViewHistoryDirection::Back => "back",
                LiveViewHistoryDirection::Forward => "forward",
            };
            let mut step = Map::new();
            step.insert("direction".to_owned(), json!(direction));
            let outcome = super::ops_nav::history(handle, &step).await;
            // An empty history is no error for the person (Playwright's goBack answers null).
            let reason = outcome.get("reason").and_then(Value::as_str);
            if outcome["kind"] != "ok" && reason != Some("no_history_entry") {
                return Err(());
            }
        }
        LiveViewInputEvent::Reload { ignore_cache } => {
            let mut params = Map::new();
            params.insert("ignoreCache".to_owned(), json!(ignore_cache == Some(true)));
            if super::ops_nav::reload(handle, &params).await["kind"] != "ok" {
                return Err(());
            }
        }
    }
    Ok(json!({}))
}

/// A one-unit key's uppercase char code, else 0 (liveControl.ts windowsVirtualKeyCode).
fn default_key_code(key: &str) -> u32 {
    let mut units = key.encode_utf16();
    match (units.next(), units.next()) {
        (Some(_), None) => key
            .to_uppercase()
            .encode_utf16()
            .next()
            .map_or(0, u32::from),
        _ => 0,
    }
}

/// The longest prefix of `text` within `max` UTF-16 units that does not split a character.
fn utf16_prefix(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..at];
        }
    }
    text
}

/// The editing command a copy, cut, select-all, undo or redo shortcut needs in headless Chromium
/// (GOAT 1 ServerBrowserViewerInput.ts:30-49). Modifier bits: 1 alt, 2 ctrl, 4 meta, 8 shift.
pub(crate) fn editing_command(key: &str, modifiers: u8) -> Option<&'static str> {
    let modifier = modifiers & 0b0111;
    if modifier != 2 && modifier != 4 {
        return None;
    }
    match key.to_lowercase().as_str() {
        "c" => Some("copy"),
        "x" => Some("cut"),
        _ if modifier != 4 => None,
        "a" => Some("selectAll"),
        "z" if modifiers & 8 != 0 => Some("redo"),
        "z" => Some("undo"),
        _ => None,
    }
}

/// Host, window and DevTools shortcuts a person may not send to the page, matched on key, code and
/// key code (liveControl.ts isForbiddenLiveKey).
/// Whether a live key event is an IME composition placeholder rather than a real key press.
pub(crate) fn is_ime_placeholder_key(key: &str, key_code: Option<u32>) -> bool {
    key == "Process" || key == "Dead" || key_code == Some(229)
}

pub(crate) fn is_forbidden_live_key(
    key: &str,
    modifiers: u8,
    code: &str,
    key_code: Option<u32>,
) -> bool {
    let key = key.to_lowercase();
    let code = code.to_lowercase();
    let is = |k: &str, c: &str, n: u32| key == k || code == c || key_code == Some(n);
    if is("f12", "f12", 123) {
        return true;
    }
    let alt = modifiers & 1 != 0;
    let ctrl = modifiers & 2 != 0;
    let meta = modifiers & 4 != 0;
    let shift = modifiers & 8 != 0;
    if alt && is("f4", "f4", 115) {
        return true;
    }
    if meta
        && (is("q", "keyq", 81)
            || is("w", "keyw", 87)
            || is("n", "keyn", 78)
            || is("h", "keyh", 72)
            || is("m", "keym", 77)
            || is(",", "comma", 188))
    {
        return true;
    }
    (meta || ctrl)
        && (shift || alt)
        && (is("i", "keyi", 73) || is("j", "keyj", 74) || is("c", "keyc", 67))
}
