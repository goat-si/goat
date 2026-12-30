// Pre-click hit test for AutomationDomHelpers.probeClickTarget, evaluated in an isolated world (like DragProbe.ts).

const CLICK_TARGET_WORLD_NAME = "goat2-click-target-probe";

/**
 * Where a click aimed at an element would land: on it, outside the visible area, or on something covering it. via_label:
 * on the label of the field it aims at, or on the code editor whose input catcher it aims at: only a left click passes on
 * to the target. occluded_by_sticky: on a fixed
 * or sticky bar at an edge of the page or of a scroll container, which scrolling the target away from that edge clears.
 */
export type ClickTargetState = "visible" | "via_label" | "not_in_viewport" | "occluded" | "occluded_by_sticky" | "unknown";

/** How far a sticky bar reaches in from each edge of the area it is pinned to, in CSS pixels. */
export interface StickyInset {
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
  readonly left: number;
}

/** A layer that asks for an answer first, wherever it is pinned. */
const DIALOG_SELECTOR = 'dialog,[role="dialog"],[role="alertdialog"],[aria-modal="true"],[popover]';
/** A small bar may float this far from the edge it is pinned to. */
const STICKY_EDGE_GAP_PX = 32;

/** The code editors that draw their text over the textarea that takes their keys. */
const EDITOR_SELECTOR = ".monaco-editor,.ace_editor,.CodeMirror";

/** What takes a click inside a label for itself, so the label's control does not toggle. */
const LABEL_INTERACTIVE_SELECTOR =
  "a[href],button,input,select,textarea,summary,iframe,embed,object,img[usemap],audio[controls],video[controls],[tabindex],[contenteditable]:not([contenteditable=false])," +
  ["button", "link", "checkbox", "radio", "switch", "tab", "option", "menuitem", "combobox", "textbox"].map((role) => `[role=${role}]`).join(",");

/**
 * Runs in an isolated world with this = the target node. (px, py) is the click point in this frame's viewport, or
 * null to use the center of the target's box. The hit test walks into open shadow roots; a hit on the target, inside
 * it, or on an ancestor that no scroll container clips away counts as visible. Otherwise a clipping ancestor or the
 * viewport edge that excludes the point means not_in_viewport, and anything else on top means occluded. A hit on the
 * label of an enabled field, or on the editor around its input catcher, is via_label, unless something interactive
 * inside the label takes the click.
 * What covers the target is a sticky bar when it, or what holds it up to the ancestor it shares with the target, is fixed
 * or sticky, is no dialog, and takes less than half of the area at the edge it is pinned to. The answer is then an object
 * with that inset. A target in a frame of the same origin is tested in every document from this one down to its own.
 */
export const CLICK_TARGET_SCRIPT = `function(px, py) {
  var test = function(el, px, py) {
    var doc = el.ownerDocument || document, win = doc.defaultView || window;
    var tag = String(el.tagName || "").toUpperCase();
    if (tag === "OPTION" || tag === "AREA") return "unknown";
    var box = el.getBoundingClientRect();
    if (!(box.width > 0 && box.height > 0)) return "unknown";
    var x = typeof px === "number" ? px : box.left + box.width / 2;
    var y = typeof py === "number" ? py : box.top + box.height / 2;
    if (!(x >= 0 && y >= 0 && x < win.innerWidth && y < win.innerHeight)) return "not_in_viewport";
    var up = function(n) { return n.assignedSlot || n.parentNode || n.host || null; };
    var clippedBetween = function(from, stop) {
      for (var a = up(from), steps = 0; a && a !== stop && steps < 512; a = up(a), steps++) {
        if (a.nodeType !== 1) continue;
        var style = getComputedStyle(a);
        if (style.overflowX === "visible" && style.overflowY === "visible") continue;
        var r = a.getBoundingClientRect();
        if (x < r.left || x >= r.right || y < r.top || y >= r.bottom) return true;
      }
      return false;
    };
    var hit = doc.elementFromPoint(x, y);
    for (var depth = 0; hit && hit.shadowRoot && depth < 32; depth++) {
      var inner = hit.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === hit) break;
      hit = inner;
    }
    if (!hit) return "not_in_viewport";
    var passesOn = function() {
      if ((tag !== "INPUT" && tag !== "TEXTAREA") || el.matches(":disabled")) return false;
      var editor = tag === "TEXTAREA" ? el.closest(${JSON.stringify(EDITOR_SELECTOR)}) : null;
      if (editor && editor.contains(hit)) return true;
      for (var n = hit, s = 0; n && s < 512; n = up(n), s++) {
        if (n.nodeType !== 1) continue;
        if (String(n.tagName).toUpperCase() === "LABEL") return n.control === el;
        if (n.matches(${JSON.stringify(LABEL_INTERACTIVE_SELECTOR)})) return false;
      }
      return false;
    };
    for (var n = hit, s = 0; n && s < 512; n = up(n), s++) if (n === el) return "visible";
    for (var a = up(el), t = 0; a && t < 512; a = up(a), t++) {
      if (a === hit) return !clippedBetween(el, hit) ? "visible" : passesOn() ? "via_label" : "not_in_viewport";
    }
    var stickyInset = function() {
      var shared = new Set();
      for (var t = el, i = 0; t && i < 512; t = up(t), i++) shared.add(t);
      var bar = null, position = "";
      for (var n = hit, s = 0; n && !shared.has(n) && s < 512; n = up(n), s++) {
        if (n.nodeType !== 1) continue;
        if (typeof n.matches === "function" && n.matches(${JSON.stringify(DIALOG_SELECTOR)})) return null;
        var p = getComputedStyle(n).position;
        if (p === "fixed" || p === "sticky") { bar = n; position = p; }
      }
      if (!bar) return null;
      var area = { left: 0, top: 0, right: win.innerWidth, bottom: win.innerHeight };
      for (var a = position === "sticky" ? up(bar) : null, c = 0; a && c < 512; a = up(a), c++) {
        if (a.nodeType !== 1 || a === doc.body || a === doc.documentElement) continue;
        var style = getComputedStyle(a);
        if (style.overflowX === "visible" && style.overflowY === "visible") continue;
        var box = a.getBoundingClientRect();
        area = { left: Math.max(0, box.left), top: Math.max(0, box.top), right: Math.min(area.right, box.right), bottom: Math.min(area.bottom, box.bottom) };
        break;
      }
      var r = bar.getBoundingClientRect();
      var width = area.right - area.left, height = area.bottom - area.top;
      var across = r.height < height / 2 && (r.width >= r.height || r.width >= width / 2);
      if (!across && r.width >= width / 2) return null;
      var near = function(gap, spans) { return position === "sticky" || spans || gap <= ${STICKY_EDGE_GAP_PX}; };
      var inset = { top: 0, right: 0, bottom: 0, left: 0 };
      if (across) {
        var above = r.top - area.top, below = area.bottom - r.bottom;
        if (!near(Math.min(above, below), r.width >= width / 2)) return null;
        if (above <= below) inset.top = r.bottom - area.top; else inset.bottom = area.bottom - r.top;
        if (Math.max(inset.top, inset.bottom) >= height / 2) return null;
      } else {
        var before = r.left - area.left, after = area.right - r.right;
        if (!near(Math.min(before, after), r.height >= height / 2)) return null;
        if (before <= after) inset.left = r.right - area.left; else inset.right = area.right - r.left;
        if (Math.max(inset.left, inset.right) >= width / 2) return null;
      }
      return inset;
    };
    if (passesOn()) return "via_label";
    if (clippedBetween(el, null)) return "not_in_viewport";
    var inset = stickyInset();
    return inset ? { state: "occluded_by_sticky", inset: inset } : "occluded";

  };
  var target = this;
  if (target && target.nodeType === 3) target = target.parentElement;
  if (!target || target.nodeType !== 1 || !target.isConnected) return "unknown";
  var frames = [];
  for (var view = target.ownerDocument && target.ownerDocument.defaultView; view && view !== window; view = view.parent) {
    if (!view.frameElement || frames.length > 32) return "unknown";
    frames.unshift(view.frameElement);
  }
  for (var f = 0; f < frames.length; f++) {
    var frame = frames[f], state = test(frame, px, py);
    if (state !== "visible") return typeof state === "string" ? state : "occluded";
    if (typeof px !== "number" || typeof py !== "number") continue;
    var at = frame.getBoundingClientRect(), look = getComputedStyle(frame);
    px = (px - at.left) / (at.width / frame.offsetWidth) - frame.clientLeft - (parseFloat(look.paddingLeft) || 0);
    py = (py - at.top) / (at.height / frame.offsetHeight) - frame.clientTop - (parseFloat(look.paddingTop) || 0);
  }
  return test(target, px, py);
}`;

/**
 * Runs in an isolated world with this = a target a sticky bar covers. Centers it, then moves each scroll container on by
 * what still separates the target from the middle of the area the bar leaves free (scroll snapping can undo the centering).
 */
const CLEAR_STICKY_SCRIPT = `function(inset) {
  var el = this;
  if (el && el.nodeType === 3) el = el.parentElement;
  if (!el || el.nodeType !== 1 || !el.isConnected) return false;
  el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
  for (var a = el.assignedSlot || el.parentNode || el.host, steps = 0; a && steps < 512; a = a.assignedSlot || a.parentNode || a.host, steps++) {
    if (a.nodeType !== 1) continue;
    var root = a === el.ownerDocument.scrollingElement, view = el.ownerDocument.defaultView;
    var style = getComputedStyle(a);
    if (!root && !/auto|scroll/.test(style.overflowX + style.overflowY)) continue;
    var box = root ? { left: 0, top: 0, right: view.innerWidth, bottom: view.innerHeight } : a.getBoundingClientRect();
    var r = el.getBoundingClientRect();
    var x = r.left + r.width / 2, y = r.top + r.height / 2;
    var left = box.left + inset.left, right = box.right - inset.right, top = box.top + inset.top, bottom = box.bottom - inset.bottom;
    var dx = x < left || x >= right ? x - (left + right) / 2 : 0;
    var dy = y < top || y >= bottom ? y - (top + bottom) / 2 : 0;
    if (dx || dy) a.scrollBy({ left: dx, top: dy, behavior: "instant" });
  }
  return true;
}`;

type Send = (method: string, params: Record<string, unknown>) => Promise<unknown>;
type Target = { readonly backendNodeId: number; readonly frameId?: string };
type Point = { readonly x: number; readonly y: number };
type Call = (script: string, args: ReadonlyArray<unknown>) => Promise<unknown>;

/** Calls scripts on the node in an isolated world of its frame; "unavailable" when one of them cannot be resolved. */
async function onTarget<T>(send: Send, target: Target, work: (call: Call) => Promise<T>): Promise<T | "unavailable"> {
  let frameId = target.frameId;
  if (frameId === undefined) {
    const tree = (await send("Page.getFrameTree", {})) as { frameTree?: { frame?: { id?: unknown } } } | null;
    const top = tree?.frameTree?.frame?.id;
    if (typeof top !== "string" || top.length === 0) return "unavailable";
    frameId = top;
  }
  const world = (await send("Page.createIsolatedWorld", { frameId, worldName: CLICK_TARGET_WORLD_NAME })) as {
    executionContextId?: unknown;
  } | null;
  if (typeof world?.executionContextId !== "number") return "unavailable";
  const resolved = (await send("DOM.resolveNode", { backendNodeId: target.backendNodeId, executionContextId: world.executionContextId })) as {
    object?: { objectId?: unknown };
  } | null;
  const objectId = resolved?.object?.objectId;
  if (typeof objectId !== "string") return "unavailable";
  try {
    return await work(async (script, args) => {
      const response = (await send("Runtime.callFunctionOn", {
        objectId,
        functionDeclaration: script,
        arguments: args.map((value) => ({ value })),
        returnByValue: true,
        silent: true,
      })) as { exceptionDetails?: unknown; result?: { value?: unknown } } | null;
      return response?.exceptionDetails ? undefined : response?.result?.value;
    });
  } finally {
    await send("Runtime.releaseObject", { objectId }).catch(() => undefined);
  }
}

const hitTest = (call: Call, point: Point | null) => call(CLICK_TARGET_SCRIPT, [point ? point.x : null, point ? point.y : null]);

const stickyInsetOf = (answer: unknown): StickyInset | null => {
  const sticky = answer as { readonly state?: unknown; readonly inset?: StickyInset } | null | undefined;
  return sticky?.state === "occluded_by_sticky" ? (sticky.inset ?? null) : null;
};

/** Hit-tests the click point on the node; "unavailable" when the frame, the world or the node cannot be resolved. */
export async function probeClickTargetInIsolatedWorld(send: Send, target: Target, point: Point | null): Promise<ClickTargetState | "unavailable"> {
  return onTarget<ClickTargetState>(send, target, async (call) => {
    const answer = await hitTest(call, point);
    if (stickyInsetOf(answer)) return "occluded_by_sticky";
    return answer === "visible" || answer === "via_label" || answer === "not_in_viewport" || answer === "occluded" ? answer : "unknown";
  });
}

/** Scrolls a target out from under the sticky bar that covers its center. False when none does: nothing is scrolled then. */
export async function scrollClearOfStickyInIsolatedWorld(send: Send, target: Target): Promise<boolean | "unavailable"> {
  return onTarget(send, target, async (call) => {
    const inset = stickyInsetOf(await hitTest(call, null));
    return inset !== null && (await call(CLEAR_STICKY_SCRIPT, [inset])) === true;
  });
}

