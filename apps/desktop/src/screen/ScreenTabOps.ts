// Wave A-2 browser tab operations for ScreenRelay.ts (all 22 new ops on top of the original 7).
// Interactive input ops run over AutomationPort's closed CDP lease; DOM/capture/tab-management ops
// run through AutomationPort's typed methods (CaptureRedaction + DeliverySession).
import type {
  AgentTabRef,
  AutomationPort,
  AutomationReceipt,
  AutomationRefusal,
  CdpLease,
  CdpProjected,
} from "../preview/automation/AutomationPort.ts";
import type { Observation, ObservedElement } from "../preview/automation/Observation.ts";

export type ScreenTabOutcome =
  | {
      readonly kind: "ok";
      readonly tabRef?: AgentTabRef;
      readonly value?: unknown;
      readonly receipt?: { readonly kind: "dispatched"; readonly requestId: string };
    }
  | { readonly kind: "refused"; readonly reason: string }
  | { readonly kind: "unknown"; readonly reason: string };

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
]);

export const READ_OPS: ReadonlySet<string> = new Set([
  "observe",
  "logs",
  "receipt",
  "screenshot",
  "verify_state",
  "list_tabs",
  "select_tab",
  "status",
  "read_page",
  "wait_for",
]);

export const KNOWN_OPS: ReadonlySet<string> = new Set([...EFFECTING_OPS, ...READ_OPS]);

type ScreenTabTarget =
  | { readonly kind: "ref"; readonly elementRef: { readonly frameId?: string; readonly backendNodeId: number } }
  | { readonly kind: "selector"; readonly selector: string }
  | { readonly kind: "point"; readonly point: { readonly x: number; readonly y: number } };

interface ScreenTabCondition {
  readonly text?: string;
  readonly urlIncludes?: string;
  readonly urlGlob?: string;
  readonly loadState?: "idle" | "loading" | "loaded" | "failed";
  readonly target?: ScreenTabTarget;
  readonly enabled?: boolean;
  readonly checked?: boolean;
  readonly selected?: boolean;
  readonly state?: string;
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

const refused = (reason: string): ScreenTabOutcome => ({ kind: "refused", reason });

const isRefusal = (value: unknown): value is AutomationRefusal =>
  typeof value === "object" && value !== null && (value as { kind?: unknown }).kind === "refused";

function receiptToOutcome(receipt: AutomationReceipt): ScreenTabOutcome {
  if (receipt.kind === "dispatched") return { kind: "ok", receipt: { kind: "dispatched", requestId: receipt.requestId } };
  if (receipt.kind === "refused") return refused(receipt.reason);
  return { kind: "unknown", reason: receipt.reason };
}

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

function parseTarget(raw: unknown): ScreenTabTarget | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  if (obj["kind"] === "ref") {
    const el = obj["elementRef"];
    if (el === null || typeof el !== "object" || Array.isArray(el)) return null;
    const node = el as Record<string, unknown>;
    if (!Number.isSafeInteger(node["backendNodeId"]) || (node["backendNodeId"] as number) <= 0) return null;
    const frameId = node["frameId"];
    if (frameId !== undefined && typeof frameId !== "string") return null;
    return {
      kind: "ref",
      elementRef: {
        backendNodeId: node["backendNodeId"] as number,
        ...(frameId !== undefined ? { frameId } : {}),
      },
    };
  }
  if (obj["kind"] === "selector") {
    const selector = obj["selector"];
    if (typeof selector !== "string" || selector.length === 0 || selector.length > 2_048) return null;
    return { kind: "selector", selector };
  }
  if (obj["kind"] === "point") {
    const pt = obj["point"];
    if (pt === null || typeof pt !== "object" || Array.isArray(pt)) return null;
    const coords = pt as Record<string, unknown>;
    if (typeof coords["x"] !== "number" || !Number.isFinite(coords["x"]) || typeof coords["y"] !== "number" || !Number.isFinite(coords["y"])) {
      return null;
    }
    return { kind: "point", point: { x: coords["x"], y: coords["y"] } };
  }
  return null;
}

function parseCondition(raw: unknown): ScreenTabCondition | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const loadState = obj["loadState"];
  if (loadState !== undefined && loadState !== "idle" && loadState !== "loading" && loadState !== "loaded" && loadState !== "failed") {
    return null;
  }
  let target: ScreenTabTarget | undefined;
  if (obj["target"] !== undefined) {
    const parsed = parseTarget(obj["target"]);
    if (!parsed) return null;
    target = parsed;
  }
  if (obj["text"] !== undefined && typeof obj["text"] !== "string") return null;
  if (obj["urlIncludes"] !== undefined && typeof obj["urlIncludes"] !== "string") return null;
  if (obj["urlGlob"] !== undefined && typeof obj["urlGlob"] !== "string") return null;
  if (obj["enabled"] !== undefined && typeof obj["enabled"] !== "boolean") return null;
  if (obj["checked"] !== undefined && typeof obj["checked"] !== "boolean") return null;
  if (obj["selected"] !== undefined && typeof obj["selected"] !== "boolean") return null;
  if (obj["state"] !== undefined && typeof obj["state"] !== "string") return null;
  return {
    ...(typeof obj["text"] === "string" ? { text: obj["text"] } : {}),
    ...(typeof obj["urlIncludes"] === "string" ? { urlIncludes: obj["urlIncludes"] } : {}),
    ...(typeof obj["urlGlob"] === "string" ? { urlGlob: obj["urlGlob"] } : {}),
    ...(loadState !== undefined ? { loadState } : {}),
    ...(target !== undefined ? { target } : {}),
    ...(typeof obj["enabled"] === "boolean" ? { enabled: obj["enabled"] } : {}),
    ...(typeof obj["checked"] === "boolean" ? { checked: obj["checked"] } : {}),
    ...(typeof obj["selected"] === "boolean" ? { selected: obj["selected"] } : {}),
    ...(typeof obj["state"] === "string" ? { state: obj["state"] } : {}),
  };
}

function quadCenter(quad: unknown): { readonly x: number; readonly y: number } | null {
  if (!Array.isArray(quad) || quad.length < 8) return null;
  const nums = quad.slice(0, 8);
  if (!nums.every((n): n is number => typeof n === "number" && Number.isFinite(n))) return null;
  const x = ((nums[0] ?? 0) + (nums[2] ?? 0) + (nums[4] ?? 0) + (nums[6] ?? 0)) / 4;
  const y = ((nums[1] ?? 0) + (nums[3] ?? 0) + (nums[5] ?? 0) + (nums[7] ?? 0)) / 4;
  return { x: Math.round(x), y: Math.round(y) };
}

function parseRoleSelector(selector: string): { readonly role: string; readonly name?: string } | null {
  const match = /^role=([a-zA-Z0-9_-]+)(?:\[name=("(?:[^"\\]|\\.)*")(?:\s+s)?\])?$/.exec(selector.trim());
  if (!match) return null;
  const role = match[1]?.toLowerCase();
  if (!role) return null;
  if (match[2] === undefined) return { role };
  try {
    const name = JSON.parse(match[2]) as unknown;
    return typeof name === "string" ? { role, name } : null;
  } catch {
    return null;
  }
}

function findByRoleSelector(obs: Observation, parsed: { readonly role: string; readonly name?: string }): ObservedElement | null {
  return (
    obs.elements.find(
      (el) =>
        el.role.toLowerCase() === parsed.role &&
        (parsed.name === undefined || el.name === parsed.name || el.text === parsed.name),
    ) ?? null
  );
}

async function resolveTargetNode(
  port: AutomationPort,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
): Promise<{ readonly backendNodeId: number } | ScreenTabOutcome> {
  if (target.kind === "ref") return { backendNodeId: target.elementRef.backendNodeId };
  if (target.kind === "selector") {
    const roleQuery = parseRoleSelector(target.selector);
    if (roleQuery) {
      const obs = await port.observe(tabRef);
      if (isRefusal(obs)) return refused(obs.reason);
      const match = findByRoleSelector(obs, roleQuery);
      return match ? { backendNodeId: match.backendNodeId } : refused("field_mismatch");
    }
    const found = await port.querySelector(tabRef, target.selector);
    if (isRefusal(found)) return refused(found.reason);
    if (found.backendNodeId === null) return refused("field_mismatch");
    return { backendNodeId: found.backendNodeId };
  }
  return refused("params_not_allowed");
}

interface StepState {
  effectStarted: boolean;
  readonly deadline: number;
  readonly now: () => number;
}

const screenshotScales = new WeakMap<AutomationPort, Map<string, { readonly generation: number; readonly scaleX: number; readonly scaleY: number }>>();

function recordScreenshotScale(port: AutomationPort, tabRef: AgentTabRef, width: number, height: number, cssWidth?: number, cssHeight?: number): void {
  const scaleX = cssWidth !== undefined && cssWidth > 0 && width > 0 ? width / cssWidth : 1;
  const scaleY = cssHeight !== undefined && cssHeight > 0 && height > 0 ? height / cssHeight : 1;
  let byTab = screenshotScales.get(port);
  if (!byTab) {
    byTab = new Map();
    screenshotScales.set(port, byTab);
  }
  byTab.set(tabRef.tabId, { generation: tabRef.generation, scaleX, scaleY });
}

function toCssPoint(port: AutomationPort, tabRef: AgentTabRef, point: { readonly x: number; readonly y: number }): { readonly x: number; readonly y: number } {
  const entry = screenshotScales.get(port)?.get(tabRef.tabId);
  if (!entry || entry.generation !== tabRef.generation || (entry.scaleX === 1 && entry.scaleY === 1)) return point;
  return { x: Math.round(point.x / entry.scaleX), y: Math.round(point.y / entry.scaleY) };
}

const failStep = (state: StepState, reason: string): ScreenTabOutcome =>
  state.effectStarted ? { kind: "unknown", reason: "lost_channel" } : refused(reason);

async function resolveTargetPoint(
  port: AutomationPort,
  lease: CdpLease,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
  scrollStepId: string,
  state: StepState,
): Promise<{ readonly x: number; readonly y: number } | ScreenTabOutcome> {
  if (target.kind === "point") return toCssPoint(port, tabRef, target.point);
  const node = await resolveTargetNode(port, tabRef, target);
  if ("kind" in node) return state.effectStarted ? { kind: "unknown", reason: "lost_channel" } : node;
  const scrolled = await sendEffectStep(lease, "DOM.scrollIntoViewIfNeeded", { backendNodeId: node.backendNodeId }, scrollStepId, state);
  if ("kind" in scrolled) return scrolled;
  if (state.now() >= state.deadline) return failStep(state, "expired");
  const quadsRes = await lease.send("DOM.getContentQuads", { backendNodeId: node.backendNodeId });
  if (!isRefusal(quadsRes)) {
    const quads = quadsRes.result["quads"];
    if (Array.isArray(quads) && quads.length > 0) {
      const center = quadCenter(quads[0]);
      if (center) return center;
    }
  }
  if (state.now() >= state.deadline) return failStep(state, "expired");
  const boxRes = await lease.send("DOM.getBoxModel", { backendNodeId: node.backendNodeId });
  if (isRefusal(boxRes)) return failStep(state, boxRes.reason);
  const model = boxRes.result["model"] as Record<string, CdpProjected> | undefined;
  const center = quadCenter(model?.["content"]);
  return center ?? failStep(state, "unavailable");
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

/** Linear-time wildcard matcher (`*` and `?`) with zero regex backtracking. */
function globMatches(pattern: string, value: string): boolean {
  let p = 0;
  let v = 0;
  let star = -1;
  let match = 0;
  while (v < value.length) {
    if (p < pattern.length && (pattern[p] === "?" || pattern[p] === value[v])) {
      p += 1;
      v += 1;
    } else if (p < pattern.length && pattern[p] === "*") {
      star = p;
      match = v;
      p += 1;
    } else if (star !== -1) {
      p = star + 1;
      match += 1;
      v = match;
    } else {
      return false;
    }
  }
  while (p < pattern.length && pattern[p] === "*") p += 1;
  return p === pattern.length;
}

function findElementForTarget(
  port: AutomationPort,
  tabRef: AgentTabRef,
  obs: Observation,
  target: ScreenTabTarget,
  resolvedNodeId: number | null,
): ObservedElement | null {
  if (target.kind === "ref") {
    return obs.elements.find((el) => el.backendNodeId === target.elementRef.backendNodeId) ?? null;
  }
  if (target.kind === "selector") {
    if (resolvedNodeId === null) return null;
    return obs.elements.find((el) => el.backendNodeId === resolvedNodeId) ?? null;
  }
  const { x, y } = toCssPoint(port, tabRef, target.point);
  return (
    obs.elements.find(
      (el) =>
        el.bounds !== undefined &&
        x >= el.bounds.x &&
        x <= el.bounds.x + el.bounds.width &&
        y >= el.bounds.y &&
        y <= el.bounds.y + el.bounds.height,
    ) ?? null
  );
}

async function checkCondition(
  port: AutomationPort,
  tabRef: AgentTabRef,
  condition: ScreenTabCondition,
): Promise<{ readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: string } | ScreenTabOutcome> {
  const status = await port.tabStatus(tabRef);
  if (isRefusal(status)) return refused(status.reason);
  let met = true;
  if (condition.loadState !== undefined && status.navPhase !== condition.loadState) met = false;
  if (met && condition.urlIncludes !== undefined && !status.url.includes(condition.urlIncludes)) met = false;
  if (met && condition.urlGlob !== undefined && !globMatches(condition.urlGlob, status.url)) met = false;

  const needsObserve = condition.text !== undefined || condition.target !== undefined;
  if (met && needsObserve) {
    const obs = await port.observe(tabRef);
    if (isRefusal(obs)) return refused(obs.reason);
    if (condition.text !== undefined) {
      const needle = condition.text;
      const hasText =
        obs.title.includes(needle) ||
        obs.elements.some((el) => (el.text?.includes(needle) ?? false) || (el.name?.includes(needle) ?? false));
      if (!hasText) met = false;
    }
    if (met && condition.target !== undefined) {
      let element: ObservedElement | null = null;
      if (condition.target.kind === "selector") {
        const roleQuery = parseRoleSelector(condition.target.selector);
        if (roleQuery) {
          element = findByRoleSelector(obs, roleQuery);
        } else {
          const queried = await port.querySelector(tabRef, condition.target.selector);
          if (isRefusal(queried)) return refused(queried.reason);
          element = findElementForTarget(port, tabRef, obs, condition.target, queried.backendNodeId);
        }
      } else {
        element = findElementForTarget(port, tabRef, obs, condition.target, null);
      }
      if (!element) {
        met = condition.state === "hidden" || condition.state === "detached";
      } else {
        const states = element.states ?? [];
        if (condition.enabled !== undefined) {
          const isEnabled = !states.includes("disabled");
          if (isEnabled !== condition.enabled) met = false;
        }
        if (met && condition.checked !== undefined) {
          const isChecked = element.field?.checked ?? states.includes("checked");
          if (isChecked !== condition.checked) met = false;
        }
        if (met && condition.selected !== undefined) {
          const isSelected = states.includes("selected");
          if (isSelected !== condition.selected) met = false;
        }
        if (met && condition.state !== undefined) {
          if (condition.state === "visible") {
            if (states.includes("offscreen") || states.includes("occluded")) met = false;
          } else if (condition.state === "hidden") {
            if (!states.includes("offscreen") && !states.includes("occluded")) met = false;
          } else if (condition.state === "detached") {
            met = false;
          } else if (condition.state !== "attached") {
            if (!states.includes(condition.state as ObservedElement["states"] extends ReadonlyArray<infer S> | undefined ? S : never)) {
              met = false;
            }
          }
        }
      }
    }
  }
  return { met, url: status.url, title: status.title, navPhase: status.navPhase };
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

/** Handles tabless ops (`list_tabs`, `select_tab`). Returns null if op requires a `tabRef`. */
export async function serveTablessOp(
  port: AutomationPort,
  op: string,
  request: Record<string, unknown>,
  maxReplyBytes: number,
): Promise<ScreenTabOutcome | null> {
  if (op === "list_tabs") {
    const listed = await port.listTabs();
    if (isRefusal(listed)) return refused(listed.reason);
    const value = { tabs: listed.tabs };
    return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
  }
  if (op === "select_tab") {
    const tabId = request["tabId"];
    const url = request["url"];
    if ((tabId !== undefined && typeof tabId !== "string") || (url !== undefined && typeof url !== "string")) {
      return refused("params_not_allowed");
    }
    const selected = await port.selectTab({
      ...(typeof tabId === "string" ? { tabId } : {}),
      ...(typeof url === "string" ? { url } : {}),
    });
    if (isRefusal(selected)) return refused(selected.reason);
    return {
      kind: "ok",
      tabRef: selected.tabRef,
      value: { owner: selected.owner, url: selected.url, title: selected.title },
    };
  }
  return null;
}

/** Serves the 20 new per-tab operations (all ops beyond the original 7 and the 2 tabless ops). */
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
      if (!target || (button !== "left" && button !== "right") || !Number.isSafeInteger(count) || (count as number) < 1 || (count as number) > 3 || modifiers === null) {
        return refused("params_not_allowed");
      }
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "s0"), steps);
        if ("kind" in pt) return pt;
        return clickAt(lease, pt, { button, count: count as number, modifiers, id }, steps);
      });
    }
    case "hover": {
      const target = parseTarget(request["target"]);
      if (!target) return refused("params_not_allowed");
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "s0"), steps);
        if ("kind" in pt) return pt;
        const moved = await sendEffectStep(lease, "Input.dispatchMouseEvent", { type: "mouseMoved", x: pt.x, y: pt.y }, id, steps);
        return "kind" in moved ? moved : receiptToOutcome(moved.receipt);
      });
    }
    case "type_text": {
      const text = request["text"];
      if (typeof text !== "string") return refused("params_not_allowed");
      const rawTarget = request["target"];
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (rawTarget !== undefined && !target) return refused("params_not_allowed");
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        if (target) {
          const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "c0"), steps);
          if ("kind" in pt) return pt;
          const clicked = await clickAt(lease, pt, { button: "left", count: 1, modifiers: 0, id, stepPrefix: "c" }, steps);
          if (clicked.kind !== "ok") return clicked;
        }
        const inserted = await sendEffectStep(lease, "Input.insertText", { text }, id, steps);
        return "kind" in inserted ? inserted : receiptToOutcome(inserted.receipt);
      });
    }
    case "press_key": {
      const key = request["key"];
      const modifiers = parseModifiers(request["modifiers"]);
      if (typeof key !== "string" || key.length === 0 || key.length > 64 || modifiers === null) {
        return refused("params_not_allowed");
      }
      const desc = keyDescriptor(key, modifiers);
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        const downParams: Record<string, unknown> = {
          type: "keyDown",
          key: desc.key,
          modifiers,
          ...(desc.code !== undefined ? { code: desc.code } : {}),
          ...(desc.vk !== undefined ? { windowsVirtualKeyCode: desc.vk } : {}),
          ...(desc.text !== undefined ? { text: desc.text, unmodifiedText: desc.text } : {}),
        };
        const down = await sendEffectStep(lease, "Input.dispatchKeyEvent", downParams, id, steps);
        if ("kind" in down) return down;
        const upParams: Record<string, unknown> = {
          type: "keyUp",
          key: desc.key,
          modifiers,
          ...(desc.code !== undefined ? { code: desc.code } : {}),
          ...(desc.vk !== undefined ? { windowsVirtualKeyCode: desc.vk } : {}),
        };
        const up = await sendEffectStep(lease, "Input.dispatchKeyEvent", upParams, stepRequestId(id, "up"), steps);
        if ("kind" in up) return up;
        return receiptToOutcome(down.receipt);
      });
    }
    case "scroll": {
      const deltaX = request["deltaX"] ?? 0;
      const deltaY = request["deltaY"] ?? 0;
      const rawTarget = request["target"];
      const target = rawTarget === undefined ? undefined : parseTarget(rawTarget);
      if (
        (rawTarget !== undefined && !target) ||
        typeof deltaX !== "number" ||
        !Number.isFinite(deltaX) ||
        typeof deltaY !== "number" ||
        !Number.isFinite(deltaY)
      ) {
        return refused("params_not_allowed");
      }
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        let point: { readonly x: number; readonly y: number } = { x: 100, y: 100 };
        if (target) {
          const pt = await resolveTargetPoint(port, lease, tabRef, target, stepRequestId(id, "s0"), steps);
          if ("kind" in pt) return pt;
          point = pt;
        } else {
          const metrics = await lease.send("Page.getLayoutMetrics", {});
          if (!isRefusal(metrics)) {
            const vp = (metrics.result["cssLayoutViewport"] ?? metrics.result["layoutViewport"]) as Record<string, CdpProjected> | undefined;
            const w = typeof vp?.["clientWidth"] === "number" ? vp["clientWidth"] : 200;
            const h = typeof vp?.["clientHeight"] === "number" ? vp["clientHeight"] : 200;
            point = { x: Math.round(w / 2), y: Math.round(h / 2) };
          }
        }
        const wheel = await sendEffectStep(
          lease,
          "Input.dispatchMouseEvent",
          { type: "mouseWheel", x: point.x, y: point.y, deltaX, deltaY },
          id,
          steps,
        );
        return "kind" in wheel ? wheel : receiptToOutcome(wheel.receipt);
      });
    }
    case "set_value": {
      const target = parseTarget(request["target"]);
      const text = request["text"];
      if (!target || typeof text !== "string") return refused("params_not_allowed");
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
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
    }
    case "drag": {
      const from = parseTarget(request["from"]);
      const to = parseTarget(request["to"]);
      if (!from || !to) return refused("params_not_allowed");
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        const start = await resolveTargetPoint(port, lease, tabRef, from, stepRequestId(id, "f0"), steps);
        if ("kind" in start) return start;
        const end = await resolveTargetPoint(port, lease, tabRef, to, stepRequestId(id, "t0"), steps);
        if ("kind" in end) return end;
        const m0 = await sendEffectStep(lease, "Input.dispatchMouseEvent", { type: "mouseMoved", x: start.x, y: start.y }, stepRequestId(id, "m0"), steps);
        if ("kind" in m0) return m0;
        const p0 = await sendEffectStep(
          lease,
          "Input.dispatchMouseEvent",
          { type: "mousePressed", x: start.x, y: start.y, button: "left", clickCount: 1 },
          stepRequestId(id, "p0"),
          steps,
        );
        if ("kind" in p0) return p0;
        for (let step = 1; step <= 3; step += 1) {
          const frac = step / 4;
          const x = Math.round(start.x + (end.x - start.x) * frac);
          const y = Math.round(start.y + (end.y - start.y) * frac);
          const mid = await sendEffectStep(lease, "Input.dispatchMouseEvent", { type: "mouseMoved", x, y, buttons: 1 }, stepRequestId(id, `i${step}`), steps);
          if ("kind" in mid) return mid;
        }
        const mt = await sendEffectStep(lease, "Input.dispatchMouseEvent", { type: "mouseMoved", x: end.x, y: end.y, buttons: 1 }, stepRequestId(id, "mt"), steps);
        if ("kind" in mt) return mt;
        const rel = await sendEffectStep(
          lease,
          "Input.dispatchMouseEvent",
          { type: "mouseReleased", x: end.x, y: end.y, button: "left", clickCount: 1 },
          id,
          steps,
        );
        return "kind" in rel ? rel : receiptToOutcome(rel.receipt);
      });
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
          deadlineAt: deadline,
        }),
      );
    }
    case "select": {
      const target = parseTarget(request["target"]);
      const value = request["value"];
      const label = request["label"];
      if (
        !target ||
        (value !== undefined && typeof value !== "string") ||
        (label !== undefined && typeof label !== "string") ||
        (value === undefined && label === undefined)
      ) {
        return refused("params_not_allowed");
      }
      const node = await resolveTargetNode(port, tabRef, target);
      if ("kind" in node) return node;
      return receiptToOutcome(
        await port.selectOption(id, tabRef, node.backendNodeId, {
          ...(typeof value === "string" ? { value } : {}),
          ...(typeof label === "string" ? { label } : {}),
          deadlineAt: deadline,
        }),
      );
    }
    case "upload": {
      const target = parseTarget(request["target"]);
      const files = request["files"];
      if (!target || !Array.isArray(files) || !files.every((file): file is string => typeof file === "string")) {
        return refused("params_not_allowed");
      }
      const node = await resolveTargetNode(port, tabRef, target);
      if ("kind" in node) return node;
      return receiptToOutcome(await port.uploadFiles(id, tabRef, node.backendNodeId, files, { deadlineAt: deadline }));
    }
    case "reload": {
      const ignoreCache = request["ignoreCache"];
      if (ignoreCache !== undefined && typeof ignoreCache !== "boolean") return refused("params_not_allowed");
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        const res = await sendEffectStep(lease, "Page.reload", { ...(ignoreCache !== undefined ? { ignoreCache } : {}) }, id, steps);
        return "kind" in res ? res : receiptToOutcome(res.receipt);
      });
    }
    case "dialog": {
      const accept = request["accept"];
      const promptText = request["promptText"];
      if (typeof accept !== "boolean" || (promptText !== undefined && typeof promptText !== "string")) {
        return refused("params_not_allowed");
      }
      const steps = newSteps();
      return withLease(port, tabRef, async (lease) => {
        const res = await sendEffectStep(
          lease,
          "Page.handleJavaScriptDialog",
          { accept, ...(promptText !== undefined ? { promptText } : {}) },
          id,
          steps,
        );
        return "kind" in res ? res : receiptToOutcome(res.receipt);
      });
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
    case "read_page": {
      const maxChars = request["maxChars"];
      if (maxChars !== undefined && (!Number.isSafeInteger(maxChars) || (maxChars as number) < 1)) {
        return refused("params_not_allowed");
      }
      const cap = typeof maxChars === "number" ? maxChars : undefined;
      // Leave headroom in observe()'s total text budget for title/url/frame slots so small maxChars still reads body text.
      const obs = await port.observe(tabRef, cap !== undefined ? { limits: { maxTextChars: cap + 16_384 } } : undefined);
      if (isRefusal(obs)) return refused(obs.reason);
      const chunks: string[] = [];
      for (const el of obs.elements) {
        if (el.omitted !== undefined) continue;
        const piece = el.text?.trim() || (el.role !== "text" ? el.name?.trim() : "");
        if (piece) chunks.push(piece);
      }
      let text = chunks.join("\n");
      let cut = false;
      if (cap !== undefined && text.length > cap) {
        text = text.slice(0, cap);
        cut = true;
      }
      const value = { url: obs.url, title: obs.title, text, truncated: obs.truncated || cut, omitted: obs.omitted };
      return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
    }
    case "screenshot": {
      const captured = await port.capturePng(tabRef, { deadlineAt: deadline });
      if (isRefusal(captured)) return refused(captured.reason);
      recordScreenshotScale(port, tabRef, captured.width, captured.height, captured.cssWidth, captured.cssHeight);
      const value = {
        mimeType: captured.mimeType,
        base64: Buffer.from(captured.png).toString("base64"),
        width: captured.width,
        height: captured.height,
      };
      return Buffer.byteLength(JSON.stringify(value), "utf8") <= maxReplyBytes ? { kind: "ok", value } : refused("unavailable");
    }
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
      const waitBudget = Math.min(typeof timeoutMs === "number" ? timeoutMs : 5_000, Math.max(0, deadline - now()));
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
    case "fill_secret": {
      const target = parseTarget(request["target"]);
      const origin = request["origin"];
      const text = request["text"];
      if (!target || target.kind === "point" || typeof origin !== "string" || origin.length === 0 || typeof text !== "string") {
        return refused("params_not_allowed");
      }
      const node = await resolveTargetNode(port, tabRef, target);
      if ("kind" in node) return node;
      return receiptToOutcome(await port.fillSecret(id, tabRef, { origin, backendNodeId: node.backendNodeId }, text, { deadlineAt: deadline }));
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
