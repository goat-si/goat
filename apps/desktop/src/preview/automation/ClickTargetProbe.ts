// Pre-click hit test for AutomationDomHelpers.probeClickTarget, evaluated in an isolated world (like DragProbe.ts).

const CLICK_TARGET_WORLD_NAME = "goat2-click-target-probe";

/** Where a click aimed at an element would land: on it, outside the visible area, or on something covering it. */
export type ClickTargetState = "visible" | "not_in_viewport" | "occluded" | "unknown";

/**
 * Runs in an isolated world with this = the target node. (px, py) is the click point in this frame's viewport, or
 * null to use the center of the target's box. The hit test walks into open shadow roots; a hit on the target, inside
 * it, or on an ancestor that no scroll container clips away counts as visible. Otherwise a clipping ancestor or the
 * viewport edge that excludes the point means not_in_viewport, and anything else on top means occluded.
 */
export const CLICK_TARGET_SCRIPT = `function(px, py) {
  var el = this;
  if (el && el.nodeType === 3) el = el.parentElement;
  if (!el || el.nodeType !== 1 || !el.isConnected) return "unknown";
  var tag = String(el.tagName || "").toUpperCase();
  if (tag === "OPTION" || tag === "AREA") return "unknown";
  var box = el.getBoundingClientRect();
  if (!(box.width > 0 && box.height > 0)) return "unknown";
  var x = typeof px === "number" ? px : box.left + box.width / 2;
  var y = typeof py === "number" ? py : box.top + box.height / 2;
  if (!(x >= 0 && y >= 0 && x < window.innerWidth && y < window.innerHeight)) return "not_in_viewport";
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
  var hit = document.elementFromPoint(x, y);
  for (var depth = 0; hit && hit.shadowRoot && depth < 32; depth++) {
    var inner = hit.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === hit) break;
    hit = inner;
  }
  if (!hit) return "not_in_viewport";
  for (var n = hit, s = 0; n && s < 512; n = up(n), s++) if (n === el) return "visible";
  for (var a = up(el), t = 0; a && t < 512; a = up(a), t++) if (a === hit) return clippedBetween(el, hit) ? "not_in_viewport" : "visible";
  return clippedBetween(el, null) ? "not_in_viewport" : "occluded";
}`;

/** Hit-tests the click point on the node; "unavailable" when the frame, the world or the node cannot be resolved. */
export async function probeClickTargetInIsolatedWorld(
  send: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  target: { readonly backendNodeId: number; readonly frameId?: string },
  point: { readonly x: number; readonly y: number } | null,
): Promise<ClickTargetState | "unavailable"> {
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
    const response = (await send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: CLICK_TARGET_SCRIPT,
      arguments: [{ value: point ? point.x : null }, { value: point ? point.y : null }],
      returnByValue: true,
      silent: true,
    })) as { exceptionDetails?: unknown; result?: { value?: unknown } } | null;
    const state = response?.exceptionDetails ? undefined : response?.result?.value;
    return state === "visible" || state === "not_in_viewport" || state === "occluded" ? state : "unknown";
  } finally {
    await send("Runtime.releaseObject", { objectId }).catch(() => undefined);
  }
}

/**
 * Runs in the top document's isolated world for a target inside a frame: at the top-level point the click will use,
 * the hit must be a frame element (or inside one); a dialog or overlay of the top document over the frame is occluded.
 */
export const FRAME_HOST_SCRIPT = `function(x, y) {
  if (!(x >= 0 && y >= 0 && x < window.innerWidth && y < window.innerHeight)) return "not_in_viewport";
  var hit = document.elementFromPoint(x, y);
  for (var depth = 0; hit && hit.shadowRoot && depth < 32; depth++) {
    var inner = hit.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === hit) break;
    hit = inner;
  }
  if (!hit) return "not_in_viewport";
  var tag = String(hit.tagName || "").toUpperCase();
  return tag === "IFRAME" || tag === "FRAME" || tag === "OBJECT" || tag === "EMBED" ? "visible" : "occluded";
}`;

/** Checks the top document at a top-level point for a target inside a frame; "unavailable" when it cannot run. */
export async function probeFrameHostInIsolatedWorld(
  send: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  point: { readonly x: number; readonly y: number },
): Promise<ClickTargetState | "unavailable"> {
  const tree = (await send("Page.getFrameTree", {})) as { frameTree?: { frame?: { id?: unknown } } } | null;
  const frameId = tree?.frameTree?.frame?.id;
  if (typeof frameId !== "string" || frameId.length === 0) return "unavailable";
  const world = (await send("Page.createIsolatedWorld", { frameId, worldName: CLICK_TARGET_WORLD_NAME })) as {
    executionContextId?: unknown;
  } | null;
  if (typeof world?.executionContextId !== "number") return "unavailable";
  const response = (await send("Runtime.evaluate", {
    contextId: world.executionContextId,
    expression: `(${FRAME_HOST_SCRIPT})(${Number(point.x)}, ${Number(point.y)})`,
    returnByValue: true,
    silent: true,
  })) as { exceptionDetails?: unknown; result?: { value?: unknown } } | null;
  const state = response?.exceptionDetails ? undefined : response?.result?.value;
  return state === "visible" || state === "not_in_viewport" || state === "occluded" ? state : "unknown";
}

