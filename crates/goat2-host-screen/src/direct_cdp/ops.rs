//! Op dispatch for one resolved tab, and the read ops: observe, read_page, screenshot.
//!
//! Screenshots are masked in Rust: the isolated-world collector reports every field, text run and
//! opaque frame box, the redaction rules decide which to hide, the PNG is captured and masked, and
//! the collection runs again afterwards. If the layout or the decision moved in between, or
//! anything could not be verified, the capture is refused (`redaction_refused`).

use super::outcome::{fits_value_budget, ok_value, refused};
use super::png_mask::{self, MaskRect};
use super::redact;
use super::scripts;
use super::tab::{OpError, TabHandle};
use base64::Engine as _;
use serde_json::{Map, Value, json};
use std::path::PathBuf;

/// Routes one tab op (ownership, generation and guards were checked by the port).
pub(crate) async fn dispatch(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
    upload_roots: &[PathBuf],
) -> Value {
    super::witness::with_action_witness(
        handle,
        op,
        dispatch_core(handle, op, request, upload_roots),
    )
    .await
}

async fn dispatch_core(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
    upload_roots: &[PathBuf],
) -> Value {
    match op {
        "navigate" => super::ops_nav::navigate(handle, request).await,
        "history" => super::ops_nav::history(handle, request).await,
        "reload" => super::ops_nav::reload(handle, request).await,
        "status" => super::ops_nav::status(handle).await,
        "claim" => super::ops_nav::claim(handle),
        "keep" => super::ops_nav::keep(handle, request),
        "observe" => observe(handle, request).await,
        "read_page" => read_page(handle, request).await,
        "screenshot" => screenshot(handle, request).await,
        "click" | "hover" | "type_text" | "press_key" | "scroll" | "set_value" | "drag"
        | "select" | "select_text" => {
            super::ops_input::run(handle, op, request, upload_roots).await
        }
        "wait_for" | "verify_state" | "wait_for_function" => {
            super::ops_wait::run(handle, op, request).await
        }
        "emulate" | "clear_storage" | "dialog" | "evaluate" | "pdf" => {
            super::ops_extra::run(handle, op, request).await
        }
        // logs, fetch, upload, network, ws_frames, analyze, wait_for_download, export_har, route,
        // unroute, live_frame, human_*, fill_*: Phase 2B. Refused before anything happens.
        _ => refused("unsupported_op"),
    }
}

/// Observes the tab: the isolated-world walker, then Rust-side redaction and limits. Returns the
/// observation and whether it was cut.
pub(crate) async fn observe_value(
    handle: &TabHandle,
    limits: &redact::ObserveLimits,
    query: Option<&Value>,
) -> Result<(Value, bool), OpError> {
    let (tab_ref, surface, dialog) = handle
        .with_tab(|t| (t.tab_ref(), t.surface_generation, t.dialog.clone()))
        .ok_or(OpError::Closed)?;
    let raw = if let Some(dialog) = &dialog {
        // A pending dialog blocks the page's scripts: report the dialog only (observation.ts).
        let url = handle.with_tab(|t| t.url.clone()).unwrap_or_default();
        json!({
            "url": url,
            "title": "",
            "frames": [{"frameId": "main", "parentFrameId": null, "url": url}],
            "elements": [],
            "dialog": {"type": dialog.kind, "message": dialog.message},
        })
    } else {
        let mut opts = json!({"maxElements": limits.max_elements});
        if let Some(query) = query {
            opts["query"] = query.clone();
        }
        handle.call_world(scripts::OBSERVE_FN, &[opts]).await?
    };
    // Cookie values and masked field values are redacted out of everything observed (the helper's
    // dynamic redactor); unreadable ones leave the static rules only, as in observeTab.
    let secrets = known_secrets(handle).await.unwrap_or_default();
    let (mut observation, truncated) = redact::finalize_observation(&raw, limits, &secrets);
    if let Value::Object(map) = &mut observation {
        map.insert("ref".into(), tab_ref);
        map.insert("surfaceGeneration".into(), json!(surface));
        if let Some(dialog) = raw.get("dialog")
            && dialog.is_object()
        {
            map.insert("dialog".into(), dialog.clone());
        }
    }
    Ok((observation, truncated))
}

fn parse_limits(request: &Map<String, Value>) -> Result<redact::ObserveLimits, ()> {
    match request.get("limits") {
        None => Ok(redact::lower_limits(None)),
        Some(raw) => {
            let parsed: goat2_contracts::screen_relay::ScreenTabObserveLimits =
                serde_json::from_value(raw.clone()).map_err(|_| ())?;
            Ok(redact::lower_limits(Some(&parsed)))
        }
    }
}

async fn observe(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Ok(limits) = parse_limits(request) else {
        return refused("params_not_allowed");
    };
    let query = request.get("query").filter(|q| !q.is_null());
    if query.is_some_and(|q| !q.is_object()) {
        return refused("params_not_allowed");
    }
    match observe_value(handle, &limits, query).await {
        Ok((observation, truncated)) => {
            handle.with_tab(|t| {
                t.needs_fresh_observe = false;
                t.unknown_effect = false;
            });
            if !fits_value_budget(&observation) {
                return refused("unavailable");
            }
            ok_value(observation, truncated)
        }
        Err(OpError::Expired) => refused("expired"),
        Err(_) => refused("unavailable"),
    }
}

async fn read_page(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let max_chars = match request.get("maxChars") {
        None => None,
        Some(v) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
            Some(n) if n >= 1 => Some(n),
            _ => return refused("params_not_allowed"),
        },
    };
    let mut limits = redact::lower_limits(None);
    if let Some(n) = max_chars {
        limits.max_text_chars = limits.max_text_chars.min(n as usize + 16_384);
    }
    match observe_value(handle, &limits, None).await {
        Ok((observation, _)) => {
            handle.with_tab(|t| t.needs_fresh_observe = false);
            let page = redact::build_read_page(&observation, max_chars);
            if !fits_value_budget(&page) {
                return refused("unavailable");
            }
            let truncated = page.get("truncated").and_then(Value::as_bool) == Some(true);
            ok_value(page, truncated)
        }
        Err(OpError::Expired) => refused("expired"),
        Err(_) => refused("unavailable"),
    }
}

/// Values the masking knows for the tab: its context's cookie values and the values of fields the
/// redaction hides. None when they cannot be read (callers then fail closed).
pub(crate) async fn known_secrets(handle: &TabHandle) -> Option<Vec<String>> {
    let context = handle.with_tab(|t| t.context.id.clone())?;
    let cookies = handle
        .browser
        .conn
        .call(
            None,
            "Storage.getCookies",
            json!({"browserContextId": context}),
            handle.deadline,
        )
        .await
        .ok()?;
    let mut values: Vec<String> = cookies["cookies"]
        .as_array()?
        .iter()
        .filter_map(|c| c["value"].as_str().map(str::to_owned))
        .collect();
    let collected = collect(handle).await?;
    for field in &collected.collection.fields {
        if !collected.decision.show.contains(&field.index) {
            values.push(field.value.clone());
        }
    }
    Some(values)
}

/// One collection: the parsed boxes and the decision over them.
struct Collected {
    collection: scripts::RedactionCollection,
    decision: redact::FrameDecision,
}

async fn collect(handle: &TabHandle) -> Option<Collected> {
    let raw = handle
        .call_world(scripts::COLLECT_REDACTION_FN, &[])
        .await
        .ok()?;
    let collection = scripts::parse_redaction_collection(&raw)?;
    let decision = redact::decide_screenshot_frame(&scripts::to_collected_frame(&collection), &[]);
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

async fn screenshot(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    if request.get("region").is_some_and(|r| !r.is_null()) {
        // Region capture needs region-relative masking; Phase 2B. Refused, nothing captured.
        return refused("unsupported_op");
    }
    match request.get("format").and_then(Value::as_str) {
        None | Some("png") => {}
        Some(_) => return refused("unsupported_op"),
    }
    let Some(before) = collect(handle).await else {
        return refused("redaction_refused");
    };
    let shot = match handle
        .cdp(
            "Page.captureScreenshot",
            json!({"format": "png", "captureBeyondViewport": false, "fromSurface": true}),
        )
        .await
    {
        Ok(shot) => shot,
        Err(OpError::Expired) => return refused("expired"),
        Err(_) => return refused("unavailable"),
    };
    let Some(after) = collect(handle).await else {
        return refused("redaction_refused");
    };
    // The page moved or changed what must be hidden while it was captured: refuse.
    if !scripts::same_layout(&before.collection, &after.collection)
        || before.decision != after.decision
    {
        return refused("transient_frame_navigation");
    }
    let Some(png) = shot
        .get("data")
        .and_then(Value::as_str)
        .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
    else {
        return refused("unavailable");
    };
    let masked = if before.decision.mask_all_text || before.collection.overflow {
        png_mask::mask_all(&png)
    } else {
        png_mask::mask_png(&png, &mask_rects(&before), before.collection.dpr)
    };
    let Ok(masked) = masked else {
        return refused("redaction_refused");
    };
    let Ok(image) = image::load_from_memory_with_format(&masked, image::ImageFormat::Png) else {
        return refused("redaction_refused");
    };
    handle.with_tab(|t| t.unknown_effect = false);
    let value = json!({
        "mimeType": "image/png",
        "base64": base64::engine::general_purpose::STANDARD.encode(&masked),
        "width": image.width(),
        "height": image.height(),
    });
    if !fits_value_budget(&value) {
        return refused("unavailable");
    }
    ok_value(value, false)
}
