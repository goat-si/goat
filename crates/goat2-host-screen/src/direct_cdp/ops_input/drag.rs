//! drag: a pointer drag, turned into drag-and-drop events when the browser starts an HTML5 drag from it.
//!
//! While the drag runs the browser hands HTML5 drags over (Input.setInterceptDrags) instead of starting one of
//! the computer's own. What it carries goes to the drop target without files and links.

use super::super::browser::Browser;
use super::super::outcome::{dispatched_ok, lost_channel, refused};
use super::super::tab::{OpError, TabHandle};
use super::super::transport::CdpTarget;
use super::landing::resolve_point;
use super::{Effect, Target, dispatch, expired, is_screenshot_point, mouse, parse_target};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

const MAX_DRAG_POINTS: usize = 64;
/// How long the browser has to report a drag of a draggable source after the last move.
const INTERCEPT_WAIT: Duration = Duration::from_millis(300);
const DISARM_BUDGET: Duration = Duration::from_secs(2);
/// Limits on what a drag carries, as on the desktop (sanitizeInterceptedDragData).
const MAX_ITEMS: usize = 16;
const MAX_ITEM_CHARS: usize = 65_536;
const MAX_TITLE_CHARS: usize = 1_024;
const MAX_MIME_CHARS: usize = 256;

/// The drag source under a point: whether the browser drags it at all, and for a draggable="true" one the text it
/// drops when the browser reports no drag. A source that holds a form field gives no text.
const DRAG_SOURCE_FN: &str = "(function(x, y) { var doc = document, el = null; for (var d = 0; d < 8; d += 1) { el = doc.elementFromPoint(x, y); for (var s = 0; el && el.shadowRoot && s < 32; s += 1) { var inner = el.shadowRoot.elementFromPoint(x, y); if (!inner || inner === el) break; el = inner; } if (!el || el.tagName !== 'IFRAME') break; var next = null; try { next = el.contentDocument; } catch (_) { next = null; } if (!next) break; var box = el.getBoundingClientRect(); x -= box.left + el.clientLeft; y -= box.top + el.clientTop; doc = next; } for (var n = el, i = 0; n && i < 512; n = n.assignedSlot || n.parentNode || n.host, i += 1) { if (n.nodeType !== 1 || n.draggable !== true) continue; if (String(n.getAttribute('draggable') || '').toLowerCase() !== 'true') return { text: null }; var fields = 'input,textarea,select,[contenteditable]'; return { text: n.matches(fields) || n.querySelector(fields) ? '' : String(n.textContent || '').trim().slice(0, 256) }; } return null; })";

/// Interception switched on for one drag. Dropping it switches it off, also when the call is cancelled, and ends a
/// drag that never reached its drop.
struct DragIntercept {
    browser: Arc<Browser>,
    target: CdpTarget,
    tab_id: String,
    armed: bool,
}

impl DragIntercept {
    async fn arm(handle: &TabHandle) -> Self {
        let guard = Self {
            browser: handle.browser.clone(),
            target: handle.target(),
            tab_id: handle.tab_id.clone(),
            armed: true,
        };
        guard.with_events(|events| events.watch_drag(&guard.tab_id));
        // A browser that cannot intercept still drags; the source's own text is dropped then.
        let _ = dispatch(handle, "Input.setInterceptDrags", json!({"enabled": true})).await;
        guard
    }

    fn with_events<T>(&self, f: impl FnOnce(&mut super::super::tab::PageEvents) -> T) -> T {
        let mut state = self.browser.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut state.frames.page)
    }

    fn reported(&self) -> bool {
        self.with_events(|events| events.drag(&self.tab_id).is_some())
    }

    /// Waits for the browser's report of a drag the page may still be starting.
    async fn wait(&self, handle: &TabHandle) {
        let until = (Instant::now() + INTERCEPT_WAIT).min(handle.deadline);
        let Some(changed) = handle.with_tab(|t| t.changed.clone()) else {
            return;
        };
        loop {
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let dialog = handle.with_tab(|t| t.dialog.is_some()) != Some(false);
            if self.reported() || dialog || tokio::time::timeout_at(until, notified).await.is_err()
            {
                return;
            }
        }
    }

    /// Switches interception off, and cancels a drag the browser reported and nothing dropped.
    async fn release(browser: &Browser, target: &CdpTarget, undropped: bool) {
        let until = Instant::now() + DISARM_BUDGET;
        if undropped {
            let nothing = json!({"items": [], "dragOperationsMask": 1});
            let cancel = json!({"type": "dragCancel", "x": 0, "y": 0, "data": nothing});
            let _ = browser
                .transport
                .call(target, "Input.dispatchDragEvent", cancel, until)
                .await;
        }
        let off = json!({"enabled": false});
        let _ = browser
            .transport
            .call(target, "Input.setInterceptDrags", off, until)
            .await;
    }

    async fn disarm(mut self) {
        let undropped = self
            .with_events(|events| events.end_drag(&self.tab_id))
            .is_some();
        Self::release(&self.browser, &self.target, undropped).await;
        self.armed = false;
    }
}

impl Drop for DragIntercept {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let undropped = self
            .with_events(|events| events.end_drag(&self.tab_id))
            .is_some();
        let (browser, target) = (self.browser.clone(), self.target.clone());
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { Self::release(&browser, &target, undropped).await });
        }
    }
}

fn clip(value: &Value, max: usize) -> String {
    let text = value.as_str().unwrap_or_default();
    text.chars().take(max).collect()
}

/// The strings a drag carries, without its files and links. Page-defined types stay: a page's own drop handler
/// reads them.
fn sanitize(raw: &Value, fallback_text: &str) -> Value {
    let items: Vec<Value> = raw["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let mime = clip(&item["mimeType"], MAX_MIME_CHARS);
            let kind = mime.split(';').next().unwrap_or_default().trim();
            if kind.is_empty() || kind.eq_ignore_ascii_case("text/uri-list") {
                return None;
            }
            Some(json!({
                "mimeType": mime,
                "data": clip(&item["data"], MAX_ITEM_CHARS),
                "title": clip(&item["title"], MAX_TITLE_CHARS),
            }))
        })
        .take(MAX_ITEMS)
        .collect();
    if items.is_empty() {
        return text_data(fallback_text);
    }
    json!({"items": items, "dragOperationsMask": raw["dragOperationsMask"].as_i64().unwrap_or(1)})
}

fn text_data(text: &str) -> Value {
    json!({
        "items": [{"mimeType": "text/plain", "data": text, "title": ""}],
        "dragOperationsMask": 1,
    })
}

async fn drop_at(handle: &TabHandle, (x, y): (f64, f64), data: &Value) -> Result<(), OpError> {
    for kind in ["dragEnter", "dragOver", "drop"] {
        let event = json!({"type": kind, "x": x, "y": y, "data": data});
        dispatch(handle, "Input.dispatchDragEvent", event).await?;
    }
    Ok(())
}

/// The source at a point, as [DRAG_SOURCE_FN] answers. A frame that shares its parent's session is given points of
/// that session, which its own document cannot read.
async fn source_at(on: &TabHandle, (x, y): (f64, f64)) -> Value {
    if let Some(scope) = &on.frame
        && on.with_tab(|t| t.frame_sessions.contains_key(&scope.frame_id)) != Some(true)
    {
        return Value::Null;
    }
    on.call_world(DRAG_SOURCE_FN, &[json!(x), json!(y)])
        .await
        .unwrap_or_default()
}

fn parse_points(
    raw: &Value,
    screenshot_scale: Option<(f64, f64, f64, f64)>,
) -> Result<Vec<(f64, f64)>, &'static str> {
    const MALFORMED: &str = "params_not_allowed";
    let items = raw.as_array().ok_or(MALFORMED)?;
    if items.len() < 2 || items.len() > MAX_DRAG_POINTS {
        return Err(MALFORMED);
    }
    items
        .iter()
        .map(|p| {
            let at = |key: &str| {
                p.get(key)
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite())
                    .ok_or(MALFORMED)
            };
            let (x, y) = (at("x")?, at("y")?);
            if !is_screenshot_point(p) {
                return Ok((x.round(), y.round()));
            }
            let (sx, sy, _, _) = screenshot_scale.ok_or("stale_reference")?;
            Ok(((x * sx).round(), (y * sy).round()))
        })
        .collect()
}

/// Presses at the first point, moves along the rest and drops or releases at the last.
async fn perform(handle: &TabHandle, points: &[(f64, f64)], steps: u64) -> Result<(), OpError> {
    let (Some(&first), Some(&end)) = (points.first(), points.last()) else {
        return Err(OpError::Failed);
    };
    let source = source_at(handle, first).await;
    let intercept = DragIntercept::arm(handle).await;
    let held = json!({"button": "left", "buttons": 1});
    let result = async {
        mouse(handle, "mouseMoved", first.0, first.1, json!({})).await?;
        let press = json!({"button": "left", "buttons": 1, "clickCount": 1});
        mouse(handle, "mousePressed", first.0, first.1, press).await?;
        'moves: for pair in points.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            for step in 1..=steps {
                let t = step as f64 / steps as f64;
                let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
                mouse(handle, "mouseMoved", x, y, held.clone()).await?;
                if intercept.reported() {
                    break 'moves;
                }
            }
        }
        if source.is_object() {
            intercept.wait(handle).await;
        }
        let own_text = source["text"].as_str();
        if let Some(carried) = intercept.with_events(|events| events.take_drag(&intercept.tab_id)) {
            // The browser took the button over with the drag: no release belongs to it.
            return drop_at(
                handle,
                end,
                &sanitize(&carried, own_text.unwrap_or_default()),
            )
            .await;
        }
        if let Some(text) = own_text {
            drop_at(handle, end, &text_data(text)).await?;
        }
        let release = json!({"button": "left", "clickCount": 1});
        mouse(handle, "mouseReleased", end.0, end.1, release).await
    }
    .await;
    intercept.disarm().await;
    result
}

pub(super) async fn run(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let steps = match request.get("steps") {
        None => None,
        Some(v) => match v.as_u64() {
            Some(n) if (1..=MAX_DRAG_POINTS as u64).contains(&n) => Some(n),
            _ => return refused("params_not_allowed"),
        },
    };
    let shot_scale = handle.with_tab(|t| t.screenshot_scale).flatten();
    let explicit = match request.get("path") {
        None => None,
        Some(raw) => match parse_points(raw, shot_scale) {
            Ok(points) => Some(points),
            Err(reason) => return refused(reason),
        },
    };
    let mut effect = Effect::default();
    let mut on = handle.clone();
    let points = match explicit {
        Some(points) => points,
        None => {
            let (Some(from), Some(to)) = (
                parse_target(request.get("from")),
                parse_target(request.get("to")),
            ) else {
                return refused("params_not_allowed");
            };
            // Both ends are checked before either is scrolled into view.
            if shot_scale.is_none()
                && [&from, &to]
                    .iter()
                    .any(|t| matches!(t, Target::ScreenshotPoint(..)))
            {
                return refused("stale_reference");
            }
            let mut start = match resolve_point(handle, &from, None, &mut effect).await {
                Ok(p) => p,
                Err(o) => return o,
            };
            if expired(handle) {
                return effect.fail("expired");
            }
            let end = match resolve_point(handle, &to, None, &mut effect).await {
                Ok(p) => p,
                Err(o) => return o,
            };
            // The two ends must share one viewport; a drag across a frame border has none.
            if start.on.frame != end.on.frame {
                return effect.fail("unsupported_op");
            }
            // Scrolling to the end may have moved the start: a press where it was would grab something else.
            if !start.refresh().await {
                return refused("scrolled_not_in_viewport");
            }
            on = start.on;
            vec![(start.x, start.y), (end.x, end.y)]
        }
    };
    let steps = steps.unwrap_or(if points.len() > 2 { 1 } else { 4 });
    if expired(handle) {
        return effect.fail("expired");
    }
    effect.started = true;
    match perform(&on, &points, steps).await {
        Ok(()) => dispatched_ok(&handle.request_id, None),
        Err(OpError::Expired) => effect.fail("expired"),
        Err(_) => lost_channel(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_keeps_its_strings_and_loses_files_and_links() {
        let raw = json!({
            "items": [
                {"mimeType": "text/plain", "data": "card", "baseURL": "https://a.test/"},
                {"mimeType": "Text/URI-List; charset=utf-8", "data": "https://a.test/"},
                {"mimeType": "application/x-card", "data": "1"},
                {"data": "untyped"},
            ],
            "files": ["/etc/hosts"],
            "dragOperationsMask": 3,
        });
        assert_eq!(
            sanitize(&raw, "own"),
            json!({"items": [
                {"mimeType": "text/plain", "data": "card", "title": ""},
                {"mimeType": "application/x-card", "data": "1", "title": ""},
            ], "dragOperationsMask": 3})
        );
        let only_files = json!({"items": [], "files": ["/etc/hosts"], "dragOperationsMask": 1});
        assert_eq!(sanitize(&only_files, "own"), text_data("own"));
    }
}
