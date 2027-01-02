// The single steps of an input: what goes out, when it may, and what its answer says about the page.
import type { AutomationReceipt, CdpLease } from "../preview/automation/AutomationPort.ts";
import { holdTooLong, type keyDescriptor, parseHoldMs, stepRequestId } from "./ScreenTabInput.ts";
import { isRefusal, receiptToOutcome, refused, type ScreenTabOutcome } from "./ScreenTabVerify.ts";

export interface StepState {
  effectStarted: boolean;
  /** An effect step went to the lease (it may be in flight with no answer yet). */
  attempted?: boolean;
  recheckFocus?: () => Promise<boolean>;
  keyboardStarted?: boolean;
  keyDown?: boolean;
  readonly deadline: number;
  readonly now: () => number;
}

/** The hold of a request. One press can be held, and only when the call lasts longer than that. */
export function readHold(request: Record<string, unknown>, deadline: number, now: () => number): { readonly ms: number | undefined } | ScreenTabOutcome {
  const ms = parseHoldMs(request["holdMs"]);
  const onePress = (request["count"] ?? 1) === 1 && request["checked"] === undefined;
  if (ms === null || (ms !== undefined && !onePress)) return refused("params_not_allowed");
  return holdTooLong(ms, deadline, now) ? refused("expired") : { ms };
}

export const failStep = (state: StepState, reason: string): ScreenTabOutcome =>
  state.effectStarted ? { kind: "unknown", reason: "lost_channel" } : refused(reason);

export async function sendEffectStep(
  lease: CdpLease,
  method: string,
  params: Record<string, unknown>,
  requestId: string,
  state: StepState,
): Promise<{ readonly receipt: AutomationReceipt } | ScreenTabOutcome> {
  const release = params["type"] === "keyUp";
  if (release && !state.keyDown) return failStep(state, "focus_mismatch");
  if (!release && state.now() >= state.deadline) return failStep(state, "expired");
  // The probe can use the last of the budget. Only releasing a key we sent may follow expiry.
  if (state.recheckFocus && !release) {
    if (!(await state.recheckFocus())) return state.keyboardStarted ? failStep(state, "focus_mismatch") : refused("focus_mismatch");
    if (state.now() >= state.deadline) return failStep(state, "expired");
    state.keyboardStarted = true;
  }
  if (method === "Input.dispatchKeyEvent") state.keyDown = params["type"] !== "keyUp";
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

export async function clickAt(
  lease: CdpLease,
  point: { readonly x: number; readonly y: number },
  opts: { readonly button: "left" | "right"; readonly count: number; readonly modifiers: number; readonly id: string; readonly stepPrefix?: string; readonly holdMs?: number | undefined },
  state: StepState,
): Promise<ScreenTabOutcome> {
  const prefix = opts.stepPrefix ?? "";
  const mouse = (type: string, id: string, clickCount?: number) => sendEffectStep(lease, "Input.dispatchMouseEvent", {
    type, x: point.x, y: point.y, modifiers: opts.modifiers,
    ...(clickCount === undefined ? {} : { button: opts.button, clickCount }),
  }, id, state);
  const move = await mouse("mouseMoved", stepRequestId(opts.id, `${prefix}m`));
  if ("kind" in move) return move;
  if (holdTooLong(opts.holdMs, state.deadline, state.now)) return failStep(state, "expired");
  let primaryReceipt: AutomationReceipt | undefined;
  for (let clickIndex = 1; clickIndex <= opts.count; clickIndex += 1) {
    const pressId = prefix === "" && clickIndex === 1 ? opts.id : stepRequestId(opts.id, `${prefix}p${clickIndex}`);
    const pressed = await mouse("mousePressed", pressId, clickIndex);
    if ("kind" in pressed) return pressed;
    if (clickIndex === 1) primaryReceipt = pressed.receipt;
    if (opts.holdMs !== undefined) await lease.hold(opts.holdMs, opts.id);
    const released = await mouse("mouseReleased", stepRequestId(opts.id, `${prefix}r${clickIndex}`), clickIndex);
    if ("kind" in released) return released;
  }
  return primaryReceipt ? receiptToOutcome(primaryReceipt) : failStep(state, "unavailable");
}

/** One press and one release of a key, with the hold between them. */
export async function pressKey(
  lease: CdpLease,
  desc: ReturnType<typeof keyDescriptor>,
  opts: { readonly command: string | null | undefined; readonly modifiers: number; readonly id: string; readonly holdMs: number | undefined },
  state: StepState,
): Promise<ScreenTabOutcome> {
  const keyParams = {
    key: desc.key,
    modifiers: opts.modifiers,
    ...(desc.code !== undefined ? { code: desc.code } : {}),
    ...(desc.vk !== undefined ? { windowsVirtualKeyCode: desc.vk, nativeVirtualKeyCode: desc.vk } : {}),
  };
  const downParams = {
    ...keyParams,
    ...(opts.command ? { type: "rawKeyDown", commands: [opts.command] } : { type: "keyDown" }),
    ...(desc.text !== undefined ? { text: desc.text, unmodifiedText: desc.text } : {}),
  };
  if (holdTooLong(opts.holdMs, state.deadline, state.now)) return failStep(state, "expired");
  const down = await sendEffectStep(lease, "Input.dispatchKeyEvent", downParams, opts.id, state);
  if ("kind" in down) return down;
  if (opts.holdMs !== undefined) await lease.hold(opts.holdMs, opts.id);
  const up = await sendEffectStep(lease, "Input.dispatchKeyEvent", { ...keyParams, type: "keyUp" }, stepRequestId(opts.id, "up"), state);
  if ("kind" in up) return up;
  return receiptToOutcome(down.receipt);
}
