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
  OVERLAY_ASIDE_SCRIPT,
  OVERLAY_RESTORE_SCRIPT,
  buildOverlayInstallScript,
  buildOverlayPassScript,
  buildOverlayRemoveScript,
  buildOverlayVisibilityScript,
  pointerTarget,
} from "./controlBar.ts";
import type { DebuggerChromeApi } from "./debuggerPolicy.ts";
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";
import { LISTEN_AGAIN_SCRIPT, FrameWatch, buildAgentInputWindowScript, buildTrustedInputWatcherScript, expectedInputEchoes, type WatchedFrame } from "./takeoverGuards.ts";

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

/** Longest a page may take to answer before the tab is let go anyway. */
const PAGE_ANSWER_MS = 500;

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
    frame?: WatchedFrame,
  ) => Promise<unknown>;
}

export interface PausedTabState {
  readonly reason: HumanYieldReason;
  readonly atMs: number;
}

export class HumanYieldManager {
  readonly frames: FrameWatch;
  /** Ends the wait for a tab's picture once a person takes the tab. */
  readonly onTaken = new Map<number, () => void>();
  private readonly callbacks: HumanYieldCallbacks;
  private readonly clock: ClockAdapter;
  private readonly pausedTabs = new Map<number, PausedTabState>();
  private readonly mustLookAgainTabs = new Set<number>();
  private readonly activeOverlayTabs = new Set<number>();
  private readonly activeWatcherTabs = new Set<number>();
  private readonly unusedTabs = new Set<number>();
  /** While the agent as a whole is paused, the tabs that pause took from it. */
  private agentPause: Set<number> | null = null;
  /** Whether the pause, if there is one, outlives this service worker. */
  isAgentPauseSaved = true;
  private pauseChanges: Promise<unknown> = Promise.resolve();
  /** The tabs handed back one by one while the agent as a whole is paused. */
  private readonly releasedTabs = new Set<number>();
  /** What the agent has down in the page of each tab, and how to let go of it. */
  private readonly heldInput = new Map<number, Map<string, () => Promise<unknown>>>();

  constructor(callbacks: HumanYieldCallbacks, clock: ClockAdapter = SYSTEM_CLOCK) {
    this.callbacks = callbacks;
    this.clock = clock;
    this.frames = new FrameWatch({
      evaluate: async (...args) => callbacks.sendIsolatedEval?.(...args),
      onPerson: (tabId) => { if (!this.isPaused(tabId)) void this.triggerYield(tabId, "trusted_click"); },
      clock,
    });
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

  /** Brings back the pause of an earlier service worker, without the callbacks that would save the state again. */
  rehydrateAgentPause(takenTabIds: readonly number[] | null): void {
    this.agentPause = takenTabIds && new Set(takenTabIds);
    if (takenTabIds === null) this.isAgentPauseSaved = true;
  }

  /** Whether the person paused the agent as a whole. No tab is the agent's then but those handed back since. */
  isAgentPaused(): boolean {
    return this.agentPause !== null;
  }

  /** The tabs the pause took that are still held for it alone: one handed back, or taken by the person since, is not. */
  getTabsTakenByPause(): number[] {
    return [...(this.agentPause ?? [])].filter((tabId) => this.pausedTabs.has(tabId));
  }

  isHeldByPerson(tabId: number): boolean {
    return this.pausedTabs.has(tabId) && this.agentPause?.has(tabId) !== true;
  }

  setAgentPause(takenTabIds: readonly number[] | null): void {
    this.rehydrateAgentPause(takenTabIds);
    this.releasedTabs.clear();
    this.callbacks.onPauseStateChanged?.(this.getPausedTabIds());
  }

  /** Runs a change of the pause after the ones before it, so the last thing the person asked for is what holds. */
  changeAgentPause(change: () => Promise<void>): Promise<void> {
    const changed = this.pauseChanges.then(change);
    this.pauseChanges = changed.catch(() => {});
    return changed;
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
    return this.pausedTabs.has(tabId) || (this.isAgentPaused() && !this.releasedTabs.has(tabId));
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
    if (this.isPaused(tabId)) {
      throw new BridgeOperationError({
        code: "user_in_control",
        message: `Tab ${tabId} is under user control (${this.pausedTabs.get(tabId)?.reason ?? "paused"}). Wait for Hand back before continuing.`,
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
    this.releasedTabs.delete(tabId);
    this.agentPause?.delete(tabId);
    const atMs = this.clock.wallNow();
    this.pausedTabs.set(tabId, { reason, atMs });
    this.onTaken.get(tabId)?.();
    this.frames.stop(tabId);
    this.activeOverlayTabs.delete(tabId);
    this.activeWatcherTabs.delete(tabId);
    this.callbacks.cancelPendingInput?.(tabId);
    this.callbacks.onPauseStateChanged?.(this.getPausedTabIds());

    if (options.alreadyDetached) this.heldInput.delete(tabId);
    else {
      await this.removeOverlay(tabId).catch(() => {});
      await this.callbacks.detachTabOnYield(tabId).catch(() => {});
    }

    this.callbacks.emitYield({ v: PROTOCOL_VERSION, t: "human.yield", tabId, reason, atMs });
  }

  /**
   * User clicks "Hand back": clear pause state, arm `mustLookAgain = true`, and emit `human.resume`.
   */
  handBack(tabId: number): void {
    // What they did while they had the tab is no new takeover.
    this.frames.forget([tabId]);
    this.pausedTabs.delete(tabId);
    if (this.agentPause !== null) {
      this.agentPause.delete(tabId);
      this.releasedTabs.add(tabId);
    }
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
    // A new page never saw the press.
    this.heldInput.delete(tabId);
    this.frames.stop(tabId);
    this.activeOverlayTabs.delete(tabId);
    this.activeWatcherTabs.delete(tabId);
  }

  clearTab(tabId: number): void {
    this.heldInput.delete(tabId);
    const wasPaused = this.pausedTabs.delete(tabId);
    this.releasedTabs.delete(tabId);
    const wasLookAgain = this.mustLookAgainTabs.delete(tabId);
    this.frames.stop(tabId);
    this.frames.forget([tabId]);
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

  /** A script wrote the page anew: its listeners and the bar are gone, and all else goes on. */
  async listenAgain(tabId: number): Promise<void> {
    if (!this.activeWatcherTabs.has(tabId)) return;
    await this.callbacks.sendIsolatedEval?.(tabId, LISTEN_AGAIN_SCRIPT + buildOverlayInstallScript(), false).catch(() => {});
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
    const echoes = expectedInputEchoes(method, params);
    this.frames.agentStarts(tabId, echoes);
    await this.evalInputWindow(tabId, pass + buildAgentInputWindowScript(true, echoes));
  }

  async closeAgentInputWindow(tabId: number): Promise<void> {
    this.frames.agentEnds(tabId);
    await this.evalInputWindow(tabId, OVERLAY_RESTORE_SCRIPT + buildAgentInputWindowScript(false));
  }

  /** Runs a hit test with the control bar out of its way. */
  async runThroughOverlay<T>(tabId: number, hitTest: () => Promise<T>): Promise<T> {
    // Also while the bar is only being put up, right after a navigation.
    const run = (script: string) => this.callbacks.sendIsolatedEval?.(tabId, script, false).catch(() => {});
    await run(OVERLAY_ASIDE_SCRIPT);
    try {
      return await hitTest();
    } finally {
      await run(OVERLAY_RESTORE_SCRIPT);
    }
  }

  private async evalInputWindow(tabId: number, script: string): Promise<void> {
    if (!this.activeWatcherTabs.has(tabId) && !this.activeOverlayTabs.has(tabId)) return;
    await this.callbacks.sendIsolatedEval?.(tabId, script, false).catch(() => {});
  }

  /**
   * Lets go of what the agent holds down in a page before the debugger leaves its tab. Once a person has the tab, the
   * host's own release is refused, and the page would go on seeing the key or the button down.
   */
  releasingInputOnDetach(api: DebuggerChromeApi): DebuggerChromeApi {
    return {
      ...api,
      attach: (target, version) => {
        // The page may be another one by now.
        this.heldInput.delete(target.tabId ?? -1);
        return api.attach(target, version);
      },
      sendCommand: async (target, method, params) => {
        const input = heldBy(method, params);
        if (input === null || target.tabId === undefined) return api.sendCommand(target, method, params);
        const held = this.heldInput.get(target.tabId) ?? new Map<string, () => Promise<unknown>>();
        this.heldInput.set(target.tabId, held);
        const id = `${target.sessionId ?? ""} ${input.id}`;
        const { release } = input;
        const before = held.get(id);
        // A press without an answer may have reached the page, so it is noted first.
        if (release) held.set(id, () => api.sendCommand(target, method, release));
        else held.delete(id);
        try {
          return await api.sendCommand(target, method, params);
        } catch (err) {
          if (!release && before && !held.has(id)) held.set(id, before);
          throw err;
        }
      },
      detach: async (target) => {
        const held = [...(this.heldInput.get(target.tabId ?? -1)?.values() ?? [])].reverse();
        this.heldInput.delete(target.tabId ?? -1);
        if (held.length > 0) {
          const releases = held.map((release) => release().catch(() => {}));
          let timer: ReturnType<typeof setTimeout> | undefined;
          // A page that stands still must not keep the tab from the person.
          await Promise.race([Promise.all(releases), new Promise((resolve) => { timer = this.clock.setTimeout(() => resolve(undefined), PAGE_ANSWER_MS); })]);
          if (timer !== undefined) this.clock.clearTimeout(timer);
        }
        return api.detach(target);
      },
    };
  }

  private startTrustedInputWatcher(tabId: number): void {
    if (!this.callbacks.sendIsolatedEval || this.activeWatcherTabs.has(tabId)) {
      return;
    }
    this.activeWatcherTabs.add(tabId);
    void this.callbacks
      .sendIsolatedEval(tabId, buildTrustedInputWatcherScript(this.frames.isPopup(tabId)), true)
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

/** The press of a command, or what a command lets go of. Null for any other command. A drag takes over the press it began with. */
function heldBy(method: string, params: Record<string, unknown> = {}): { readonly id: string; readonly release?: Record<string, unknown> } | null {
  const { type, x, y, button, clickCount, modifiers, key, code, windowsVirtualKeyCode, nativeVirtualKeyCode } = params;
  if (method === "Input.dispatchDragEvent" && type !== "dragOver") {
    const release = { type: "dragCancel", x, y, data: { items: [], dragOperationsMask: 1 } };
    return { id: "button left", ...(type === "dragEnter" ? { release } : {}) };
  }
  if (method === "Input.dispatchMouseEvent" && (type === "mousePressed" || type === "mouseReleased")) {
    const release = { type: "mouseReleased", x, y, button, buttons: 0, clickCount, modifiers };
    return { id: `button ${String(button)}`, ...(type === "mousePressed" ? { release } : {}) };
  }
  if (method === "Input.dispatchKeyEvent" && (type === "keyDown" || type === "rawKeyDown" || type === "keyUp")) {
    const release = { type: "keyUp", key, code, windowsVirtualKeyCode, nativeVirtualKeyCode };
    return { id: `key ${String(code || key)}`, ...(type !== "keyUp" ? { release } : {}) };
  }
  return null;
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
