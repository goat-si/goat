// HTML5 draggable="true" & CDP Input.dispatchDragEvent parity for @goat2/browser-helper (B-P2).
// Probes draggable="true" side-effect-free (throwOnSideEffect: true) and supplements pointer drag
// with allowlisted text/plain dragEnter -> dragOver -> drop CDP events when needed.
import type { ScreenTabOutcome, ScreenTabTarget } from "./observation.ts";
import type { PageLike } from "./pageAdapter.ts";
import { dispatchedOk, refused } from "./tabActions.ts";

export interface DragPoint {
  readonly x: number;
  readonly y: number;
}

export interface Html5DragInfo {
  readonly text: string;
}

const MAX_DRAG_TEXT_CHARS = 256;
export const MAX_DRAG_POINTS = 64;

export function parsePointArray(raw: unknown): ReadonlyArray<DragPoint> | null {
  if (!Array.isArray(raw) || raw.length < 2 || raw.length > MAX_DRAG_POINTS) return null;
  const out: DragPoint[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object" || Array.isArray(item)) return null;
    const rec = item as Record<string, unknown>;
    const x = rec["x"];
    const y = rec["y"];
    if (typeof x !== "number" || !Number.isFinite(x) || typeof y !== "number" || !Number.isFinite(y)) {
      return null;
    }
    out.push({ x: Math.round(x), y: Math.round(y) });
  }
  return out;
}

/** Side-effect-free check for an HTML5 `draggable="true"` element at CSS point `point`. */
export async function detectHtml5DragSource(
  page: PageLike,
  point: DragPoint,
  request: Readonly<Record<string, unknown>>,
): Promise<Html5DragInfo | null> {
  if (request["html5"] === false) return null;
  if (request["html5"] === true) {
    const explicit = typeof request["dragText"] === "string" ? request["dragText"].slice(0, MAX_DRAG_TEXT_CHARS) : "";
    return { text: explicit };
  }
  if (typeof page.sendCdp !== "function") return null;
  const rx = Math.round(point.x);
  const ry = Math.round(point.y);
  const expression = `(function(){const e=document.elementFromPoint(${rx},${ry});const d=e&&typeof e.closest==="function"?e.closest('[draggable="true"]'):null;if(!d)return{draggable:false,text:""};const sel='input[type="password"],input[autocomplete*="password"],input[autocomplete*="cc-"]';const sensitive=!!((d.matches&&d.matches(sel))||(d.querySelector&&d.querySelector(sel)));return{draggable:true,text:sensitive?"":String(d.textContent||"").trim().slice(0,${MAX_DRAG_TEXT_CHARS})};})()`;
  try {
    const res = (await page.sendCdp("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: false,
      silent: true,
      throwOnSideEffect: true,
      timeout: 400,
    })) as { exceptionDetails?: unknown; result?: { value?: { draggable?: unknown; text?: unknown } } } | undefined;
    if (!res || res.exceptionDetails) return null;
    const val = res.result?.value;
    if (!val || typeof val !== "object" || val.draggable !== true) return null;
    return { text: typeof val.text === "string" ? val.text.slice(0, MAX_DRAG_TEXT_CHARS) : "" };
  } catch {
    return null;
  }
}

/**
 * Dispatches a single page-side synthetic HTML5 drag sequence (`dragstart -> dragenter -> dragover
 * -> drop -> dragend`) using a bounded text-only DataTransfer (no files, no text/uri-list, no
 * `.value`/`.innerHTML` reads, self-node + descendant sensitive-field blanking).
 */
export async function dispatchHtml5DragEvents(
  page: PageLike,
  first: DragPoint,
  last: DragPoint,
  info: Html5DragInfo,
): Promise<void> {
  if (typeof page.sendCdp !== "function") return;
  const payload = JSON.stringify({
    fx: Math.round(first.x),
    fy: Math.round(first.y),
    tx: Math.round(last.x),
    ty: Math.round(last.y),
    text: info.text.slice(0, MAX_DRAG_TEXT_CHARS),
  });
  const expression = `(function(cfg){
    var elFrom = document.elementFromPoint(cfg.fx, cfg.fy);
    var src = (elFrom && typeof elFrom.closest === "function" ? elFrom.closest('[draggable="true"]') : null) || elFrom;
    var dst = document.elementFromPoint(cfg.tx, cfg.ty);
    if (!src || !dst) return { ok: false };
    var sel = 'input[type="password"],input[autocomplete*="password"],input[autocomplete*="cc-"]';
    var isSensitive = function(n){ return !!(n && ((n.matches && n.matches(sel)) || (n.querySelector && n.querySelector(sel)))); };
    var safeText = isSensitive(src) ? "" : String(cfg.text || "").slice(0, 256);
    var store = Object.create(null);
    var types = [];
    var put = function(k, v){
      var key = String(k || "").trim().toLowerCase();
      if (!key || key === "files" || key === "text/uri-list") return;
      if (key === "text") key = "text/plain";
      if (!Object.prototype.hasOwnProperty.call(store, key)) {
        if (types.length >= 16) return;
        types.push(key);
      }
      store[key] = String(v == null ? "" : v).slice(0, 4096);
    };
    if (safeText) put("text/plain", safeText);
    var emptyFiles = Object.freeze([]);
    var dt = {
      dropEffect: "move",
      effectAllowed: "all",
      files: emptyFiles,
      items: emptyFiles,
      get types(){ return types.slice(); },
      setData: function(format, data){ put(format, data); },
      getData: function(format){
        var key = String(format || "").trim().toLowerCase();
        if (key === "text") key = "text/plain";
        if (key === "files" || key === "text/uri-list") return "";
        return Object.prototype.hasOwnProperty.call(store, key) ? store[key] : "";
      },
      clearData: function(format){
        if (format === undefined) { store = Object.create(null); types = []; return; }
        var key = String(format || "").trim().toLowerCase();
        if (key === "text") key = "text/plain";
        if (Object.prototype.hasOwnProperty.call(store, key)) {
          delete store[key];
          types = types.filter(function(t){ return t !== key; });
        }
      },
      setDragImage: function(){}
    };
    var mk = function(type, x, y, cancelable){
      var ev;
      try {
        ev = new DragEvent(type, { bubbles: true, cancelable: cancelable, composed: true, clientX: x, clientY: y });
      } catch (_) {
        ev = new Event(type, { bubbles: true, cancelable: cancelable, composed: true });
      }
      try { Object.defineProperty(ev, "dataTransfer", { value: dt, configurable: true }); } catch (_) {}
      return ev;
    };
    var startEv = mk("dragstart", cfg.fx, cfg.fy, true);
    var proceed = src.dispatchEvent(startEv);
    if (!proceed) return { ok: true, canceled: true };
    dst.dispatchEvent(mk("dragenter", cfg.tx, cfg.ty, true));
    dst.dispatchEvent(mk("dragover", cfg.tx, cfg.ty, true));
    dst.dispatchEvent(mk("drop", cfg.tx, cfg.ty, true));
    src.dispatchEvent(mk("dragend", cfg.tx, cfg.ty, false));
    return { ok: true };
  })(${payload})`;
  await page.sendCdp("Runtime.evaluate", {
    expression,
    awaitPromise: false,
    returnByValue: true,
    silent: true,
    userGesture: true,
  });
}

/** One drag: press at the first point, move through every point, release at the last. */
export async function executeDragOp(input: {
  readonly page: PageLike;
  readonly request: Readonly<Record<string, unknown>>;
  readonly requestId: string;
  readonly expired: () => boolean;
  readonly parseTarget: (raw: unknown) => ScreenTabTarget | null;
  readonly resolvePoint: (target: ScreenTabTarget, state: { effectStarted: boolean }) => Promise<DragPoint | ScreenTabOutcome>;
}): Promise<ScreenTabOutcome> {
  const { page, request, requestId, expired } = input;
  const rawSteps = request["steps"];
  if (rawSteps !== undefined && !(typeof rawSteps === "number" && Number.isSafeInteger(rawSteps) && rawSteps >= 1 && rawSteps <= MAX_DRAG_POINTS)) {
    return refused("params_not_allowed");
  }
  const steps = typeof rawSteps === "number" ? rawSteps : undefined;
  const explicitPath = request["path"] === undefined ? undefined : parsePointArray(request["path"]);
  if (request["path"] !== undefined && !explicitPath) return refused("params_not_allowed");
  const state = { effectStarted: false };
  const fail = (reason: string): ScreenTabOutcome => (state.effectStarted ? { kind: "unknown", reason: "lost_channel" } : refused(reason));
  let points: ReadonlyArray<DragPoint>;
  if (explicitPath) {
    points = explicitPath;
  } else {
    const from = input.parseTarget(request["from"]);
    const to = input.parseTarget(request["to"]);
    if (!from || !to) return refused("params_not_allowed");
    const start = await input.resolvePoint(from, state);
    if ("kind" in start) return start;
    if (expired()) return fail("expired");
    const end = await input.resolvePoint(to, state);
    if ("kind" in end) return end;
    points = [start, end];
  }
  const first = points[0];
  const last = points[points.length - 1];
  if (!first || !last) return refused("params_not_allowed");
  if (expired()) return fail("expired");
  const html5Drag = await detectHtml5DragSource(page, first, request);
  if (expired()) return fail("expired");
  state.effectStarted = true;
  try {
    if (typeof page.mouseDragPath === "function" && (explicitPath !== undefined || steps !== undefined)) {
      const done = await page.mouseDragPath(points, { steps: steps ?? (points.length > 2 ? 1 : 4), shouldStop: expired });
      if (done === "stopped") return fail("expired");
    } else if (points.length > 2) {
      for (let idx = 0; idx < points.length - 1; idx += 1) {
        if (idx > 0 && expired()) return fail("expired");
        const segFrom = points[idx];
        const segTo = points[idx + 1];
        if (segFrom && segTo) await page.mouseDrag(segFrom, segTo);
      }
    } else {
      await page.mouseDrag(first, last);
    }
    if (html5Drag !== null) {
      if (expired()) return fail("expired");
      await dispatchHtml5DragEvents(page, first, last, html5Drag);
    }
    return dispatchedOk(requestId);
  } catch {
    return { kind: "unknown", reason: "lost_channel" };
  }
}

