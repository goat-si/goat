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
import { clickTargetBlocked } from "./ScreenTabClickTarget.ts";
import { serveEmulateOp } from "./ScreenTabEmulate.ts";
import { settleCheckedClick } from "./ScreenTabCheckedClick.ts";
import { dispatchRichTextSteps, normalizeInputText } from "./ScreenTabRichInput.ts";
import { evaluateTruncationFields } from "../preview/automation/AutomationEvaluateResult.ts";
import {
  MAX_DRAG_POINTS,
  parsePointArray,
  interpolateDragSegment,
  raceWithTimeout,
  stepRequestId,
  parseModifiers,
  quadCenter,
  keyDescriptor,
} from "./ScreenTabInput.ts";
import { LEAPFROG_EFFECTING_OPS, LEAPFROG_READ_OPS, serveLeapfrogOp } from "./ScreenTabLeapfrog.ts";
import { serveAnalyzeOp, serveNetworkOp, serveWsFramesOp } from "./ScreenTabInspect.ts";
import { noteFieldWrite, refuseIfHumanEdited } from "./ScreenTabHumanEdits.ts";
import { resolveVerifyNode, serveWaitForOp } from "./ScreenTabWait.ts";
import { SCROLL_OFFSETS_READ_MS, SCROLL_SETTLE_MAX_MS, scrollOffsetsReader, waitForScrollToSettle, type ScrollFallbackPort } from "./ScreenTabScroll.ts";
import {
  serveFetchOp,
  serveFillCardOp,
  serveFillLoginOp,
  serveFillSecretOp,
  serveHumanInputOp,
  serveHumanNavigateOp,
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
  checkPendingDialogOutcome,
  classifyBrowserActionOutcome,
  finalizeDialogGuardedInputOutcome,
  findByRoleSelector,
  findElementForTarget,
  hasPendingDialogBefore,
  isRefusal,
  parseCondition,
  parseRoleSelector,
  parseTarget,
  POST_ACTION_SETTLE_MS,
  receiptToOutcome,
  refused,
  resolveTargetNode,
  toCssPoint,
  type ScreenTabOutcome,
  type ScreenTabTarget,
} from "./ScreenTabVerify.ts";

export type { ScreenTabOutcome };
export { serveTablessOp };
export { serveOpenWithProfileOp } from "./ScreenTabLeapfrog.ts";

export const EFFECTING_OPS: ReadonlySet<string> = new Set([
  "open", "close", "navigate", "history", "reload", "claim", "keep",
  "click", "hover", "type_text", "press_key", "scroll",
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
  "emulate", ...LEAPFROG_EFFECTING_OPS,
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
  "human_navigate",
  "verify_state",
  "list_tabs",
  "select_tab",
  "claim_external_tab",
  "release_claimed_tabs",
  "status",
  "read_page",
  "wait_for",
  "fetch",
  "network",
  "ws_frames",
  "analyze", ...LEAPFROG_READ_OPS,
]);

export const KNOWN_OPS: ReadonlySet<string> = new Set([...EFFECTING_OPS, ...READ_OPS]);

const MAX_SELECT_VALUES = 64;
const DEFAULT_WAIT_FOR_TIMEOUT_MS = 15_000;
const SCROLL_WHEEL_TIMEOUT_MS = 1_500;
interface StepState {
  effectStarted: boolean;
  /** An effect step went to the lease (it may be in flight with no answer yet). */
  attempted?: boolean;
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
  beforeScroll?: (point: { readonly x: number; readonly y: number; readonly backendNodeId: number; readonly frameId?: string }) => Promise<ScreenTabOutcome | null>,
): Promise<{ readonly x: number; readonly y: number; readonly backendNodeId?: number; readonly frameId?: string } | ScreenTabOutcome> {
  if (target.kind === "point") return toCssPoint(port, tabRef, target.point) ?? refused("stale_reference");
  const node = preResolvedNode ?? (await resolveTargetNode(port, tabRef, target));
  if ("kind" in node) return state.effectStarted ? { kind: "unknown", reason: "lost_channel" } : node;
  const nodeTarget = {
    backendNodeId: node.backendNodeId,
    ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
  };
  const readQuadCenter = async (): Promise<{ readonly x: number; readonly y: number } | null> => {
    const quadsRes = await lease.send("DOM.getContentQuads", nodeTarget);
    if (isRefusal(quadsRes)) return null;
    const quads = quadsRes.result["quads"];
    return Array.isArray(quads) && quads.length > 0 ? quadCenter(quads[0]) : null;
  };
  const quadBefore = await readQuadCenter();
  // A step that can stop the action before anything is dispatched (the click's pre-scroll hit test).
  if (beforeScroll && quadBefore) {
    const stop = await beforeScroll({ ...quadBefore, ...nodeTarget });
    if (stop) return stop;
  }
  const scrolled = await sendEffectStep(lease, "DOM.scrollIntoViewIfNeeded", nodeTarget, scrollStepId, state);
  if ("kind" in scrolled) return scrolled;
  if (state.now() >= state.deadline) return failStep(state, "expired");
  const quadAfter = await readQuadCenter();
  const elementMoved =
    quadAfter !== null && (quadBefore === null || quadAfter.x !== quadBefore.x || quadAfter.y !== quadBefore.y);
  if (elementMoved) {
    const remaining = Math.max(0, state.deadline - state.now());
    if (remaining > 0) {
      const settlePort = port as AutomationPort & { settleFrame?(ref: AgentTabRef, frameId?: string): Promise<void> };
      if (typeof settlePort.settleFrame === "function") {
        await raceWithTimeout(settlePort.settleFrame(tabRef, node.frameId), Math.min(100, remaining));
      } else {
        await new Promise((resolve) => setTimeout(resolve, Math.min(16, remaining)));
      }
    }
    if (state.now() >= state.deadline) return failStep(state, "expired");
    const settledCenter = await readQuadCenter();
    if (settledCenter) return { ...settledCenter, ...nodeTarget };
  } else if (quadAfter) {
    return { ...quadAfter, ...nodeTarget };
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
  state.attempted = true;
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

/** Whether any of these CSS points lies outside the layout viewport (false when the viewport cannot be read). */
async function outsideViewport(lease: CdpLease, points: ReadonlyArray<{ readonly x: number; readonly y: number }>): Promise<boolean> {
  const metrics = await lease.send("Page.getLayoutMetrics", {});
  if (isRefusal(metrics)) return false;
  const viewport = (metrics.result["cssLayoutViewport"] ?? metrics.result["layoutViewport"]) as { readonly clientWidth?: unknown; readonly clientHeight?: unknown } | undefined;
  const width = viewport?.clientWidth;
  const height = viewport?.clientHeight;
  if (typeof width !== "number" || typeof height !== "number" || width <= 0 || height <= 0) return false;
  return points.some((pt) => pt.x < 0 || pt.y < 0 || pt.x >= width || pt.y >= height);
}

/** Where a resolved node's center is now (it may have moved since it was resolved); a point target stays put. */
async function readNodeCenter<T extends { readonly x: number; readonly y: number; readonly backendNodeId?: number; readonly frameId?: string }>(
  lease: CdpLease,
  point: T,
): Promise<T | null> {
  if (point.backendNodeId === undefined) return point;
  const quads = await lease.send("DOM.getContentQuads", {
    backendNodeId: point.backendNodeId,
    ...(point.frameId !== undefined ? { frameId: point.frameId } : {}),
  });
  if (isRefusal(quads)) return point;
  const list = quads.result["quads"];
  if (!Array.isArray(list)) return point;
  // No quads: the node has no box any more (it left the layout), so there is nothing to press on.
  const center = list.length > 0 ? quadCenter(list[0]) : null;
  return center ? { ...point, ...center } : null;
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

/** The after read of an action whose before read carried the page witness settles in the page. */
function afterWitness(before: Awaited<ReturnType<typeof captureActionSnapshot>>) {
  return before?.witness !== undefined ? { witnessSince: before.witness, phase: "after" as const } : {};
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
      const verifyTarget = preResolvedNode ?? (await resolveVerifyNode(port, tabRef, target));
      const hadDialogBefore = await hasPendingDialogBefore(port, tabRef);
      const before = hadDialogBefore ? null : await captureActionSnapshot(port, tabRef, verifyTargetOpts(verifyTarget, deadline, now));
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        // A target in view but covered is refused before anything goes out. After the scroll into view, a target
        // still clipped or covered is refused before any mouse event as scrolled_* (the scroll went out, no click).
        const coveredInPlace = async (before: { readonly x: number; readonly y: number; readonly backendNodeId: number; readonly frameId?: string }) =>
          (await clickTargetBlocked(port, lease, tabRef, target, before, deadline, true)) === "occluded" ? refused("occluded") : null;
        const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "s0"), steps, preResolvedNode, coveredInPlace);
        if ("kind" in pt) return pt;
        const blocked = await clickTargetBlocked(port, lease, tabRef, target, pt, deadline);
        if (blocked) return refused(`scrolled_${blocked}`);
        return clickAt(lease, pt, { button, count: count as number, modifiers, id }, steps);
      });
      if (typeof checked === "boolean" && outcome.kind === "ok") {
        // Bounded: the state reads and the one retry share CHECKED_CLICK_VERIFY_MS, and a click that left the state
        // unchanged answers suspected_noop with the state read back (ScreenTabCheckedClick.ts).
        return settleCheckedClick({
          port, tabRef, checked, outcome, hadDialogBefore, before, target: verifyTarget, deadline, now,
          retry: (retryDeadline) => {
            const retrySteps: StepState = { effectStarted: false, deadline: retryDeadline, now };
            // Cancelled when the budget runs out: the lease ends, so a step still waiting to go out (an input wake, a
            // late lease) is refused at the lease and never reaches the page after the answer.
            let cancelled = false;
            let held: CdpLease | null = null;
            const done = (async (): Promise<ScreenTabOutcome> => {
              const lease = await port.cdp(tabRef);
              if (isRefusal(lease)) return refused(lease.reason);
              if (cancelled) return (lease.end(), refused("expired"));
              held = lease;
              try {
                const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "rs0"), retrySteps, preResolvedNode);
                if ("kind" in pt) return pt;
                return await clickAt(lease, pt, { button, count: count as number, modifiers, id, stepPrefix: "r" }, retrySteps);
              } finally {
                held = null;
                lease.end();
              }
            })();
            const cancel = () => ((cancelled = true), (held as CdpLease | null)?.end());
            return { done, sent: () => retrySteps.attempted === true, cancel };
          },
        });
      }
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
      const after = await captureActionSnapshot(port, tabRef, { ...verifyTargetOpts(verifyTarget, deadline, now), ...afterWitness(before) });
      return attachVerification(outcome, classifyBrowserActionOutcome("hover", before, after));
    }
    case "type_text": {
      const text = request["text"];
      if (typeof text !== "string") return refused("params_not_allowed");
      const rawTarget = request["target"];
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (rawTarget !== undefined && !target) return refused("params_not_allowed");
      const editTarget = target?.kind === "ref" ? target.elementRef : undefined;
      const edited = await refuseIfHumanEdited(port, tabRef, editTarget, id); if (edited) return edited;
      const verifyTarget = editTarget ?? (await resolveVerifyNode(port, tabRef, target));
      const hadDialogBefore = await hasPendingDialogBefore(port, tabRef);
      const before = hadDialogBefore ? null : await captureActionSnapshot(port, tabRef, verifyTargetOpts(verifyTarget, deadline, now));
      const steps = newSteps();
      const inputKind = typeof port.classifyEditableInput === "function"
        ? await port.classifyEditableInput(tabRef, verifyTarget?.backendNodeId, verifyTarget?.frameId !== undefined ? { frameId: verifyTarget.frameId } : undefined).then((r) => (isRefusal(r) ? "native_input" : r.kind)).catch(() => "native_input")
        : "native_input";
      const outcome = await withLease(port, tabRef, async (lease) => {
        if (target) {
          const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "c0"), steps);
          if ("kind" in pt) return pt;
          const clicked = await clickAt(lease, pt, { button: "left", count: 1, modifiers: 0, id, stepPrefix: "c" }, steps);
          if (clicked.kind !== "ok") return clicked;
        }
        return dispatchRichTextSteps({
          text, primaryId: id, stepId: (s) => stepRequestId(id, s),
          translateEnter: inputKind === "rich_editor" || inputKind === "native_textarea",
          translateTab: inputKind === "rich_editor",
          sendStep: (m, p, reqId) => sendEffectStep(lease, m, p, reqId, steps), receiptToOutcome,
        });
      });
      return noteFieldWrite(port, tabRef, editTarget, null, await finalizeDialogGuardedInputOutcome({ port, tabRef, op: "type_text", outcome, hadDialogBefore, before, verifyOpts: verifyTargetOpts(verifyTarget, deadline, now) }));
    }
    case "press_key": {
      const key = request["key"];
      const modifiers = parseModifiers(request["modifiers"]);
      const rawTarget = request["target"];
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (typeof key !== "string" || key.length === 0 || key.length > 64 || modifiers === null || (rawTarget !== undefined && !target)) {
        return refused("params_not_allowed");
      }
      const targetNodeForVerify = (await resolveVerifyNode(port, tabRef, target))?.backendNodeId;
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
      const parseInnerOffsetPair = (raw: string | null): { readonly innerScrollX: number; readonly innerScrollY: number } | undefined => {
        if (!raw) return undefined;
        const comma = raw.indexOf(",");
        if (comma <= 0) return undefined;
        const left = Number(raw.slice(0, comma));
        const top = Number(raw.slice(comma + 1));
        return Number.isFinite(left) && Number.isFinite(top) ? { innerScrollX: left, innerScrollY: top } : undefined;
      };
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        const beforeBase = await captureActionSnapshot(port, tabRef, { lease, readScroll: true, deadline, now });
        let point: { readonly x: number; readonly y: number; readonly frameId?: string } = { x: 100, y: 100 };
        if (target) {
          const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "s0"), steps);
          if ("kind" in pt) return pt;
          point = { x: pt.x, y: pt.y, ...(pt.frameId !== undefined ? { frameId: pt.frameId } : {}) };
        } else if (typeof rawX === "number" && typeof rawY === "number") {
          // Explicit CSS { x, y } coordinates must not be divided by Retina screenshot DPR scale.
          point = { x: rawX, y: rawY };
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
        const readOffsets = scrollOffsetsReader(lease, scrollFallbackPort, tabRef, point);
        const offsetsBefore = deltaX !== 0 || deltaY !== 0 ? await readOffsets(SCROLL_OFFSETS_READ_MS) : { window: null, inner: null };
        const beforeInner = parseInnerOffsetPair(offsetsBefore.inner);
        const before = beforeBase && beforeInner ? { ...beforeBase, ...beforeInner } : beforeBase;
        const fallbackInput = {
          x: point.x,
          y: point.y,
          deltaX,
          deltaY,
          ...(point.frameId !== undefined ? { frameId: point.frameId } : {}),
        };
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
            const fb = await scrollFallbackPort.scrollAtPoint(tabRef, fallbackInput);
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
        let afterBase = await captureActionSnapshot(port, tabRef, { lease, readScroll: true, deadline, now });
        let offsetsAfter = deltaX !== 0 || deltaY !== 0 ? await readOffsets(SCROLL_OFFSETS_READ_MS) : { window: null, inner: null };
        const windowMoved =
          afterBase != null &&
          before.scrollX !== undefined && before.scrollY !== undefined &&
          afterBase.scrollX !== undefined && afterBase.scrollY !== undefined &&
          (afterBase.scrollX !== before.scrollX || afterBase.scrollY !== before.scrollY);
        const innerMoved =
          offsetsBefore.inner !== null &&
          offsetsAfter.inner !== null &&
          offsetsAfter.inner !== offsetsBefore.inner;
        if (!usedFallback && !wheelMoved && !windowMoved && !innerMoved && (deltaX !== 0 || deltaY !== 0) && typeof scrollFallbackPort.scrollAtPoint === "function") {
          const fb = await scrollFallbackPort.scrollAtPoint(tabRef, fallbackInput);
          if (!("kind" in fb)) {
            afterBase = await captureActionSnapshot(port, tabRef, { lease, readScroll: true, deadline, now });
            offsetsAfter = await readOffsets(SCROLL_OFFSETS_READ_MS);
          }
        }
        const afterInner = parseInnerOffsetPair(offsetsAfter.inner);
        const after = afterBase && afterInner ? { ...afterBase, ...afterInner } : afterBase;
        return attachVerification(outcome, classifyBrowserActionOutcome("scroll", before, after));
      });
    }
    case "set_value": {
      const target = parseTarget(request["target"]);
      const rawText = request["text"];
      if (!target || typeof rawText !== "string") return refused("params_not_allowed");
      const text = normalizeInputText(rawText);
      const editTarget = target.kind === "ref" ? target.elementRef : undefined;
      const edited = await refuseIfHumanEdited(port, tabRef, editTarget, id); if (edited) return edited;
      const verifyTarget = editTarget ?? (await resolveVerifyNode(port, tabRef, target));
      const hadDialogBefore = await hasPendingDialogBefore(port, tabRef);
      const before = hadDialogBefore ? null : await captureActionSnapshot(port, tabRef, verifyTargetOpts(verifyTarget, deadline, now));
      let inputKind: "rich_editor" | "native_textarea" | "native_input" = "native_input";
      if (verifyTarget && typeof port.setSpecializedInputValue === "function") {
        const spec = await port.setSpecializedInputValue(id, tabRef, verifyTarget.backendNodeId, text, { ...(verifyTarget.frameId !== undefined ? { frameId: verifyTarget.frameId } : {}), deadlineAt: deadline });
        if ("kind" in spec) return receiptToOutcome(spec);
        if (spec.status === "ok" && spec.receipt) {
          return noteFieldWrite(port, tabRef, verifyTarget, text, await finalizeDialogGuardedInputOutcome({ port, tabRef, op: "set_value", outcome: receiptToOutcome(spec.receipt), hadDialogBefore, before, verifyOpts: verifyTargetOpts(verifyTarget, deadline, now) }));
        }
        if (spec.inputKind) inputKind = spec.inputKind;
      }
      const steps = newSteps();
      const outcome = await withLease(port, tabRef, async (lease) => {
        const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "c0"), steps);
        if ("kind" in pt) return pt;
        const clicked = await clickAt(lease, pt, { button: "left", count: 1, modifiers: 0, id, stepPrefix: "c" }, steps);
        if (clicked.kind !== "ok") return clicked;
        const selAll = await sendEffectStep(lease, "Input.dispatchKeyEvent", { type: "rawKeyDown", key: "a", commands: ["selectAll"] }, stepRequestId(id, "sa"), steps);
        if ("kind" in selAll) return selAll;
        const cleared = await sendEffectStep(lease, "Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Backspace", commands: ["deleteBackward"] }, text.length === 0 ? id : stepRequestId(id, "db"), steps);
        if ("kind" in cleared) return cleared;
        if (text.length === 0) return receiptToOutcome(cleared.receipt);
        return dispatchRichTextSteps({
          text, primaryId: id, stepId: (s) => stepRequestId(id, s),
          translateEnter: inputKind === "rich_editor" || inputKind === "native_textarea",
          translateTab: inputKind === "rich_editor",
          sendStep: (m, p, reqId) => sendEffectStep(lease, m, p, reqId, steps), receiptToOutcome,
        });
      });
      return noteFieldWrite(port, tabRef, verifyTarget, text, await finalizeDialogGuardedInputOutcome({ port, tabRef, op: "set_value", outcome, hadDialogBefore, before, verifyOpts: verifyTargetOpts(verifyTarget, deadline, now) }));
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
          const scaled = explicitPath.flatMap((pt) => toCssPoint(port, tabRef, pt) ?? []);
          if (scaled.length !== explicitPath.length) return refused("stale_reference");
          waypoints = scaled.length === 2 && scaled[0] && scaled[1] ? interpolateDragSegment(scaled[0], scaled[1], requestedSteps) : scaled;
        } else {
          const start = await resolveTargetPoint(port, lease, tabRef, from as ScreenTabTarget, stepRequestId(id, "f0"), steps);
          if ("kind" in start) return start;
          const end = await resolveTargetPoint(port, lease, tabRef, to as ScreenTabTarget, stepRequestId(id, "t0"), steps);
          if ("kind" in end) return end;
          // Scrolling the end into view can move the start (a horizontal list scrolls both): press where the start is
          // now, and refuse before any mouse event when either end is out of view (a drag from or to nothing).
          const startNow = await readNodeCenter(lease, start);
          for (const [target, point] of [[from as ScreenTabTarget, startNow], [to as ScreenTabTarget, end]] as const) {
            if (point === null || (await clickTargetBlocked(port, lease, tabRef, target, point, deadline)) === "not_in_viewport") {
              return refused(steps.effectStarted ? "scrolled_not_in_viewport" : "not_in_viewport");
            }
          }
          waypoints = interpolateDragSegment(startNow as { readonly x: number; readonly y: number }, end, requestedSteps);
        }
        const first = waypoints[0];
        if (!first) return refused("params_not_allowed");
        // A coordinate drag that starts or ends outside the viewport reaches nothing there: refuse before any mouse event.
        const last = waypoints[waypoints.length - 1] ?? first;
        if (await outsideViewport(lease, [first, last])) return refused(steps.effectStarted ? "scrolled_not_in_viewport" : "not_in_viewport");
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
      // The page found no drag source or drop target: keep that answer (later reads might show unrelated changes).
      if (outcome.kind === "ok" && (outcome.value as { _verification?: { verdict?: string } } | undefined)?._verification?.verdict === "suspected_noop") return outcome;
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
      const edited = await refuseIfHumanEdited(port, tabRef, node, id); if (edited) return edited;
      const before = await captureActionSnapshot(port, tabRef, verifyTargetOpts(node, deadline, now));
      const outcome = noteFieldWrite(port, tabRef, node, typeof value === "string" && label === undefined && values === undefined ? value : null, receiptToOutcome(
        await port.selectOption(id, tabRef, node.backendNodeId, {
          ...(typeof value === "string" ? { value } : {}),
          ...(typeof label === "string" ? { label } : {}),
          ...(Array.isArray(values) ? { values: values as ReadonlyArray<string> } : {}),
          ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
          deadlineAt: deadline,
        }),
      ));
      if (outcome.kind !== "ok" || !before) return outcome;
      const after = await captureActionSnapshot(port, tabRef, { ...verifyTargetOpts(node, deadline, now), ...afterWitness(before) });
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
      const after = await captureActionSnapshot(port, tabRef, { ...verifyTargetOpts(node, deadline, now), ...afterWitness(before) });
      return attachVerification(outcome, classifyBrowserActionOutcome("upload", before, after));
    }
    case "reload": {
      const ignoreCache = request["ignoreCache"];
      if (ignoreCache !== undefined && typeof ignoreCache !== "boolean") return refused("params_not_allowed");
      // The guest reloads itself (AutomationPort.reload): a CDP Page.reload on a <webview> guest reloads the embedding
      // window and destroys the guest, which left the tab listed as loaded while every later read answered tab_closed.
      if (typeof port.reload !== "function") return refused("unavailable");
      const before = await captureActionSnapshot(port, tabRef, { deadline, now });
      const outcome = receiptToOutcome(await port.reload(id, tabRef, { ...(ignoreCache !== undefined ? { ignoreCache } : {}), deadlineAt: deadline }));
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
    case "human_navigate":
      return serveHumanNavigateOp(input);
    case "fetch":
      return serveFetchOp(input);
    case "emulate":
      return serveEmulateOp(input);
    case "network":
      return serveNetworkOp(input);
    case "ws_frames":
      return serveWsFramesOp(input);
    case "analyze":
      return serveAnalyzeOp(input);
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
    case "wait_for":
      return serveWaitForOp({ port, tabRef, request, deadline, now, defaultTimeoutMs: DEFAULT_WAIT_FOR_TIMEOUT_MS });
    case "evaluate": {
      const expression = request["expression"];
      if (typeof expression !== "string" || expression.length === 0) return refused("params_not_allowed");
      const res = await port.evaluate(id, tabRef, expression, { deadlineAt: deadline });
      const base = receiptToOutcome(res.receipt);
      if (base.kind !== "ok") return base;
      // V8's side-effect check proved the expression read only: the call did all it was asked, so it reads confirmed.
      // A result cut by the caps says so with its counts (tab.evaluate() then answers an explicit partial envelope).
      const value = {
        result: res.result ?? null,
        ...evaluateTruncationFields(res.truncation),
        ...(res.readOnly === true ? { _verification: { verdict: "confirmed", evidence: ["observed:side_effect_free"] } } : {}),
      };
      // Expression already ran on the page: if the serialized reply exceeds maxReplyBytes,
      // withhold it as unknown (possibly landed) and never claim refused / nothingSent.
      return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes
        ? { ...base, value }
        : { kind: "unknown", reason: "lost_channel" };
    }
    default:
      return serveLeapfrogOp(input);
  }
}
