// Browser tab operations for ScreenRelay.ts (Wave A-2 + Wave 2 parity S2-01..S2-08 & S2-19).
// Interactive input ops run over AutomationPort's closed CDP lease; DOM/capture/tab-management/secret ops
// run through AutomationPort's typed methods (CaptureRedaction + DeliverySession).
import type {
  AgentTabRef,
  AutomationPort,
  AutomationReceipt,
  CdpLease,
  CdpProjected,
} from "../preview/automation/AutomationPort.ts";
import type { ObservedElement } from "../preview/automation/Observation.ts";
import { detectHtml5DragSource, executeDragSequence, parseDragTarget } from "./ScreenTabDrag.ts";
import {
  serveFetchOp,
  serveFillCardOp,
  serveFillLoginOp,
  serveFillSecretOp,
  serveHumanInputOp,
  serveHumanReleaseControlOp,
  serveHumanTakeControlOp,
  serveLiveFrameOp,
  serveReadPageOp,
  serveScreenshotOp,
  serveTablessOp,
} from "./ScreenTabExtras.ts";
import {
  attachVerification,
  captureActionSnapshot,
  checkCondition,
  classifyBrowserActionOutcome,
  finalizeDialogGuardedInputOutcome,
  findByRoleSelector,
  findElementForTarget,
  hasPendingDialogBefore,
  isRefusal,
  parseCondition,
  parseRoleSelector,
  parseTarget,
  receiptToOutcome,
  refused,
  resolveTargetNode,
  toCssPoint,
  type ScreenTabOutcome,
  type ScreenTabTarget,
} from "./ScreenTabVerify.ts";

export type { ScreenTabOutcome };
export { serveTablessOp };

export const EFFECTING_OPS: ReadonlySet<string> = new Set([
  "open",
  "close",
  "navigate",
  "history",
  "reload",
  "claim",
  "keep",
  "click",
  "hover",
  "type_text",
  "press_key",
  "scroll",
  "set_value",
  "drag",
  "select_text",
  "select",
  "dialog",
  "upload",
  "evaluate",
  "fill_secret",
  "fill_login",
  "fill_card",
]);

export const READ_OPS: ReadonlySet<string> = new Set([
  "observe",
  "logs",
  "receipt",
  "screenshot",
  "live_frame",
  "human_take_control",
  "human_release_control",
  "human_input",
  "verify_state",
  "list_tabs",
  "select_tab",
  "status",
  "read_page",
  "wait_for",
  "fetch",
]);

export const KNOWN_OPS: ReadonlySet<string> = new Set([...EFFECTING_OPS, ...READ_OPS]);

const MAX_SELECT_VALUES = 64;
const DEFAULT_WAIT_FOR_TIMEOUT_MS = 15_000;
const SCROLL_WHEEL_TIMEOUT_MS = 1_500;
// A wheel scroll can animate for a few hundred ms after Chromium acks it (smooth scrolling on macOS), and a wheel
// over an inner container moves the container, not the window. The handler reads both until they stop moving before
// it decides the wheel did nothing; an early read made the scrollBy fallback stack on top of the wheel.
const SCROLL_SETTLE_POLL_MS = 40;
const SCROLL_SETTLE_IDLE_MS = 300;
const SCROLL_SETTLE_STABLE_MS = 120;
const SCROLL_SETTLE_MAX_MS = 1_500;
const DEFAULT_DRAG_MIN_STEPS = 8;
const DEFAULT_DRAG_MAX_STEPS = 24;
const DEFAULT_DRAG_STEP_SPACING_PX = 12;
const MAX_DRAG_POINTS = 64;

interface ScrollFallbackPort {
  scrollAtPoint?(
    ref: AgentTabRef,
    input: { readonly x: number; readonly y: number; readonly deltaX: number; readonly deltaY: number },
  ): Promise<{ readonly scrolled: boolean } | { readonly kind: "refused"; readonly reason: string }>;
  scrollOffsetsAtPoint?(
    ref: AgentTabRef,
    point: { readonly x: number; readonly y: number },
  ): Promise<{ readonly left: number; readonly top: number } | { readonly kind: "refused"; readonly reason: string }>;
}

/** Polls scroll offsets until they stop changing; true when anything moved from `start`. */
async function waitForScrollToSettle(read: () => Promise<string>, start: string, budgetMs: number): Promise<boolean> {
  const startedAt = Date.now();
  let last = start;
  let lastChangeAt = startedAt;
  let moved = false;
  while (Date.now() - startedAt < budgetMs) {
    await new Promise((resolve) => setTimeout(resolve, SCROLL_SETTLE_POLL_MS));
    const current = await read();
    const at = Date.now();
    if (current !== last) {
      last = current;
      lastChangeAt = at;
      moved = true;
      continue;
    }
    if (!moved && at - startedAt >= SCROLL_SETTLE_IDLE_MS) break;
    if (moved && at - lastChangeAt >= SCROLL_SETTLE_STABLE_MS) break;
  }
  return moved;
}

function parsePointArray(raw: unknown): ReadonlyArray<{ readonly x: number; readonly y: number }> | null {
  if (!Array.isArray(raw) || raw.length < 2 || raw.length > MAX_DRAG_POINTS) return null;
  const out: Array<{ readonly x: number; readonly y: number }> = [];
  for (const item of raw) {
    if (typeof item !== "object" || item === null) return null;
    const rec = item as Record<string, unknown>;
    if (typeof rec["x"] !== "number" || !Number.isFinite(rec["x"]) || typeof rec["y"] !== "number" || !Number.isFinite(rec["y"])) {
      return null;
    }
    out.push({ x: rec["x"], y: rec["y"] });
  }
  return out;
}

function interpolateDragSegment(
  start: { readonly x: number; readonly y: number },
  end: { readonly x: number; readonly y: number },
  requestedSteps: number | undefined,
): Array<{ readonly x: number; readonly y: number }> {
  const dist = Math.hypot(end.x - start.x, end.y - start.y);
  const count =
    requestedSteps ??
    Math.max(DEFAULT_DRAG_MIN_STEPS, Math.min(DEFAULT_DRAG_MAX_STEPS, Math.ceil(dist / DEFAULT_DRAG_STEP_SPACING_PX)));
  const out: Array<{ readonly x: number; readonly y: number }> = [start];
  for (let step = 1; step <= count; step += 1) {
    const frac = step / count;
    out.push({ x: Math.round(start.x + (end.x - start.x) * frac), y: Math.round(start.y + (end.y - start.y) * frac) });
  }
  return out;
}

async function raceWithTimeout<T>(promise: Promise<T>, timeoutMs: number): Promise<{ readonly timedOut: false; readonly value: T } | { readonly timedOut: true }> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      promise.then((value) => ({ timedOut: false as const, value })),
      new Promise<{ readonly timedOut: true }>((resolve) => {
        timer = setTimeout(() => resolve({ timedOut: true }), Math.max(1, timeoutMs));
      }),
    ]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

const MODIFIER_BITS: Readonly<Record<string, number>> = {
  alt: 1,
  ctrl: 2,
  meta: 4,
  shift: 8,
};

const NAMED_KEYS: Readonly<Record<string, { readonly key: string; readonly code: string; readonly vk: number; readonly text?: string }>> = {
  Enter: { key: "Enter", code: "Enter", vk: 13, text: "\r" },
  Tab: { key: "Tab", code: "Tab", vk: 9 },
  Escape: { key: "Escape", code: "Escape", vk: 27 },
  Esc: { key: "Escape", code: "Escape", vk: 27 },
  Backspace: { key: "Backspace", code: "Backspace", vk: 8 },
  Delete: { key: "Delete", code: "Delete", vk: 46 },
  Insert: { key: "Insert", code: "Insert", vk: 45 },
  Space: { key: " ", code: "Space", vk: 32, text: " " },
  " ": { key: " ", code: "Space", vk: 32, text: " " },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", vk: 38 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", vk: 40 },
  ArrowLeft: { key: "ArrowLeft", code: "ArrowLeft", vk: 37 },
  ArrowRight: { key: "ArrowRight", code: "ArrowRight", vk: 39 },
  Home: { key: "Home", code: "Home", vk: 36 },
  End: { key: "End", code: "End", vk: 35 },
  PageUp: { key: "PageUp", code: "PageUp", vk: 33 },
  PageDown: { key: "PageDown", code: "PageDown", vk: 34 },
};

/** Derives a valid ledger sub-requestId from the host's `<epoch>.<client>:<seq>` without exceeding 95 client chars. */
function stepRequestId(baseId: string, step: string): string {
  const dot = baseId.indexOf(".");
  const colon = baseId.lastIndexOf(":");
  if (dot <= 0 || colon <= dot) return baseId;
  const epoch = baseId.slice(0, dot);
  const client = baseId.slice(dot + 1, colon);
  const seq = baseId.slice(colon + 1);
  const suffix = `-${step}`;
  const trimmed = client.length + suffix.length <= 95 ? client : client.slice(0, 95 - suffix.length);
  return `${epoch}.${trimmed}${suffix}:${seq}`;
}

function parseModifiers(raw: unknown): number | null {
  if (raw === undefined) return 0;
  if (!Array.isArray(raw)) return null;
  let mask = 0;
  for (const item of raw) {
    if (typeof item !== "string" || !(item in MODIFIER_BITS)) return null;
    mask |= MODIFIER_BITS[item] ?? 0;
  }
  return mask;
}

function quadCenter(quad: unknown): { readonly x: number; readonly y: number } | null {
  if (!Array.isArray(quad) || quad.length < 8) return null;
  const nums = quad.slice(0, 8);
  if (!nums.every((n): n is number => typeof n === "number" && Number.isFinite(n))) return null;
  const x = ((nums[0] ?? 0) + (nums[2] ?? 0) + (nums[4] ?? 0) + (nums[6] ?? 0)) / 4;
  const y = ((nums[1] ?? 0) + (nums[3] ?? 0) + (nums[5] ?? 0) + (nums[7] ?? 0)) / 4;
  return { x: Math.round(x), y: Math.round(y) };
}

interface StepState {
  effectStarted: boolean;
  readonly deadline: number;
  readonly now: () => number;
}

const failStep = (state: StepState, reason: string): ScreenTabOutcome =>
  state.effectStarted ? { kind: "unknown", reason: "lost_channel" } : refused(reason);

async function resolveTargetNodeWithTimeout(
  port: AutomationPort,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
  timeoutMs: number | undefined,
  deadline: number,
  now: () => number,
): Promise<{ readonly backendNodeId: number; readonly frameId?: string } | ScreenTabOutcome> {
  if (target.kind === "point" || timeoutMs === undefined || timeoutMs <= 0) {
    return resolveTargetNode(port, tabRef, target);
  }
  const waitBudget = Math.min(timeoutMs, Math.max(0, deadline - now()));
  const until = now() + waitBudget;
  const maxPolls = Math.ceil(waitBudget / 100) + 2;
  let polls = 0;
  while (true) {
    if (now() >= deadline) return refused("expired");
    const found = await resolveTargetNode(port, tabRef, target);
    if (!("kind" in found) || found.kind !== "refused" || found.reason !== "field_mismatch") return found;
    polls += 1;
    const left = Math.min(until, deadline) - now();
    if (left <= 0 || polls >= maxPolls) return found;
    await new Promise((resolve) => setTimeout(resolve, Math.min(100, left)));
  }
}

async function resolveObservedElementForChecked(
  port: AutomationPort,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
  timeoutMs: number | undefined,
  deadline: number,
  now: () => number,
): Promise<{ readonly element: ObservedElement | null } | ScreenTabOutcome> {
  const waitBudget = timeoutMs !== undefined && timeoutMs > 0 ? Math.min(timeoutMs, Math.max(0, deadline - now())) : 0;
  const until = now() + waitBudget;
  const maxPolls = waitBudget > 0 ? Math.ceil(waitBudget / 100) + 2 : 1;
  let polls = 0;
  while (true) {
    if (now() >= deadline) return refused("expired");
    const obs = await port.observe(tabRef);
    if (isRefusal(obs)) return refused(obs.reason);
    let element: ObservedElement | null = null;
    if (target.kind === "selector") {
      const roleQuery = parseRoleSelector(target.selector);
      if (roleQuery) {
        element = findByRoleSelector(obs, roleQuery);
      } else {
        const queried = await port.querySelector(tabRef, target.selector);
        if (isRefusal(queried)) return refused(queried.reason);
        element = findElementForTarget(port, tabRef, obs, target, queried.backendNodeId);
      }
    } else {
      element = findElementForTarget(port, tabRef, obs, target, null);
    }
    if (element !== null) return { element };
    polls += 1;
    const left = Math.min(until, deadline) - now();
    if (left <= 0 || polls >= maxPolls) return { element: null };
    await new Promise((resolve) => setTimeout(resolve, Math.min(100, left)));
  }
}

async function resolveTargetPoint(
  port: AutomationPort,
  lease: CdpLease,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
  scrollStepId: string,
  state: StepState,
  preResolvedNode?: { readonly backendNodeId: number; readonly frameId?: string },
): Promise<{ readonly x: number; readonly y: number; readonly backendNodeId?: number; readonly frameId?: string } | ScreenTabOutcome> {
  if (target.kind === "point") return toCssPoint(port, tabRef, target.point);
  const node = preResolvedNode ?? (await resolveTargetNode(port, tabRef, target));
  if ("kind" in node) return state.effectStarted ? { kind: "unknown", reason: "lost_channel" } : node;
  const nodeTarget = {
    backendNodeId: node.backendNodeId,
    ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
  };
  const scrolled = await sendEffectStep(lease, "DOM.scrollIntoViewIfNeeded", nodeTarget, scrollStepId, state);
  if ("kind" in scrolled) return scrolled;
  if (state.now() >= state.deadline) return failStep(state, "expired");
  const quadsRes = await lease.send("DOM.getContentQuads", nodeTarget);
  if (!isRefusal(quadsRes)) {
    const quads = quadsRes.result["quads"];
    if (Array.isArray(quads) && quads.length > 0) {
      const center = quadCenter(quads[0]);
      if (center) return { ...center, ...nodeTarget };
    }
  }
  if (state.now() >= state.deadline) return failStep(state, "expired");
  const boxRes = await lease.send("DOM.getBoxModel", nodeTarget);
  if (isRefusal(boxRes)) return failStep(state, boxRes.reason);
  const model = boxRes.result["model"] as Record<string, CdpProjected> | undefined;
  const center = quadCenter(model?.["content"]);
  return center ? { ...center, ...nodeTarget } : failStep(state, "unavailable");
}

async function sendEffectStep(
  lease: CdpLease,
  method: string,
  params: Record<string, unknown>,
  requestId: string,
  state: StepState,
): Promise<{ readonly receipt: AutomationReceipt } | ScreenTabOutcome> {
  if (state.now() >= state.deadline) return failStep(state, "expired");
  const answer = await lease.send(method, params, requestId);
  if (isRefusal(answer)) return failStep(state, answer.reason);
  if (!answer.receipt) return failStep(state, "unavailable");
  if (answer.receipt.kind === "dispatched") {
    state.effectStarted = true;
    return { receipt: answer.receipt };
  }
  if (answer.receipt.kind === "unknown") {
    state.effectStarted = true;
    return receiptToOutcome(answer.receipt);
  }
  return failStep(state, answer.receipt.reason);
}

function keyDescriptor(rawKey: string, modifiers: number): { readonly key: string; readonly code?: string; readonly vk?: number; readonly text?: string } {
  const named = NAMED_KEYS[rawKey];
  if (named) {
    return {
      key: named.key,
      code: named.code,
      vk: named.vk,
      ...(named.text !== undefined && (modifiers & 6) === 0 ? { text: named.text } : {}),
    };
  }
  if (/^F([1-9]|1[0-2])$/.test(rawKey)) {
    const num = Number(rawKey.slice(1));
    return { key: rawKey, code: rawKey, vk: 111 + num };
  }
  if (rawKey.length === 1) {
    const upper = rawKey.toUpperCase();
    const charCode = upper.charCodeAt(0);
    const code =
      upper >= "A" && upper <= "Z"
        ? `Key${upper}`
        : rawKey >= "0" && rawKey <= "9"
          ? `Digit${rawKey}`
          : undefined;
    return {
      key: rawKey,
      ...(code !== undefined ? { code } : {}),
      vk: charCode,
      ...((modifiers & 6) === 0 ? { text: rawKey } : {}),
    };
  }
  return { key: rawKey };
}

async function withLease(
  port: AutomationPort,
  tabRef: AgentTabRef,
  work: (lease: CdpLease) => Promise<ScreenTabOutcome>,
): Promise<ScreenTabOutcome> {
  const lease = await port.cdp(tabRef);
  if (isRefusal(lease)) return refused(lease.reason);
  try {
    return await work(lease);
  } finally {
    lease.end();
  }
}

async function clickAt(
  lease: CdpLease,
  point: { readonly x: number; readonly y: number },
  opts: { readonly button: "left" | "right"; readonly count: number; readonly modifiers: number; readonly id: string; readonly stepPrefix?: string },
  state: StepState,
): Promise<ScreenTabOutcome> {
  const prefix = opts.stepPrefix ?? "";
  const move = await sendEffectStep(
    lease,
    "Input.dispatchMouseEvent",
    { type: "mouseMoved", x: point.x, y: point.y, modifiers: opts.modifiers },
    stepRequestId(opts.id, `${prefix}m`),
    state,
  );
  if ("kind" in move) return move;
  let primaryReceipt: AutomationReceipt | undefined;
  for (let clickIndex = 1; clickIndex <= opts.count; clickIndex += 1) {
    const pressId = prefix === "" && clickIndex === 1 ? opts.id : stepRequestId(opts.id, `${prefix}p${clickIndex}`);
    const pressed = await sendEffectStep(
      lease,
      "Input.dispatchMouseEvent",
      { type: "mousePressed", x: point.x, y: point.y, button: opts.button, clickCount: clickIndex, modifiers: opts.modifiers },
      pressId,
      state,
    );
    if ("kind" in pressed) return pressed;
    if (clickIndex === 1) primaryReceipt = pressed.receipt;
    const released = await sendEffectStep(
      lease,
      "Input.dispatchMouseEvent",
      { type: "mouseReleased", x: point.x, y: point.y, button: opts.button, clickCount: clickIndex, modifiers: opts.modifiers },
      stepRequestId(opts.id, `${prefix}r${clickIndex}`),
      state,
    );
    if ("kind" in released) return released;
  }
  return primaryReceipt ? receiptToOutcome(primaryReceipt) : failStep(state, "unavailable");
}

function verifyTargetOpts(
  node: { readonly backendNodeId?: number; readonly frameId?: string } | undefined,
  deadline: number,
  now: () => number,
) {
  return {
    ...(node?.backendNodeId !== undefined ? { targetBackendNodeId: node.backendNodeId } : {}),
    ...(node?.frameId !== undefined ? { targetFrameId: node.frameId } : {}),
    deadline,
    now,
  };
}

/** Serves per-tab operations beyond the original core relay ops. */
export async function serveExtendedTabOp(input: {
  readonly port: AutomationPort;
  readonly op: string;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
  readonly now: () => number;
  readonly maxReplyBytes: number;
}): Promise<ScreenTabOutcome> {
  const { port, op, id, tabRef, request, deadline, now, maxReplyBytes } = input;
  const newSteps = (): StepState => ({ effectStarted: false, deadline, now });
  switch (op) {
    case "click": {
      const target = parseTarget(request["target"]);
      const button = request["button"] ?? "left";
      const count = request["count"] ?? 1;
      const modifiers = parseModifiers(request["modifiers"]);
      const checked = request["checked"];
      const timeoutMs = request["timeoutMs"];
      if (
        !target ||
        (button !== "left" && button !== "right") ||
        !Number.isSafeInteger(count) ||
        (count as number) < 1 ||
        (count as number) > 3 ||
        modifiers === null ||
        (checked !== undefined && typeof checked !== "boolean") ||
        (timeoutMs !== undefined && (!Number.isSafeInteger(timeoutMs) || (timeoutMs as number) < 0))
      ) {
        return refused("params_not_allowed");
      }
      const waitMs = typeof timeoutMs === "number" ? timeoutMs : undefined;
      let preResolvedNode: { readonly backendNodeId: number; readonly frameId?: string } | undefined;
      if (typeof checked === "boolean") {
        const obsEl = await resolveObservedElementForChecked(port, tabRef, target, waitMs, deadline, now);
        if ("kind" in obsEl) return obsEl;
        if (obsEl.element) {
          const currentChecked = obsEl.element.field?.checked ?? obsEl.element.states?.includes("checked") ?? false;
          if (currentChecked === checked) {
            return {
              kind: "ok",
              value: {
                pressed: false,
                checked: currentChecked,
                _verification: { verdict: "confirmed", evidence: ["observed:already_in_state"] },
              },
            };
          }
          preResolvedNode = { backendNodeId: obsEl.element.backendNodeId, frameId: obsEl.element.frameId };
        }
      }
      if (preResolvedNode === undefined && target.kind !== "point" && waitMs !== undefined && waitMs > 0) {
        const resolved = await resolveTargetNodeWithTimeout(port, tabRef, target, waitMs, deadline, now);
        if ("kind" in resolved) return resolved;
        preResolvedNode = resolved;
      }
      const verifyTarget = preResolvedNode ?? (target.kind === "ref" ? target.elementRef : undefined);
      const hadDialogBefore = await hasPendingDialogBefore(port, tabRef);
      const before = hadDialogBefore ? null : await captureActionSnapshot(port, tabRef, verifyTargetOpts(verifyTarget, deadline, now));
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "s0"), steps, preResolvedNode);
        if ("kind" in pt) return pt;
        return clickAt(lease, pt, { button, count: count as number, modifiers, id }, steps);
      });
      return finalizeDialogGuardedInputOutcome({ port, tabRef, op: "click", outcome, hadDialogBefore, before, verifyOpts: verifyTargetOpts(verifyTarget, deadline, now) });
    }
    case "hover": {
      const target = parseTarget(request["target"]);
      const timeoutMs = request["timeoutMs"];
      if (!target || (timeoutMs !== undefined && (!Number.isSafeInteger(timeoutMs) || (timeoutMs as number) < 0))) {
        return refused("params_not_allowed");
      }
      const waitMs = typeof timeoutMs === "number" ? timeoutMs : undefined;
      let preResolvedNode: { readonly backendNodeId: number; readonly frameId?: string } | undefined;
      if (target.kind !== "point" && waitMs !== undefined && waitMs > 0) {
        const resolved = await resolveTargetNodeWithTimeout(port, tabRef, target, waitMs, deadline, now);
        if ("kind" in resolved) return resolved;
        preResolvedNode = resolved;
      }
      const verifyTarget = preResolvedNode ?? (target.kind === "ref" ? target.elementRef : undefined);
      const before = await captureActionSnapshot(port, tabRef, verifyTargetOpts(verifyTarget, deadline, now));
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "s0"), steps, preResolvedNode);
        if ("kind" in pt) return pt;
        const moved = await sendEffectStep(lease, "Input.dispatchMouseEvent", { type: "mouseMoved", x: pt.x, y: pt.y }, id, steps);
        return "kind" in moved ? moved : receiptToOutcome(moved.receipt);
      });
      if (outcome.kind !== "ok" || !before) return outcome;
      const after = await captureActionSnapshot(port, tabRef, verifyTargetOpts(verifyTarget, deadline, now));
      return attachVerification(outcome, classifyBrowserActionOutcome("hover", before, after));
    }
    case "type_text": {
      const text = request["text"];
      if (typeof text !== "string") return refused("params_not_allowed");
      const rawTarget = request["target"];
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (rawTarget !== undefined && !target) return refused("params_not_allowed");
      const verifyTarget = target?.kind === "ref" ? target.elementRef : undefined;
      const hadDialogBefore = await hasPendingDialogBefore(port, tabRef);
      const before = hadDialogBefore ? null : await captureActionSnapshot(port, tabRef, verifyTargetOpts(verifyTarget, deadline, now));
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        if (target) {
          const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "c0"), steps);
          if ("kind" in pt) return pt;
          const clicked = await clickAt(lease, pt, { button: "left", count: 1, modifiers: 0, id, stepPrefix: "c" }, steps);
          if (clicked.kind !== "ok") return clicked;
        }
        const inserted = await sendEffectStep(lease, "Input.insertText", { text }, id, steps);
        return "kind" in inserted ? inserted : receiptToOutcome(inserted.receipt);
      });
      return finalizeDialogGuardedInputOutcome({ port, tabRef, op: "type_text", outcome, hadDialogBefore, before, verifyOpts: verifyTargetOpts(verifyTarget, deadline, now) });
    }
    case "press_key": {
      const key = request["key"];
      const modifiers = parseModifiers(request["modifiers"]);
      const rawTarget = request["target"];
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (typeof key !== "string" || key.length === 0 || key.length > 64 || modifiers === null || (rawTarget !== undefined && !target)) {
        return refused("params_not_allowed");
      }
      const targetNodeForVerify = target?.kind === "ref" ? target.elementRef.backendNodeId : undefined;
      const hadDialogBefore = await hasPendingDialogBefore(port, tabRef);
      const before = hadDialogBefore ? null : await captureActionSnapshot(port, tabRef, { ...(targetNodeForVerify !== undefined ? { targetBackendNodeId: targetNodeForVerify } : {}), deadline, now });
      const desc = keyDescriptor(key, modifiers);
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        if (target) {
          const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "c0"), steps);
          if ("kind" in pt) return pt;
          const clicked = await clickAt(lease, pt, { button: "left", count: 1, modifiers: 0, id, stepPrefix: "c" }, steps);
          if (clicked.kind !== "ok") return clicked;
        }
        const downParams: Record<string, unknown> = {
          type: "keyDown",
          key: desc.key,
          modifiers,
          ...(desc.code !== undefined ? { code: desc.code } : {}),
          ...(desc.vk !== undefined ? { windowsVirtualKeyCode: desc.vk, nativeVirtualKeyCode: desc.vk } : {}),
          ...(desc.text !== undefined ? { text: desc.text, unmodifiedText: desc.text } : {}),
        };
        const down = await sendEffectStep(lease, "Input.dispatchKeyEvent", downParams, id, steps);
        if ("kind" in down) return down;
        const upParams: Record<string, unknown> = {
          type: "keyUp",
          key: desc.key,
          modifiers,
          ...(desc.code !== undefined ? { code: desc.code } : {}),
          ...(desc.vk !== undefined ? { windowsVirtualKeyCode: desc.vk, nativeVirtualKeyCode: desc.vk } : {}),
        };
        const up = await sendEffectStep(lease, "Input.dispatchKeyEvent", upParams, stepRequestId(id, "up"), steps);
        if ("kind" in up) return up;
        return receiptToOutcome(down.receipt);
      });
      return finalizeDialogGuardedInputOutcome({ port, tabRef, op: "press_key", outcome, hadDialogBefore, before, verifyOpts: { ...(targetNodeForVerify !== undefined ? { targetBackendNodeId: targetNodeForVerify } : {}), deadline, now } });
    }
    case "scroll": {
      const deltaX = request["deltaX"] ?? 0;
      const deltaY = request["deltaY"] ?? 0;
      const rawTarget = request["target"];
      const rawX = request["x"];
      const rawY = request["y"];
      const hasCoords = rawX !== undefined || rawY !== undefined;
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (
        (rawTarget !== undefined && !target) ||
        (hasCoords && (typeof rawX !== "number" || !Number.isFinite(rawX) || typeof rawY !== "number" || !Number.isFinite(rawY))) ||
        typeof deltaX !== "number" ||
        !Number.isFinite(deltaX) ||
        typeof deltaY !== "number" ||
        !Number.isFinite(deltaY)
      ) {
        return refused("params_not_allowed");
      }
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        const before = await captureActionSnapshot(port, tabRef, { lease, readScroll: true, deadline, now });
        let point: { readonly x: number; readonly y: number } = { x: 100, y: 100 };
        if (target) {
          const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "s0"), steps);
          if ("kind" in pt) return pt;
          point = pt;
        } else if (typeof rawX === "number" && typeof rawY === "number") {
          point = toCssPoint(port, tabRef, { x: rawX, y: rawY });
        } else {
          const metrics = await lease.send("Page.getLayoutMetrics", {});
          if (!isRefusal(metrics)) {
            const vp = (metrics.result["cssLayoutViewport"] ?? metrics.result["layoutViewport"]) as Record<string, CdpProjected> | undefined;
            const w = typeof vp?.["clientWidth"] === "number" ? vp["clientWidth"] : 200;
            const h = typeof vp?.["clientHeight"] === "number" ? vp["clientHeight"] : 200;
            point = { x: Math.round(w / 2), y: Math.round(h / 2) };
          }
        }
        const wheelBudget = Math.min(SCROLL_WHEEL_TIMEOUT_MS, Math.max(50, deadline - now()));
        const scrollFallbackPort = port as AutomationPort & ScrollFallbackPort;
        const readOffsets = async (): Promise<string> => {
          const metrics = await lease.send("Page.getLayoutMetrics", {});
          let windowOffsets = "";
          if (!isRefusal(metrics)) {
            const vp = (metrics.result["cssLayoutViewport"] ?? metrics.result["layoutViewport"]) as Record<string, CdpProjected> | undefined;
            windowOffsets = `${String(vp?.["pageX"])},${String(vp?.["pageY"])}`;
          }
          let innerOffsets = "";
          if (typeof scrollFallbackPort.scrollOffsetsAtPoint === "function") {
            const inner = await scrollFallbackPort.scrollOffsetsAtPoint(tabRef, point);
            if (!("kind" in inner)) innerOffsets = `${inner.left},${inner.top}`;
          }
          return `${windowOffsets}|${innerOffsets}`;
        };
        const offsetsBefore = deltaX !== 0 || deltaY !== 0 ? await readOffsets() : "";
        const raced = await raceWithTimeout(
          sendEffectStep(
            lease,
            "Input.dispatchMouseEvent",
            { type: "mouseWheel", x: point.x, y: point.y, deltaX, deltaY },
            id,
            steps,
          ),
          wheelBudget,
        );
        let outcome: ScreenTabOutcome;
        let usedFallback = false;
        let wheelMoved = false;
        if (raced.timedOut) {
          if (typeof scrollFallbackPort.scrollAtPoint === "function") {
            const fb = await scrollFallbackPort.scrollAtPoint(tabRef, { x: point.x, y: point.y, deltaX, deltaY });
            if ("kind" in fb) return refused(fb.reason);
            usedFallback = true;
            outcome = { kind: "ok", value: { ok: true, fallback: "scrollBy" } };
          } else {
            return { kind: "unknown", reason: "lost_channel" };
          }
        } else {
          const wheel = raced.value;
          outcome = "kind" in wheel ? wheel : receiptToOutcome(wheel.receipt);
          if (outcome.kind === "ok" && (deltaX !== 0 || deltaY !== 0)) {
            const settleBudget = Math.min(SCROLL_SETTLE_MAX_MS, Math.max(0, deadline - now()));
            wheelMoved = await waitForScrollToSettle(readOffsets, offsetsBefore, settleBudget);
          }
        }
        if (outcome.kind !== "ok" || !before) return outcome;
        let after = await captureActionSnapshot(port, tabRef, { lease, readScroll: true, deadline, now });
        const moved =
          after != null &&
          before.scrollX !== undefined && before.scrollY !== undefined &&
          after.scrollX !== undefined && after.scrollY !== undefined &&
          (after.scrollX !== before.scrollX || after.scrollY !== before.scrollY);
        if (!usedFallback && !wheelMoved && !moved && (deltaX !== 0 || deltaY !== 0) && typeof scrollFallbackPort.scrollAtPoint === "function") {
          const fb = await scrollFallbackPort.scrollAtPoint(tabRef, { x: point.x, y: point.y, deltaX, deltaY });
          if (!("kind" in fb)) after = await captureActionSnapshot(port, tabRef, { lease, readScroll: true, deadline, now });
        }
        return attachVerification(outcome, classifyBrowserActionOutcome("scroll", before, after));
      });
    }
    case "set_value": {
      const target = parseTarget(request["target"]);
      const text = request["text"];
      if (!target || typeof text !== "string") return refused("params_not_allowed");
      const verifyTarget = target.kind === "ref" ? target.elementRef : undefined;
      const hadDialogBefore = await hasPendingDialogBefore(port, tabRef);
      const before = hadDialogBefore ? null : await captureActionSnapshot(port, tabRef, verifyTargetOpts(verifyTarget, deadline, now));
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "c0"), steps);
        if ("kind" in pt) return pt;
        const clicked = await clickAt(lease, pt, { button: "left", count: 1, modifiers: 0, id, stepPrefix: "c" }, steps);
        if (clicked.kind !== "ok") return clicked;
        const selAll = await sendEffectStep(
          lease,
          "Input.dispatchKeyEvent",
          { type: "rawKeyDown", key: "a", commands: ["selectAll"] },
          stepRequestId(id, "sa"),
          steps,
        );
        if ("kind" in selAll) return selAll;
        const clearId = text.length === 0 ? id : stepRequestId(id, "db");
        const cleared = await sendEffectStep(
          lease,
          "Input.dispatchKeyEvent",
          { type: "rawKeyDown", key: "Backspace", commands: ["deleteBackward"] },
          clearId,
          steps,
        );
        if ("kind" in cleared) return cleared;
        if (text.length === 0) return receiptToOutcome(cleared.receipt);
        const inserted = await sendEffectStep(lease, "Input.insertText", { text }, id, steps);
        return "kind" in inserted ? inserted : receiptToOutcome(inserted.receipt);
      });
      return finalizeDialogGuardedInputOutcome({ port, tabRef, op: "set_value", outcome, hadDialogBefore, before, verifyOpts: verifyTargetOpts(verifyTarget, deadline, now) });
    }
    case "drag": {
      const rawPath = request["path"];
      const rawSteps = request["steps"];
      const requestedSteps =
        rawSteps === undefined
          ? undefined
          : typeof rawSteps === "number" && Number.isSafeInteger(rawSteps) && rawSteps >= 1 && rawSteps <= MAX_DRAG_POINTS
            ? rawSteps
            : null;
      if (requestedSteps === null) return refused("params_not_allowed");
      const explicitPath = rawPath === undefined ? undefined : parsePointArray(rawPath);
      if (rawPath !== undefined && !explicitPath) return refused("params_not_allowed");
      const from = explicitPath ? undefined : parseDragTarget(request["from"]);
      const to = explicitPath ? undefined : parseDragTarget(request["to"]);
      if (!explicitPath && (!from || !to)) return refused("params_not_allowed");
      const hadDialogBefore = await hasPendingDialogBefore(port, tabRef);
      const before = hadDialogBefore ? null : await captureActionSnapshot(port, tabRef, { deadline, now });
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        let waypoints: Array<{ readonly x: number; readonly y: number }>;
        if (explicitPath) {
          const scaled = explicitPath.map((pt) => toCssPoint(port, tabRef, pt));
          waypoints = scaled.length === 2 && scaled[0] && scaled[1] ? interpolateDragSegment(scaled[0], scaled[1], requestedSteps) : scaled;
        } else {
          const start = await resolveTargetPoint(port, lease, tabRef, from as ScreenTabTarget, stepRequestId(id, "f0"), steps);
          if ("kind" in start) return start;
          const end = await resolveTargetPoint(port, lease, tabRef, to as ScreenTabTarget, stepRequestId(id, "t0"), steps);
          if ("kind" in end) return end;
          waypoints = interpolateDragSegment(start, end, requestedSteps);
        }
        const first = waypoints[0];
        if (!first) return refused("params_not_allowed");
        const html5Drag = await detectHtml5DragSource(port, tabRef, first, request, deadline);
        return executeDragSequence({
          lease,
          waypoints,
          html5Drag,
          allowIntercept: request["html5"] !== false,
          id,
          stepId: (suffix) => stepRequestId(id, suffix),
          sendStep: (method, params, reqId) => sendEffectStep(lease, method, params, reqId, steps),
          noteEffect: (answer) => {
            if (isRefusal(answer)) return failStep(steps, answer.reason);
            if (!answer.receipt) return failStep(steps, "unavailable");
            if (answer.receipt.kind === "dispatched") { steps.effectStarted = true; return { receipt: answer.receipt }; }
            if (answer.receipt.kind === "unknown") { steps.effectStarted = true; return receiptToOutcome(answer.receipt); }
            return failStep(steps, answer.receipt.reason);
          },
        });
      });
      return finalizeDialogGuardedInputOutcome({ port, tabRef, op: "drag", outcome, hadDialogBefore, before, verifyOpts: { deadline, now } });
    }
    case "select_text": {
      const target = parseTarget(request["target"]);
      const text = request["text"];
      const occurrence = request["occurrence"];
      const prefix = request["prefix"];
      const suffix = request["suffix"];
      const selection = request["selection"];
      if (
        !target ||
        typeof text !== "string" ||
        text.length === 0 ||
        (occurrence !== undefined && (!Number.isSafeInteger(occurrence) || (occurrence as number) < 0)) ||
        (prefix !== undefined && typeof prefix !== "string") ||
        (suffix !== undefined && typeof suffix !== "string") ||
        (selection !== undefined && selection !== "text" && selection !== "cursor_before" && selection !== "cursor_after")
      ) {
        return refused("params_not_allowed");
      }
      const node = await resolveTargetNode(port, tabRef, target);
      if ("kind" in node) return node;
      return receiptToOutcome(
        await port.selectText(id, tabRef, node.backendNodeId, {
          text,
          ...(typeof occurrence === "number" ? { occurrence } : {}),
          ...(typeof prefix === "string" ? { prefix } : {}),
          ...(typeof suffix === "string" ? { suffix } : {}),
          ...(selection !== undefined ? { selection } : {}),
          ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
          deadlineAt: deadline,
        }),
      );
    }
    case "select": {
      const target = parseTarget(request["target"]);
      const value = request["value"];
      const label = request["label"];
      const values = request["values"];
      const validValues =
        values === undefined ||
        (Array.isArray(values) &&
          values.length >= 1 &&
          values.length <= MAX_SELECT_VALUES &&
          values.every((item): item is string => typeof item === "string"));
      if (
        !target ||
        (value !== undefined && typeof value !== "string") ||
        (label !== undefined && typeof label !== "string") ||
        !validValues ||
        (value === undefined && label === undefined && values === undefined)
      ) {
        return refused("params_not_allowed");
      }
      const node = await resolveTargetNode(port, tabRef, target);
      if ("kind" in node) return node;
      const before = await captureActionSnapshot(port, tabRef, verifyTargetOpts(node, deadline, now));
      const outcome = receiptToOutcome(
        await port.selectOption(id, tabRef, node.backendNodeId, {
          ...(typeof value === "string" ? { value } : {}),
          ...(typeof label === "string" ? { label } : {}),
          ...(Array.isArray(values) ? { values: values as ReadonlyArray<string> } : {}),
          ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
          deadlineAt: deadline,
        }),
      );
      if (outcome.kind !== "ok" || !before) return outcome;
      const after = await captureActionSnapshot(port, tabRef, verifyTargetOpts(node, deadline, now));
      return attachVerification(outcome, classifyBrowserActionOutcome("select", before, after));
    }
    case "upload": {
      const target = parseTarget(request["target"]);
      const files = request["files"];
      if (!target || !Array.isArray(files) || !files.every((file): file is string => typeof file === "string")) {
        return refused("params_not_allowed");
      }
      const node = await resolveTargetNode(port, tabRef, target);
      if ("kind" in node) return node;
      const before = await captureActionSnapshot(port, tabRef, verifyTargetOpts(node, deadline, now));
      const outcome = receiptToOutcome(
        await port.uploadFiles(id, tabRef, node.backendNodeId, files, {
          ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
          deadlineAt: deadline,
        }),
      );
      if (outcome.kind !== "ok" || !before) return outcome;
      const after = await captureActionSnapshot(port, tabRef, verifyTargetOpts(node, deadline, now));
      return attachVerification(outcome, classifyBrowserActionOutcome("upload", before, after));
    }
    case "reload": {
      const ignoreCache = request["ignoreCache"];
      if (ignoreCache !== undefined && typeof ignoreCache !== "boolean") return refused("params_not_allowed");
      const before = await captureActionSnapshot(port, tabRef, { deadline, now });
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        const res = await sendEffectStep(lease, "Page.reload", { ...(ignoreCache !== undefined ? { ignoreCache } : {}) }, id, steps);
        return "kind" in res ? res : receiptToOutcome(res.receipt);
      });
      if (outcome.kind !== "ok" || !before) return outcome;
      const after = await captureActionSnapshot(port, tabRef, { deadline, now });
      return attachVerification(outcome, classifyBrowserActionOutcome("reload", before, after));
    }
    case "dialog": {
      const accept = request["accept"];
      const promptText = request["promptText"];
      if (typeof accept !== "boolean" || (promptText !== undefined && typeof promptText !== "string")) {
        return refused("params_not_allowed");
      }
      const before = await captureActionSnapshot(port, tabRef, { readDialog: true, deadline, now });
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        const res = await sendEffectStep(
          lease,
          "Page.handleJavaScriptDialog",
          { accept, ...(promptText !== undefined ? { promptText } : {}) },
          id,
          steps,
        );
        return "kind" in res ? res : receiptToOutcome(res.receipt);
      });
      if (outcome.kind !== "ok" || !before) return outcome;
      const after = await captureActionSnapshot(port, tabRef, { readDialog: true, deadline, now });
      return attachVerification(outcome, classifyBrowserActionOutcome("dialog", before, after));
    }
    case "claim": {
      const res = await port.claimTab(id, tabRef, { deadlineAt: deadline });
      const base = receiptToOutcome(res.receipt);
      if (base.kind !== "ok") return base;
      return { ...base, value: { claimed: true, controller: "agent" } };
    }
    case "keep": {
      const reason = request["reason"];
      if (reason !== undefined && typeof reason !== "string") return refused("params_not_allowed");
      const res = await port.keepTab(id, tabRef, reason, { deadlineAt: deadline });
      const base = receiptToOutcome(res.receipt);
      if (base.kind !== "ok") return base;
      return { ...base, value: { kept: true, ...(reason !== undefined ? { reason } : {}) } };
    }
    case "status": {
      const status = await port.tabStatus(tabRef);
      if (isRefusal(status)) return refused(status.reason);
      return { kind: "ok", value: status };
    }
    case "read_page":
      return serveReadPageOp(input);
    case "screenshot":
      return serveScreenshotOp(input);
    case "live_frame":
      return serveLiveFrameOp(input);
    case "human_take_control":
      return serveHumanTakeControlOp(input);
    case "human_release_control":
      return serveHumanReleaseControlOp(input);
    case "human_input":
      return serveHumanInputOp(input);
    case "fetch":
      return serveFetchOp(input);
    case "fill_secret":
      return serveFillSecretOp(input);
    case "fill_login":
      return serveFillLoginOp(input);
    case "fill_card":
      return serveFillCardOp(input);
    case "verify_state": {
      const condition = parseCondition(request["condition"]);
      if (!condition) return refused("params_not_allowed");
      const checked = await checkCondition(port, tabRef, condition);
      if ("kind" in checked) return checked;
      return { kind: "ok", value: checked };
    }
    case "wait_for": {
      const condition = parseCondition(request["condition"]);
      const timeoutMs = request["timeoutMs"];
      if (!condition || (timeoutMs !== undefined && (!Number.isSafeInteger(timeoutMs) || (timeoutMs as number) < 0))) {
        return refused("params_not_allowed");
      }
      const waitBudget = Math.min(typeof timeoutMs === "number" ? timeoutMs : DEFAULT_WAIT_FOR_TIMEOUT_MS, Math.max(0, deadline - now()));
      const until = now() + waitBudget;
      const maxPolls = Math.ceil(waitBudget / 100) + 2;
      let polls = 0;
      let last: { readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: string } | null = null;
      while (true) {
        if (now() >= deadline) return refused("expired");
        const checked = await checkCondition(port, tabRef, condition);
        if ("kind" in checked) return checked;
        last = checked;
        if (checked.met) {
          return { kind: "ok", value: { status: "met", met: true, url: checked.url, title: checked.title, navPhase: checked.navPhase } };
        }
        polls += 1;
        const left = Math.min(until, deadline) - now();
        if (left <= 0 || polls >= maxPolls) {
          return { kind: "ok", value: { status: "timeout", met: false, url: last.url, title: last.title, navPhase: last.navPhase } };
        }
        await new Promise((resolve) => setTimeout(resolve, Math.min(100, left)));
      }
    }
    case "evaluate": {
      const expression = request["expression"];
      if (typeof expression !== "string" || expression.length === 0) return refused("params_not_allowed");
      const res = await port.evaluate(id, tabRef, expression, { deadlineAt: deadline });
      const base = receiptToOutcome(res.receipt);
      if (base.kind !== "ok") return base;
      const value = { result: res.result ?? null };
      // Expression already ran on the page: if the serialized reply exceeds maxReplyBytes,
      // withhold it as unknown (possibly landed) and never claim refused / nothingSent.
      return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes
        ? { ...base, value }
        : { kind: "unknown", reason: "lost_channel" };
    }
    default:
      return refused("unsupported_op");
  }
}
