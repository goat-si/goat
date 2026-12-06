// HTML5 draggable detection & CDP Input.dispatchDragEvent support for browser drag (Wave C).
// Supplements distance-interpolated pointer drag so HTML5 `draggable="true"` elements (Kanban cards,
// sortable lists) receive `dragEnter -> dragOver -> drop` events on the first attempt.
import type { AgentTabRef, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";

export interface DragPoint {
  readonly x: number;
  readonly y: number;
}

export interface Html5DragInfo {
  readonly text: string;
}

export type DragStepOutcome<TOutcome> = { readonly receipt: AutomationReceipt } | TOutcome;

const MAX_DRAG_TEXT_CHARS = 256;

/**
 * Checks whether the drag source at `point` is an HTML5 `draggable="true"` element using the
 * read-only, non-effecting `probeDraggable` port helper (never mutating `port.evaluate` or the
 * per-tab unknown-effect latch). Never throws or blocks normal pointer drags on slow pages.
 */
export async function detectHtml5DragSource(
  port: AutomationPort,
  tabRef: AgentTabRef,
  point: DragPoint,
  request: Record<string, unknown>,
  deadline: number,
): Promise<Html5DragInfo | null> {
  if (request["html5"] === false) return null;
  if (request["html5"] === true) {
    const explicit = typeof request["dragText"] === "string" ? request["dragText"].slice(0, MAX_DRAG_TEXT_CHARS) : "";
    return { text: explicit };
  }
  if (typeof port.probeDraggable !== "function") return null;
  try {
    const res = await port.probeDraggable(tabRef, point, { timeoutMs: 400, deadlineAt: deadline });
    if ("kind" in res || res.draggable !== true) return null;
    return { text: res.text.slice(0, MAX_DRAG_TEXT_CHARS) };
  } catch {
    return null;
  }
}

/**
 * Dispatches CDP HTML5 dragEnter -> dragOver -> drop sequence using only allowlisted text/plain
 * items, routing every step through `sendEffect` so unknown or refused outcomes propagate honestly.
 */
export async function dispatchHtml5DragEvents<TOutcome extends { readonly kind: string }>(
  first: DragPoint,
  last: DragPoint,
  info: Html5DragInfo,
  sendEffect: (
    method: string,
    params: Record<string, unknown>,
    suffix: string,
  ) => Promise<DragStepOutcome<TOutcome>>,
): Promise<TOutcome | null> {
  const data = {
    items: [{ mimeType: "text/plain", data: info.text, title: "" }],
    dragOperationsMask: 1,
  };
  const steps: ReadonlyArray<readonly [string, DragPoint, string]> = [
    ["dragEnter", first, "de"],
    ["dragOver", last, "do"],
    ["drop", last, "dp"],
  ];
  for (const [type, pt, suffix] of steps) {
    const step = await sendEffect("Input.dispatchDragEvent", { type, x: pt.x, y: pt.y, data }, suffix);
    if ("kind" in step) return step;
  }
  return null;
}
