// Verification, condition checking (S2-05), target resolution, and fail-closed post-action verification (S2-19)
// for ScreenRelay / ScreenTabOps.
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

export type ScreenTabTarget =
  | { readonly kind: "ref"; readonly elementRef: { readonly frameId?: string; readonly backendNodeId: number } }
  | { readonly kind: "selector"; readonly selector: string }
  | { readonly kind: "point"; readonly point: { readonly x: number; readonly y: number } };

export type ScreenTabLoadState = "idle" | "loading" | "loaded" | "failed" | "load" | "domContentLoaded" | "networkIdle";

export interface ScreenTabCondition {
  readonly text?: string;
  readonly value?: string;
  readonly urlIncludes?: string;
  readonly urlGlob?: string;
  readonly loadState?: ScreenTabLoadState;
  readonly target?: ScreenTabTarget;
  readonly enabled?: boolean;
  readonly checked?: boolean;
  readonly selected?: boolean;
  readonly state?: string;
}

export interface BrowserActionTargetSnapshot {
  readonly backendNodeId: number;
  readonly checked?: boolean;
  readonly filled?: boolean;
  readonly selected?: ReadonlyArray<string>;
  readonly selectedHash?: string;
  readonly states?: ReadonlyArray<string>;
  readonly text?: string;
  readonly textHash?: string;
  readonly valueHash?: string;
  readonly name?: string;
}

export interface BrowserActionSnapshot {
  readonly url?: string;
  readonly urlHash?: string;
  readonly surfaceGeneration?: number;
  readonly navPhase?: string;
  readonly scrollX?: number;
  readonly scrollY?: number;
  readonly dialogOpen?: boolean;
  readonly target?: BrowserActionTargetSnapshot | null;
}

export interface BrowserActionVerification {
  readonly verdict: "confirmed" | "unverifiable";
  readonly evidence: ReadonlyArray<string>;
}

const VALID_LOAD_STATES: ReadonlySet<string> = new Set([
  "idle",
  "loading",
  "loaded",
  "failed",
  "load",
  "domContentLoaded",
  "networkIdle",
]);

export const refused = (reason: string): ScreenTabOutcome => ({ kind: "refused", reason });

export const isRefusal = (value: unknown): value is AutomationRefusal =>
  typeof value === "object" && value !== null && (value as { kind?: unknown }).kind === "refused";

export function receiptToOutcome(receipt: AutomationReceipt): ScreenTabOutcome {
  if (receipt.kind === "dispatched") return { kind: "ok", receipt: { kind: "dispatched", requestId: receipt.requestId } };
  if (receipt.kind === "refused") return refused(receipt.reason);
  return { kind: "unknown", reason: receipt.reason };
}

export function parseTarget(raw: unknown): ScreenTabTarget | null {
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

export function parseCondition(raw: unknown): ScreenTabCondition | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const loadState = obj["loadState"];
  if (loadState !== undefined && (typeof loadState !== "string" || !VALID_LOAD_STATES.has(loadState))) {
    return null;
  }
  let target: ScreenTabTarget | undefined;
  if (obj["target"] !== undefined) {
    const parsed = parseTarget(obj["target"]);
    if (!parsed) return null;
    target = parsed;
  }
  if (obj["text"] !== undefined && typeof obj["text"] !== "string") return null;
  if (obj["value"] !== undefined && typeof obj["value"] !== "string") return null;
  if (obj["urlIncludes"] !== undefined && typeof obj["urlIncludes"] !== "string") return null;
  if (obj["urlGlob"] !== undefined && typeof obj["urlGlob"] !== "string") return null;
  if (obj["enabled"] !== undefined && typeof obj["enabled"] !== "boolean") return null;
  if (obj["checked"] !== undefined && typeof obj["checked"] !== "boolean") return null;
  if (obj["selected"] !== undefined && typeof obj["selected"] !== "boolean") return null;
  if (obj["state"] !== undefined && typeof obj["state"] !== "string") return null;
  return {
    ...(typeof obj["text"] === "string" ? { text: obj["text"] } : {}),
    ...(typeof obj["value"] === "string" ? { value: obj["value"] } : {}),
    ...(typeof obj["urlIncludes"] === "string" ? { urlIncludes: obj["urlIncludes"] } : {}),
    ...(typeof obj["urlGlob"] === "string" ? { urlGlob: obj["urlGlob"] } : {}),
    ...(typeof loadState === "string" ? { loadState: loadState as ScreenTabLoadState } : {}),
    ...(target !== undefined ? { target } : {}),
    ...(typeof obj["enabled"] === "boolean" ? { enabled: obj["enabled"] } : {}),
    ...(typeof obj["checked"] === "boolean" ? { checked: obj["checked"] } : {}),
    ...(typeof obj["selected"] === "boolean" ? { selected: obj["selected"] } : {}),
    ...(typeof obj["state"] === "string" ? { state: obj["state"] } : {}),
  };
}

export function parseRoleSelector(selector: string): { readonly role: string; readonly name?: string } | null {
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

export function findByRoleSelector(obs: Observation, parsed: { readonly role: string; readonly name?: string }): ObservedElement | null {
  return (
    obs.elements.find(
      (el) =>
        el.role.toLowerCase() === parsed.role &&
        (parsed.name === undefined || el.name === parsed.name || el.text === parsed.name),
    ) ?? null
  );
}

export async function resolveTargetNode(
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

const screenshotScales = new WeakMap<AutomationPort, Map<string, { readonly generation: number; readonly scaleX: number; readonly scaleY: number }>>();

export function recordScreenshotScale(
  port: AutomationPort,
  tabRef: AgentTabRef,
  width: number,
  height: number,
  cssWidth?: number,
  cssHeight?: number,
): void {
  const scaleX = cssWidth !== undefined && cssWidth > 0 && width > 0 ? width / cssWidth : 1;
  const scaleY = cssHeight !== undefined && cssHeight > 0 && height > 0 ? height / cssHeight : 1;
  let byTab = screenshotScales.get(port);
  if (!byTab) {
    byTab = new Map();
    screenshotScales.set(port, byTab);
  }
  byTab.set(tabRef.tabId, { generation: tabRef.generation, scaleX, scaleY });
}

export function toCssPoint(
  port: AutomationPort,
  tabRef: AgentTabRef,
  point: { readonly x: number; readonly y: number },
): { readonly x: number; readonly y: number } {
  const entry = screenshotScales.get(port)?.get(tabRef.tabId);
  if (!entry || entry.generation !== tabRef.generation || (entry.scaleX === 1 && entry.scaleY === 1)) return point;
  return { x: Math.round(point.x / entry.scaleX), y: Math.round(point.y / entry.scaleY) };
}

/** Linear-time wildcard matcher (`*` and `?`) with zero regex backtracking. */
export function globMatches(pattern: string, value: string): boolean {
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

export function findElementForTarget(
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

// Note: Playwright's "load", "domContentLoaded", and "networkIdle" currently map to navPhase === "loaded"
// on AutomationNavState (which exposes coarse idle/loading/loaded/failed phases).
function loadStateMet(navPhase: string, expected: ScreenTabLoadState): boolean {
  if (expected === "load" || expected === "domContentLoaded" || expected === "networkIdle") {
    return navPhase === "loaded";
  }
  return navPhase === expected;
}

export async function checkCondition(
  port: AutomationPort,
  tabRef: AgentTabRef,
  condition: ScreenTabCondition,
): Promise<{ readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: string } | ScreenTabOutcome> {
  const status = await port.tabStatus(tabRef);
  if (isRefusal(status)) return refused(status.reason);
  let met = true;
  if (condition.loadState !== undefined && !loadStateMet(status.navPhase, condition.loadState)) met = false;
  if (met && condition.urlIncludes !== undefined && !status.url.includes(condition.urlIncludes)) met = false;
  if (met && condition.urlGlob !== undefined && !globMatches(condition.urlGlob, status.url)) met = false;

  const needsObserve = condition.text !== undefined || condition.target !== undefined || condition.value !== undefined;
  if (met && needsObserve) {
    const obs = await port.observe(tabRef);
    if (isRefusal(obs)) return refused(obs.reason);
    if (condition.text !== undefined) {
      const needle = condition.text;
      // Match visible, non-omitted page elements only (never obs.title).
      const hasText = obs.elements.some(
        (el) =>
          el.omitted === undefined &&
          !(el.states?.includes("offscreen") || el.states?.includes("occluded")) &&
          ((el.text?.includes(needle) ?? false) || (el.name?.includes(needle) ?? false)),
      );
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
        if (met && condition.value !== undefined) {
          if (element.omitted === "sensitive") {
            met = false;
          } else if (element.field?.selected?.includes(condition.value)) {
            met = true;
          } else if (typeof port.matchElementValue === "function") {
            const matched = await port.matchElementValue(tabRef, element.backendNodeId, condition.value);
            if (isRefusal(matched)) return refused(matched.reason);
            if (!matched.matches) met = false;
          } else if (element.text !== condition.value && element.name !== condition.value) {
            met = false;
          }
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
    } else if (met && condition.value !== undefined) {
      const want = condition.value;
      const anyMatch = obs.elements.some(
        (el) =>
          el.omitted !== "sensitive" &&
          ((el.field?.selected?.includes(want) ?? false) || el.text === want || el.name === want),
      );
      if (!anyMatch) met = false;
    }
  }
  return { met, url: status.url, title: status.title, navPhase: status.navPhase };
}

function sameStringList(a: ReadonlyArray<string> | undefined, b: ReadonlyArray<string> | undefined): boolean {
  const left = a ?? [];
  const right = b ?? [];
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

/**
 * Classifies post-action browser verification strictly from observable pre/post snapshots.
 * Returns "confirmed" ONLY when a concrete observable change occurred; never fabricates confirmation.
 */
export function classifyBrowserActionOutcome(
  op: string,
  before: BrowserActionSnapshot | null,
  after: BrowserActionSnapshot | null,
): BrowserActionVerification {
  if (!before || !after) return { verdict: "unverifiable", evidence: [] };
  const evidence: string[] = [];
  if (
    (before.url !== undefined && after.url !== undefined && before.url !== after.url) ||
    (before.urlHash !== undefined && after.urlHash !== undefined && before.urlHash !== after.urlHash)
  ) {
    evidence.push("observed:url_changed");
  }
  if (
    before.surfaceGeneration !== undefined &&
    after.surfaceGeneration !== undefined &&
    before.surfaceGeneration !== after.surfaceGeneration
  ) {
    evidence.push("observed:navigation");
  }
  if (
    op === "scroll" &&
    before.scrollX !== undefined &&
    after.scrollX !== undefined &&
    before.scrollY !== undefined &&
    after.scrollY !== undefined &&
    (before.scrollX !== after.scrollX || before.scrollY !== after.scrollY)
  ) {
    evidence.push("observed:scroll_changed");
  }
  if (before.dialogOpen !== undefined && after.dialogOpen !== undefined && before.dialogOpen !== after.dialogOpen) {
    evidence.push("observed:state_changed");
  }
  if (before.target !== undefined && after.target !== undefined) {
    if ((before.target === null) !== (after.target === null)) {
      evidence.push("observed:dom_changed");
    } else if (before.target !== null && after.target !== null) {
      // Exclude "focused" alone so a click that merely moves focus does not count as a confirmed state change (R2-P3-2).
      const beforeStates = (before.target.states ?? []).filter((s) => s !== "focused");
      const afterStates = (after.target.states ?? []).filter((s) => s !== "focused");
      if (before.target.checked !== after.target.checked || !sameStringList(beforeStates, afterStates)) {
        evidence.push("observed:state_changed");
      }
      if (
        before.target.filled !== after.target.filled ||
        !sameStringList(before.target.selected, after.target.selected) ||
        (before.target.selectedHash !== undefined &&
          after.target.selectedHash !== undefined &&
          before.target.selectedHash !== after.target.selectedHash) ||
        (before.target.valueHash !== undefined &&
          after.target.valueHash !== undefined &&
          before.target.valueHash !== after.target.valueHash)
      ) {
        evidence.push("observed:value_changed");
      }
      if (
        before.target.text !== after.target.text ||
        before.target.name !== after.target.name ||
        (before.target.textHash !== undefined &&
          after.target.textHash !== undefined &&
          before.target.textHash !== after.target.textHash)
      ) {
        evidence.push("observed:dom_changed");
      }
    }
  }
  return evidence.length > 0 ? { verdict: "confirmed", evidence } : { verdict: "unverifiable", evidence: [] };
}

/**
 * Best-effort lightweight snapshot for S2-19 verification; never throws, never fails a dispatched action,
 * and NEVER calls port.observe() (avoids admitting page text into DeliverySession on every action).
 */
export async function captureActionSnapshot(
  port: AutomationPort,
  tabRef: AgentTabRef,
  options?: {
    readonly lease?: CdpLease;
    readonly readScroll?: boolean;
    readonly targetBackendNodeId?: number;
    readonly readDialog?: boolean;
    readonly deadline?: number;
    readonly now?: () => number;
  },
): Promise<BrowserActionSnapshot | null> {
  const hasProbe = typeof port.actionProbe === "function";
  const hasStatus = typeof port.tabStatus === "function";
  if (!hasProbe && !hasStatus) return null;
  if (options?.deadline !== undefined && options.now && options.now() >= options.deadline) return null;
  try {
    let url: string | undefined;
    let urlHash: string | undefined;
    let surfaceGeneration: number | undefined;
    let navPhase: string | undefined;
    let dialogOpen: boolean | undefined;
    let target: BrowserActionTargetSnapshot | null | undefined;
    if (hasProbe && port.actionProbe) {
      const probed = await port.actionProbe(tabRef, {
        ...(options?.targetBackendNodeId !== undefined ? { backendNodeId: options.targetBackendNodeId } : {}),
        ...(options?.readDialog ? { readDialog: true } : {}),
      });
      if (isRefusal(probed)) return null;
      urlHash = probed.urlHash;
      surfaceGeneration = probed.surfaceGeneration;
      navPhase = probed.navPhase;
      dialogOpen = probed.dialogOpen;
      if (options?.targetBackendNodeId !== undefined && probed.target !== undefined) {
        target = probed.target.exists
          ? {
              backendNodeId: options.targetBackendNodeId,
              ...(probed.target.checked !== undefined ? { checked: probed.target.checked } : {}),
              ...(probed.target.filled !== undefined ? { filled: probed.target.filled } : {}),
              ...(probed.target.selectedHash !== undefined ? { selectedHash: probed.target.selectedHash } : {}),
              ...(probed.target.states !== undefined ? { states: probed.target.states } : {}),
              ...(probed.target.textHash !== undefined ? { textHash: probed.target.textHash } : {}),
              ...(probed.target.valueHash !== undefined ? { valueHash: probed.target.valueHash } : {}),
            }
          : null;
      }
    } else if (hasStatus) {
      const status = await port.tabStatus(tabRef);
      if (isRefusal(status)) return null;
      url = status.url;
      surfaceGeneration = status.surfaceGeneration;
      navPhase = status.navPhase;
    }
    let scrollX: number | undefined;
    let scrollY: number | undefined;
    if (options?.readScroll && options.lease) {
      const metrics = await options.lease.send("Page.getLayoutMetrics", {});
      if (!isRefusal(metrics)) {
        const vp = (metrics.result["cssLayoutViewport"] ?? metrics.result["layoutViewport"]) as Record<string, CdpProjected> | undefined;
        if (typeof vp?.["pageX"] === "number") scrollX = vp["pageX"];
        if (typeof vp?.["pageY"] === "number") scrollY = vp["pageY"];
      }
    }
    return {
      ...(url !== undefined ? { url } : {}),
      ...(urlHash !== undefined ? { urlHash } : {}),
      ...(surfaceGeneration !== undefined ? { surfaceGeneration } : {}),
      ...(navPhase !== undefined ? { navPhase } : {}),
      ...(scrollX !== undefined ? { scrollX } : {}),
      ...(scrollY !== undefined ? { scrollY } : {}),
      ...(dialogOpen !== undefined ? { dialogOpen } : {}),
      ...(target !== undefined ? { target } : {}),
    };
  } catch {
    return null;
  }
}

export function attachVerification(outcome: ScreenTabOutcome, verification: BrowserActionVerification): ScreenTabOutcome {
  if (outcome.kind !== "ok" || verification.verdict !== "confirmed" || verification.evidence.length === 0) {
    return outcome;
  }
  const existing =
    typeof outcome.value === "object" && outcome.value !== null && !Array.isArray(outcome.value)
      ? (outcome.value as Record<string, unknown>)
      : {};
  return {
    ...outcome,
    value: {
      ...existing,
      _verification: { verdict: "confirmed", evidence: [...verification.evidence] },
    },
  };
}
