//! Masked viewport screenshot capture and script/animation freeze helpers split from `ops.rs`.

use super::super::dynamic_secrets::DynamicSecrets;
use super::super::outcome::{fits_value_budget, ok_value, refused};
use super::super::png_mask::{self, MaskRect, PixelBox};
use super::super::redact;
use super::super::script_effect::{MOVE_FN, ORIGIN_FN, STILL_FN};
use super::super::scripts;
use super::super::tab::TabHandle;
use super::super::transport::CdpError;
use super::known_secrets;
use base64::Engine as _;
use goat2_contracts::browser_capture_redaction::{BrowserCaptureRedaction, is_loopback_origin};
use goat2_contracts::screen_relay::ScreenTabScreenshotRegion;
use serde_json::{Map, Value, json};

#[path = "ops_screenshot_live.rs"]
mod live;
pub(crate) use live::masked_running_viewport;

/// What a capture hides, from the person's setting and the page the tab shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Screening {
    /// Every sensitive field and text, and every frame that cannot be read.
    Full,
    /// A page of this computer: only the frames in it that cannot be read, which another site may fill.
    ForeignFrames,
    /// Any page, while GOAT has a secret in use: only the frames in it, where that secret cannot be looked for.
    UnreadFrames,
    /// Nothing.
    Off,
    /// The page shows a secret GOAT has in use where nothing can cover it: no capture.
    Refused,
}

impl Screening {
    fn for_page(setting: Option<BrowserCaptureRedaction>, page: &str) -> Self {
        match setting {
            Some(BrowserCaptureRedaction::Off) => Self::Off,
            Some(BrowserCaptureRedaction::SkipLocalhost) if is_loopback_origin(page) => {
                Self::ForeignFrames
            }
            _ => Self::Full,
        }
    }

    /// Read again after the pixels are taken: a page or a setting that changed meanwhile voids them. The document names
    /// its own origin (the isolated world's, out of the page's reach): a sandboxed local page has none and is screened.
    pub(crate) async fn of(handle: &TabHandle) -> Self {
        let setting = (handle.browser.policy)().capture_redaction;
        let url = handle.with_tab(|t| t.url.clone()).unwrap_or_default();
        let screening = match Self::for_page(setting, &url) {
            Self::ForeignFrames => match handle.call_world(ORIGIN_FN, &[]).await {
                Ok(Value::String(origin)) => Self::for_page(setting, &origin),
                _ => Self::Full,
            },
            screening => screening,
        };
        match (live_secret(handle, screening).await, screening) {
            (LiveSecret::Generated, _) => Self::Refused,
            (_, Self::Full) | (LiveSecret::Text, _) => Self::Full,
            (LiveSecret::Unread, _) => Self::Refused,
            (LiveSecret::UnreadFrame, Self::Off) => Self::UnreadFrames,
            (LiveSecret::UnreadFrame | LiveSecret::None, _) => screening,
        }
    }
}

/// Characters of page text [live_secret] reads; a longer page cannot be left unscreened.
const LIVE_SECRET_TEXT_LIMIT: usize = 4 * 1024 * 1024;

/// Where a page shows a secret GOAT has in use (a vault or handoff value, a token). No setting shows those.
enum LiveSecret {
    None,
    /// In its text or fields, which the masks cover.
    Text,
    /// In text a stylesheet adds, which has no box to mask.
    Generated,
    /// Nowhere that can be read, but the page has a frame that cannot.
    UnreadFrame,
    /// The page cannot be read.
    Unread,
}

/// Whether the document has a frame that another process renders, so that its content is not in root.
fn has_unread_frame(root: &Value) -> bool {
    let mut found = false;
    super::super::pierce::walk(root, 0, &mut |node| {
        found |= node["frameId"].is_string()
            && node["nodeType"].as_u64() == Some(1)
            && node["nodeName"] != "HTML"
            && node.get("contentDocument").is_none();
        !found
    });
    found
}

/// The text stylesheets add to the page, in one read: a page can have thousands of generated icons. The ones without a
/// box of their own (display: contents) are in no layout and are read together after it.
async fn generated_text(handle: &TabHandle, root: &Value) -> Option<String> {
    let mut any = false;
    super::super::pierce::walk(root, 0, &mut |node| {
        any |= node.get("pseudoType").is_some();
        !any
    });
    if !any {
        return Some(String::new());
    }
    let snapshot = handle
        .cdp(
            "DOMSnapshot.captureSnapshot",
            json!({"computedStyles": ["content"]}),
        )
        .await
        .ok()?;
    let strings = snapshot["strings"].as_array()?;
    let mut contents = std::collections::HashMap::new();
    for document in snapshot["documents"].as_array()? {
        let ids = document["nodes"]["backendNodeId"].as_array()?;
        let nodes = document["layout"]["nodeIndex"].as_array()?;
        let styles = document["layout"]["styles"].as_array()?;
        for (node, style) in nodes.iter().zip(styles) {
            let at = |value: &Value| value.as_u64().and_then(|at| usize::try_from(at).ok());
            let id = at(node).and_then(|at| ids.get(at)).and_then(Value::as_i64);
            let content = at(&style[0])
                .and_then(|at| strings.get(at))
                .and_then(Value::as_str);
            if let (Some(id), Some(content)) = (id, content) {
                contents.insert(id, content);
            }
        }
    }
    let pseudos = super::super::pierce::pseudo_elements(root, &|id| contents.contains_key(&id))?;
    let mut boxless = Vec::new();
    let mut texts: Vec<Option<String>> = Vec::with_capacity(pseudos.len());
    let mut waiting = Vec::new();
    for pseudo in pseudos {
        match pseudo {
            Ok(id) => {
                let content = contents.get(&id);
                texts.push(content.map(|c| super::super::pierce::css_content_text(c)));
            }
            Err(alone) => {
                waiting.push(texts.len());
                texts.push(None);
                boxless.push(alone);
            }
        }
    }
    if !boxless.is_empty() {
        let read = super::super::pierce::boxless_content(handle, &boxless).await?;
        for (at, text) in waiting.into_iter().zip(read) {
            texts[at] = text;
        }
    }
    // In document order: a secret can be split over neighbours.
    let mut out = String::new();
    for text in texts.into_iter().flatten() {
        out.push('\n');
        out.push_str(&text);
    }
    Some(out)
}

/// A screened capture (Full) only asks for generated text: its masks look for the secret in everything else.
async fn live_secret(handle: &TabHandle, screening: Screening) -> LiveSecret {
    use crate::secrets::redact::{live_secret_count, redact_live_values};
    if live_secret_count() == 0 {
        return LiveSecret::None;
    }
    let holds = |text: &str| {
        let joined = text.replace('\n', "");
        redact_live_values(text, "") != text || redact_live_values(&joined, "") != joined
    };
    let Ok(root) = super::super::pierce::document(handle).await else {
        return LiveSecret::Unread;
    };
    let Some(generated) = generated_text(handle, &root).await else {
        return LiveSecret::Unread;
    };
    if holds(&generated) {
        return LiveSecret::Generated;
    }
    if screening == Screening::Full {
        return LiveSecret::None;
    }
    let Some((text, attributes)) = super::super::pierce::strings(&root, LIVE_SECRET_TEXT_LIMIT)
    else {
        return LiveSecret::Unread;
    };
    // Typed values are in no attribute.
    let collection = handle
        .call_world(scripts::COLLECT_REDACTION_FN, &[json!(true)])
        .await
        .ok()
        .and_then(|raw| scripts::parse_redaction_collection(&raw));
    let shown = collection.is_none_or(|collection| {
        holds(&text)
            || holds(&attributes)
            || collection.fields.iter().any(|field| holds(&field.value))
    });
    if shown {
        LiveSecret::Text
    } else if has_unread_frame(&root) {
        LiveSecret::UnreadFrame
    } else {
        LiveSecret::None
    }
}

/// One collection: the parsed boxes and the decision over them.
struct Collected {
    collection: scripts::RedactionCollection,
    decision: redact::FrameDecision,
}

async fn collect(
    handle: &TabHandle,
    screening: Screening,
    secrets: &DynamicSecrets,
    full_page: bool,
) -> Option<Collected> {
    let raw = handle
        .call_world(scripts::COLLECT_REDACTION_FN, &[json!(full_page)])
        .await
        .ok()?;
    let mut collection = scripts::parse_redaction_collection(&raw)?;
    if screening != Screening::Full {
        // The page can have moved on since [Screening::of]: these boxes must be from a local document too.
        if screening == Screening::ForeignFrames && !is_loopback_origin(&collection.origin) {
            return None;
        }
        collection.fields.clear();
        collection.texts.clear();
        collection.opaque.retain(|o| o.reason != "data-sensitive");
        collection.overflow = false;
        if screening == Screening::Off {
            collection.opaque.clear();
            return Some(Collected {
                collection,
                decision: redact::FrameDecision::default(),
            });
        }
    }
    // Closed shadow roots are invisible to the collector: their hosts' whole boxes are masked.
    collection.opaque.extend(
        super::super::pierce::closed_root_masks(handle, screening != Screening::Full).await?,
    );
    let decision =
        redact::decide_screenshot_frame(&scripts::to_collected_frame(&collection), secrets);
    Some(Collected {
        collection,
        decision,
    })
}

/// The CSS boxes to mask: hidden fields, flagged text runs and every opaque frame.
fn mask_rects(collected: &Collected) -> Vec<MaskRect> {
    let c = &collected.collection;
    let d = &collected.decision;
    let to_mask = |r: &scripts::RedactionRect| MaskRect {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    };
    let mut rects = Vec::new();
    for field in &c.fields {
        if !d.show.contains(&field.index) {
            rects.extend(field.rects.iter().map(to_mask));
        }
    }
    for text in &c.texts {
        if d.mask.contains(&text.index) {
            rects.extend(text.rects.iter().map(to_mask));
        }
    }
    rects.extend(c.opaque.iter().map(|o| to_mask(&o.rect)));
    rects
}

/// A redaction_refused outcome that says why in the fixed words of ScreenTabRefusalDiagnostic. Nothing
/// the page holds goes in: seen only tells what kind of thing its decision hides.
fn unredactable(rule: &str, phase: &str, seen: Option<&Collected>) -> Value {
    because("redaction_refused", rule, phase, seen)
}

fn because(reason: &str, rule: &str, phase: &str, seen: Option<&Collected>) -> Value {
    let (category, element) = match seen {
        Some(c) if c.decision.show.len() < c.collection.fields.len() => {
            ("sensitive_field", "field")
        }
        Some(c) if c.decision.mask_all_text || !c.decision.mask.is_empty() => {
            ("secret_text", "text")
        }
        Some(c) if !c.collection.opaque.is_empty() => ("hidden_frame", "iframe"),
        _ => ("none", "none"),
    };
    let mut refusal = refused(reason);
    refusal["diagnostic"] = json!({
        "rule": rule,
        "category": category,
        "phase": phase,
        "elementRole": element,
        "frameKind": if seen.is_some() { "top" } else { "none" },
    });
    refusal
}

/// Starts counting DOM mutations in the isolated world (subtree, attributes, text).
pub(crate) const WATCH_START_FN: &str = "(function () { var r = globalThis.__goat2_capture_watch__ || (globalThis.__goat2_capture_watch__ = {}); if (r.obs) r.obs.disconnect(); r.count = 0; r.obs = new MutationObserver(function (list) { r.count += list.length; }); r.obs.observe(document, {subtree: true, childList: true, attributes: true, characterData: true}); return true; })";
/// Stops counting and answers the number of mutations seen (-1 when the watch is gone).
pub(crate) const WATCH_STOP_FN: &str = "(function () { var r = globalThis.__goat2_capture_watch__; if (!r || !r.obs) return -1; var n = r.count + r.obs.takeRecords().length; r.obs.disconnect(); r.obs = null; return n; })";

/// Turns page scripts and animations off (or back on). Restoring uses its own short budget so an
/// expired request still leaves the page running.
pub(crate) async fn freeze(handle: &TabHandle, on: bool) -> Result<(), ()> {
    let deadline = if on {
        handle.deadline
    } else {
        tokio::time::Instant::now() + std::time::Duration::from_secs(5)
    };
    let call = |method: &'static str, params: Value| {
        let target = handle.target();
        async move {
            handle
                .browser
                .call_target(&target, method, params, deadline)
                .await
        }
    };
    let attached = handle.external_tab_id.is_some();
    let within = TabHandle {
        deadline,
        ..handle.clone()
    };
    if on {
        if !attached {
            call("Animation.enable", json!({})).await.map_err(|_| ())?;
            call("Animation.setPlaybackRate", json!({"playbackRate": 0}))
                .await
                .map_err(|_| ())?;
        }
        call(
            "Emulation.setScriptExecutionDisabled",
            json!({"value": true}),
        )
        .await
        .map_err(|_| ())?;
        // After the scripts, so none starts another animation. No answer means it still moves: refuse.
        if attached && within.call_world(STILL_FN, &[]).await != Ok(Value::Bool(true)) {
            return Err(());
        }
    } else {
        let disabled = handle
            .with_tab(|t| {
                t.emulation
                    .as_ref()
                    .and_then(|s| s.get("javaScriptEnabled"))
                    .and_then(Value::as_bool)
                    == Some(false)
            })
            .ok_or(())?;
        let scripts = call(
            "Emulation.setScriptExecutionDisabled",
            json!({"value": disabled}),
        )
        .await;
        if attached {
            let moved = within.call_world(MOVE_FN, &[]).await;
            return scripts
                .map_err(|_| ())
                .and(moved.map(|_| ()).map_err(|_| ()));
        }
        let rate = call("Animation.setPlaybackRate", json!({"playbackRate": 1})).await;
        let _ = call("Animation.disable", json!({})).await;
        scripts.and(rate).map_err(|_| ())?;
    }
    Ok(())
}

/// Longest a capture waits for a page that still moves although its scripts and animations are off.
const SETTLE_BUDGET: std::time::Duration = std::time::Duration::from_millis(2_500);
/// Least time a second try is worth. An attached Chrome refuses to read the page in a request's last second.
const RETRY_NEEDS: std::time::Duration = std::time::Duration::from_secs(2);
const SETTLE_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);
const MOVED: &str = "transient_frame_navigation";
const TIMED_OUT: &str = "capture_timeout";
/// Longest one try waits for the browser's picture. A tab that paints nothing would use up the whole request.
const CAPTURE_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);
const FULL_PAGE_CAPTURE_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// Why an attached Chrome gave no picture. Its extension puts the reason in front of the message, and gives up a moment
/// before the budget here is over.
fn no_picture(error: &CdpError) -> &'static str {
    let message = match error {
        CdpError::Timeout => return TIMED_OUT,
        CdpError::Protocol { message, .. } => message,
        _ => return "unavailable",
    };
    match message.split_once(':').unwrap_or_default() {
        // The capture and the request around it run on two timers, and either can end first.
        ("timeout", _) => TIMED_OUT,
        ("capture_surface_unavailable", why) if why.contains("timed out") => TIMED_OUT,
        ("capture_surface_unavailable", _) => "capture_surface_unavailable",
        ("stale_generation", _) => MOVED,
        ("user_in_control", _) => "user_in_control",
        _ => "unavailable",
    }
}

/// [capture_frozen] until the page rests. A public page that changes by itself stops when its scripts are
/// off, except for what the browser still finishes: a smooth scroll, an image that arrives. Every try
/// checks its own pixels against its own boxes, so waiting never weakens a mask. A picture that does not
/// come in time is asked for once more, in the same way, and that try's answer is final.
async fn capture_at_rest(handle: &TabHandle, full_page: bool) -> Result<(Collected, Value), Value> {
    let until = handle
        .deadline
        .min(tokio::time::Instant::now() + SETTLE_BUDGET);
    let mut timed_out = false;
    loop {
        match capture_frozen(handle, full_page).await {
            Err(refusal)
                if refusal["reason"] == TIMED_OUT
                    && !timed_out
                    && tokio::time::Instant::now() + RETRY_NEEDS < handle.deadline =>
            {
                timed_out = true;
            }
            Err(refusal)
                if refusal["reason"] == MOVED
                    && !timed_out
                    && tokio::time::Instant::now() + SETTLE_PAUSE < until =>
            {
                tokio::time::sleep(SETTLE_PAUSE).await;
            }
            done => return done,
        }
    }
}

/// Collects, captures and collects again while page scripts are off; refuses unless nothing moved.
async fn capture_frozen(handle: &TabHandle, full_page: bool) -> Result<(Collected, Value), Value> {
    let screening = Screening::of(handle).await;
    if screening == Screening::Refused {
        return Err(unredactable("image_masking", "prepare", None));
    }
    // Every cookie and sensitive field value the page holds: text echoing one of them is masked too.
    let secrets = if screening == Screening::Full {
        known_secrets(handle)
            .await
            .ok_or_else(|| unredactable("page_unreadable", "prepare", None))?
    } else {
        DynamicSecrets::default()
    };
    let before = collect(handle, screening, &secrets, full_page)
        .await
        .ok_or_else(|| unredactable("page_unreadable", "prepare", None))?;
    let mut params = json!({"format":"png","captureBeyondViewport":full_page,"fromSurface":true});
    if full_page {
        let c = &before.collection;
        if c.scroll_x != 0.0 || c.scroll_y != 0.0 {
            return Err(refused("params_not_allowed"));
        }
        let (w, h) = (c.doc_width * c.dpr, c.doc_height * c.dpr);
        if w > 16384.0 || h > 16384.0 || w * h > 64.0 * 1024.0 * 1024.0 {
            return Err(refused("image_too_large"));
        }
        params["clip"] = json!({"x":0,"y":0,"width":c.doc_width,"height":c.doc_height,"scale":1});
    }
    if handle.call_world(WATCH_START_FN, &[]).await != Ok(Value::Bool(true)) {
        return Err(unredactable("page_unreadable", "prepare", Some(&before)));
    }
    let budget = if full_page {
        FULL_PAGE_CAPTURE_BUDGET
    } else {
        CAPTURE_BUDGET
    };
    let until = tokio::time::Instant::now() + budget;
    let shot = handle
        .cdp_raw("Page.captureScreenshot", params, until)
        .await
        .map_err(|error| match no_picture(&error) {
            TIMED_OUT if until >= handle.deadline => refused("expired"),
            reason => refused(reason),
        })?;
    let mutations = handle.call_world(WATCH_STOP_FN, &[]).await;
    if Screening::of(handle).await != screening {
        return Err(because(MOVED, "page_changed", "verify", Some(&before)));
    }
    if screening == Screening::Off {
        return Ok((before, shot));
    }
    let after = collect(handle, screening, &secrets, full_page)
        .await
        .ok_or_else(|| unredactable("page_unreadable", "verify", Some(&before)))?;
    // The page changed, moved or changed what must be hidden while it was captured: refuse.
    if mutations != Ok(json!(0))
        || !scripts::same_layout(&before.collection, &after.collection)
        || before.decision != after.decision
    {
        return Err(because(MOVED, "page_changed", "verify", Some(&before)));
    }
    Ok((before, shot))
}

fn round_metric(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

/// JPEG quality when the request names none.
const DEFAULT_JPEG_QUALITY: u8 = 80;

/// The region and the JPEG quality (None for a PNG) a request asks for; None when it is malformed.
fn image_options(
    request: &Map<String, Value>,
) -> Option<(Option<ScreenTabScreenshotRegion>, Option<u8>)> {
    let region = match request.get("region").filter(|r| !r.is_null()) {
        None => None,
        Some(raw) => Some(
            serde_json::from_value::<ScreenTabScreenshotRegion>(raw.clone())
                .ok()
                .filter(|r| r.width > 0 && r.height > 0)?,
        ),
    };
    let quality = match request.get("quality").filter(|q| !q.is_null()) {
        None => DEFAULT_JPEG_QUALITY,
        Some(raw) => raw
            .as_u64()
            .and_then(|q| u8::try_from(q).ok())
            .filter(|q| (1..=100).contains(q))?,
    };
    let jpeg = match request.get("format").filter(|f| !f.is_null()) {
        None => false,
        Some(raw) => match raw.as_str()? {
            "png" => false,
            "jpeg" => true,
            _ => return None,
        },
    };
    Some((region, jpeg.then_some(quality)))
}

/// JPEG qualities tried, best first, when a PNG nobody asked for by name does not fit one reply.
const FALLBACK_QUALITIES: [u8; 3] = [90, 80, 60];

/// The image pixels a CSS viewport region covers, cut at the image's edges; None when it lies outside.
/// `scale` is CSS pixels per image pixel, `offset` the CSS point of the image's first pixel.
fn region_pixels(
    region: &ScreenTabScreenshotRegion,
    image: (u32, u32),
    scale: (f64, f64),
    offset: (f64, f64),
) -> Option<PixelBox> {
    let span = |start: u32, length: u32, pixels: u32, scale: f64, offset: f64| {
        let from = ((f64::from(start) - offset) / scale).floor().max(0.0);
        let to = ((f64::from(start) + f64::from(length) - offset) / scale)
            .ceil()
            .min(f64::from(pixels));
        (to > from).then_some((from as u32, (to - from) as u32))
    };
    let (x, width) = span(region.x, region.width, image.0, scale.0, offset.0)?;
    let (y, height) = span(region.y, region.height, image.1, scale.1, offset.1)?;
    Some(PixelBox {
        x,
        y,
        width,
        height,
    })
}

/// The viewport, or a CSS region of it, as a PNG or JPEG. The whole viewport is always captured and
/// masked first; cutting and JPEG encoding only see masked pixels.
pub(super) async fn screenshot(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some((region, jpeg_quality)) = image_options(request) else {
        return refused("params_not_allowed");
    };
    let full_page = request.get("fullPage") == Some(&Value::Bool(true));
    if full_page && region.is_some() {
        return refused("params_not_allowed");
    }
    if let Err(refusal) = super::super::paint_guard::verify_tab_painted(handle).await {
        return refusal;
    }
    let (masked, geometry) = match masked_viewport_png_with_dpr(handle, full_page).await {
        Ok(res) => res,
        Err(refusal) => return refusal,
    };
    let Ok(image) = image::load_from_memory_with_format(&masked, image::ImageFormat::Png) else {
        return unredactable("image_masking", "mask", None);
    };
    let dom_dpr = geometry.dpr;
    let pixel_w = image.width();
    let pixel_h = image.height();
    if pixel_w == 0 || pixel_h == 0 {
        return refused(super::super::paint_guard::UNPAINTED_TAB_CODE);
    }
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await.ok();
    if let Err(refusal) =
        super::super::paint_guard::check_and_record_layout_viewport(handle, metrics.as_ref())
    {
        return refusal;
    }
    let num = |ptr: &str| {
        metrics
            .as_ref()
            .and_then(|m| m.pointer(ptr))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
    };
    let layout_w =
        num("/cssLayoutViewport/clientWidth").or_else(|| num("/layoutViewport/clientWidth"));
    let layout_h =
        num("/cssLayoutViewport/clientHeight").or_else(|| num("/layoutViewport/clientHeight"));
    let visual_w =
        num("/cssVisualViewport/clientWidth").or_else(|| num("/visualViewport/clientWidth"));
    let visual_h =
        num("/cssVisualViewport/clientHeight").or_else(|| num("/visualViewport/clientHeight"));
    let visual_ox = num("/cssVisualViewport/offsetX")
        .or_else(|| num("/visualViewport/offsetX"))
        .unwrap_or(0.0);
    let visual_oy = num("/cssVisualViewport/offsetY")
        .or_else(|| num("/visualViewport/offsetY"))
        .unwrap_or(0.0);
    let page_scale = num("/cssVisualViewport/scale")
        .or_else(|| num("/visualViewport/scale"))
        .filter(|&v| v > 0.0)
        .unwrap_or(1.0);
    let page_scale = if full_page { 1.0 } else { page_scale };
    let zoomed = (page_scale - 1.0).abs() > 1e-4;
    let fallback_dpr = if dom_dpr.is_finite() && dom_dpr > 0.0 {
        dom_dpr
    } else {
        1.0
    };
    let (css_w, css_h) = if full_page {
        (geometry.doc_width, geometry.doc_height)
    } else if zoomed
        && let (Some(vw), Some(vh)) = (visual_w.filter(|&v| v > 0.0), visual_h.filter(|&v| v > 0.0))
    {
        (vw, vh)
    } else if let (Some(lw), Some(lh)) =
        (layout_w.filter(|&v| v > 0.0), layout_h.filter(|&v| v > 0.0))
    {
        (lw, lh)
    } else {
        (
            f64::from(pixel_w) / fallback_dpr,
            f64::from(pixel_h) / fallback_dpr,
        )
    };
    let dpr = if !full_page
        && !zoomed
        && let Some(lw) = layout_w.filter(|&v| v > 0.0)
    {
        round_metric(f64::from(pixel_w) / lw)
    } else {
        round_metric(fallback_dpr)
    };
    let scale_x = if pixel_w > 0 && css_w > 0.0 {
        css_w / f64::from(pixel_w)
    } else {
        1.0
    };
    let scale_y = if pixel_h > 0 && css_h > 0.0 {
        css_h / f64::from(pixel_h)
    } else {
        1.0
    };
    // Wire `scale` matches Desktop & host images.rs: pixelWidth / effectiveCssWidth (e.g. 2.0 on 2x Retina).
    let wire_scale = if css_w > 0.0 && pixel_w > 0 {
        f64::from(pixel_w) / css_w
    } else {
        1.0
    };
    let offset_x = if zoomed { visual_ox } else { 0.0 };
    let offset_y = if zoomed { visual_oy } else { 0.0 };
    let cut = match &region {
        None => None,
        Some(region) => match region_pixels(
            region,
            (pixel_w, pixel_h),
            (scale_x, scale_y),
            (offset_x, offset_y),
        ) {
            Some(cut) => Some(cut),
            // Wholly outside the viewport: there is nothing to show.
            None => return refused("params_not_allowed"),
        },
    };
    let encode = |quality: Option<u8>| png_mask::encode_masked(&masked, cut, quality);
    let encoded = if cut.is_some() || jpeg_quality.is_some() {
        match encode(jpeg_quality) {
            Ok(encoded) => encoded,
            Err(_) => return unredactable("image_masking", "mask", None),
        }
    } else {
        masked.clone()
    };
    handle.with_tab(|t| {
        t.unknown_effect = false;
        // The whole viewport was captured, whatever part is sent: this is the newest scale. A cut's
        // pixels count from cropX, cropY (below), and the host adds them.
        t.screenshot_scale = (!full_page).then_some((scale_x, scale_y, offset_x, offset_y));
    });
    let whole = (pixel_w, pixel_h, css_w, css_h);
    let (pixel_w, pixel_h, css_w, css_h) = match cut {
        None => (pixel_w, pixel_h, css_w, css_h),
        Some(cut) => (
            cut.width,
            cut.height,
            f64::from(cut.width) * scale_x,
            f64::from(cut.height) * scale_y,
        ),
    };
    let mut obj = Map::new();
    if full_page {
        obj.insert("fullPage".into(), Value::Bool(true));
    }
    if request.get("nativePixels") == Some(&Value::Bool(true)) {
        obj.insert("nativePixels".into(), Value::Bool(true));
    }
    if handle.with_tab(|t| {
        t.emulation
            .as_ref()
            .is_some_and(|s| s.contains_key("viewport"))
    }) == Some(true)
    {
        obj.insert("emulatedViewport".into(), Value::Bool(true));
    }
    obj.insert("width".into(), json!(pixel_w));
    obj.insert("height".into(), json!(pixel_h));
    obj.insert("pixelWidth".into(), json!(pixel_w));
    obj.insert("pixelHeight".into(), json!(pixel_h));
    obj.insert("cssWidth".into(), json!(round_metric(css_w)));
    obj.insert("cssHeight".into(), json!(round_metric(css_h)));
    obj.insert("scale".into(), json!(round_metric(wire_scale)));
    obj.insert("dpr".into(), json!(dpr));
    obj.insert("sourceWidth".into(), json!(whole.0));
    obj.insert("sourceHeight".into(), json!(whole.1));
    obj.insert("sourceCssWidth".into(), json!(whole.2));
    obj.insert("sourceCssHeight".into(), json!(whole.3));
    obj.insert("cropX".into(), json!(cut.map_or(0, |cut| cut.x)));
    obj.insert("cropY".into(), json!(cut.map_or(0, |cut| cut.y)));
    obj.insert("pageScaleFactor".into(), json!(round_metric(page_scale)));
    if !full_page
        && let (Some(vw), Some(vh)) = (visual_w.filter(|&v| v > 0.0), visual_h.filter(|&v| v > 0.0))
    {
        obj.insert(
            "visualViewport".into(),
            json!({
                "offsetX": round_metric(visual_ox),
                "offsetY": round_metric(visual_oy),
                "scale": round_metric(page_scale),
                "width": round_metric(vw),
                "height": round_metric(vh),
            }),
        );
    }
    let reply = |bytes: &[u8], mime_type: &str| {
        let mut obj = obj.clone();
        obj.insert("mimeType".into(), json!(mime_type));
        obj.insert(
            "base64".into(),
            json!(base64::engine::general_purpose::STANDARD.encode(bytes)),
        );
        Some(Value::Object(obj)).filter(fits_value_budget)
    };
    let named = request
        .get("format")
        .is_some_and(|format| !format.is_null());
    let first = if jpeg_quality.is_some() {
        "image/jpeg"
    } else {
        "image/png"
    };
    // A busy page at 2x is too large as a PNG: the same pixels go as a JPEG, so points still fit.
    let value = reply(&encoded, first).or_else(|| {
        FALLBACK_QUALITIES
            .into_iter()
            .filter(|_| !named)
            .find_map(|quality| reply(&encode(Some(quality)).ok()?, "image/jpeg"))
    });
    match value {
        Some(value) => ok_value(value, false),
        None => refused("image_too_large"),
    }
}

/// The viewport as a PNG with every field, flagged text run and opaque frame masked, or the refusal.
/// Pixels never leave this function unmasked (the agent screenshot encodes from its result; the
/// paired person's live frame is captured plainly in [super::super::ops_live]).
async fn masked_viewport_png_with_dpr(
    handle: &TabHandle,
    full_page: bool,
) -> Result<(Vec<u8>, scripts::RedactionCollection), Value> {
    use super::super::prepaint_blank::{
        BlankError, DEFAULT_LEASE_MS, MAX_NAV_RETRIES, PrePaintBlankGuard,
    };
    let mut attempt = 0usize;
    let (before, shot) = loop {
        let screening = Screening::of(handle).await;
        if screening == Screening::Refused {
            return Err(unredactable("image_masking", "prepare", None));
        }
        let guard = if screening != Screening::Off {
            let include_main = screening == Screening::Full;
            match PrePaintBlankGuard::acquire(handle, include_main, DEFAULT_LEASE_MS).await {
                Ok(guard) => Some(guard),
                Err(BlankError::NavigationRace) if attempt + 1 < MAX_NAV_RETRIES => {
                    attempt += 1;
                    continue;
                }
                Err(BlankError::NavigationRace) => {
                    return Err(because(MOVED, "page_changed", "prepare", None));
                }
                Err(BlankError::Refused) => {
                    return Err(unredactable("page_unreadable", "prepare", None));
                }
            }
        } else {
            None
        };
        let frozen = match freeze(handle, true).await {
            Ok(()) => capture_at_rest(handle, full_page).await,
            Err(()) => Err(unredactable("page_unreadable", "prepare", None)),
        };
        let verified = match (&frozen, &guard) {
            (Ok(_), Some(guard)) => guard.verify(handle).await,
            _ => Ok(()),
        };
        let _ = freeze(handle, false).await;
        if let Some(guard) = guard {
            guard.release(handle).await;
        }
        match (frozen, verified) {
            (Ok(res), Ok(())) => break res,
            (Ok(_), Err(BlankError::NavigationRace)) if attempt + 1 < MAX_NAV_RETRIES => {
                attempt += 1;
                continue;
            }
            (Ok((before, _)), Err(BlankError::NavigationRace)) => {
                return Err(because(MOVED, "page_changed", "verify", Some(&before)));
            }
            (Ok((before, _)), Err(BlankError::Refused)) => {
                return Err(unredactable("page_unreadable", "verify", Some(&before)));
            }
            (Err(refusal), _) => return Err(refusal),
        }
    };
    let png = shot
        .get("data")
        .and_then(Value::as_str)
        .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
        .ok_or_else(|| refused("unavailable"))?;
    let c = &before.collection;
    let scale = if full_page {
        let expected = (
            (c.doc_width * c.dpr).round() as u32,
            (c.doc_height * c.dpr).round() as u32,
        );
        if image::ImageReader::with_format(std::io::Cursor::new(&png), image::ImageFormat::Png)
            .into_dimensions()
            .ok()
            != Some(expected)
        {
            return Err(unredactable("image_masking", "mask", Some(&before)));
        }
        c.dpr
    } else {
        c.dpr * c.page_scale.unwrap_or(1.0)
    };
    let masked = if before.decision.mask_all_text || before.collection.overflow {
        png_mask::mask_all(&png)
    } else {
        png_mask::mask_png(&png, &mask_rects(&before), scale)
    };
    match masked {
        Ok(bytes) => Ok((bytes, before.collection)),
        Err(_) => Err(unredactable("image_masking", "mask", Some(&before))),
    }
}

#[cfg(test)]
#[path = "ops_screenshot_changing_tests.rs"]
mod changing_tests;
#[cfg(test)]
#[path = "ops_screenshot_tests.rs"]
mod tests;
