// Isolated-world <html> Shadow DOM control bar (pure CSSOM + WAAPI, CSP & Trusted Types safe),
// stealth awaitPromise trusted input watcher, user_in_control yield, and mustLookAgain fence.

import {
  BridgeOperationError,
  PROTOCOL_VERSION,
  isRecord,
  type HumanResumeFrame,
  type HumanYieldFrame,
  type HumanYieldReason,
} from "./protocol.ts";
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";

export const OVERLAY_AUTO_FADE_MS = 120_000;
export const OVERLAY_HOST_ID = "__goat2_bridge_control_bar__";
export const ISOLATED_WORLD_NAME = "goat2-isolated";

const OBSERVATION_CDP_METHODS = new Set([
  "Accessibility.getFullAXTree",
  "Accessibility.getPartialAXTree",
  "Accessibility.getRootAXNode",
  "DOMSnapshot.captureSnapshot",
  "Page.captureScreenshot",
]);

const MUTATION_CDP_PREFIXES = ["Input."];
const MUTATION_CDP_METHODS = new Set([
  "DOM.setFileInputFiles",
  "DOM.focus",
  "DOM.setAttributeValue",
  "DOM.setNodeValue",
  "Page.navigate",
  "Page.reload",
  "Page.handleJavaScriptDialog",
  "Runtime.callFunctionOn",
  "Runtime.evaluate",
]);

export function isObservationCdpMethod(method: string): boolean {
  return OBSERVATION_CDP_METHODS.has(method);
}

export function isMutationCdpMethod(method: string, params?: Record<string, unknown>): boolean {
  if (OBSERVATION_CDP_METHODS.has(method)) return false;
  for (const prefix of MUTATION_CDP_PREFIXES) {
    if (method.startsWith(prefix)) return true;
  }
  if (!MUTATION_CDP_METHODS.has(method)) return false;
  if (method === "Runtime.evaluate" && params?.["readOnly"] === true) {
    return false;
  }
  return true;
}

/**
 * Pure CSSOM + WAAPI isolated-world expression that mounts a neutral monochrome control pill on
 * `document.documentElement` (`<html>`, never `<body>`) with zero `innerHTML` and zero `<style>`
 * text injection so strict CSP and Trusted Types pages remain intact.
 */
export function buildOverlayInstallScript(autoFadeMs: number = OVERLAY_AUTO_FADE_MS): string {
  const hostIdJson = JSON.stringify(OVERLAY_HOST_ID);
  const fadeMs = Math.max(1_000, Math.floor(autoFadeMs));
  return `(() => {
    const HOST_ID = ${hostIdJson};
    const rootEl = document.documentElement;
    if (!rootEl) return { mounted: false };

    const existingHost = document.getElementById(HOST_ID);
    if (existingHost) {
      // Always recreate in a fresh isolated world so the closed-shadow Take over button
      // binds to the current world's __goat2ResolveYield callback.
      existingHost.remove();
    }

    const host = document.createElement("div");
    host.id = HOST_ID;
    host.setAttribute("data-goat2-overlay", "true");
    host.style.position = "fixed";
    host.style.top = "12px";
    host.style.right = "12px";
    host.style.zIndex = "2147483647";
    host.style.pointerEvents = "auto";
    host.style.display = "block";
    const shadow = host.attachShadow({ mode: "closed" });

    const bar = document.createElement("div");
    bar.setAttribute("role", "status");
    bar.setAttribute("aria-live", "polite");
    bar.style.display = "flex";
    bar.style.alignItems = "center";
    bar.style.gap = "8px";
    bar.style.padding = "6px 10px";
    bar.style.borderRadius = "10px";
    bar.style.border = "1px solid rgba(255, 255, 255, 0.14)";
    bar.style.backgroundColor = "#0F0F10";
    bar.style.color = "#F3F3F4";
    bar.style.fontFamily = "-apple-system, BlinkMacSystemFont, system-ui, sans-serif";
    bar.style.fontSize = "12px";
    bar.style.fontWeight = "500";
    bar.style.lineHeight = "16px";
    bar.style.boxShadow = "0 4px 16px rgba(0, 0, 0, 0.32)";

    const dot = document.createElement("span");
    dot.style.width = "7px";
    dot.style.height = "7px";
    dot.style.borderRadius = "9999px";
    dot.style.backgroundColor = "#3B9EFF";
    dot.style.flexShrink = "0";

    const label = document.createElement("span");
    label.textContent = "GOAT is controlling this tab";

    const btn = document.createElement("button");
    btn.type = "button";
    btn.textContent = "Take over";
    btn.setAttribute("data-goat2-action", "take-over");
    btn.style.appearance = "none";
    btn.style.border = "1px solid rgba(255, 255, 255, 0.2)";
    btn.style.backgroundColor = "#1C1C1F";
    btn.style.color = "#F3F3F4";
    btn.style.borderRadius = "6px";
    btn.style.padding = "3px 8px";
    btn.style.fontSize = "12px";
    btn.style.fontWeight = "500";
    btn.style.cursor = "pointer";

    btn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      const fn = globalThis.__goat2ResolveYield;
      if (typeof fn === "function") fn("take_over_button");
    });

    if (typeof CSSStyleSheet === "function" && "adoptedStyleSheets" in shadow) {
      try {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(":host { all: initial; } button:focus-visible { outline: 2px solid #3B9EFF; outline-offset: 1px; }");
        shadow.adoptedStyleSheets = [sheet];
      } catch {
        // Inline CSSOM styles above already style the control bar cleanly.
      }
    }

    bar.appendChild(dot);
    bar.appendChild(label);
    bar.appendChild(btn);
    shadow.appendChild(bar);
    rootEl.appendChild(host);
    globalThis.__goat2OverlayHost = host;

    host.style.display = "block";
    host.style.opacity = "1";
    if (typeof host.animate === "function") {
      try {
        host.animate([{ opacity: 0.01 }, { opacity: 1 }], { duration: 120, fill: "forwards" });
      } catch {
        // Ignore WAAPI failure on unusual documents.
      }
    }

    if (globalThis.__goat2FadeTimer) {
      clearTimeout(globalThis.__goat2FadeTimer);
    }
    globalThis.__goat2FadeTimer = setTimeout(() => {
      const el = document.getElementById(HOST_ID);
      if (el && typeof el.animate === "function") {
        try {
          el.animate([{ opacity: 1 }, { opacity: 0.22 }], { duration: 300, fill: "forwards" });
        } catch {
          el.style.opacity = "0.22";
        }
      }
    }, ${fadeMs});

    return { mounted: true };
  })()`;
}

export function buildOverlayVisibilityScript(hidden: boolean): string {
  const hostIdJson = JSON.stringify(OVERLAY_HOST_ID);
  const displayValue = hidden ? "none" : "block";
  return `(() => {
    const el = document.getElementById(${hostIdJson});
    if (el) { el.style.display = ${JSON.stringify(displayValue)}; }
    return { hidden: ${hidden ? "true" : "false"} };
  })()`;
}

export function buildOverlayRemoveScript(): string {
  const hostIdJson = JSON.stringify(OVERLAY_HOST_ID);
  return `(() => {
    if (globalThis.__goat2FadeTimer) {
      clearTimeout(globalThis.__goat2FadeTimer);
      globalThis.__goat2FadeTimer = 0;
    }
    const el = document.getElementById(${hostIdJson});
    if (el) el.remove();
    return { removed: true };
  })()`;
}

/** How long after an agent command its own presses may still arrive. */
export const AGENT_INPUT_GRACE_MS = 200;
/** How long a press that matches exactly what was sent is still taken for the agent's own. */
export const AGENT_INPUT_ECHO_MS = 1_000;
const MAX_EXPECTED_ECHOES = 32;

/** A trusted event the page should see because the agent sent it. */
export type ExpectedInputEcho =
  | { readonly type: "pointerdown"; readonly x: number; readonly y: number }
  | { readonly type: "keydown"; readonly key: string; readonly code: string };

/** The presses an Input.* command causes. null: they cannot be told from the command (a synthesized gesture). */
export function expectedInputEchoes(
  method: string,
  params: Record<string, unknown> = {},
): readonly ExpectedInputEcho[] | null {
  const type = params["type"];
  const pointer = (at: Record<string, unknown>): ExpectedInputEcho => ({
    type: "pointerdown",
    x: Number(at["x"]) || 0,
    y: Number(at["y"]) || 0,
  });
  switch (method) {
    case "Input.dispatchMouseEvent":
    case "Input.emulateTouchFromMouseEvent":
      return type === "mousePressed" ? [pointer(params)] : [];
    case "Input.dispatchTouchEvent":
      return type === "touchStart" && Array.isArray(params["touchPoints"])
        ? params["touchPoints"].filter(isRecord).slice(0, MAX_EXPECTED_ECHOES).map(pointer)
        : [];
    case "Input.dispatchKeyEvent":
      return type === "keyDown" || type === "rawKeyDown"
        ? [{ type: "keydown", key: String(params["key"] ?? ""), code: String(params["code"] ?? "") }]
        : [];
    case "Input.dispatchDragEvent":
    case "Input.insertText":
    case "Input.imeSetComposition":
      return [];
    default:
      return null;
  }
}

/** Opens (with the presses the command will cause) or closes the window in which the agent's own input arrives. */
export function buildAgentInputWindowScript(
  active: boolean,
  echoes: readonly ExpectedInputEcho[] | null = null,
): string {
  const opened =
    echoes === null
      ? "globalThis.__goat2AgentInputUnknown = true;"
      : `globalThis.__goat2AgentInputEchoes = [...echoes, ...${JSON.stringify(echoes)}].slice(-${MAX_EXPECTED_ECHOES});`;
  const closed = `if (next === 0) {
      const now = performance.now();
      globalThis.__goat2AgentInputGraceUntil = now + ${AGENT_INPUT_GRACE_MS};
      if (globalThis.__goat2AgentInputUnknown === true) globalThis.__goat2AgentInputUnknownUntil = now + ${AGENT_INPUT_GRACE_MS};
      globalThis.__goat2AgentInputUnknown = false;
      for (const echo of echoes) echo.until ??= now + ${AGENT_INPUT_ECHO_MS};
    }`;
  return `(() => {
    const cur = typeof globalThis.__goat2AgentInputCount === "number" ? globalThis.__goat2AgentInputCount : 0;
    const next = ${active ? "cur + 1" : "Math.max(0, cur - 1)"};
    const echoes = globalThis.__goat2AgentInputEchoes ?? [];
    globalThis.__goat2AgentInputCount = next;
    globalThis.__goat2AgentInputActive = next > 0;
    ${active ? opened : closed}
    return next;
  })()`;
}

/**
 * Isolated-world Promise script evaluated with `Runtime.evaluate({ awaitPromise: true })`.
 * Resolves on a trusted press or key that is not the agent's own, or on the overlay "Take over" button. Scrolling
 * never resolves it. During a command and its grace time one press of the kind that was sent counts as the agent's,
 * wherever it lands (zoom moves coordinates); after that only the exact press does, until it expires.
 */
export function buildTrustedInputWatcherScript(): string {
  return `new Promise((resolve) => {
    let settled = false;
    const finish = (reason) => {
      if (settled) return;
      settled = true;
      window.removeEventListener("pointerdown", onTrusted, true);
      window.removeEventListener("keydown", onTrusted, true);
      globalThis.__goat2ResolveYield = null;
      resolve({ reason });
    };
    const isExact = (echo, event) => echo.type === "pointerdown"
      ? Math.abs(echo.x - event.clientX) <= 2 && Math.abs(echo.y - event.clientY) <= 2
      : (echo.key !== "" || echo.code !== "") && (echo.key === "" || echo.key === event.key) && (echo.code === "" || echo.code === event.code);
    const isAgentInput = (event) => {
      const now = performance.now();
      const active = globalThis.__goat2AgentInputActive === true;
      const echoes = (globalThis.__goat2AgentInputEchoes ?? []).filter((echo) => echo.until === undefined || now < echo.until);
      globalThis.__goat2AgentInputEchoes = echoes;
      let index = echoes.findIndex((echo) => echo.type === event.type && isExact(echo, event));
      if (index < 0 && (active || now < (globalThis.__goat2AgentInputGraceUntil ?? 0))) {
        index = echoes.findIndex((echo) => echo.type === event.type);
      }
      if (index >= 0) {
        echoes.splice(index, 1);
        return true;
      }
      return (active && globalThis.__goat2AgentInputUnknown === true) || now < (globalThis.__goat2AgentInputUnknownUntil ?? 0);
    };
    // The press or key that clicks the control bar's button: its click answers, with the button's own reason.
    const startsBarClick = (event) => event.target !== undefined && event.target === globalThis.__goat2OverlayHost
      && (event.type === "pointerdown" || event.key === "Enter" || event.key === " ");
    const onTrusted = (event) => {
      if (!event || event.isTrusted !== true) return;
      if (isAgentInput(event) || startsBarClick(event)) return;
      finish("trusted_click");
    };
    globalThis.__goat2ResolveYield = finish;
    window.addEventListener("pointerdown", onTrusted, true);
    window.addEventListener("keydown", onTrusted, true);
  })`;
}

export interface HumanYieldCallbacks {
  readonly emitYield: (frame: HumanYieldFrame) => void;
  readonly emitResume: (frame: HumanResumeFrame) => void;
  readonly onPauseStateChanged?: (pausedTabIds: readonly number[]) => void;
  readonly onMustLookAgainChanged?: (mustLookAgainTabIds: readonly number[]) => void;
  readonly detachTabOnYield: (tabId: number) => Promise<void>;
  readonly cancelPendingInput?: (tabId: number) => void;
  readonly sendIsolatedEval?: (
    tabId: number,
    expression: string,
    awaitPromise: boolean,
  ) => Promise<unknown>;
}

export interface PausedTabState {
  readonly reason: HumanYieldReason;
  readonly atMs: number;
}

export class HumanYieldManager {
  private readonly callbacks: HumanYieldCallbacks;
  private readonly clock: ClockAdapter;
  private readonly pausedTabs = new Map<number, PausedTabState>();
  private readonly mustLookAgainTabs = new Set<number>();
  private readonly activeOverlayTabs = new Set<number>();
  private readonly activeWatcherTabs = new Set<number>();

  constructor(callbacks: HumanYieldCallbacks, clock: ClockAdapter = SYSTEM_CLOCK) {
    this.callbacks = callbacks;
    this.clock = clock;
  }

  rehydratePausedTabs(tabIds: readonly number[]): void {
    const now = this.clock.wallNow();
    for (const tabId of tabIds) {
      if (!this.pausedTabs.has(tabId)) {
        this.pausedTabs.set(tabId, { reason: "take_over_button", atMs: now });
      }
    }
  }

  rehydrateMustLookAgainTabs(tabIds: readonly number[]): void {
    for (const tabId of tabIds) {
      this.mustLookAgainTabs.add(tabId);
    }
  }

  getPausedTabIds(): number[] {
    return [...this.pausedTabs.keys()];
  }

  getMustLookAgainTabIds(): number[] {
    return [...this.mustLookAgainTabs];
  }

  getPauseState(tabId: number): PausedTabState | undefined {
    return this.pausedTabs.get(tabId);
  }

  isPaused(tabId: number): boolean {
    return this.pausedTabs.has(tabId);
  }

  isMustLookAgain(tabId: number): boolean {
    return this.mustLookAgainTabs.has(tabId);
  }

  hasAnyPausedTab(): boolean {
    return this.pausedTabs.size > 0;
  }

  /**
   * Enforce fail-closed human control fences before any CDP command runs on a tab.
   */
  assertCommandAllowed(tabId: number, method: string, params?: Record<string, unknown>): void {
    const pause = this.pausedTabs.get(tabId);
    if (pause !== undefined) {
      throw new BridgeOperationError({
        code: "user_in_control",
        message: `Tab ${tabId} is under user control (${pause.reason}). Wait for Hand back before continuing.`,
        nothingSent: true,
      });
    }

    if (this.mustLookAgainTabs.has(tabId) && isMutationCdpMethod(method, params)) {
      throw new BridgeOperationError({
        code: "stale_generation",
        message:
          "Human returned control to this tab. Run observe() or screenshot() before mutating.",
        nothingSent: true,
      });
    }
  }

  /**
   * Clear `mustLookAgain` once a fresh observation or screenshot completes.
   */
  recordObservationCompleted(tabId: number, method: string): void {
    if (isObservationCdpMethod(method)) {
      if (this.mustLookAgainTabs.delete(tabId)) {
        this.callbacks.onMustLookAgainChanged?.(this.getMustLookAgainTabIds());
      }
    }
  }

  /**
   * Explicitly mark a tab as requiring a fresh observation (e.g. COOP reload / BFCache restore).
   */
  markMustLookAgain(tabId: number): void {
    if (!this.mustLookAgainTabs.has(tabId)) {
      this.mustLookAgainTabs.add(tabId);
      this.callbacks.onMustLookAgainChanged?.(this.getMustLookAgainTabIds());
    }
  }

  /**
   * Trigger human yield: cancel in-flight non-atomic input, mark tab `user_in_control`,
   * remove overlay, detach debugger, and emit `human.yield`.
   */
  async triggerYield(
    tabId: number,
    reason: HumanYieldReason,
    options: { readonly alreadyDetached?: boolean } = {},
  ): Promise<void> {
    const atMs = this.clock.wallNow();
    this.pausedTabs.set(tabId, { reason, atMs });
    this.activeOverlayTabs.delete(tabId);
    this.activeWatcherTabs.delete(tabId);
    this.callbacks.cancelPendingInput?.(tabId);
    this.callbacks.onPauseStateChanged?.(this.getPausedTabIds());

    if (!options.alreadyDetached) {
      await this.removeOverlay(tabId).catch(() => {});
      await this.callbacks.detachTabOnYield(tabId).catch(() => {});
    }

    this.callbacks.emitYield({
      v: PROTOCOL_VERSION,
      t: "human.yield",
      tabId,
      reason,
      atMs,
    });
  }

  /**
   * User clicks "Hand back": clear pause state, arm `mustLookAgain = true`, and emit `human.resume`.
   */
  handBack(tabId: number): void {
    this.pausedTabs.delete(tabId);
    this.mustLookAgainTabs.add(tabId);
    this.callbacks.onPauseStateChanged?.(this.getPausedTabIds());
    this.callbacks.onMustLookAgainChanged?.(this.getMustLookAgainTabIds());
    this.callbacks.emitResume({
      v: PROTOCOL_VERSION,
      t: "human.resume",
      tabId,
    });
  }

  resetOverlayForNavigation(tabId: number): void {
    this.activeOverlayTabs.delete(tabId);
    this.activeWatcherTabs.delete(tabId);
  }

  clearTab(tabId: number): void {
    const wasPaused = this.pausedTabs.delete(tabId);
    const wasLookAgain = this.mustLookAgainTabs.delete(tabId);
    this.activeOverlayTabs.delete(tabId);
    this.activeWatcherTabs.delete(tabId);
    if (wasPaused) {
      this.callbacks.onPauseStateChanged?.(this.getPausedTabIds());
    }
    if (wasLookAgain) {
      this.callbacks.onMustLookAgainChanged?.(this.getMustLookAgainTabIds());
    }
  }

  async mountOverlayAndWatch(tabId: number): Promise<void> {
    if (!this.callbacks.sendIsolatedEval || this.pausedTabs.has(tabId)) {
      return;
    }
    try {
      await this.callbacks.sendIsolatedEval(tabId, buildOverlayInstallScript(), false);
      this.activeOverlayTabs.add(tabId);
    } catch {
      return;
    }
    this.startTrustedInputWatcher(tabId);
  }

  async setOverlayHiddenForScreenshot(tabId: number, hidden: boolean): Promise<void> {
    if (!this.callbacks.sendIsolatedEval || !this.activeOverlayTabs.has(tabId)) {
      return;
    }
    await this.callbacks
      .sendIsolatedEval(tabId, buildOverlayVisibilityScript(hidden), false)
      .catch(() => {});
  }

  async removeOverlay(tabId: number): Promise<void> {
    this.activeOverlayTabs.delete(tabId);
    this.activeWatcherTabs.delete(tabId);
    if (!this.callbacks.sendIsolatedEval) {
      return;
    }
    await this.callbacks.sendIsolatedEval(tabId, buildOverlayRemoveScript(), false).catch(() => {});
  }

  async setAgentInputWindow(
    tabId: number,
    active: boolean,
    echoes: readonly ExpectedInputEcho[] | null = null,
  ): Promise<void> {
    if (!this.callbacks.sendIsolatedEval || !this.activeWatcherTabs.has(tabId)) {
      return;
    }
    await this.callbacks
      .sendIsolatedEval(tabId, buildAgentInputWindowScript(active, echoes), false)
      .catch(() => {});
  }

  private startTrustedInputWatcher(tabId: number): void {
    if (!this.callbacks.sendIsolatedEval || this.activeWatcherTabs.has(tabId)) {
      return;
    }
    this.activeWatcherTabs.add(tabId);
    void this.callbacks
      .sendIsolatedEval(tabId, buildTrustedInputWatcherScript(), true)
      .then((res) => {
        if (!this.activeWatcherTabs.has(tabId)) return;
        this.activeWatcherTabs.delete(tabId);
        const reason = extractYieldReason(res);
        if (reason !== null) {
          void this.triggerYield(tabId, reason);
        }
      })
      .catch(() => {
        this.activeWatcherTabs.delete(tabId);
      });
  }
}

function extractYieldReason(evalResult: unknown): HumanYieldReason | null {
  if (!isRecord(evalResult)) return null;
  const inner = isRecord(evalResult["result"]) ? evalResult["result"] : evalResult;
  const val = isRecord(inner["value"]) ? inner["value"] : inner;
  const reason = val["reason"];
  if (reason === "trusted_click" || reason === "take_over_button") {
    return reason;
  }
  return null;
}
