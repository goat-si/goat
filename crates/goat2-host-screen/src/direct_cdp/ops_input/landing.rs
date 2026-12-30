//! Where an input lands: the point of a target, and for a click whether the target takes it there.

use super::super::oopif::{self, OOPIF_ID_OFFSET};
use super::super::outcome::{lost_channel, refused};
use super::super::pierce::{self, CLOSED_SHADOW_ID_OFFSET};
use super::super::scripts;
use super::super::tab::{FrameScope, OpError, TabHandle};
use super::dispatch::RICH_EDITORS;
use super::{Effect, Target, expired, resolve_clicked, resolve_element};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// Frame levels walked from a child frame out to the page.
const MAX_FRAME_HOPS: usize = 8;
/// A frame of another process scrolls the page around it a moment after its own scroll was answered.
const OUTER_SCROLL_SETTLE: Duration = Duration::from_millis(500);
const OUTER_SCROLL_POLL: Duration = Duration::from_millis(25);
/// How long a page may take to put the focus into a field that was clicked.
const FOCUS_SETTLE: Duration = Duration::from_millis(100);

/// Where a click on a text field that something covers still focuses it, in the viewport of this session: on its own
/// label, or on the code editor whose input catcher it is. Null anywhere else, and once scrolled also out of view.
pub(crate) const FOCUSED_THROUGH_FN: &str = r#"(function(args, node) {
  var ref = node ? null : globalThis.__goat2_isolated_reg__.idToEl.get(args.backendNodeId);
  var el = node || (ref instanceof WeakRef ? ref.deref() : ref);
  if (!el || (el.tagName !== "INPUT" && el.tagName !== "TEXTAREA") || el.disabled) return null;
  var box = el.getBoundingClientRect(), x = box.left + box.width / 2, y = box.top + box.height / 2;
  var hit = el.getRootNode().elementFromPoint(x, y);
  if (!hit) return null;
  var editor = el.tagName === "TEXTAREA" ? el.closest(args.editors) : null;
  var taker = hit.closest("label,a[href],button,input,select,textarea,summary,iframe,[tabindex],[contenteditable]");
  if (!(editor && editor.contains(hit)) && !(taker && taker.tagName === "LABEL" && taker.control === el)) return null;
  for (var win = el.ownerDocument.defaultView; win && win !== window; win = win.parent) {
    var frame = win.frameElement;
    if (!frame) return null;
    var at = frame.getBoundingClientRect(), look = getComputedStyle(frame);
    x = at.left + (frame.clientLeft + (parseFloat(look.paddingLeft) || 0) + x) * (at.width / frame.offsetWidth);
    y = at.top + (frame.clientTop + (parseFloat(look.paddingTop) || 0) + y) * (at.height / frame.offsetHeight);
    var away = x < 0 || y < 0 || x >= win.parent.innerWidth || y >= win.parent.innerHeight;
    if (away ? args.scrolled : frame.getRootNode().elementFromPoint(x, y) !== frame) return null;
  }
  return { x: x, y: y };
})"#;

/// Whether the keyboard goes to a text field or to the editor around it. True for anything else: a canvas or a
/// custom control may keep its focus elsewhere.
pub(crate) const HOLDS_FOCUS_FN: &str = r#"(function(args, node) {
  var ref = node ? null : globalThis.__goat2_isolated_reg__.idToEl.get(args.backendNodeId);
  var el = node || (ref instanceof WeakRef ? ref.deref() : ref);
  if (el && el.nodeType === 3) el = el.parentElement;
  if (!el || !el.isConnected) return false;
  var field = el.tagName === "INPUT" || el.tagName === "TEXTAREA";
  var editor = field ? null : el.closest(args.editors);
  if (!editor && !field && !el.isContentEditable) return true;
  var at = el.getRootNode().activeElement;
  if (!at || !((editor || el).contains(at) || (el.isContentEditable && at.isContentEditable && at.contains(el)))) return false;
  for (var win = el.ownerDocument.defaultView; win && win !== window; win = win.parent) {
    var frame = win.frameElement;
    if (frame && frame.getRootNode().activeElement !== frame) return false;
  }
  return true;
})"#;

/// The click a target is hit-tested for.
#[derive(Clone, Copy, Debug)]
pub(super) struct HitTest<'a> {
    pub(super) button: &'a str,
    /// The click opens a file chooser: a file input laid over its styled button counts as the button.
    pub(super) file_input: bool,
}

impl HitTest<'_> {
    fn options(self, stay: bool) -> Value {
        json!({"button": self.button, "fileInput": self.file_input, "stay": stay})
    }
}

/// An element as page scripts take it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Element {
    /// An id of the observe walker.
    Walker(u64),
    /// The browser's own node id of an element in a closed shadow root, which no walker reaches.
    Closed(u64),
}

impl Element {
    /// The element behind a localized target id. A closed-shadow id counts only while the latest observation
    /// admits it.
    pub(super) fn admitted(on: &TabHandle, id: u64) -> Result<Self, Value> {
        let Some(node) = id.checked_sub(CLOSED_SHADOW_ID_OFFSET) else {
            return Ok(Self::Walker(id));
        };
        let known = node > 0
            && id < OOPIF_ID_OFFSET
            && on.with_tab(|t| t.pierced_closed_nodes.contains(&node)) == Some(true);
        if known {
            Ok(Self::Closed(node))
        } else {
            Err(refused("field_mismatch"))
        }
    }

    /// Calls (args, node) scripts: args carries the walker id, node the element itself for a closed one.
    pub(super) async fn call(
        self,
        on: &TabHandle,
        function: &str,
        mut args: Value,
    ) -> Result<Value, OpError> {
        match self {
            Self::Walker(id) => {
                args["backendNodeId"] = json!(id);
                on.call_world(function, &[args]).await
            }
            Self::Closed(node) => {
                call_with_node(on, node, function, |element| {
                    vec![json!({"value": args}), element]
                })
                .await
            }
        }
    }

    async fn center(self, on: &TabHandle, options: Value) -> Result<Value, OpError> {
        match self {
            Self::Walker(id) => {
                on.call_world(scripts::CENTER_BY_ID_FN, &[json!(id), options])
                    .await
            }
            Self::Closed(node) => {
                call_with_node(on, node, scripts::CENTER_BY_ID_FN, |element| {
                    vec![element, json!({"value": options})]
                })
                .await
            }
        }
    }
}

/// Calls an isolated-world function with an element the browser knows by its own node id. arguments places
/// the element among the call's CDP arguments.
pub(super) async fn call_with_node(
    on: &TabHandle,
    node: u64,
    function: &str,
    arguments: impl FnOnce(Value) -> Vec<Value>,
) -> Result<Value, OpError> {
    let context = on.world().await?;
    let resolved = on
        .cdp(
            "DOM.resolveNode",
            json!({"backendNodeId": node, "executionContextId": context}),
        )
        .await?;
    let object = resolved
        .pointer("/object/objectId")
        .and_then(Value::as_str)
        .ok_or(OpError::Failed)?;
    let answer = on
        .cdp(
            "Runtime.callFunctionOn",
            json!({
                "functionDeclaration": function,
                "executionContextId": context,
                "arguments": arguments(json!({"objectId": object})),
                "returnByValue": true,
                "awaitPromise": true,
                "userGesture": true,
            }),
        )
        .await;
    let _ = on
        .cdp("Runtime.releaseObject", json!({"objectId": object}))
        .await;
    let answer = answer?;
    if answer.get("exceptionDetails").is_some() {
        return Err(OpError::Failed);
    }
    Ok(answer
        .pointer("/result/value")
        .cloned()
        .unwrap_or(Value::Null))
}

/// Where an input lands: a CSS viewport point and the handle that takes it. An element inside a
/// child frame of another process is reached through that frame's own session, in its own viewport.
pub(super) struct Landing {
    pub(super) on: TabHandle,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) element: Option<Element>,
}

impl Landing {
    /// Whether the keys typed now reach the element. A page may move the focus a moment after the click. An answer
    /// that does not come counts as no.
    pub(super) async fn holds_focus(&self) -> bool {
        let Some(element) = self.element else {
            return true;
        };
        let until = (Instant::now() + FOCUS_SETTLE).min(self.on.deadline);
        loop {
            let args = json!({"editors": RICH_EDITORS});
            let held = element.call(&self.on, HOLDS_FOCUS_FN, args).await;
            if matches!(held, Ok(Value::Bool(true))) {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(OUTER_SCROLL_POLL).await;
        }
    }

    /// Reads the element's point again where it is now, after something else scrolled the page. False when it is
    /// no longer in view.
    pub(super) async fn refresh(&mut self) -> bool {
        let Some(element) = self.element else {
            return true;
        };
        let stay = HitTest {
            button: "left",
            file_input: false,
        };
        let Ok(now) = element.center(&self.on, stay.options(true)).await else {
            return false;
        };
        let (Some((x, y)), Some(state)) = (point_of(&now), now["state"].as_str()) else {
            return false;
        };
        if state == "not_in_viewport" {
            return false;
        }
        match oopif::session_point(&self.on, x, y).await {
            Some((x, y)) => {
                (self.x, self.y) = (x, y);
                true
            }
            None => false,
        }
    }
}

fn point_of(value: &Value) -> Option<(f64, f64)> {
    Some((value.get("x")?.as_f64()?, value.get("y")?.as_f64()?))
}

/// What the documents around a child frame show at a point of it.
enum Around {
    Shown,
    Covered {
        pinned: bool,
    },
    OutOfView,
    /// A document on the way cannot be read: the frame's own hit test decides alone.
    Unknown,
}

/// The document around a frame, as a handle that answers for it.
fn parent_of(on: &TabHandle, frame: &str) -> Option<TabHandle> {
    let page = TabHandle {
        frame: None,
        ..on.clone()
    };
    let state = on.browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let tab = state.tabs.get(&on.tab_id)?;
    let parent = state.frames.parent.get(frame)?;
    if *parent == tab.main_frame_id {
        return Some(page);
    }
    // A frame without a session of its own is served by the nearest one around it.
    let mut served_by = parent;
    let mut session = None;
    for _ in 0..MAX_FRAME_HOPS {
        session = tab.frame_sessions.get(served_by).cloned();
        if session.is_some() {
            break;
        }
        if *served_by == tab.main_frame_id {
            session = Some(tab.session_id.clone());
            break;
        }
        served_by = state.frames.parent.get(served_by)?;
    }
    let loader = state.frames.loader.get(parent);
    let scope = FrameScope {
        frame_id: parent.clone(),
        session_id: session?,
        loader_id: loader.map(|(_, id)| id.clone()).unwrap_or_default(),
    };
    Some(page.scoped(scope))
}

/// Hit-tests a point of the child frame on is scoped to in every document around it: each must show its own
/// <iframe> there, so a dialog of the page over the frame covers what is inside.
async fn around_frame(on: &TabHandle, x: f64, y: f64) -> Around {
    let (mut x, mut y) = (x, y);
    let mut frame = match &on.frame {
        Some(scope) => scope.frame_id.clone(),
        None => return Around::Shown,
    };
    for _ in 0..MAX_FRAME_HOPS {
        let Some(outside) = parent_of(on, &frame) else {
            return Around::Unknown;
        };
        let owner = outside
            .cdp("DOM.getFrameOwner", json!({"frameId": frame}))
            .await;
        let Some(owner) = owner.ok().and_then(|o| o["backendNodeId"].as_u64()) else {
            return Around::Unknown;
        };
        let shown = call_with_node(&outside, owner, scripts::CENTER_BY_ID_FN, |iframe| {
            vec![iframe, json!({"value": {"inner": {"x": x, "y": y}}})]
        })
        .await
        .unwrap_or_default();
        match shown["state"].as_str() {
            Some("visible") => {}
            Some("occluded") => {
                return Around::Covered {
                    pinned: shown["pinned"] == true,
                };
            }
            Some("not_in_viewport") => return Around::OutOfView,
            _ => return Around::Unknown,
        }
        let Some(point) = point_of(&shown) else {
            return Around::Unknown;
        };
        (x, y) = point;
        match outside.frame {
            Some(scope) => frame = scope.frame_id,
            None => return Around::Shown,
        }
    }
    Around::Unknown
}

/// Refuses a target of a child frame that is covered where it is now, in its frame or around it.
async fn covered_in_place(on: &TabHandle, element: Element, hit: HitTest<'_>) -> Result<(), Value> {
    let now = match element.center(on, hit.options(true)).await {
        Ok(Value::Null) => return Err(refused("field_mismatch")),
        Ok(now) => now,
        // The scrolling call that follows meets the same failure and settles it.
        Err(_) => return Ok(()),
    };
    match now["state"].as_str() {
        Some("occluded") if now["pinned"] != true => return Err(refused("occluded")),
        Some("not_in_viewport") => return Ok(()),
        _ => {}
    }
    let Some((x, y)) = point_of(&now) else {
        return Ok(());
    };
    match around_frame(on, x, y).await {
        Around::Covered { pinned: false } => Err(refused("occluded")),
        _ => Ok(()),
    }
}

/// The same after the scroll into view, once the page around the frame has followed it.
async fn covered_after_scroll(on: &TabHandle, x: f64, y: f64) -> Result<(), Value> {
    let until = (Instant::now() + OUTER_SCROLL_SETTLE).min(on.deadline);
    loop {
        match around_frame(on, x, y).await {
            Around::Shown | Around::Unknown => return Ok(()),
            blocked if Instant::now() >= until => {
                return Err(refused(match blocked {
                    Around::Covered { .. } => "scrolled_occluded",
                    _ => "scrolled_not_in_viewport",
                }));
            }
            _ => tokio::time::sleep(OUTER_SCROLL_POLL).await,
        }
    }
}

/// Why a closed-shadow element does not take a click where it is now, and whether a pinned bar is the reason. None when
/// it does, or when the hit test cannot run: the browser's own node calls still reach the element then.
async fn closed_verdict(
    on: &TabHandle,
    element: Element,
    hit: HitTest<'_>,
) -> Option<(&'static str, bool)> {
    let now = element.center(on, hit.options(true)).await.ok()?;
    match now["state"].as_str()? {
        "occluded" => Some(("occluded", now["pinned"] == true)),
        "not_in_viewport" => Some(("not_in_viewport", false)),
        _ => None,
    }
}

/// [resolve_point] for an input that types: the click that focuses the target must land on it. Unlike a click it
/// never reaches a sensitive field of a child frame.
pub(super) async fn resolve_typed(
    handle: &TabHandle,
    target: &Target,
    effect: &mut Effect,
) -> Result<Landing, Value> {
    if matches!(target, Target::Point(..) | Target::ScreenshotPoint(..)) {
        return resolve_point(handle, target, None, effect).await;
    }
    let (on, id) = resolve_element(handle, target).await?;
    let target = Target::Ref(id);
    let hit = HitTest {
        button: "left",
        file_input: false,
    };
    let refusal = match resolve_point(&on, &target, Some(hit), effect).await {
        Err(refusal) if refusal["kind"] == "refused" => refusal,
        landed => return landed,
    };
    let element = Element::admitted(&on, id)?;
    let focused_through = async |scrolled: bool| {
        let args = json!({"editors": RICH_EDITORS, "scrolled": scrolled});
        let at = element.call(&on, FOCUSED_THROUGH_FN, args).await.ok()?;
        point_of(&at)
    };
    let Some((x, y)) = focused_through(false).await else {
        return Err(refusal);
    };
    let around = around_frame(&on, x, y).await;
    if matches!(around, Around::Covered { pinned: false }) {
        return Err(refusal);
    }
    let landing = resolve_point(&on, &target, None, effect).await?;
    let Some((x, y)) = focused_through(true).await else {
        return Err(refused("scrolled_occluded"));
    };
    covered_after_scroll(&on, x, y).await?;
    Ok(landing)
}

/// The landing point of a target; scrolling an element into view starts the effect. With hit the target must
/// also take a click there: a covered one is refused as occluded before anything reaches the page, and as
/// scrolled_* when only the scroll went out.
pub(super) async fn resolve_point(
    handle: &TabHandle,
    target: &Target,
    hit: Option<HitTest<'_>>,
    effect: &mut Effect,
) -> Result<Landing, Value> {
    let here = |x: f64, y: f64| Landing {
        on: handle.clone(),
        x,
        y,
        element: None,
    };
    match target {
        Target::Point(x, y) => return Ok(here(*x, *y)),
        Target::ScreenshotPoint(x, y) => {
            // Input.dispatchMouseEvent expects visual-viewport CSS coords (Chromium applies offsetX/Y internally).
            // Without a screenshot of the current page its pixels name nothing: a guess would click elsewhere.
            let Some((sx, sy, _, _)) = handle.with_tab(|t| t.screenshot_scale).flatten() else {
                return Err(effect.fail("stale_reference"));
            };
            return Ok(here((*x * sx).round(), (*y * sy).round()));
        }
        _ => {}
    }
    let found = match hit {
        Some(_) => resolve_clicked(handle, target).await,
        None => resolve_element(handle, target).await,
    };
    let (on, id) = match found {
        Ok(found) => found,
        Err(refusal) => {
            return Err(if effect.started {
                lost_channel()
            } else {
                refusal
            });
        }
    };
    if expired(handle) {
        return Err(effect.fail("expired"));
    }
    let element = Element::admitted(&on, id)?;
    if let Element::Closed(node) = element {
        if let Some(hit) = hit
            && closed_verdict(&on, element, hit).await == Some(("occluded", false))
        {
            return Err(refused("occluded"));
        }
        effect.started = true;
        let (x, y) = match pierce::closed_shadow_node_center(handle, node).await {
            Ok(center) => center,
            Err(OpError::Expired) => return Err(effect.fail("expired")),
            Err(_) => return Err(refused("field_mismatch")),
        };
        if let Some(hit) = hit
            && let Some((blocked, _)) = closed_verdict(&on, element, hit).await
        {
            return Err(refused(&format!("scrolled_{blocked}")));
        }
        return Ok(Landing {
            element: Some(element),
            ..here(x, y)
        });
    }
    if let (Some(hit), Some(_)) = (hit, &on.frame) {
        covered_in_place(&on, element, hit).await?;
        if expired(handle) {
            return Err(effect.fail("expired"));
        }
    }
    let options = hit.map_or(Value::Null, |hit| hit.options(false));
    let center = match element.center(&on, options).await {
        Ok(Value::Null) => return Err(refused("field_mismatch")),
        Ok(center) => center,
        Err(_) => {
            effect.started = true;
            return Err(lost_channel());
        }
    };
    if let Some(blocked) = center["blocked"].as_str() {
        effect.started |= blocked != "occluded";
        return Err(refused(blocked));
    }
    effect.started = true;
    let Some((x, y)) = point_of(&center) else {
        return Err(lost_channel());
    };
    if hit.is_some() && on.frame.is_some() {
        covered_after_scroll(&on, x, y).await?;
    }
    match oopif::session_point(&on, x, y).await {
        Some((x, y)) => Ok(Landing {
            on,
            x,
            y,
            element: Some(element),
        }),
        None => Err(effect.fail("field_mismatch")),
    }
}
