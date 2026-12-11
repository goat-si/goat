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
        "live_frame" | "human_take_control" | "human_release_control" | "human_input" => {
            super::ops_live::run(handle, op, request).await
        }
        "logs" => super::ops_logs::run(handle, request).await,
        "upload" => super::ops_upload::run(handle, request, upload_roots).await,
        "fetch" => super::ops_fetch::run(handle, request).await,
        // network, ws_frames, analyze, wait_for_download, export_har, route, unroute, human_navigate
        // (the Node helper serves none of these either), fill_* (the fallback port refuses them
        // first): refused before anything happens.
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
    observe_value_filtered(handle, limits, query, &ObserveFilters::default()).await
}

fn dialog_only_raw(dialog: &super::tab::PendingDialog) -> Value {
    // A pending dialog blocks the page's scripts: report the dialog only (observation.ts). The
    // field values the URL might carry cannot be read while it is open, so the URL is withheld.
    let url = crate::secrets::redact::replacement();
    json!({
        "url": url,
        "title": "",
        "frames": [{"frameId": "main", "parentFrameId": null, "url": url}],
        "elements": [],
        "dialog": {"seq": dialog.seq, "type": dialog.kind, "message": dialog.message},
    })
}

/// Runs `fut` while returning `Ok(None)` immediately if a JavaScript dialog opens on the tab
/// (a modal JS dialog pauses the renderer thread so in-flight `Runtime.callFunctionOn` /
/// `DOMSnapshot` calls would otherwise stall until `handle.deadline`).
async fn race_with_dialog<T>(
    handle: &TabHandle,
    fut: impl std::future::Future<Output = Result<T, OpError>>,
) -> Result<Option<T>, OpError> {
    let Some((open, changed)) = handle.with_tab(|t| (t.dialog.is_some(), t.changed.clone())) else {
        return Err(OpError::Closed);
    };
    if open {
        return Ok(None);
    }
    tokio::pin!(fut);
    loop {
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if handle.with_tab(|t| t.dialog.is_some()) == Some(true) {
            return Ok(None);
        }
        tokio::select! {
            res = &mut fut => return res.map(Some),
            () = &mut notified => {}
        }
    }
}

async fn observe_value_filtered(
    handle: &TabHandle,
    limits: &redact::ObserveLimits,
    query: Option<&Value>,
    filters: &ObserveFilters<'_>,
) -> Result<(Value, bool), OpError> {
    let (tab_ref, surface, initial_dialog) = handle
        .with_tab(|t| (t.tab_ref(), t.surface_generation, t.dialog.clone()))
        .ok_or(OpError::Closed)?;
    let has_filters = filters.interactive_only || filters.viewport_only || filters.scope.is_some();
    let mut dialog = initial_dialog;
    let mut raw = if let Some(d) = &dialog {
        dialog_only_raw(d)
    } else {
        // When post-walk filters are active, collect up to the default cap first so caller-lowered
        // maxElements applies AFTER scope/interactiveOnly/fullPage filtering (parity with Desktop).
        let walk_cap = if has_filters {
            redact::lower_limits(None).max_elements
        } else {
            limits.max_elements
        };
        let mut opts = json!({"maxElements": walk_cap});
        if let Some(query) = query {
            opts["query"] = query.clone();
        }
        match race_with_dialog(handle, handle.call_world(scripts::OBSERVE_FN, &[opts])).await? {
            Some(v) => v,
            None => {
                dialog = handle.with_tab(|t| t.dialog.clone()).flatten();
                let Some(d) = &dialog else {
                    return Err(OpError::Failed);
                };
                dialog_only_raw(d)
            }
        }
    };
    // Cookie values and sensitive field values are redacted out of everything observed (the
    // helper's dynamic redactor). A page could echo any of them in ordinary text, so an unreadable
    // cookie list or a partial field sweep withholds the observation. While a dialog is open only
    // the dialog and URL are reported, and the cookies cover them.
    let mut secrets = cookie_values(handle).await.ok_or(OpError::Failed)?;
    handle.with_tab(|t| t.pierced_closed_nodes.clear());
    if dialog.is_none() {
        let mut interrupted_by_dialog = false;
        match race_with_dialog(handle, async { Ok(field_secrets(handle).await) }).await? {
            Some(Some((values, true))) => secrets.extend(values),
            None => interrupted_by_dialog = true,
            Some(None) if handle.with_tab(|t| t.dialog.is_some()) == Some(true) => {
                interrupted_by_dialog = true;
            }
            _ => return Err(OpError::Failed),
        }
        if !interrupted_by_dialog {
            let raw_url = raw["url"].as_str().unwrap_or("").to_owned();
            match race_with_dialog(
                handle,
                super::pierce::closed_shadow_observe_elements(handle, &raw_url, query),
            )
            .await?
            {
                Some(closed) => {
                    if !closed.secrets.is_empty() {
                        handle.with_tab(|t| remember_secrets(t, &closed.secrets));
                        secrets.extend(closed.secrets);
                    }
                    if filters.scope.is_none() {
                        if !closed.admitted_backend_ids.is_empty() {
                            handle.with_tab(|t| {
                                t.pierced_closed_nodes =
                                    closed.admitted_backend_ids.into_iter().collect();
                            });
                        }
                        if !closed.elements.is_empty()
                            && let Some(arr) = raw["elements"].as_array_mut()
                        {
                            arr.extend(closed.elements);
                        }
                    }
                }
                None => interrupted_by_dialog = true,
            }
        }
        if !interrupted_by_dialog && has_filters {
            if race_with_dialog(handle, apply_observe_filters(handle, &mut raw, filters))
                .await?
                .is_none()
            {
                interrupted_by_dialog = true;
            }
        }
        if interrupted_by_dialog {
            let Some(d) = handle.with_tab(|t| t.dialog.clone()).flatten() else {
                return Err(OpError::Failed);
            };
            raw = dialog_only_raw(&d);
        }
    }
    let (mut observation, truncated) = redact::finalize_observation(&raw, limits, &secrets);
    if let Value::Object(map) = &mut observation {
        map.insert("ref".into(), tab_ref);
        map.insert("surfaceGeneration".into(), json!(surface));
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

#[derive(Default)]
struct ObserveFilters<'a> {
    interactive_only: bool,
    viewport_only: bool,
    scope: Option<&'a str>,
}

/// Checks real DOM + open Shadow DOM composed containment against `document.querySelector(selector)`.
/// Returns `null` when the selector is invalid or matches no connected element, or the subset of
/// isolated-world `backendNodeId`s contained inside the matched scope root.
const FILTER_IDS_IN_SCOPE_FN: &str = "(function(selector, ids) { var scopeEl = null; try { scopeEl = document.querySelector(selector); } catch (e) { return null; } if (!scopeEl || !scopeEl.isConnected) return null; var reg = globalThis.__goat2_isolated_reg__; if (!reg || !(reg.idToEl instanceof Map)) return []; var kept = []; for (var i = 0; i < ids.length; i += 1) { var id = ids[i]; var ref = reg.idToEl.get(id); var cur = ref && typeof WeakRef === 'function' && ref instanceof WeakRef ? ref.deref() : ref; for (var d = 0; cur && d < 128; d += 1) { if (cur === scopeEl) { kept.push(id); break; } cur = cur.parentNode || cur.host || null; } } return kept; })";

fn is_interactive_element(el: &Value) -> bool {
    if el.get("field").is_some_and(|f| !f.is_null())
        || el.get("sensitive").and_then(Value::as_bool) == Some(true)
        || el.get("omitted").and_then(Value::as_str) == Some("sensitive")
    {
        return true;
    }
    if el["states"].as_array().is_some_and(|s| {
        s.iter()
            .any(|v| matches!(v.as_str(), Some("pointer" | "focused")))
    }) {
        return true;
    }
    matches!(
        el["role"].as_str(),
        Some(
            "button"
                | "link"
                | "checkbox"
                | "radio"
                | "combobox"
                | "textbox"
                | "searchbox"
                | "spinbutton"
                | "slider"
                | "switch"
                | "tab"
                | "menuitem"
                | "menuitemcheckbox"
                | "menuitemradio"
                | "option"
                | "treeitem"
                | "gridcell"
                | "dialog"
                | "canvas"
        )
    )
}

async fn apply_observe_filters(
    handle: &TabHandle,
    raw: &mut Value,
    filters: &ObserveFilters<'_>,
) -> Result<(), OpError> {
    let Some(arr) = raw.get_mut("elements").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let in_scope: Option<std::collections::HashSet<u64>> = if let Some(selector) = filters.scope {
        let candidate_ids: Vec<u64> = arr
            .iter()
            .filter_map(|el| el["backendNodeId"].as_u64())
            .collect();
        match handle
            .call_world(
                FILTER_IDS_IN_SCOPE_FN,
                &[json!(selector), json!(candidate_ids)],
            )
            .await?
        {
            Value::Array(kept) => Some(kept.into_iter().filter_map(|v| v.as_u64()).collect()),
            _ => return Err(OpError::Failed),
        }
    } else {
        None
    };
    arr.retain(|el| {
        if let Some(ref allowed) = in_scope
            && !el["backendNodeId"]
                .as_u64()
                .is_some_and(|id| allowed.contains(&id))
        {
            return false;
        }
        if filters.interactive_only && !is_interactive_element(el) {
            return false;
        }
        if filters.viewport_only
            && el["states"]
                .as_array()
                .is_some_and(|s| s.iter().any(|v| v.as_str() == Some("offscreen")))
        {
            return false;
        }
        true
    });
    // Pre-filter omittedCap reflects elements dropped outside the requested filter; finalize_observation
    // will still count any post-filter elements exceeding limits.max_elements.
    if filters.scope.is_some() || filters.interactive_only || filters.viewport_only {
        raw["omittedCap"] = json!(0);
    }
    Ok(())
}

fn parse_scope_selector(raw_scope: Option<&Value>) -> Result<Option<&str>, Value> {
    let Some(scope_val) = raw_scope.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    scope_val
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 2048)
        .map(Some)
        .ok_or_else(|| refused("params_not_allowed"))
}

async fn verify_scope_exists(handle: &TabHandle, scope: Option<&str>) -> Result<(), Value> {
    let Some(selector) = scope else {
        return Ok(());
    };
    if handle.with_tab(|t| t.dialog.is_some()) == Some(true) {
        return Ok(());
    }
    match race_with_dialog(
        handle,
        handle.call_world(scripts::QUERY_SELECTOR_FN, &[json!(selector)]),
    )
    .await
    {
        Ok(None) => Ok(()),
        Ok(Some(Value::Number(n))) if n.as_u64().is_some_and(|id| id > 0) => Ok(()),
        Ok(Some(_)) | Err(OpError::Failed) => Err(refused("field_mismatch")),
        Err(OpError::Expired) => Err(refused("expired")),
        Err(OpError::Closed) => Err(refused("tab_closed")),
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
    let interactive_only = match request.get("interactiveOnly") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return refused("params_not_allowed"),
    };
    let viewport_only = match request.get("fullPage") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => !*b,
        Some(_) => return refused("params_not_allowed"),
    };
    let scope = match parse_scope_selector(request.get("scope")) {
        Ok(s) => s,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) = verify_scope_exists(handle, scope).await {
        return refusal;
    }
    let filters = ObserveFilters {
        interactive_only,
        viewport_only,
        scope,
    };
    match observe_value_filtered(handle, &limits, query, &filters).await {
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
    let format = match request.get("format") {
        None | Some(Value::Null) => "markdown",
        Some(Value::String(s)) if s == "markdown" || s == "text" => s.as_str(),
        Some(_) => return refused("params_not_allowed"),
    };
    let offset = match request.get("offset") {
        None | Some(Value::Null) => 0usize,
        Some(v) => match v.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) => n,
            None => return refused("params_not_allowed"),
        },
    };
    let max_chars = match request.get("maxChars") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
            Some(n) if n >= 1 => Some(n),
            _ => return refused("params_not_allowed"),
        },
    };
    let scope = match parse_scope_selector(request.get("scope")) {
        Ok(s) => s,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) = verify_scope_exists(handle, scope).await {
        return refusal;
    }
    let mut limits = redact::lower_limits(None);
    if offset == 0
        && let Some(n) = max_chars
    {
        limits.max_text_chars = limits.max_text_chars.min(n as usize + 16_384);
    }
    let filters = ObserveFilters {
        interactive_only: false,
        viewport_only: false,
        scope,
    };
    match observe_value_filtered(handle, &limits, None, &filters).await {
        Ok((observation, _)) => {
            handle.with_tab(|t| t.needs_fresh_observe = false);
            let mut page =
                redact::build_read_page_with_options(&observation, format, offset, max_chars);
            // A PDF tab reads the document's text, not the viewer's chrome.
            if let Some(refusal) =
                super::ops_fetch::read_pdf_into(handle, &observation, &mut page, offset, max_chars)
                    .await
            {
                return refusal;
            }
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

/// Every DOM-wide sensitive value (dynamicSecrets.ts DOM_COLLECT_SENSITIVE_VALUES_SCRIPT): password,
/// one-time-code and card fields and secret-labelled inputs, wherever they are on the page (offscreen,
/// hidden by layout, in open shadow roots), so redaction never depends on what is in view.
const SENSITIVE_VALUES_FN: &str = include_str!("js/sensitive_values.js");

/// Distinct sensitive values remembered per tab.
const MAX_SEEN_SECRETS: usize = 1024;

/// Adds `values` to the tab's seen secrets.
fn remember_secrets(tab: &mut super::tab::TabEntry, values: &[String]) {
    for value in values {
        if value.is_empty() || tab.seen_secrets.contains(value) {
            continue;
        }
        if tab.seen_secrets.len() >= MAX_SEEN_SECRETS {
            tab.seen_overflow = true;
            return;
        }
        tab.seen_secrets.push(value.clone());
    }
}

/// Every sensitive value seen on the tab while it lived; None when more were seen than are kept.
pub(crate) fn seen_secrets(handle: &TabHandle) -> Option<Vec<String>> {
    handle
        .with_tab(|t| (!t.seen_overflow).then(|| t.seen_secrets.clone()))
        .flatten()
}

/// The cookie values of the tab's browser context (read from the browser, so a dialog that blocks
/// the page's scripts does not stop it).
pub(crate) async fn cookie_values(handle: &TabHandle) -> Option<Vec<String>> {
    let cookies = if handle.external_tab_id.is_some() {
        handle
            .cdp_raw("Network.getCookies", json!({}), handle.deadline)
            .await
            .ok()?
    } else {
        let context = handle.with_tab(|t| t.context.id.clone())?;
        handle
            .browser
            .call_session(
                None,
                "Storage.getCookies",
                json!({"browserContextId": context}),
                handle.deadline,
            )
            .await
            .ok()?
    };
    Some(
        cookies["cookies"]
            .as_array()?
            .iter()
            .filter_map(|c| c["value"].as_str().map(str::to_owned))
            .collect(),
    )
}

/// The values of every sensitive field on the page and whether the sweep saw all of them (false
/// past its value cap or for a value too large to keep); None while a dialog blocks page scripts or
/// when the page cannot be read.
pub(crate) async fn field_secrets(handle: &TabHandle) -> Option<(Vec<String>, bool)> {
    if handle.with_tab(|t| t.dialog.is_some()) != Some(false) {
        return None;
    }
    let swept = handle.call_world(SENSITIVE_VALUES_FN, &[]).await.ok()?;
    let values: Vec<String> = swept["values"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    handle.with_tab(|t| remember_secrets(t, &values));
    Some((values, swept["complete"].as_bool()?))
}

/// Every value the masking knows for the tab (cookie values and sensitive field values); None when
/// either part cannot be read, so callers that must not guess fail closed.
pub(crate) async fn known_secrets(handle: &TabHandle) -> Option<Vec<String>> {
    let mut values = cookie_values(handle).await?;
    let (fields, complete) = field_secrets(handle).await?;
    // A partial sweep is not "every value": callers that must not guess refuse.
    if !complete {
        return None;
    }
    values.extend(fields);
    Some(values)
}

/// One collection: the parsed boxes and the decision over them.
struct Collected {
    collection: scripts::RedactionCollection,
    decision: redact::FrameDecision,
}

async fn collect(handle: &TabHandle, secrets: &[String]) -> Option<Collected> {
    let raw = handle
        .call_world(scripts::COLLECT_REDACTION_FN, &[])
        .await
        .ok()?;
    let mut collection = scripts::parse_redaction_collection(&raw)?;
    // Closed shadow roots are invisible to the collector: their hosts' whole boxes are masked.
    collection
        .opaque
        .extend(super::pierce::closed_root_masks(handle).await?);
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
    if on {
        call("Animation.enable", json!({})).await.map_err(|_| ())?;
        call("Animation.setPlaybackRate", json!({"playbackRate": 0}))
            .await
            .map_err(|_| ())?;
        call(
            "Emulation.setScriptExecutionDisabled",
            json!({"value": true}),
        )
        .await
        .map_err(|_| ())?;
    } else {
        let scripts = call(
            "Emulation.setScriptExecutionDisabled",
            json!({"value": false}),
        )
        .await;
        let rate = call("Animation.setPlaybackRate", json!({"playbackRate": 1})).await;
        let _ = call("Animation.disable", json!({})).await;
        scripts.and(rate).map_err(|_| ())?;
    }
    Ok(())
}

/// Collects, captures and collects again while page scripts are off; refuses unless nothing moved.
async fn capture_frozen(handle: &TabHandle) -> Result<(Collected, Value), Value> {
    // Every cookie and sensitive field value the page holds: text echoing one of them is masked too.
    let secrets = known_secrets(handle)
        .await
        .ok_or_else(|| refused("redaction_refused"))?;
    let before = collect(handle, &secrets)
        .await
        .ok_or_else(|| refused("redaction_refused"))?;
    if handle.call_world(WATCH_START_FN, &[]).await != Ok(Value::Bool(true)) {
        return Err(refused("redaction_refused"));
    }
    let shot = match handle
        .cdp(
            "Page.captureScreenshot",
            json!({"format": "png", "captureBeyondViewport": false, "fromSurface": true}),
        )
        .await
    {
        Ok(shot) => shot,
        Err(OpError::Expired) => return Err(refused("expired")),
        Err(_) => return Err(refused("unavailable")),
    };
    let mutations = handle.call_world(WATCH_STOP_FN, &[]).await;
    let after = collect(handle, &secrets)
        .await
        .ok_or_else(|| refused("redaction_refused"))?;
    // The page changed, moved or changed what must be hidden while it was captured: refuse.
    if mutations != Ok(json!(0))
        || !scripts::same_layout(&before.collection, &after.collection)
        || before.decision != after.decision
    {
        return Err(refused("transient_frame_navigation"));
    }
    Ok((before, shot))
}

fn round_metric(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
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
    let (masked, dom_dpr) = match masked_viewport_png_with_dpr(handle).await {
        Ok(res) => res,
        Err(refusal) => return refusal,
    };
    let Ok(image) = image::load_from_memory_with_format(&masked, image::ImageFormat::Png) else {
        return refused("redaction_refused");
    };
    let pixel_w = image.width();
    let pixel_h = image.height();
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await.ok();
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
    let zoomed = (page_scale - 1.0).abs() > 1e-4;
    let fallback_dpr = if dom_dpr.is_finite() && dom_dpr > 0.0 {
        dom_dpr
    } else {
        1.0
    };
    let (css_w, css_h) = if zoomed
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
    let dpr = if !zoomed && let Some(lw) = layout_w.filter(|&v| v > 0.0) {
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
    handle.with_tab(|t| {
        t.unknown_effect = false;
        t.screenshot_scale = Some((scale_x, scale_y, offset_x, offset_y));
    });
    let mut obj = Map::new();
    obj.insert("mimeType".into(), json!("image/png"));
    obj.insert(
        "base64".into(),
        json!(base64::engine::general_purpose::STANDARD.encode(&masked)),
    );
    obj.insert("width".into(), json!(pixel_w));
    obj.insert("height".into(), json!(pixel_h));
    obj.insert("pixelWidth".into(), json!(pixel_w));
    obj.insert("pixelHeight".into(), json!(pixel_h));
    obj.insert("cssWidth".into(), json!(round_metric(css_w)));
    obj.insert("cssHeight".into(), json!(round_metric(css_h)));
    obj.insert("scale".into(), json!(round_metric(wire_scale)));
    obj.insert("dpr".into(), json!(dpr));
    obj.insert("pageScaleFactor".into(), json!(round_metric(page_scale)));
    if let (Some(vw), Some(vh)) = (visual_w.filter(|&v| v > 0.0), visual_h.filter(|&v| v > 0.0)) {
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
    let value = Value::Object(obj);
    if !fits_value_budget(&value) {
        return refused("unavailable");
    }
    ok_value(value, false)
}

/// The viewport as a PNG with every field, flagged text run and opaque frame masked, or the refusal.
/// Pixels never leave this function unmasked (screenshot and live_frame both encode from its result).
pub(crate) async fn masked_viewport_png(handle: &TabHandle) -> Result<Vec<u8>, Value> {
    masked_viewport_png_with_dpr(handle)
        .await
        .map(|(png, _)| png)
}

async fn masked_viewport_png_with_dpr(handle: &TabHandle) -> Result<(Vec<u8>, f64), Value> {
    // The page's own scripts and every CSS/Web animation and transition are stopped for the capture:
    // timers, rAF, handlers and animations cannot reveal or move anything between the collection and
    // the pixels, and a DOM mutation during it refuses the shot (screenshotRedaction.ts freeze +
    // mutation check). Cross-origin frames need no freeze: the collector masks their whole box, whose
    // position the frozen parent document decides. Both are always turned back on.
    let frozen = match freeze(handle, true).await {
        Ok(()) => capture_frozen(handle).await,
        Err(()) => Err(refused("redaction_refused")),
    };
    let _ = freeze(handle, false).await;
    let (before, shot) = frozen?;
    let png = shot
        .get("data")
        .and_then(Value::as_str)
        .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
        .ok_or_else(|| refused("unavailable"))?;
    let masked = if before.decision.mask_all_text || before.collection.overflow {
        png_mask::mask_all(&png)
    } else {
        png_mask::mask_png(&png, &mask_rects(&before), before.collection.dpr)
    };
    masked
        .map(|bytes| (bytes, before.collection.dpr))
        .map_err(|_| refused("redaction_refused"))
}
