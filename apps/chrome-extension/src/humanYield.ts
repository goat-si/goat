// Stealth awaitPromise trusted input watcher, user_in_control yield, and mustLookAgain fence.

import {
  BridgeOperationError,
  PROTOCOL_VERSION,
  isRecord,
  type HumanResumeFrame,
  type HumanYieldFrame,
  type CommandEffect,
  type HumanYieldReason,
} from "./protocol.ts";
import {
  OVERLAY_RESTORE_SCRIPT,
  buildOverlayInstallScript,
  buildOverlayPassScript,
  buildOverlayRemoveScript,
  buildOverlayVisibilityScript,
  pointerTarget,
} from "./controlBar.ts";
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";


const OBSERVATION_CDP_METHODS = new Set([
  "Accessibility.getFullAXTree",
  "Accessibility.getPartialAXTree",
  "Accessibility.getRootAXNode",
  "Page.captureScreenshot",
]);

const MUTATION_CDP_PREFIXES = ["Input."];
const MUTATION_CDP_METHODS = new Set([
  "DOM.setFileInputFiles",
  "DOM.focus",
  "DOM.setAttributeValue",
  "DOM.setNodeValue",
  "Network.setBypassServiceWorker",
  "Page.navigate",
  "Page.reload",
  "Page.navigateToHistoryEntry",
  "Page.handleJavaScriptDialog",
  "Runtime.callFunctionOn",
  "Runtime.evaluate",
]);

export function isObservationCdpMethod(method: string): boolean {
  return OBSERVATION_CDP_METHODS.has(method);
}

export function isMutationCdpMethod(
  method: string,
  params?: Record<string, unknown>,
  effect: CommandEffect = "act",
): boolean {
  if (OBSERVATION_CDP_METHODS.has(method) || effect === "read" || effect === "observe") return false;
  for (const prefix of MUTATION_CDP_PREFIXES) {
    if (method.startsWith(prefix)) return true;
  }
  if (!MUTATION_CDP_METHODS.has(method)) return false;
  if (method === "Runtime.evaluate" && params?.["readOnly"] === true) {
    return false;
  }
  return true;
}

/** How long after an agent command its own presses may still arrive. */
export const AGENT_INPUT_GRACE_MS = 200;
/** How long a press that matches exactly what was sent is still taken for the agent's own. */
export const AGENT_INPUT_ECHO_MS = 1_000;
const MAX_EXPECTED_ECHOES = 32;
/** Longest a page may take to answer before the tab is let go anyway. */
const PAGE_ANSWER_MS = 500;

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
    // The page outlives a detach, and so do its listeners: one from before would use up the agent's own presses.
    globalThis.__goat2StopWatching?.();
    // A detach in the middle of a click leaves these set, and they would hide the person's input.
    globalThis.__goat2AgentInputCount = 0;
    globalThis.__goat2AgentInputActive = globalThis.__goat2AgentInputUnknown = false;
    globalThis.__goat2AgentInputEchoes = [];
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
    globalThis.__goat2StopWatching = () => finish(null);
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
  private readonly unusedTabs = new Set<number>();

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
  assertCommandAllowed(
    tabId: number,
    method: string,
    params?: Record<string, unknown>,
    effect: CommandEffect = "act",
  ): void {
    const pause = this.pausedTabs.get(tabId);
    if (pause !== undefined) {
      throw new BridgeOperationError({
        code: "user_in_control",
        message: `Tab ${tabId} is under user control (${pause.reason}). Wait for Hand back before continuing.`,
        nothingSent: true,
      });
    }

    if (this.mustLookAgainTabs.has(tabId) && isMutationCdpMethod(method, params, effect)) {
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
  recordObservationCompleted(tabId: number, method: string, effect: CommandEffect = "act"): void {
    if (isObservationCdpMethod(method) || effect === "observe") {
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

  async mountOverlayAndWatch(tabId: number, restored = false): Promise<void> {
    if (!this.callbacks.sendIsolatedEval || this.pausedTabs.has(tabId)) {
      return;
    }
    try {
      await this.callbacks.sendIsolatedEval(tabId, buildOverlayInstallScript(), false);
      this.activeOverlayTabs.add(tabId);
    } catch {
      return;
    }
    this.unusedTabs.delete(tabId);
    this.startTrustedInputWatcher(tabId);
    // Asked once the person's input is watched, so nothing falls between. A page back from the cache may hold their work.
    const used = await this.evalInTime(tabId, "navigator.userActivation.hasBeenActive");
    if (used === false && !restored) this.unusedTabs.add(tabId);
  }

  async setOverlayHiddenForScreenshot(tabId: number, hidden: boolean): Promise<void> {
    if (!this.callbacks.sendIsolatedEval || !this.activeOverlayTabs.has(tabId)) {
      return;
    }
    await this.callbacks
      .sendIsolatedEval(tabId, buildOverlayVisibilityScript(hidden), false)
      .catch(() => {});
  }

  /**
   * Whether no person can have work in the page: unused when the watching began, and watched since. Input inside a frame
   * does not reach the watcher, so a page with frames never counts, nor one that does not answer in time.
   */
  async isUnusedByPerson(tabId: number): Promise<boolean> {
    if (!this.activeWatcherTabs.has(tabId) || !this.unusedTabs.has(tabId)) return false;
    return (await this.evalInTime(tabId, "window.length === 0 && !document.querySelector('iframe,frame')")) === true && !this.pausedTabs.has(tabId);
  }

  /** The value of a script in the page, or nothing from a page that stands still. */
  private async evalInTime(tabId: number, script: string): Promise<unknown> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<undefined>((resolve) => { timer = this.clock.setTimeout(() => resolve(undefined), PAGE_ANSWER_MS); });
    const answer = await Promise.race([this.callbacks.sendIsolatedEval?.(tabId, script, false).catch(() => undefined), late]);
    if (timer !== undefined) this.clock.clearTimeout(timer);
    return isRecord(answer) && isRecord(answer["result"]) ? answer["result"]["value"] : undefined;
  }

  async removeOverlay(tabId: number): Promise<void> {
    this.activeOverlayTabs.delete(tabId);
    this.activeWatcherTabs.delete(tabId);
    if (!this.callbacks.sendIsolatedEval) {
      return;
    }
    await this.evalInTime(tabId, buildOverlayRemoveScript());
  }

  /** Opens the window in which the agent's own input arrives, with the control bar out of a pointer command's way. */
  async openAgentInputWindow(tabId: number, method: string, params?: Record<string, unknown>): Promise<void> {
    const pass = buildOverlayPassScript(pointerTarget(method, params));
    await this.evalInputWindow(tabId, pass + buildAgentInputWindowScript(true, expectedInputEchoes(method, params)));
  }

  async closeAgentInputWindow(tabId: number): Promise<void> {
    await this.evalInputWindow(tabId, OVERLAY_RESTORE_SCRIPT + buildAgentInputWindowScript(false));
  }

  private async evalInputWindow(tabId: number, script: string): Promise<void> {
    if (!this.activeWatcherTabs.has(tabId) && !this.activeOverlayTabs.has(tabId)) return;
    await this.callbacks.sendIsolatedEval?.(tabId, script, false).catch(() => {});
  }

  private startTrustedInputWatcher(tabId: number): void {
    if (!this.callbacks.sendIsolatedEval || this.activeWatcherTabs.has(tabId)) {
      return;
    }
    this.activeWatcherTabs.add(tabId);
    void this.callbacks
      .sendIsolatedEval(tabId, buildTrustedInputWatcherScript(), true)
      .then((res) => {
        const reason = extractYieldReason(res);
        if (reason === null || !this.activeWatcherTabs.delete(tabId)) return;
        void this.triggerYield(tabId, reason);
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
