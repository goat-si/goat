// Verification, condition checking (S2-05), target resolution, and fail-closed post-action verification (S2-19)
// for ScreenRelay / ScreenTabOps.
import type {
  ActionProbeResult,
  AgentTabRef,
  AutomationPort,
  AutomationReceipt,
  AutomationRefusal,
  CdpLease,
  CdpProjected,
} from "../preview/automation/AutomationPort.ts";
import type { Observation, ObservedElement } from "../preview/automation/Observation.ts";
import { witnessMutationEvidence, type PageActionWitness } from "@goat2/secret-redaction";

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
  | {
      readonly kind: "point";
      readonly point: {
        readonly x: number;
        readonly y: number;
        readonly observationId?: string;
        readonly regionId?: string;
        readonly coordinateSpace?: "css" | "screenshot";
      };
    };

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

export interface BrowserActionActiveElementSnapshot {
  readonly tagName?: string;
  readonly backendNodeId?: number;
  /** The in-page witness's per-document id for the focused element (identity only). */
  readonly focusId?: number;
  readonly expanded?: boolean;
  readonly filled?: boolean;
  readonly valueHash?: string;
  readonly textHash?: string;
  readonly selectionStart?: number;
  readonly selectionEnd?: number;
  readonly checked?: boolean;
}

export interface BrowserActionSnapshot {
  readonly url?: string;
  readonly urlHash?: string;
  readonly surfaceGeneration?: number;
  readonly navPhase?: string;
  readonly scrollX?: number;
  readonly scrollY?: number;
  readonly innerScrollX?: number;
  readonly innerScrollY?: number;
  readonly dialogOpen?: boolean;
  readonly target?: BrowserActionTargetSnapshot | null;
  readonly activeElement?: BrowserActionActiveElementSnapshot | null;
  readonly witness?: Omit<PageActionWitness, "activeElement">;
}

/** Bounded post-action settle grace (ms) matching GOAT 1 clickEffect settle timing. */
export const POST_ACTION_SETTLE_MS = 50;
const POST_ACTION_DEADLINE_HEADROOM_MS = 5;

/** Self-contained expression returning only non-reversible hashes & booleans for document.activeElement, omitting hashes/offsets on sensitive fields. */
export const ACTIVE_ELEMENT_PROBE_EXPRESSION = `(function() {
  var el = document.activeElement;
  if (!el || el === document.body || el === document.documentElement) return null;
  function hashText(str) {
    var h1 = 0x811c9dc5;
    var h2 = 0x811c9dc5;
    for (var i = 0; i < str.length; i += 1) {
      var c = str.charCodeAt(i);
      h1 = Math.imul(h1 ^ c, 0x01000193) >>> 0;
      h2 = Math.imul(h2 ^ (c + i), 0x85ebca6b) >>> 0;
    }
    return h1.toString(16).padStart(8, "0") + h2.toString(16).padStart(8, "0");
  }
  function getAttr(name) {
    return typeof el.getAttribute === "function" ? (el.getAttribute(name) || "") : "";
  }
  var tag = (el.tagName || "").toUpperCase();
  var type = tag === "INPUT" ? String(el.type || getAttr("type") || "text").toLowerCase() : "";
  var nonSensitiveTypes = { checkbox: true, radio: true, button: true, submit: true, reset: true, image: true, range: true, color: true, file: true };
  var ac = getAttr("autocomplete").toLowerCase();
  var style = typeof window !== "undefined" && typeof window.getComputedStyle === "function" ? window.getComputedStyle(el) : null;
  var rawSec = style ? ((typeof style.getPropertyValue === "function" ? style.getPropertyValue("-webkit-text-security") : "") || style.webkitTextSecurity || "") : "";
  var maskedByCss = String(rawSec).trim().toLowerCase() !== "" && String(rawSec).trim().toLowerCase() !== "none";
  var hints = [el.name || "", el.id || "", getAttr("name"), getAttr("id"), getAttr("aria-label"), getAttr("placeholder"), getAttr("title")];
  var labelledBy = getAttr("aria-labelledby").trim();
  if (labelledBy && typeof document.getElementById === "function") {
    var ids = labelledBy.split(/\\s+/);
    for (var li = 0; li < ids.length; li += 1) {
      var ref = document.getElementById(ids[li]);
      if (ref && ref.textContent) hints.push(ref.textContent);
    }
  }
  if (el.labels && el.labels.length > 0) {
    for (var lj = 0; lj < el.labels.length; lj += 1) {
      if (el.labels[lj] && el.labels[lj].textContent) hints.push(el.labels[lj].textContent);
    }
  }
  var elId = getAttr("id") || el.id || "";
  if (elId && typeof document.querySelector === "function") {
    try {
      var esc = typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(elId) : elId.replace(/["\\\\]/g, "\\\\$&");
      var fl = document.querySelector('label[for="' + esc + '"]');
      if (fl && fl.textContent) hints.push(fl.textContent);
    } catch (e) {}
  }
  if (typeof el.closest === "function") {
    var pl = el.closest("label");
    if (pl && pl.textContent) hints.push(pl.textContent);
  }
  var sensitiveHintRe = /(?:passw(?:or)?d|passwd|secret|token|otp|totp|2fa|mfa|verification[-_ ]?code|pin[-_ ]?code|cvv|cvc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|private[-_ ]?key|비밀\\s*번호|패스워드|암호|인증\\s*번호|보안\\s*문자|보안\\s*코드|주민\\s*(?:등록\\s*)?번호|카드\\s*번호|유효\\s*기간|간편\\s*비밀\\s*번호|결제\\s*비밀\\s*번호|계좌\\s*번호|생년\\s*월일)/i;
  var sensitive = false;
  if (!(tag === "INPUT" && nonSensitiveTypes[type])) {
    sensitive =
      type === "password" ||
      maskedByCss ||
      ac.indexOf("password") !== -1 ||
      ac.indexOf("cc-") !== -1 ||
      ac === "one-time-code" ||
      sensitiveHintRe.test(hints.join(" "));
  }
  var out = { tagName: tag };
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
    var val = typeof el.value === "string" ? el.value : "";
    out.filled = val.length > 0;
    if (typeof el.checked === "boolean" && (type === "checkbox" || type === "radio")) out.checked = el.checked;
    if (!sensitive) {
      out.valueHash = hashText(val);
      if (typeof el.selectionStart === "number") out.selectionStart = el.selectionStart;
      if (typeof el.selectionEnd === "number") out.selectionEnd = el.selectionEnd;
    }
  } else if (el.isContentEditable) {
    var txt = el.textContent || "";
    out.filled = txt.length > 0;
    if (!sensitive) {
      out.valueHash = hashText(txt);
      out.textHash = hashText(txt);
    }
  } else if (!sensitive) {
    var text = (el.textContent || "").trim();
    out.textHash = hashText(text);
  }
  return out;
})()`;

export function parseActiveElementProbe(raw: unknown): BrowserActionActiveElementSnapshot | null {
  if (raw === null || raw === undefined) return null;
  if (typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const out: {
    tagName?: string;
    backendNodeId?: number;
    filled?: boolean;
    valueHash?: string;
    textHash?: string;
    selectionStart?: number;
    selectionEnd?: number;
    checked?: boolean;
    focusId?: number;
    expanded?: boolean;
  } = {};
  if (typeof obj["tagName"] === "string" && obj["tagName"].length > 0 && obj["tagName"].length <= 64) out.tagName = obj["tagName"];
  if (typeof obj["backendNodeId"] === "number" && Number.isSafeInteger(obj["backendNodeId"]) && obj["backendNodeId"] > 0) {
    out.backendNodeId = obj["backendNodeId"];
  }
  if (typeof obj["filled"] === "boolean") out.filled = obj["filled"];
  if (typeof obj["valueHash"] === "string" && obj["valueHash"].length <= 64) out.valueHash = obj["valueHash"];
  if (typeof obj["textHash"] === "string" && obj["textHash"].length <= 64) out.textHash = obj["textHash"];
  if (typeof obj["selectionStart"] === "number" && Number.isSafeInteger(obj["selectionStart"]) && obj["selectionStart"] >= 0) {
    out.selectionStart = obj["selectionStart"];
  }
  if (typeof obj["selectionEnd"] === "number" && Number.isSafeInteger(obj["selectionEnd"]) && obj["selectionEnd"] >= 0) {
    out.selectionEnd = obj["selectionEnd"];
  }
  if (typeof obj["checked"] === "boolean") out.checked = obj["checked"];
  if (typeof obj["focusId"] === "number" && Number.isSafeInteger(obj["focusId"]) && obj["focusId"] > 0) out.focusId = obj["focusId"];
  if (typeof obj["expanded"] === "boolean") out.expanded = obj["expanded"];
  return Object.keys(out).length > 0 ? out : null;
}

/** Bounded post-action settle wait; never sleeps past POST_ACTION_SETTLE_MS or the cell deadline. */
export async function waitForPostActionSettle(options?: {
  readonly settleMs?: number;
  readonly deadline?: number;
  readonly now?: () => number;
  readonly sleep?: (ms: number) => Promise<void>;
}): Promise<number> {
  let ms = Math.min(POST_ACTION_SETTLE_MS, Math.max(0, options?.settleMs ?? POST_ACTION_SETTLE_MS));
  if (options?.deadline !== undefined && options.now) {
    const remaining = options.deadline - options.now();
    if (remaining <= POST_ACTION_DEADLINE_HEADROOM_MS) return 0;
    ms = Math.min(ms, Math.floor(remaining - POST_ACTION_DEADLINE_HEADROOM_MS));
  }
  if (ms <= 0) return 0;
  const sleep = options?.sleep ?? ((delay: number) => new Promise<void>((resolve) => setTimeout(resolve, delay)));
  await sleep(ms);
  return ms;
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
    const observationId = typeof coords["observationId"] === "string" && coords["observationId"].length > 0 ? coords["observationId"] : undefined;
    const regionId = typeof coords["regionId"] === "string" && coords["regionId"].length > 0 ? coords["regionId"] : undefined;
    const coordinateSpace = coords["coordinateSpace"] === "css" || coords["coordinateSpace"] === "screenshot" ? coords["coordinateSpace"] : undefined;
    return {
      kind: "point",
      point: {
        x: coords["x"],
        y: coords["y"],
        ...(observationId !== undefined ? { observationId } : {}),
        ...(regionId !== undefined ? { regionId } : {}),
        ...(coordinateSpace !== undefined ? { coordinateSpace } : {}),
      },
    };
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

import { findByRoleSelector, parseRoleSelector } from "./ScreenTabRoleMatch.ts";
import { NETWORK_RECORD_INCOMPLETE, networkIdleOf } from "./ScreenTabNetworkIdle.ts";
export { findByRoleSelector, parseRoleSelector };

export async function resolveTargetNode(
  port: AutomationPort,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
): Promise<{ readonly backendNodeId: number; readonly frameId?: string } | ScreenTabOutcome> {
  if (target.kind === "ref") {
    return {
      backendNodeId: target.elementRef.backendNodeId,
      ...(target.elementRef.frameId !== undefined ? { frameId: target.elementRef.frameId } : {}),
    };
  }
  if (target.kind === "selector") {
    const roleQuery = parseRoleSelector(target.selector);
    if (roleQuery) {
      const obs = await port.observe(tabRef);
      if (isRefusal(obs)) return refused(obs.reason);
      const match = findByRoleSelector(obs, roleQuery);
      return match ? { backendNodeId: match.backendNodeId, frameId: match.frameId } : refused("field_mismatch");
    }
    const found = await port.querySelector(tabRef, target.selector);
    if (isRefusal(found)) return refused(found.reason);
    if (found.backendNodeId === null) return refused("field_mismatch");
    return { backendNodeId: found.backendNodeId };
  }
  return refused("params_not_allowed");
}

interface ScreenshotScaleEntry {
  readonly generation: number;
  readonly scaleX: number;
  readonly scaleY: number;
  readonly offsetX: number;
  readonly offsetY: number;
}

const screenshotScales = new WeakMap<AutomationPort, Map<string, ScreenshotScaleEntry>>();

export function recordScreenshotScale(
  port: AutomationPort,
  tabRef: AgentTabRef,
  width: number,
  height: number,
  cssWidth?: number,
  cssHeight?: number,
  visualViewport?: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number },
): void {
  const effectiveCssWidth =
    visualViewport && visualViewport.scale > 0 && visualViewport.scale !== 1 && visualViewport.width > 0
      ? visualViewport.width
      : cssWidth;
  const effectiveCssHeight =
    visualViewport && visualViewport.scale > 0 && visualViewport.scale !== 1 && visualViewport.height > 0
      ? visualViewport.height
      : cssHeight;
  const scaleX = effectiveCssWidth !== undefined && effectiveCssWidth > 0 && width > 0 ? width / effectiveCssWidth : 1;
  const scaleY = effectiveCssHeight !== undefined && effectiveCssHeight > 0 && height > 0 ? height / effectiveCssHeight : 1;
  const offsetX = visualViewport && visualViewport.scale !== 1 ? visualViewport.offsetX : 0;
  const offsetY = visualViewport && visualViewport.scale !== 1 ? visualViewport.offsetY : 0;
  let byTab = screenshotScales.get(port);
  if (!byTab) {
    byTab = new Map();
    screenshotScales.set(port, byTab);
  }
  byTab.set(tabRef.tabId, { generation: tabRef.generation, scaleX, scaleY, offsetX, offsetY });
}

type PointWithSpace = { readonly x: number; readonly y: number; readonly observationId?: string; readonly regionId?: string; readonly coordinateSpace?: "css" | "screenshot" };

function mapScreenshotPoint(port: AutomationPort, tabRef: AgentTabRef, point: PointWithSpace, includeOffset: boolean): { readonly x: number; readonly y: number } {
  const isShot = point.coordinateSpace === "screenshot" || (point.observationId !== undefined && point.regionId !== undefined);
  if (!isShot) return { x: point.x, y: point.y };
  const entry = screenshotScales.get(port)?.get(tabRef.tabId);
  if (!entry || entry.generation !== tabRef.generation) return { x: point.x, y: point.y };
  const ox = includeOffset ? entry.offsetX : 0;
  const oy = includeOffset ? entry.offsetY : 0;
  if (entry.scaleX === 1 && entry.scaleY === 1 && ox === 0 && oy === 0) return { x: point.x, y: point.y };
  return { x: Math.round(point.x / entry.scaleX + ox), y: Math.round(point.y / entry.scaleY + oy) };
}

/** Visual-viewport CSS coordinates for Input.dispatchMouseEvent (Chromium adds visualViewport offset internally). */
export function toCssPoint(port: AutomationPort, tabRef: AgentTabRef, point: PointWithSpace): { readonly x: number; readonly y: number } {
  return mapScreenshotPoint(port, tabRef, point, false);
}

/** Layout-viewport CSS coordinates for hit-testing getBoundingClientRect() / observation bounds under pinch-zoom. */
export function toLayoutCssPoint(port: AutomationPort, tabRef: AgentTabRef, point: PointWithSpace): { readonly x: number; readonly y: number } {
  return mapScreenshotPoint(port, tabRef, point, true);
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
    return (
      obs.elements.find(
        (el) =>
          el.backendNodeId === target.elementRef.backendNodeId &&
          (target.elementRef.frameId === undefined || el.frameId === target.elementRef.frameId),
      ) ?? null
    );
  }
  if (target.kind === "selector") {
    if (resolvedNodeId === null) return null;
    return obs.elements.find((el) => el.backendNodeId === resolvedNodeId) ?? null;
  }
  const { x, y } = toLayoutCssPoint(port, tabRef, target.point);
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

// "load" and "domContentLoaded" both mean navPhase === "loaded" (AutomationNavState has coarse phases). For "networkIdle" that
// is only the first half: networkIdleOf (ScreenTabNetworkIdle.ts) answers the rest.
export function loadStateMet(navPhase: string, expected: ScreenTabLoadState): boolean {
  if (expected === "load" || expected === "domContentLoaded" || expected === "networkIdle") {
    return navPhase === "loaded";
  }
  return navPhase === expected;
}

export async function checkCondition(
  port: AutomationPort,
  tabRef: AgentTabRef,
  condition: ScreenTabCondition,
): Promise<{ readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: string; readonly reason?: string } | ScreenTabOutcome> {
  const status = await port.tabStatus(tabRef);
  if (isRefusal(status)) return refused(status.reason);
  const idle = await networkIdleOf(port, tabRef, condition.loadState);
  if (isRefusal(idle)) return refused(idle.reason);
  let met = idle === "quiet";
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
      const found = obs.elements.filter(
        (el) =>
          el.omitted === undefined &&
          !(el.states?.includes("offscreen") || el.states?.includes("occluded")) &&
          ((el.text?.includes(needle) ?? false) || (el.name?.includes(needle) ?? false)),
      );
      // The page knows exactly which words are in view, also of a text the observation cut short or shows only in part. It
      // is never asked about text that overlaps a secret (waitInPage refuses), and it does not read frames, closed shadow
      // roots and most names: what it did not find, and an out-of-view text a name or frame shows too, stay as observed.
      const read = port.waitInPage ? await port.waitInPage(tabRef, { text: needle, timeoutMs: 0 }) : null;
      const page = read === null || isRefusal(read) ? null : read;
      const mainFrameId = obs.frames[0]?.frameId;
      const ownTextOnly = found.every((el) => el.role === "text" && el.frameId === mainFrameId);
      const inView = page?.met === true || (found.length > 0 && !(page?.reason === "text_offscreen" && ownTextOnly));
      if (!inView) met = false;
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
            const matched = await port.matchElementValue(tabRef, element.backendNodeId, condition.value, element.frameId);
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
  return { met, url: status.url, title: status.title, navPhase: status.navPhase, ...(idle === "incomplete" ? { reason: NETWORK_RECORD_INCOMPLETE } : {}) };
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
  const pushEvidence = (item: string) => {
    if (!evidence.includes(item)) evidence.push(item);
  };
  const isTypeText = op === "type_text";
  if (
    !isTypeText &&
    ((before.url !== undefined && after.url !== undefined && before.url !== after.url) ||
      (before.urlHash !== undefined && after.urlHash !== undefined && before.urlHash !== after.urlHash))
  ) {
    pushEvidence("observed:url_changed");
  }
  if (
    !isTypeText &&
    before.surfaceGeneration !== undefined &&
    after.surfaceGeneration !== undefined &&
    before.surfaceGeneration !== after.surfaceGeneration
  ) {
    pushEvidence("observed:navigation");
  }
  if (op === "scroll") {
    const windowMoved =
      before.scrollX !== undefined &&
      after.scrollX !== undefined &&
      before.scrollY !== undefined &&
      after.scrollY !== undefined &&
      (before.scrollX !== after.scrollX || before.scrollY !== after.scrollY);
    const innerMoved =
      before.innerScrollX !== undefined &&
      after.innerScrollX !== undefined &&
      before.innerScrollY !== undefined &&
      after.innerScrollY !== undefined &&
      (before.innerScrollX !== after.innerScrollX || before.innerScrollY !== after.innerScrollY);
    if (windowMoved || innerMoved) {
      pushEvidence("observed:scroll_changed");
    }
  }
  if (!isTypeText && before.dialogOpen !== undefined && after.dialogOpen !== undefined && before.dialogOpen !== after.dialogOpen) {
    pushEvidence("observed:state_changed");
  }
  if (before.target !== undefined && after.target !== undefined) {
    if ((before.target === null) !== (after.target === null)) {
      if (!isTypeText) pushEvidence("observed:dom_changed");
    } else if (before.target !== null && after.target !== null) {
      const beforeFocused = (before.target.states ?? []).includes("focused");
      const afterFocused = (after.target.states ?? []).includes("focused");
      if (op === "click" && !beforeFocused && afterFocused) {
        pushEvidence("observed:focus_changed");
      }
      const beforeStates = (before.target.states ?? []).filter((s) => s !== "focused");
      const afterStates = (after.target.states ?? []).filter((s) => s !== "focused");
      if (!isTypeText && (before.target.checked !== after.target.checked || !sameStringList(beforeStates, afterStates))) {
        pushEvidence("observed:state_changed");
      }
      const targetFilledChanged =
        before.target.filled !== undefined &&
        after.target.filled !== undefined &&
        before.target.filled !== after.target.filled;
      const targetValueHashChanged =
        before.target.valueHash !== undefined &&
        after.target.valueHash !== undefined &&
        before.target.valueHash !== after.target.valueHash;
      if (
        targetFilledChanged ||
        targetValueHashChanged ||
        (!isTypeText &&
          (!sameStringList(before.target.selected, after.target.selected) ||
            (before.target.selectedHash !== undefined &&
              after.target.selectedHash !== undefined &&
              before.target.selectedHash !== after.target.selectedHash)))
      ) {
        pushEvidence("observed:value_changed");
      }
      if (
        !isTypeText &&
        (before.target.text !== after.target.text ||
          before.target.name !== after.target.name ||
          (before.target.textHash !== undefined &&
            after.target.textHash !== undefined &&
            before.target.textHash !== after.target.textHash))
      ) {
        pushEvidence("observed:dom_changed");
      }
    }
  }
  if (before.activeElement !== undefined && after.activeElement !== undefined) {
    if ((before.activeElement === null) !== (after.activeElement === null)) {
      // click only confirms gaining focus onto a non-null element (never blur-to-null); type_text never confirms on focus change alone.
      const clickGainedFocus = op === "click" && before.activeElement === null && after.activeElement !== null;
      if (clickGainedFocus || op === "press_key" || op === "evaluate") {
        pushEvidence("observed:focus_changed");
      }
    } else if (before.activeElement !== null && after.activeElement !== null) {
      const focusTargetChanged =
        (before.activeElement.backendNodeId !== undefined &&
          after.activeElement.backendNodeId !== undefined &&
          before.activeElement.backendNodeId !== after.activeElement.backendNodeId) ||
        (before.activeElement.focusId !== undefined &&
          after.activeElement.focusId !== undefined &&
          before.activeElement.focusId !== after.activeElement.focusId) ||
        (before.activeElement.tagName !== undefined &&
          after.activeElement.tagName !== undefined &&
          before.activeElement.tagName !== after.activeElement.tagName);
      if (focusTargetChanged && (op === "click" || op === "press_key" || op === "evaluate")) {
        pushEvidence("observed:focus_changed");
      }
      if (!isTypeText && !focusTargetChanged && (before.activeElement.checked !== after.activeElement.checked || before.activeElement.expanded !== after.activeElement.expanded)) {
        pushEvidence("observed:state_changed");
      }
      const activeFilledChanged =
        before.activeElement.filled !== undefined &&
        after.activeElement.filled !== undefined &&
        before.activeElement.filled !== after.activeElement.filled;
      const activeValueHashChanged =
        before.activeElement.valueHash !== undefined &&
        after.activeElement.valueHash !== undefined &&
        before.activeElement.valueHash !== after.activeElement.valueHash;
      const selectionMoved =
        op === "press_key" &&
        !focusTargetChanged &&
        ((before.activeElement.selectionStart !== undefined &&
          after.activeElement.selectionStart !== undefined &&
          before.activeElement.selectionStart !== after.activeElement.selectionStart) ||
          (before.activeElement.selectionEnd !== undefined &&
            after.activeElement.selectionEnd !== undefined &&
            before.activeElement.selectionEnd !== after.activeElement.selectionEnd));
      if ((!isTypeText || !focusTargetChanged) && (activeFilledChanged || activeValueHashChanged || selectionMoved)) {
        pushEvidence("observed:value_changed");
      }
      if (
        !isTypeText &&
        before.activeElement.textHash !== undefined &&
        after.activeElement.textHash !== undefined &&
        before.activeElement.textHash !== after.activeElement.textHash
      ) {
        pushEvidence("observed:dom_changed");
      }
    }
  }
  for (const item of witnessMutationEvidence(op, before.witness, after.witness)) pushEvidence(item);
  return evidence.length > 0 ? { verdict: "confirmed", evidence } : { verdict: "unverifiable", evidence: [] };
}

export interface CaptureActionSnapshotOptions {
  readonly lease?: CdpLease;
  readonly readScroll?: boolean;
  readonly targetBackendNodeId?: number;
  readonly targetFrameId?: string;
  readonly readDialog?: boolean;
  readonly readActiveElement?: boolean;
  readonly probeActiveElement?: () => Promise<BrowserActionActiveElementSnapshot | null | undefined>;
  readonly phase?: "before" | "after";
  readonly settleMs?: number;
  readonly sleep?: (ms: number) => Promise<void>;
  readonly deadline?: number;
  readonly now?: () => number;
  /** The before snapshot's witness: the after read settles in the page (first change or settleMs) instead of sleeping. */
  readonly witnessSince?: Omit<PageActionWitness, "activeElement">;
}

type ExtendedActionProbe = (
  ref: AgentTabRef,
  options?: Parameters<NonNullable<AutomationPort["actionProbe"]>>[1],
) => Promise<(ActionProbeResult & { readonly activeElement?: unknown }) | AutomationRefusal>;

/**
 * Best-effort lightweight snapshot for S2-19 / BD-213 verification; never throws, never fails a dispatched action,
 * and NEVER calls port.observe() (avoids admitting page text into DeliverySession on every action).
 */
export async function captureActionSnapshot(
  port: AutomationPort,
  tabRef: AgentTabRef,
  options?: CaptureActionSnapshotOptions,
): Promise<BrowserActionSnapshot | null> {
  const hasProbe = typeof port.actionProbe === "function";
  const hasStatus = typeof port.tabStatus === "function";
  if (!hasProbe && !hasStatus && !options?.probeActiveElement) return null;
  if (options?.deadline !== undefined && options.now && options.now() >= options.deadline) return null;
  const settleInPage = hasProbe && options?.witnessSince !== undefined;
  const settleOnHost = async () =>
    waitForPostActionSettle({
      ...(options?.settleMs !== undefined ? { settleMs: options.settleMs } : {}),
      ...(options?.deadline !== undefined ? { deadline: options.deadline } : {}),
      ...(options?.now ? { now: options.now } : {}),
      ...(options?.sleep ? { sleep: options.sleep } : {}),
    });
  const wantsSettle = options?.phase === "after" || (options?.settleMs !== undefined && options.settleMs > 0);
  if (wantsSettle && !settleInPage) {
    await settleOnHost();
    if (options?.deadline !== undefined && options.now && options.now() >= options.deadline) return null;
  }
  try {
    let url: string | undefined;
    let urlHash: string | undefined;
    let surfaceGeneration: number | undefined;
    let navPhase: string | undefined;
    let dialogOpen: boolean | undefined;
    let target: BrowserActionTargetSnapshot | null | undefined;
    let activeElement: BrowserActionActiveElementSnapshot | null | undefined;
    let witness: Omit<PageActionWitness, "activeElement"> | undefined;
    const shouldReadActive = options?.targetBackendNodeId === undefined && options?.readActiveElement !== false;
    if (hasProbe && port.actionProbe) {
      const probeFn = port.actionProbe as ExtendedActionProbe;
      const since = options?.witnessSince;
      const probeOnce = (inPageSettle: boolean) =>
        probeFn(tabRef, {
          ...(options?.targetBackendNodeId !== undefined ? { backendNodeId: options.targetBackendNodeId } : {}),
          ...(options?.targetFrameId !== undefined ? { frameId: options.targetFrameId } : {}),
          ...(options?.readDialog ? { readDialog: true } : {}),
          ...(shouldReadActive ? { readActiveElement: true } : {}),
          witness: inPageSettle && since
            ? { sinceMutSeq: since.mutSeq, sinceEventSeq: since.eventSeq, settleMs: Math.min(POST_ACTION_SETTLE_MS, options?.settleMs ?? POST_ACTION_SETTLE_MS) }
            : {},
        });
      let probed = await probeOnce(settleInPage && wantsSettle);
      if (!isRefusal(probed) && settleInPage && wantsSettle && probed.witness === undefined) {
        // The page could not run the witness (a blocked or replaced document): settle on the host and read again.
        await settleOnHost();
        probed = await probeOnce(false);
      }
      if (isRefusal(probed)) return null;
      witness = probed.witness;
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
      if (shouldReadActive && probed.activeElement !== undefined) {
        activeElement = parseActiveElementProbe(probed.activeElement);
      }
    } else if (hasStatus) {
      const status = await port.tabStatus(tabRef);
      if (isRefusal(status)) return null;
      url = status.url;
      surfaceGeneration = status.surfaceGeneration;
      navPhase = status.navPhase;
    }
    if (shouldReadActive && activeElement === undefined && options?.probeActiveElement) {
      const probedActive = await options.probeActiveElement();
      if (probedActive !== undefined) activeElement = probedActive;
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
      ...(activeElement !== undefined ? { activeElement } : {}),
      ...(witness !== undefined ? { witness } : {}),
    };
  } catch {
    return null;
  }
}

/** Captures a post-action verification snapshot after the bounded 50ms settle grace window. */
export function capturePostActionSnapshot(
  port: AutomationPort,
  tabRef: AgentTabRef,
  options?: Omit<CaptureActionSnapshotOptions, "phase">,
): Promise<BrowserActionSnapshot | null> {
  return captureActionSnapshot(port, tabRef, {
    settleMs: POST_ACTION_SETTLE_MS,
    ...options,
    phase: "after",
  });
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

/** Returns true when the tab already had an open JS dialog before an input action runs. */
export async function hasPendingDialogBefore(port: AutomationPort, tabRef: AgentTabRef): Promise<boolean> {
  if (typeof port.pendingDialog !== "function") return false;
  const dialogBefore = await port.pendingDialog(tabRef);
  return dialogBefore !== null && !isRefusal(dialogBefore);
}

/** Attaches a redacted pendingDialog onto a successful input outcome, confirming dialog_opened when newly opened. */
export async function checkPendingDialogOutcome(
  port: AutomationPort,
  tabRef: AgentTabRef,
  outcome: ScreenTabOutcome,
  hadDialogBefore: boolean,
): Promise<ScreenTabOutcome | null> {
  if (outcome.kind !== "ok" || typeof port.pendingDialog !== "function") return null;
  const openDialog = await port.pendingDialog(tabRef);
  if (openDialog === null || isRefusal(openDialog)) return null;
  const baseVal =
    outcome.value && typeof outcome.value === "object" && !Array.isArray(outcome.value)
      ? (outcome.value as Record<string, unknown>)
      : {};
  const withDialog: ScreenTabOutcome = { ...outcome, value: { ...baseVal, pendingDialog: openDialog } };
  return hadDialogBefore ? withDialog : attachVerification(withDialog, { verdict: "confirmed", evidence: ["observed:dialog_opened"] });
}

/** Finalizes an input op outcome with pending-dialog detection or post-action verification. */
export async function finalizeDialogGuardedInputOutcome(input: {
  readonly port: AutomationPort;
  readonly tabRef: AgentTabRef;
  readonly op: "click" | "type_text" | "press_key" | "set_value" | "drag";
  readonly outcome: ScreenTabOutcome;
  readonly hadDialogBefore: boolean;
  readonly before: Awaited<ReturnType<typeof captureActionSnapshot>>;
  readonly verifyOpts: Parameters<typeof captureActionSnapshot>[2];
}): Promise<ScreenTabOutcome> {
  if (input.outcome.kind !== "ok") return input.outcome;
  const withDialog = await checkPendingDialogOutcome(input.port, input.tabRef, input.outcome, input.hadDialogBefore);
  if (withDialog) return withDialog;
  if (!input.before) return input.outcome;
  const after = await captureActionSnapshot(input.port, input.tabRef, {
    ...input.verifyOpts,
    ...(input.before.witness !== undefined ? { witnessSince: input.before.witness } : {}),
    phase: "after",
    settleMs: input.verifyOpts?.settleMs ?? POST_ACTION_SETTLE_MS,
  });
  return attachVerification(input.outcome, classifyBrowserActionOutcome(input.op, input.before, after));
}
