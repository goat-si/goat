//! Op dispatch for one resolved tab, and the read ops: observe, read_page, screenshot.
//!
//! Screenshots are masked in Rust: the isolated-world collector reports every field, text run and
//! opaque frame box, the redaction rules decide which to hide, the PNG is captured and masked, and
//! the collection runs again afterwards. If the layout or the decision moved in between, or
//! anything could not be verified, the capture is refused (`redaction_refused`).

#[path = "challenge.rs"]
pub(crate) mod challenge;
#[path = "observe_cache.rs"]
mod observe_cache;
#[path = "ops_screenshot.rs"]
mod ops_screenshot;

pub(crate) use ops_screenshot::{
    Screening, WATCH_START_FN, WATCH_STOP_FN, freeze, masked_running_viewport,
};

use super::dynamic_secrets::{DynamicSecrets, merge};
use super::outcome::{fits_value_budget, ok_value, refused};
use super::redact;
use super::scripts;
use super::tab::{OpError, TabHandle, attach_dialog_location};
use crate::screen::handoff_lease::READING;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// The pause before each try of a click or hover target, in milliseconds. The last one repeats until the
/// request's `timeoutMs` ends. The desktop uses the same ladder (ActionabilityRetry.ts).
pub(super) const ACTIONABILITY_RETRY_MS: [u64; 5] = [0, 20, 100, 100, 500];

/// Paces the tries of one request. The first try needs no pause.
#[derive(Default)]
pub(super) struct ActionabilityRetry {
    tries: usize,
}

impl ActionabilityRetry {
    fn next_pause(&mut self) -> Duration {
        self.tries += 1;
        let rung = self.tries.min(ACTIONABILITY_RETRY_MS.len() - 1);
        Duration::from_millis(ACTIONABILITY_RETRY_MS[rung])
    }

    /// Waits for the next try, at most until `until`.
    pub(super) async fn pause(&mut self, until: Instant) {
        let left = until.saturating_duration_since(Instant::now());
        tokio::time::sleep(self.next_pause().min(left)).await;
    }
}

/// Ops that read or capture page content and MUST abort immediately if the tab's origin grant
/// is revoked mid-flight (including screenshots, PDF, DOM observe, fetch, evaluate, and state export).
fn is_grant_watched_read_op(op: &str) -> bool {
    matches!(
        op,
        "observe"
            | "read_page"
            | "screenshot"
            | "pdf"
            | "evaluate"
            | "wait_for_function"
            | "wait_for"
            | "verify_state"
            | "dom_settle"
            | "fetch"
            | "logs"
            | "network"
            | "ws_frames"
            | "analyze"
            | "export_har"
            | "live_frame"
            | "export_state"
            | "browser.export_state"
            | "extract"
            | "collect"
    )
}

/// Builds a large future on the heap, in a frame that is gone before the future runs. `Box::pin(f())` inside an
/// `async fn` keeps room for the whole future in that function's own frame in debug builds, and nested tab calls
/// then overflow the 2 MiB stack of a Linux test thread.
#[inline(never)]
pub(super) fn on_heap<F: Future>(make: impl FnOnce() -> F) -> Pin<Box<F>> {
    Box::pin(make())
}

/// Routes one tab op (ownership, generation and guards were checked by the port).
pub(crate) async fn dispatch(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
    upload_roots: &[PathBuf],
) -> Value {
    let is_input = matches!(
        op,
        "click"
            | "hover"
            | "type_text"
            | "press_key"
            | "scroll"
            | "set_value"
            | "drag"
            | "select"
            | "select_text"
            | "paste"
    );
    // Before the address is checked, which may be another one after the wait.
    let document = if is_input {
        match super::paint_guard::wait_first_paint(handle).await {
            Ok(document) => Some(document),
            Err(refusal) => return refusal,
        }
    } else {
        None
    };
    let grant_context = if !matches!(
        op,
        "close" | "claim" | "keep" | "human_take_control" | "human_release_control" | "navigate"
    ) {
        let Some((thread, tab_url)) = handle.with_tab(|t| (t.thread_key.clone(), t.url.clone()))
        else {
            return refused("tab_closed");
        };
        let session = handle.browser.grant_session_for(&thread).to_owned();
        if let Err(err) = handle
            .browser
            .origin_grants
            .check_origin(&session, &tab_url)
        {
            return refused(err.wire_code());
        }
        if is_grant_watched_read_op(op) {
            let watcher = handle
                .browser
                .origin_grants
                .watch_origin(&session, &tab_url);
            Some((session, watcher))
        } else {
            None
        }
    } else {
        None
    };

    if super::oopif::names_foreign_element(handle, request) {
        return refused(if op == "upload" {
            "unsupported_oopif_upload"
        } else {
            "field_mismatch"
        });
    }
    if document.is_some()
        && let Err(refusal) = super::paint_guard::verify_tab_painted(handle).await
    {
        return refusal;
    }
    if let Some(refusal) = challenge::refusal(handle, op, request).await {
        return refusal;
    }
    // Last, as another document may take over during each wait above.
    if document.is_some() && handle.with_tab(|t| t.doc_generation) != document {
        return refused(super::paint_guard::UNPAINTED_TAB_CODE);
    }
    let script = match super::ops_fill::admit(handle, op, request).await {
        Ok(script) => script,
        Err(refusal) => return refusal,
    };
    let core_fut = super::witness::with_action_witness(
        handle,
        op,
        on_heap(|| dispatch_core(handle, op, request, upload_roots)),
    );
    let outcome = if let Some((session, mut watcher)) = grant_context {
        let revoked_outcome = || {
            if super::outcome::is_effecting(op) {
                // An effecting op (e.g. `evaluate`) may already have mutated page state before
                // revocation won the race: withhold its return value AND report `unknown` so
                // callers never mistake it for "nothing sent".
                super::outcome::lost_channel()
            } else {
                refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE)
            }
        };
        let out = tokio::select! {
            biased;
            () = watcher.wait_revoked() => revoked_outcome(),
            res = core_fut => res,
        };
        if out.get("kind").and_then(Value::as_str) == Some("ok") {
            let live_url = handle.with_tab(|t| t.url.clone()).unwrap_or_default();
            if watcher.is_revoked()
                || handle
                    .browser
                    .origin_grants
                    .check_origin(&session, &live_url)
                    .is_err()
            {
                revoked_outcome()
            } else {
                out
            }
        } else {
            out
        }
    } else {
        core_fut.await
    };
    super::ops_fill::finish(handle, script, &outcome).await;
    if op == "close" {
        observe_cache::forget_tab(handle);
    } else if !observe_cache::preserves_observe_cache(op) {
        observe_cache::invalidate(handle);
    }
    outcome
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
        "claim" => super::ops_nav::claim(handle, request).await,
        "keep" => super::ops_nav::keep(handle, request),
        "observe" => observe(handle, request).await,
        "read_page" => read_page(handle, request).await,
        "screenshot" => ops_screenshot::screenshot(handle, request).await,
        "click" | "hover" | "type_text" | "press_key" | "scroll" | "set_value" | "drag"
        | "select" | "select_text" | "paste" => {
            on_heap(|| super::ops_input::run(handle, op, request, upload_roots)).await
        }
        "wait_for" | "verify_state" | "wait_for_function" | "dom_settle" => {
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
        "network" | "ws_frames" | "analyze" | "export_har" => {
            super::ops_network::run(handle, op, request).await
        }
        "route" => super::ops_routes::route(handle, request).await,
        "unroute" => super::ops_routes::unroute(handle, request).await,
        "wait_for_download" => super::ops_download::wait(handle, request).await,
        "fill_secret" | "fill_login" | "fill_card" => {
            super::ops_fill::run(handle, op, request).await
        }
        "export_state" | "browser.export_state" => {
            super::state_handoff::export_state(handle, request).await
        }
        "import_state" | "browser.import_state" => {
            super::state_handoff::import_state(handle, request).await
        }
        // human_navigate (the fallback port refuses it first): refused before anything happens.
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
pub(super) async fn race_with_dialog<T>(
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

/// Elements read past the most that is delivered, so that a secret split over the edge is still recognised.
const CONTEXT_ELEMENTS: usize = 256;
/// Elements read when only those in view are delivered: a long page has most of its elements above the view.
const VIEWPORT_WALK_ELEMENTS: usize = 16_384;

/// The ids of the last elements read before the walk stopped. What follows them was never read, so one of them may hold
/// half of a secret that nothing recognised. Empty for a complete walk.
fn unread_edge(raw: &Value, walk_cap: usize) -> HashSet<u64> {
    let all = raw["elements"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let cut = raw["omittedCap"].as_u64().unwrap_or(0) > 0;
    if !cut && all.len() <= walk_cap {
        return HashSet::new();
    }
    let id_of = |el: &Value| el["backendNodeId"].as_u64();
    let last = all.iter().skip(walk_cap - CONTEXT_ELEMENTS);
    let mut edge: HashSet<u64> = last.filter_map(id_of).collect();
    let withheld = |frame: &Value| {
        let parent = frame["parentFrameId"].as_str();
        frame["omitted"].is_string() && parent.is_some_and(|parent| parent != "main")
    };
    let mut frames = raw["frames"].as_array().into_iter().flatten();
    if all.len() >= walk_cap && raw["spent"] != true && !frames.any(withheld) {
        return edge;
    }
    // A frame was cut and then lost its withheld parts, or its texts were too long: which one is not known, so each gives
    // up its end. No secret is as long as the texts behind what stays.
    let mut seen: HashMap<&str, (usize, usize)> = HashMap::new();
    let at_the_end = all.iter().rev().filter(|el| {
        let (count, chars) = seen
            .entry(el["frameId"].as_str().unwrap_or(""))
            .or_default();
        let near = *count < CONTEXT_ELEMENTS && *chars < 65_536;
        *count += 1;
        *chars += ["text", "name"]
            .map(|key| el[key].as_str().map_or(0, str::len))
            .iter()
            .sum::<usize>();
        near
    });
    edge.extend(at_the_end.filter_map(id_of));
    edge
}

async fn observe_value_filtered(
    handle: &TabHandle,
    limits: &redact::ObserveLimits,
    query: Option<&Value>,
    filters: &ObserveFilters<'_>,
) -> Result<(Value, bool), OpError> {
    let (obs, truncated, _) = observe_value_inner(handle, limits, query, filters).await?;
    Ok((obs, truncated))
}

async fn observe_value_inner(
    handle: &TabHandle,
    limits: &redact::ObserveLimits,
    query: Option<&Value>,
    filters: &ObserveFilters<'_>,
) -> Result<(Value, bool, bool), OpError> {
    let (tab_ref, surface, initial_dialog) = handle
        .with_tab(|t| (t.tab_ref(), t.surface_generation, t.dialog.clone()))
        .ok_or(OpError::Closed)?;
    let mut had_closed_shadow = false;
    let has_filters = filters.interactive_only || filters.viewport_only || filters.scope.is_some();
    // Everything is read a little past the default cap and redacted before anything is taken away: a secret split over
    // elements is only recognised while all of them are there. The filters, the query and the caller's limits come after.
    let most = redact::ObserveLimits {
        max_text_chars: usize::MAX,
        max_run_chars: limits.max_run_chars,
        ..redact::lower_limits(None)
    };
    let whole = redact::ObserveLimits {
        max_elements: CONTEXT_ELEMENTS
            + if filters.viewport_only {
                VIEWPORT_WALK_ELEMENTS
            } else {
                most.max_elements
            },
        ..most
    };
    let walk_cap = whole.max_elements;
    let mut kept = None;
    let mut edge = HashSet::new();
    let mut dialog = initial_dialog;
    let mut raw = if let Some(d) = &dialog {
        dialog_only_raw(d)
    } else {
        let mut opts = json!({"maxElements": walk_cap});
        if filters.read {
            opts["read"] = json!(true);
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
    if dialog.is_none() && shows_pdf(handle, &raw).await {
        raw["contentType"] = json!("application/pdf");
    }
    // Cookie values and sensitive field values are redacted out of everything observed (the
    // helper's dynamic redactor). A page could echo any of them in ordinary text, so an unreadable
    // cookie list or a partial field sweep withholds the observation. While a dialog is open only
    // the dialog and URL are reported, and the cookies cover them.
    let mut secrets = DynamicSecrets {
        cookies: cookie_values(handle).await.ok_or(OpError::Failed)?,
        sensitive_values: Vec::new(),
    };
    handle.with_tab(|t| t.pierced_closed_nodes.clear());
    if dialog.is_none() {
        let mut interrupted_by_dialog = false;
        match race_with_dialog(handle, async { Ok(field_secrets(handle).await) }).await? {
            Some(Some((values, true))) => secrets.sensitive_values.extend(values),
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
                super::pierce::closed_shadow_observe_elements(handle, &raw_url),
            )
            .await?
            {
                Some(closed) => {
                    if !closed.elements.is_empty()
                        || !closed.secrets.is_empty()
                        || !closed.admitted_backend_ids.is_empty()
                    {
                        had_closed_shadow = true;
                    }
                    if !closed.secrets.is_empty() {
                        handle.with_tab(|t| remember_secrets(t, &closed.secrets));
                        secrets.sensitive_values.extend(closed.secrets);
                    }
                    // A scope selects within the main document: it delivers no element of a closed root.
                    if filters.scope.is_none() && !closed.admitted_backend_ids.is_empty() {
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
                None => interrupted_by_dialog = true,
            }
        }
        // Also for a scope, which no cross-origin frame is part of: their fields hold values the page may repeat.
        if !interrupted_by_dialog {
            let merged = race_with_dialog(handle, async {
                Ok(super::oopif::merge_frames(handle, &mut raw, None, walk_cap).await)
            })
            .await?;
            match merged {
                Some(values) => secrets = merge(&secrets, &values),
                None => interrupted_by_dialog = true,
            }
        }
        edge = unread_edge(&raw, walk_cap);
        if !interrupted_by_dialog && has_filters {
            kept = race_with_dialog(handle, filtered_ids(handle, &raw, filters)).await?;
            interrupted_by_dialog = kept.is_none();
            // The walk's own cap counts elements the filters may not even ask for.
            raw["omittedCap"] = json!(0);
        }
        if interrupted_by_dialog {
            let Some(d) = handle.with_tab(|t| t.dialog.clone()).flatten() else {
                return Err(OpError::Failed);
            };
            raw = dialog_only_raw(&d);
            dialog = Some(d);
        }
    }
    if dialog.is_some()
        && let Some(seen) = seen_secrets(handle)
    {
        secrets.sensitive_values.extend(seen);
    }
    redact::ObserveLimits::keep_texts_apart(&mut raw, &mut secrets, filters.read);
    let (mut observation, _) = redact::finalize_observation(&raw, &whole, &secrets);
    // Before anything can pick one of them.
    if !edge.is_empty() {
        let before = observation["elements"].as_array().map_or(0, Vec::len);
        redact::ObserveLimits::retain(&mut observation, |el| {
            let id = el["backendNodeId"].as_u64();
            id.is_none_or(|id| !edge.contains(&id))
        });
        let after = observation["elements"].as_array().map_or(0, Vec::len);
        redact::ObserveLimits::count_cut(&mut observation, (before - after).max(1));
    }
    if !filters.read {
        let held = seen_secrets(handle).is_none_or(|seen| !seen.is_empty());
        whole.add_names(&mut observation, &raw, &secrets, held);
    }
    if let Some(kept) = &kept {
        redact::ObserveLimits::retain(&mut observation, |el| {
            let id = el["backendNodeId"].as_u64();
            id.is_some_and(|id| kept.contains(&id))
        });
    }
    if filters.read && filters.scope.is_none() {
        redact::ObserveLimits::keep_main(&mut observation);
    }
    if let Some(query) = query {
        filter_observation_by_query(&mut observation, query);
    }
    let truncated = limits.cut(&mut observation);
    if let Value::Object(map) = &mut observation {
        map.insert("ref".into(), tab_ref);
        map.insert("surfaceGeneration".into(), json!(surface));
        if raw["frameGenerations"].is_object() {
            map.insert("frameGenerations".into(), raw["frameGenerations"].take());
        }
        if let Some(generation) = raw["domGeneration"].as_u64() {
            // A clock in one document of the tab covered for what no document shows by itself.
            let unseen = raw["unseenChanges"].as_u64().unwrap_or(0);
            let covered = if raw["hasTicked"] == true { unseen } else { 0 };
            map.insert("domGeneration".into(), json!(generation + covered));
        }
        if let Some(d) = &dialog {
            // While a modal JS dialog pauses the renderer, field_secrets cannot sweep DOM passwords
            // that the page may have copied into the URL path (Review Round 9). Emit only the
            // SOP-enforced normalized origin here; full sanitized URL is emitted only after dialog
            // settlement once a complete field_secrets sweep can verify it.
            attach_dialog_location(map, d, &secrets, false, limits.max_url_chars);
        }
    }
    Ok((observation, truncated, had_closed_shadow))
}

/// Keeps the elements a query asks for (AutomationSecretFence.ts filterObservationByQuery). Name and text are only
/// compared with what is delivered: an element that holds a secret has neither, and a masked value reads as masked.
fn filter_observation_by_query(observation: &mut Value, query: &Value) {
    let wanted = |key: &str| query[key].as_str().map(|w| w.trim().to_lowercase());
    let (role, name, text) = (wanted("role"), wanted("name"), wanted("text"));
    let has = |value: &str, wanted: &Option<String>| {
        let wanted = wanted.as_deref();
        wanted.is_none_or(|wanted| value.to_lowercase().contains(wanted))
    };
    if let Some(elements) = observation["elements"].as_array_mut() {
        elements.retain(|e| {
            let shown = |key: &str| e[key].as_str().unwrap_or("");
            let named = shown("name");
            has(shown("role"), &role)
                && (name.is_none() && text.is_none() || e.get("omitted").is_none())
                && has(named, &name)
                && has(&format!("{named} {}", shown("text")), &text)
        });
    }
}

/// Chrome's PDF viewer: an extension whose frame sits right under the document that shows a PDF.
const PDF_VIEWER: &str = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/";
/// Longest a read waits for the frame tree that may name a PDF.
const FRAME_TREE_BUDGET: Duration = Duration::from_secs(2);

/// Whether the tab shows a PDF that the page itself did not name: by the type its document was recorded with, or by
/// the browser's frames when the page has no words, as around the viewer. A page that embeds a PDF is no PDF.
async fn shows_pdf(handle: &TabHandle, raw: &Value) -> bool {
    use super::ops_fetch::is_pdf_type;
    if raw["contentType"] == "application/pdf" {
        return true;
    }
    let recorded = handle.with_tab(|t| {
        let url = super::network_record::recordable_url(&t.url)?;
        let same =
            |e: &&super::network_record::HttpEntry| e.resource_type == "document" && e.url == url;
        let newest = t.network.http().filter(same).last()?;
        newest.mime_type.as_deref().map(is_pdf_type)
    });
    if recorded.flatten() == Some(true) {
        return true;
    }
    let has_words = |e: &Value| e["name"].is_string() || e["text"].is_string();
    if raw["elements"]
        .as_array()
        .is_some_and(|all| all.iter().any(has_words))
    {
        return false;
    }
    let until = Instant::now() + FRAME_TREE_BUDGET;
    let asked = handle.cdp_until("Page.getFrameTree", json!({}), until);
    // Without an answer the page is just not known to be a PDF. A dialog has its own report.
    let Ok(Some(answer)) = race_with_dialog(handle, asked).await else {
        return false;
    };
    let top = &answer["frameTree"];
    let is_viewer = |child: &Value| {
        let url = child["frame"]["url"].as_str();
        url.is_some_and(|url| url.starts_with(PDF_VIEWER))
    };
    top["frame"]["mimeType"].as_str().is_some_and(is_pdf_type)
        || top["childFrames"]
            .as_array()
            .is_some_and(|all| all.iter().any(is_viewer))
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
    /// Texts in the order and the places they are read in, for [read_page].
    read: bool,
}

/// Checks real DOM + open Shadow DOM composed containment against `document.querySelector(selector)`.
/// Returns `null` when the selector is invalid or matches no connected element, or the subset of
/// isolated-world `backendNodeId`s contained inside the matched scope root.
pub(crate) const FILTER_IDS_IN_SCOPE_FN: &str = "(function(selector, ids) { var scopeEl = null; try { scopeEl = document.querySelector(selector); } catch (e) { return null; } if (!scopeEl || !scopeEl.isConnected) return null; var reg = globalThis.__goat2_isolated_reg__; if (!reg || !(reg.idToEl instanceof Map)) return []; var parentOf = Object.getOwnPropertyDescriptor(Node.prototype, 'parentNode').get; var kept = []; for (var i = 0; i < ids.length; i += 1) { var id = ids[i]; var ref = reg.idToEl.get(id); var cur = ref && typeof WeakRef === 'function' && ref instanceof WeakRef ? ref.deref() : ref; for (var d = 0; cur && d < 128; d += 1) { if (cur === scopeEl) { kept.push(id); break; } cur = parentOf.call(cur) || cur.host || (cur.nodeType === 9 && cur.defaultView ? cur.defaultView.frameElement : null); } } return kept; })";

pub(crate) fn is_interactive_element(el: &Value) -> bool {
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

/// The ids of the elements the filters let through.
async fn filtered_ids(
    handle: &TabHandle,
    raw: &Value,
    filters: &ObserveFilters<'_>,
) -> Result<HashSet<u64>, OpError> {
    let all = raw["elements"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let id_of = |el: &Value| el["backendNodeId"].as_u64();
    let in_scope: Option<HashSet<u64>> = if let Some(selector) = filters.scope {
        let candidate_ids: Vec<u64> = all.iter().filter_map(id_of).collect();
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
    let is_offscreen = |el: &Value| {
        let states = el["states"].as_array();
        states.is_some_and(|s| s.iter().any(|v| v.as_str() == Some("offscreen")))
    };
    Ok(all
        .iter()
        .filter(|el| !filters.interactive_only || is_interactive_element(el))
        .filter(|el| !filters.viewport_only || !is_offscreen(el))
        .filter_map(id_of)
        .filter(|id| in_scope.as_ref().is_none_or(|allowed| allowed.contains(id)))
        .collect())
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
    let Some((thread, tab_url, page)) =
        handle.with_tab(|t| (t.thread_key.clone(), t.url.clone(), t.page()))
    else {
        return refused("tab_closed");
    };
    let grant_session = handle.browser.grant_session_for(&thread);
    if let Err(err) = handle
        .browser
        .origin_grants
        .check_origin(grant_session, &tab_url)
    {
        return refused(err.wire_code());
    }
    let mut grant_watcher = handle
        .browser
        .origin_grants
        .watch_origin(grant_session, &tab_url);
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
        read: false,
    };
    let cache_key = observe_cache::ObserveRequestKey::from_request(&limits, query, &filters);
    let cached = tokio::select! {
        biased;
        () = grant_watcher.wait_revoked() => {
            return refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE);
        }
        res = observe_cache::try_hit(handle, &cache_key) => res,
    };
    match cached {
        Ok(Some((observation, truncated))) => {
            if let Some(final_url) = observation.get("url").and_then(Value::as_str)
                && let Err(err) = handle
                    .browser
                    .origin_grants
                    .check_origin(grant_session, final_url)
            {
                return refused(err.wire_code());
            }
            let _ = READING.try_with(|check| {
                let _ = check.seen.set((Arc::downgrade(&handle.browser), page));
            });
            if !fits_value_budget(&observation) {
                return refused("unavailable");
            }
            return ok_value(observation, truncated);
        }
        Err(OpError::Expired) => return refused("expired"),
        Err(OpError::Closed) => return refused("tab_closed"),
        Ok(None) | Err(OpError::Failed) => {}
    }
    let before_baseline = tokio::select! {
        biased;
        () = grant_watcher.wait_revoked() => {
            return refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE);
        }
        res = observe_cache::capture_before(handle) => res,
    };
    let observed = tokio::select! {
        biased;
        () = grant_watcher.wait_revoked() => {
            return refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE);
        }
        res = observe_value_inner(handle, &limits, query, &filters) => res,
    };
    match observed {
        Ok((mut observation, truncated, had_closed_shadow)) => {
            let challenge_val = match challenge::visible(handle).await {
                Ok(shown) => {
                    let val = shown.unwrap_or(Value::Bool(false));
                    observation["challenge"] = val.clone();
                    Some(val)
                }
                Err(_) => None,
            };
            if let Some(final_url) = observation.get("url").and_then(Value::as_str)
                && let Err(err) = handle
                    .browser
                    .origin_grants
                    .check_origin(grant_session, final_url)
            {
                return refused(err.wire_code());
            }
            let _ = READING.try_with(|check| {
                let _ = check.seen.set((Arc::downgrade(&handle.browser), page));
            });
            if !fits_value_budget(&observation) {
                return refused("unavailable");
            }
            tokio::select! {
                biased;
                () = grant_watcher.wait_revoked() => {
                    return refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE);
                }
                () = observe_cache::store(
                    handle,
                    cache_key,
                    before_baseline,
                    &observation,
                    truncated,
                    had_closed_shadow,
                    challenge_val,
                ) => {}
            }
            ok_value(observation, truncated)
        }
        Err(OpError::Expired) => refused("expired"),
        Err(_) => refused("unavailable"),
    }
}

async fn read_page(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some((thread, tab_url)) = handle.with_tab(|t| (t.thread_key.clone(), t.url.clone())) else {
        return refused("tab_closed");
    };
    let grant_session = handle.browser.grant_session_for(&thread);
    if let Err(err) = handle
        .browser
        .origin_grants
        .check_origin(grant_session, &tab_url)
    {
        return refused(err.wire_code());
    }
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
    // Whole text nodes come from the page, and only share the budget of all texts.
    limits.max_run_chars = usize::MAX;
    let filters = ObserveFilters {
        interactive_only: false,
        viewport_only: false,
        scope,
        read: true,
    };
    let mut grant_watcher = handle
        .browser
        .origin_grants
        .watch_origin(grant_session, &tab_url);
    let observed = tokio::select! {
        biased;
        () = grant_watcher.wait_revoked() => {
            return refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE);
        }
        res = observe_value_filtered(handle, &limits, None, &filters) => res,
    };
    match observed {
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

/// Distinct sensitive values remembered per tab.
const MAX_SEEN_SECRETS: usize = 1024;

/// Adds `values` to the tab's seen secrets.
pub(crate) fn remember_secrets(tab: &mut super::tab::TabEntry, values: &[String]) {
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
        .with_tab(|t| (!t.seen_overflow).then(|| t.seen_secrets.to_vec()))
        .flatten()
}

/// The cookies of the tab's browser context as (name, value) pairs (read from the browser, so a
/// dialog that blocks the page's scripts does not stop it). The name decides whether a value is a
/// secret or a preference ([super::dynamic_secrets]).
pub(crate) async fn cookie_values(handle: &TabHandle) -> Option<Vec<(String, String)>> {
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
            .filter_map(|c| {
                let name = c["name"].as_str().unwrap_or_default();
                Some((name.to_owned(), c["value"].as_str()?.to_owned()))
            })
            .collect(),
    )
}

/// The values of every sensitive field on the page, with every secret filled in the thread, and
/// whether the sweep saw all of them (false past its value cap or for a value too large to keep);
/// None while a dialog blocks page scripts or when the page cannot be read.
pub(crate) async fn field_secrets(handle: &TabHandle) -> Option<(Vec<String>, bool)> {
    if handle.with_tab(|t| t.dialog.is_some()) != Some(false) {
        return None;
    }
    let swept = handle
        .call_world(scripts::SENSITIVE_VALUES_FN, &[])
        .await
        .ok()?;
    let mut values: Vec<String> = swept["values"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    // A page can move a filled value out of its field, or show it on a later page.
    let thread = handle.with_tab(|t| t.thread_key.clone())?;
    values.extend(handle.browser.fills.secrets(&thread));
    handle.with_tab(|t| remember_secrets(t, &values));
    Some((values, swept["complete"].as_bool()?))
}

/// Everything the masking knows for the tab (cookies and sensitive field values); None when either
/// part cannot be read, so callers that must not guess fail closed.
pub(crate) async fn known_secrets(handle: &TabHandle) -> Option<DynamicSecrets> {
    let cookies = cookie_values(handle).await?;
    let (sensitive_values, complete) = field_secrets(handle).await?;
    // A partial sweep is not "every value": callers that must not guess refuse.
    complete.then_some(DynamicSecrets {
        cookies,
        sensitive_values,
    })
}

/// [known_secrets] with every field value the tab held earlier; None when either is incomplete.
pub(crate) async fn known_and_seen_secrets(handle: &TabHandle) -> Option<DynamicSecrets> {
    let mut secrets = known_secrets(handle).await?;
    secrets.sensitive_values.extend(seen_secrets(handle)?);
    Some(secrets)
}

#[cfg(test)]
#[path = "ops_observe_tests.rs"]
pub(crate) mod observe_tests;
