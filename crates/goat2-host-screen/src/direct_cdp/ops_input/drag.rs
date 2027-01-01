//! drag: a pointer drag, turned into drag-and-drop events when the browser starts an HTML5 drag from it.
//!
//! While the drag runs the browser hands HTML5 drags over (Input.setInterceptDrags) instead of starting one of
//! the computer's own. What it carries goes to the drop target without files and links.

use super::super::browser::{Browser, State};
use super::super::ops::race_with_dialog;
use super::super::outcome::{dispatched_ok, lost_channel, refused};
use super::super::tab::{OpError, TabHandle, call_while};
use super::super::transport::CdpTarget;
use super::dispatch::dispatch_drag_event;
use super::landing::resolve_point;
use super::{Effect, Target, expired, is_screenshot_point, mouse, parse_target, resolve_node};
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
pub(crate) const DRAG_SOURCE_FN: &str = "(function(x, y) { var doc = document, el = null; for (var d = 0; d < 8; d += 1) { el = doc.elementFromPoint(x, y); for (var s = 0; el && el.shadowRoot && s < 32; s += 1) { var inner = el.shadowRoot.elementFromPoint(x, y); if (!inner || inner === el) break; el = inner; } if (!el || el.tagName !== 'IFRAME') break; var next = null; try { next = el.contentDocument; } catch (_) { next = null; } if (!next) break; var box = el.getBoundingClientRect(); x -= box.left + el.clientLeft; y -= box.top + el.clientTop; doc = next; } for (var n = el, i = 0; n && i < 512; n = n.assignedSlot || n.parentNode || n.host, i += 1) { if (n.nodeType !== 1 || n.draggable !== true) continue; if (String(n.getAttribute('draggable') || '').toLowerCase() !== 'true') return { text: null }; var fields = 'input,textarea,select,[contenteditable]'; return { text: n.matches(fields) || n.querySelector(fields) ? '' : String(n.textContent || '').trim().slice(0, 256) }; } return null; })";

/// Interception switched on for one drag. Dropping it switches it off, also when the call is cancelled, and ends a
/// drag that never reached its drop.
struct DragIntercept {
    browser: Arc<Browser>,
    /// The session the drag runs on, then the tab's own when that is another one: the browser starts the drag of a
    /// frame in its own process from the page around it.
    targets: Vec<CdpTarget>,
    tab_id: String,
    armed: bool,
}

impl DragIntercept {
    /// Switches interception on; the reason beside the guard says why it is not.
    async fn arm(handle: &TabHandle) -> (Self, Option<&'static str>) {
        let mut targets = vec![handle.target()];
        let tab = TabHandle {
            frame: None,
            ..handle.clone()
        };
        if tab.target() != targets[0] {
            targets.push(tab.target());
        }
        let guard = Self {
            browser: handle.browser.clone(),
            targets,
            tab_id: handle.tab_id.clone(),
            armed: true,
        };
        guard.with_events(|events| events.watch_drag(&guard.tab_id, guard.targets.clone()));
        let mut refusal = None;
        for on in [Some(handle), (guard.targets.len() > 1).then_some(&tab)] {
            let Some(on) = on else { continue };
            let call = on.cdp("Input.setInterceptDrags", json!({"enabled": true}));
            match race_with_dialog(on, call).await {
                Ok(Some(_)) => {}
                Ok(None) => refusal = Some("dialog_open"),
                Err(_) => refusal = Some("unsupported_op"),
            }
        }
        (guard, refusal)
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

    /// Switches interception off, and cancels a drag the browser reported and nothing dropped. A clean-up that comes
    /// late leaves the sessions of the tab's next drag alone.
    async fn release(browser: &Browser, tab: &str, targets: &[CdpTarget], undropped: bool) {
        let until = Instant::now() + DISARM_BUDGET;
        let is_last =
            |state: &mut State, on: &CdpTarget| !state.frames.page.is_watching_drag(tab, on);
        if undropped && let Some(target) = targets.first() {
            let nothing = json!({"items": [], "dragOperationsMask": 1});
            let cancel = json!({"type": "dragCancel", "x": 0, "y": 0, "data": nothing});
            let call = browser.call_target(target, "Input.dispatchDragEvent", cancel, until);
            let _ = call_while(browser, call, |state| is_last(state, target)).await;
        }
        if !browser.virtual_screen_headed {
            for target in targets {
                let off = json!({"enabled": false});
                let call = browser.call_target(target, "Input.setInterceptDrags", off, until);
                let _ = call_while(browser, call, |state| is_last(state, target)).await;
            }
        }
    }

    async fn disarm(mut self) {
        let undropped = self
            .with_events(|events| events.end_drag(&self.tab_id))
            .is_some();
        Self::release(&self.browser, &self.tab_id, &self.targets, undropped).await;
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
        let (browser, targets) = (self.browser.clone(), std::mem::take(&mut self.targets));
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let tab = self.tab_id.clone();
            runtime.spawn(async move { Self::release(&browser, &tab, &targets, undropped).await });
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
        dispatch_drag_event(handle, kind, x, y, data).await?;
    }
    Ok(())
}

/// What a drag from a point starts.
enum Source {
    /// A pointer drag the page handles alone.
    None,
    /// The browser drags what is there. text is what a draggable="true" source drops when no drag is reported.
    Dragged { text: Option<String> },
    /// The document at the point cannot be read.
    Unknown,
}

/// The source at a point. A frame that shares its parent's session is given points of that session, which its own
/// document cannot read.
async fn source_at(on: &TabHandle, (x, y): (f64, f64)) -> Source {
    if let Some(scope) = &on.frame
        && on.with_tab(|t| t.frame_sessions.contains_key(&scope.frame_id)) != Some(true)
    {
        return Source::Unknown;
    }
    match on.call_world(DRAG_SOURCE_FN, &[json!(x), json!(y)]).await {
        Ok(Value::Null) => Source::None,
        Ok(source) => Source::Dragged {
            text: source["text"].as_str().map(str::to_owned),
        },
        Err(_) => Source::Unknown,
    }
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
async fn perform(
    handle: &TabHandle,
    points: &[(f64, f64)],
    steps: u64,
    source: &Source,
    intercept: &DragIntercept,
) -> Result<(), OpError> {
    let (Some(&first), Some(&end)) = (points.first(), points.last()) else {
        return Err(OpError::Failed);
    };
    let held = json!({"button": "left", "buttons": 1});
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
    if !matches!(source, Source::None) {
        intercept.wait(handle).await;
    }
    let own_text = match source {
        Source::Dragged { text } => text.as_deref(),
        _ => None,
    };
    let carried = intercept.with_events(|events| events.drag(&intercept.tab_id).cloned());
    if let Some(carried) = carried {
        // The browser took the button over with the drag: no release belongs to it.
        drop_at(
            handle,
            end,
            &sanitize(&carried, own_text.unwrap_or_default()),
        )
        .await?;
        intercept.with_events(|events| events.drag_dropped(&intercept.tab_id));
        return Ok(());
    }
    if let Some(text) = own_text {
        drop_at(handle, end, &text_data(text)).await?;
    }
    let release = json!({"button": "left", "clickCount": 1});
    mouse(handle, "mouseReleased", end.0, end.1, release).await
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
    // An open dialog holds every input back, so nothing would be dragged.
    if handle.with_tab(|t| t.dialog.is_some()) == Some(true) {
        return refused("dialog_open");
    }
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
            // An end that fits several elements is refused before the start is scrolled into view. The end itself is
            // looked up after that, because the page may draw other things into its elements while it scrolls.
            if matches!(to, Target::Selector(_))
                && let Err(o) = resolve_node(handle, &to).await
                && o["reason"] == "target_ambiguous"
            {
                return o;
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
    let source = source_at(&on, points[0]).await;
    let (intercept, refusal) = DragIntercept::arm(&on).await;
    // Any press may start a drag of the browser's own, of selected text for example, with its files and links.
    if let Some(reason) = refusal {
        intercept.disarm().await;
        return effect.fail(reason);
    }
    effect.started = true;
    let dragged = perform(&on, &points, steps, &source, &intercept).await;
    intercept.disarm().await;
    match dragged {
        Ok(()) => dispatched_ok(&handle.request_id, None),
        Err(OpError::Expired) => effect.fail("expired"),
        Err(_) => lost_channel(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::security_fetch_webauthn_tests::{insert_tab, make_test_browser};
    use super::super::super::tab::PendingDialog;
    use super::super::super::transport::{CdpError, CdpTransport};
    use super::*;
    use std::sync::Mutex;

    /// Records what is sent, with the switch of the interception calls.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl CdpTransport for Recorder {
        async fn call(
            &self,
            target: &CdpTarget,
            method: &str,
            params: Value,
            _deadline: Instant,
        ) -> Result<Value, CdpError> {
            let what = match params["enabled"].as_bool() {
                Some(on) => format!("{} {on}", target.session_id.as_deref().unwrap_or_default()),
                None => params["type"].as_str().unwrap_or(method).to_owned(),
            };
            self.0.lock().unwrap().push(what);
            Ok(json!({}))
        }

        fn is_closed(&self) -> bool {
            false
        }

        async fn close(&self) {}
    }

    async fn tab() -> (Arc<Recorder>, TabHandle, impl Sized) {
        let recorder = Arc::new(Recorder::default());
        let (browser, context, events) = make_test_browser(recorder.clone(), Vec::new()).await;
        insert_tab(&browser, &context, "https://app.example/");
        let handle = TabHandle {
            browser,
            tab_id: "tab-1".to_owned(),
            session_id: "sess-1".to_owned(),
            external_tab_id: None,
            request_id: "req-1".to_owned(),
            deadline: Instant::now() + Duration::from_secs(10),
            frame: None,
        };
        (recorder, handle, events)
    }

    /// The clean-up of a cancelled drag runs on its own and may come after the next drag armed: it must not switch
    /// that one's interception off.
    #[tokio::test]
    async fn a_cancelled_drags_cleanup_leaves_the_next_drag_armed() {
        let (recorder, handle, _events) = tab().await;
        drop(DragIntercept::arm(&handle).await);
        let next = DragIntercept::arm(&handle).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        let sent = recorder.0.lock().unwrap().clone();
        assert_eq!(sent, ["sess-1 true", "sess-1 true"]);
        drop(next);
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        assert_eq!(recorder.0.lock().unwrap().last().unwrap(), "sess-1 false");
    }

    /// A session only the cancelled drag used, such as a frame's own, is still switched off.
    #[tokio::test]
    async fn a_cancelled_drags_cleanup_covers_sessions_the_next_drag_does_not_use() {
        let (recorder, handle, _events) = tab().await;
        let (mut cancelled, _) = DragIntercept::arm(&handle).await;
        cancelled
            .targets
            .insert(0, CdpTarget::session("frame-1".to_owned()));
        drop(cancelled);
        let _next = DragIntercept::arm(&handle).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        let sent = recorder.0.lock().unwrap().clone();
        assert_eq!(sent, ["sess-1 true", "sess-1 true", "frame-1 false"]);
    }

    /// An open dialog holds every input back, the switch for interception included: the drag is refused.
    #[tokio::test]
    async fn a_drag_is_refused_while_a_dialog_is_open() {
        let (recorder, handle, _events) = tab().await;
        handle.with_tab(|t| {
            t.dialog = Some(PendingDialog {
                seq: 1,
                kind: "alert".to_owned(),
                message: String::new(),
                origin: None,
                url: None,
            });
        });
        let point = |x: i32| json!({"kind": "point", "point": {"x": x, "y": 10}});
        let request = json!({"from": point(10), "to": point(200)});
        let outcome = run(&handle, request.as_object().unwrap()).await;
        assert_eq!(outcome, refused("dialog_open"));
        assert!(recorder.0.lock().unwrap().is_empty());
    }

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

    #[tokio::test]
    async fn headed_virtual_screen_keeps_drag_interception_armed_on_release() {
        let (recorder, handle, _events) = tab().await;
        // Simulate a headed virtual-screen browser via direct release check with an undropped drag.
        let targets = vec![handle.target()];
        let mut headed_browser = Arc::try_unwrap(handle.browser).ok();
        if let Some(browser) = headed_browser.as_mut() {
            browser.virtual_screen_headed = true;
            DragIntercept::release(browser, &handle.tab_id, &targets, true).await;
            let sent = recorder.0.lock().unwrap().clone();
            assert_eq!(sent, ["dragCancel"]);
        } else {
            panic!("expected unique browser Arc in test");
        }
    }
}
