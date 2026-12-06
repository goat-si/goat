// HTML5 draggable="true" & CDP Input.dispatchDragEvent parity for @goat2/browser-helper (B-P2).
// Probes draggable="true" side-effect-free (throwOnSideEffect: true) and supplements pointer drag
// with allowlisted text/plain dragEnter -> dragOver -> drop CDP events when needed.
import type { PageLike } from "./pageAdapter.ts";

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
  const expression = `(function(){const e=document.elementFromPoint(${rx},${ry});const d=e&&typeof e.closest==="function"?e.closest('[draggable="true"]'):null;if(!d)return{draggable:false,text:""};const sensitive=!!(d.querySelector&&d.querySelector('input[type="password"],input[autocomplete*="password"],input[autocomplete*="cc-"]'));return{draggable:true,text:sensitive?"":String(d.textContent||"").trim().slice(0,${MAX_DRAG_TEXT_CHARS})};})()`;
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

/** Dispatches allowlisted text/plain HTML5 dragEnter -> dragOver -> drop CDP events. */
export async function dispatchHtml5DragEvents(
  page: PageLike,
  first: DragPoint,
  last: DragPoint,
  info: Html5DragInfo,
): Promise<void> {
  if (typeof page.sendCdp !== "function") return;
  const data = {
    items: [{ mimeType: "text/plain", data: info.text, title: "" }],
    dragOperationsMask: 1,
  };
  await page.sendCdp("Input.dispatchDragEvent", { type: "dragEnter", x: first.x, y: first.y, data });
  await page.sendCdp("Input.dispatchDragEvent", { type: "dragOver", x: last.x, y: last.y, data });
  await page.sendCdp("Input.dispatchDragEvent", { type: "drop", x: last.x, y: last.y, data });
}
