// HTML5 draggable detection & CDP Input.setInterceptDrags / Input.dispatchDragEvent support for browser drag (Wave C / BT-E03a).
// Uses Chromium's Playwright-style drag interception (Input.setInterceptDrags -> Input.dragIntercepted ->
// dragEnter/dragOver/drop) so HTML5 `draggable="true"` elements fire real `dragstart`/`drop` while
// preserving jQuery Sortable / Excalidraw pointer drags untouched, and falls back to probeDraggable.
import type { AgentTabRef, AutomationPort, AutomationReceipt, CdpLease } from "../preview/automation/AutomationPort.ts";
import { parseTarget, receiptToOutcome, type ScreenTabOutcome, type ScreenTabTarget } from "./ScreenTabVerify.ts";

export interface DragPoint {
  readonly x: number;
  readonly y: number;
}

export interface Html5DragInfo {
  readonly text: string;
}

export type DragStepOutcome<TOutcome> = { readonly receipt: AutomationReceipt } | TOutcome;

const MAX_DRAG_TEXT_CHARS = 256;

/** Parses a drag endpoint: standard ScreenTabTarget OR a bare CSS `{ x, y }` point (BT-E06b). */
export function parseDragTarget(raw: unknown): ScreenTabTarget | null {
  const standard = parseTarget(raw);
  if (standard !== null) return standard;
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const keys = Object.keys(obj);
  if (
    keys.length === 2 &&
    keys.every((k) => k === "x" || k === "y") &&
    typeof obj["x"] === "number" &&
    Number.isFinite(obj["x"]) &&
    typeof obj["y"] === "number" &&
    Number.isFinite(obj["y"])
  ) {
    return { kind: "point", point: { x: obj["x"], y: obj["y"] } };
  }
  return null;
}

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
 * items at the drop point (the source is not a drop target), routing every step through `sendEffect` so unknown or refused outcomes propagate honestly.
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
    ["dragEnter", last, "de"],
    ["dragOver", last, "do"],
    ["drop", last, "dp"],
  ];
  for (const [type, pt, suffix] of steps) {
    const step = await sendEffect("Input.dispatchDragEvent", { type, x: pt.x, y: pt.y, data }, suffix);
    if ("kind" in step) return step;
  }
  return null;
}

/**
 * Runs a drag sequence over a CDP lease with Playwright-style `Input.setInterceptDrags` support.
 * When Chromium emits `Input.dragIntercepted` during pointer movement (real HTML5 `dragstart`),
 * switches to `dragEnter -> dragOver -> drop` with the intercepted sanitized DragData.
 * Chromium starts a drag only from moves that name the held button, so every move carries `button: "left"` and
 * `buttons: 1`. Otherwise preserves pointer drag (`mouseMoved -> mouseReleased`) untouched,
 * supplementing with `dispatchHtml5DragEvents` only when `html5Drag` was explicitly detected.
 */
export async function executeDragSequence(input: {
  readonly lease: CdpLease;
  readonly waypoints: ReadonlyArray<DragPoint>;
  readonly html5Drag: Html5DragInfo | null;
  readonly allowIntercept: boolean;
  readonly id: string;
  readonly stepId: (suffix: string) => string;
  readonly sendStep: (
    method: string,
    params: Record<string, unknown>,
    requestId: string,
  ) => Promise<{ readonly receipt: AutomationReceipt } | ScreenTabOutcome>;
  readonly noteEffect: (answer: Awaited<ReturnType<CdpLease["send"]>>) => { readonly receipt: AutomationReceipt } | ScreenTabOutcome;
}): Promise<ScreenTabOutcome> {
  const first = input.waypoints[0];
  const last = input.waypoints[input.waypoints.length - 1];
  if (!first || !last) return { kind: "refused", reason: "params_not_allowed" };

  const runBody = async (
    intercept: Parameters<NonNullable<CdpLease["withDragIntercept"]>>[0] extends (state: infer S) => unknown ? S | null : never,
  ): Promise<ScreenTabOutcome> => {
    const m0 = await input.sendStep("Input.dispatchMouseEvent", { type: "mouseMoved", x: first.x, y: first.y }, input.stepId("m0"));
    if ("kind" in m0) return m0;
    const p0 = await input.sendStep(
      "Input.dispatchMouseEvent",
      { type: "mousePressed", x: first.x, y: first.y, button: "left", buttons: 1, clickCount: 1 },
      input.stepId("p0"),
    );
    if ("kind" in p0) return p0;

    for (let idx = 1; idx < input.waypoints.length; idx += 1) {
      const wp = input.waypoints[idx];
      if (!wp) continue;
      const mid = await input.sendStep(
        "Input.dispatchMouseEvent",
        { type: "mouseMoved", x: wp.x, y: wp.y, button: "left", buttons: 1 },
        input.stepId(`i${idx}`),
      );
      if ("kind" in mid) return mid;
      if (intercept?.wasIntercepted()) break;
    }

    if (intercept?.wasIntercepted()) {
      const fallbackText = input.html5Drag?.text ?? "";
      const enter = input.noteEffect(await intercept.dispatchIntercepted("dragEnter", last.x, last.y, input.stepId("de"), fallbackText));
      if ("kind" in enter) return enter;
      const over = input.noteEffect(await intercept.dispatchIntercepted("dragOver", last.x, last.y, input.stepId("do"), fallbackText));
      if ("kind" in over) return over;
      const dropped = input.noteEffect(await intercept.dispatchIntercepted("drop", last.x, last.y, input.id, fallbackText));
      return "kind" in dropped ? dropped : receiptToOutcome(dropped.receipt);
    }

    let noDragTarget = false;
    if (input.html5Drag !== null) {
      if (typeof intercept?.dispatchSyntheticHtml5Drag === "function") {
        const answer = await intercept.dispatchSyntheticHtml5Drag(first, last, input.html5Drag.text, input.stepId("h5"));
        const h5 = input.noteEffect(answer);
        if ("kind" in h5) return h5;
        noDragTarget = !("kind" in answer) && answer.result["dropped"] === false;
      } else {
        const h5 = await dispatchHtml5DragEvents(first, last, input.html5Drag, (method, params, s) =>
          input.sendStep(method, params, input.stepId(s)),
        );
        if (h5 !== null) return h5;
      }
    }
    const rel = await input.sendStep(
      "Input.dispatchMouseEvent",
      { type: "mouseReleased", x: last.x, y: last.y, button: "left", clickCount: 1 },
      input.id,
    );
    if ("kind" in rel) return rel;
    // The mouse went out, but the page found nothing to drag from or drop on at those points: no drag event ran.
    const released = receiptToOutcome(rel.receipt);
    return noDragTarget && released.kind === "ok"
      ? { ...released, value: { _verification: { verdict: "suspected_noop", evidence: ["observed:no_drag_target"] } } }
      : released;
  };

  if (input.allowIntercept && typeof input.lease.withDragIntercept === "function") {
    return input.lease.withDragIntercept((state) => runBody(state));
  }
  return runBody(null);
}
