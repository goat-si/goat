// tab.emulate (2026-12-09): request checks, the emulation state merge and the CDP call plan. Pure: the debugger calls
// run in ../preview/automation/AutomationEmulation.ts, which owns the tab's session (AutomationPort.ts layering).
// Emulation is cell-scoped: the host sends emulate { reset: true } when the cell ends, and the desktop clears it when a
// person takes the tab, so a person never inherits a device, theme or offline override.
// Only type imports and the dependency-free EmulatedMedia.ts: the automation ports (subsystem chunk) import this plan,
// and request-time modules such as ScreenTabVerify.ts must stay out of that chunk (startupImportGraph.test.ts).
import type { AgentTabRef, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";
import { composeMediaFeatures, type MediaFeature, type PreviewColorScheme } from "../preview/EmulatedMedia.ts";
import type { ScreenTabOutcome } from "./ScreenTabVerify.ts";

export { composeMediaFeatures, type MediaFeature, type PreviewColorScheme };

export const VIEWPORT_MIN = 100;
export const VIEWPORT_MAX = 4096;
export const LATENCY_MAX_MS = 10_000;
/** Touch points an emulated touch screen reports. */
export const EMULATED_TOUCH_POINTS = 5;

export type EmulatedColorScheme = "light" | "dark" | "no-preference";
export type EmulatedReducedMotion = "reduce" | "no-preference";

export interface EmulatedViewport {
  readonly width: number;
  readonly height: number;
  readonly deviceScaleFactor?: number;
  readonly isMobile?: boolean;
  readonly hasTouch?: boolean;
}

/** What is emulated on a tab now. An empty state is represented as null. */
export interface TabEmulationState {
  readonly viewport?: EmulatedViewport;
  readonly colorScheme?: EmulatedColorScheme;
  readonly reducedMotion?: EmulatedReducedMotion;
  readonly javaScriptEnabled?: boolean;
  readonly offline?: boolean;
  readonly latencyMs?: number;
}

export type TabEmulationRequest = { readonly reset: true } | TabEmulationState;

export interface CdpStep {
  readonly method: string;
  readonly params: Record<string, unknown>;
}

const COLOR_SCHEMES: ReadonlySet<string> = new Set(["light", "dark", "no-preference"]);
const REDUCED_MOTION: ReadonlySet<string> = new Set(["reduce", "no-preference"]);
const REQUEST_KEYS: ReadonlySet<string> = new Set(["viewport", "colorScheme", "reducedMotion", "offline", "latencyMs", "javaScriptEnabled", "reset"]);
const VIEWPORT_KEYS: ReadonlySet<string> = new Set(["width", "height", "deviceScaleFactor", "isMobile", "hasTouch"]);

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value) && Object.getPrototypeOf(value) === Object.prototype;
const edge = (value: unknown): value is number => Number.isSafeInteger(value) && (value as number) >= VIEWPORT_MIN && (value as number) <= VIEWPORT_MAX;
const optionalBool = (value: unknown): boolean => value === undefined || typeof value === "boolean";

function parseViewport(raw: unknown): EmulatedViewport | null {
  if (!isPlainObject(raw) || Object.keys(raw).some((key) => !VIEWPORT_KEYS.has(key))) return null;
  const { width, height, deviceScaleFactor, isMobile, hasTouch } = raw;
  if (!edge(width) || !edge(height)) return null;
  if (
    deviceScaleFactor !== undefined &&
    (typeof deviceScaleFactor !== "number" ||
      !Number.isFinite(deviceScaleFactor) ||
      (deviceScaleFactor !== 0 && (deviceScaleFactor < 0.5 || deviceScaleFactor > 4)))
  ) {
    return null;
  }
  if (!optionalBool(isMobile) || !optionalBool(hasTouch)) return null;
  return {
    width,
    height,
    ...(deviceScaleFactor !== undefined ? { deviceScaleFactor: deviceScaleFactor as number } : {}),
    ...(isMobile !== undefined ? { isMobile: isMobile as boolean } : {}),
    ...(hasTouch !== undefined ? { hasTouch: hasTouch as boolean } : {}),
  };
}

/** The checked request (the contract's bounds, again), or null: nothing is sent for a null. */
export function parseEmulateRequest(raw: unknown): TabEmulationRequest | null {
  if (!isPlainObject(raw)) return null;
  const keys = Object.keys(raw);
  if (keys.length === 0 || keys.some((key) => !REQUEST_KEYS.has(key))) return null;
  if ("reset" in raw) return raw["reset"] === true && keys.length === 1 ? { reset: true } : null;
  const out: { -readonly [K in keyof TabEmulationState]: TabEmulationState[K] } = {};
  if (raw["viewport"] !== undefined) {
    const viewport = parseViewport(raw["viewport"]);
    if (viewport === null) return null;
    out.viewport = viewport;
  }
  if (raw["colorScheme"] !== undefined) {
    if (typeof raw["colorScheme"] !== "string" || !COLOR_SCHEMES.has(raw["colorScheme"])) return null;
    out.colorScheme = raw["colorScheme"] as EmulatedColorScheme;
  }
  if (raw["reducedMotion"] !== undefined) {
    if (typeof raw["reducedMotion"] !== "string" || !REDUCED_MOTION.has(raw["reducedMotion"])) return null;
    out.reducedMotion = raw["reducedMotion"] as EmulatedReducedMotion;
  }
  if (raw["javaScriptEnabled"] !== undefined) {
    if (typeof raw["javaScriptEnabled"] !== "boolean") return null;
    out.javaScriptEnabled = raw["javaScriptEnabled"];
  }
  if (raw["offline"] !== undefined) {
    if (typeof raw["offline"] !== "boolean") return null;
    out.offline = raw["offline"];
  }
  if (raw["latencyMs"] !== undefined) {
    const latency = raw["latencyMs"];
    if (!Number.isSafeInteger(latency) || (latency as number) < 0 || (latency as number) > LATENCY_MAX_MS) return null;
    out.latencyMs = latency as number;
  }
  return Object.keys(out).length > 0 ? out : null;
}

/** The emulation after a request: fields left out keep their value; reset clears all (null). */
export function mergeEmulation(previous: TabEmulationState | null, request: TabEmulationRequest): TabEmulationState | null {
  if ("reset" in request) return null;
  const merged = { ...(previous ?? {}), ...request };
  return Object.keys(merged).length > 0 ? merged : null;
}

const sameViewport = (a: EmulatedViewport | undefined, b: EmulatedViewport | undefined): boolean =>
  a === b ||
  (a !== undefined &&
    b !== undefined &&
    a.width === b.width &&
    a.height === b.height &&
    a.deviceScaleFactor === b.deviceScaleFactor &&
    a.isMobile === b.isMobile &&
    a.hasTouch === b.hasTouch);

/**
 * The CDP calls that move a tab from one emulation to the next (null = nothing emulated): only what changed, so a
 * reset clears exactly what was set and a theme change does not touch the viewport.
 */
export function emulationPlan(
  previous: TabEmulationState | null,
  next: TabEmulationState | null,
  preview: PreviewColorScheme,
): ReadonlyArray<CdpStep> {
  const steps: CdpStep[] = [];
  const before = previous ?? {};
  const after = next ?? {};
  if (!sameViewport(before.viewport, after.viewport)) {
    steps.push(
      after.viewport
        ? {
            method: "Emulation.setDeviceMetricsOverride",
            params: {
              width: after.viewport.width,
              height: after.viewport.height,
              deviceScaleFactor: after.viewport.deviceScaleFactor ?? 0,
              mobile: after.viewport.isMobile === true,
              // Else the page reads the machine's own screen size and lays itself out for it.
              screenWidth: after.viewport.width,
              screenHeight: after.viewport.height,
            },
          }
        : { method: "Emulation.clearDeviceMetricsOverride", params: {} },
    );
  }
  const touchBefore = before.viewport?.hasTouch === true;
  const touchAfter = after.viewport?.hasTouch === true;
  if (touchBefore !== touchAfter) {
    steps.push({
      method: "Emulation.setTouchEmulationEnabled",
      params: touchAfter ? { enabled: true, maxTouchPoints: EMULATED_TOUCH_POINTS } : { enabled: false },
    });
  }
  if (before.colorScheme !== after.colorScheme || before.reducedMotion !== after.reducedMotion) {
    steps.push({ method: "Emulation.setEmulatedMedia", params: { media: "", features: composeMediaFeatures(next, preview) } });
  }
  if ((before.javaScriptEnabled === false) !== (after.javaScriptEnabled === false)) {
    steps.push({ method: "Emulation.setScriptExecutionDisabled", params: { value: after.javaScriptEnabled === false } });
  }
  const networkBefore = { offline: before.offline === true, latency: before.latencyMs ?? 0 };
  const networkAfter = { offline: after.offline === true, latency: after.latencyMs ?? 0 };
  if (networkBefore.offline !== networkAfter.offline || networkBefore.latency !== networkAfter.latency) {
    steps.push({
      method: "Network.emulateNetworkConditions",
      params: { offline: networkAfter.offline, latency: networkAfter.latency, downloadThroughput: -1, uploadThroughput: -1 },
    });
  }
  return steps;
}

const refusedOutcome = (reason: string): ScreenTabOutcome => ({ kind: "refused", reason });

/** ScreenTabVerify.receiptToOutcome, kept local (see the imports note). */
function outcomeOf(receipt: AutomationReceipt): ScreenTabOutcome {
  if (receipt.kind === "dispatched") return { kind: "ok", receipt: { kind: "dispatched", requestId: receipt.requestId } };
  return { kind: receipt.kind === "refused" ? "refused" : "unknown", reason: receipt.reason };
}

/** emulate op: check the request, let the port apply it, answer with the tab's emulation now. */
export async function serveEmulateOp(input: {
  readonly port: AutomationPort;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
}): Promise<ScreenTabOutcome> {
  const { port, id, tabRef, request, deadline } = input;
  const parsed = parseEmulateRequest(request["emulation"]);
  if (parsed === null) return refusedOutcome("params_not_allowed");
  if (typeof port.emulateTab !== "function") return refusedOutcome("unsupported_op");
  const result = await port.emulateTab(id, tabRef, parsed, { deadlineAt: deadline });
  const base = outcomeOf(result.receipt);
  if (base.kind !== "ok") return base;
  // clearPending: a reset waits for an open dialog (or a busy debugger) and lands when it can.
  return { ...base, value: { emulation: result.emulation ?? {}, ...(result.clearPending ? { clearPending: true } : {}) } };
}
