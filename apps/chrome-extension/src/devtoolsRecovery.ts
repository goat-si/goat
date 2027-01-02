// DevTools close detection & auto-recovery tracker for DebuggerManager.
// Monitors tabs in `devtools_open` state via non-invasive `chrome.debugger.getTargets()` probes
// (never competing with an open DevTools session) and transitions tabs back to `detached_idle`
// (or `withheld` / `closed` when the tab navigated to a withheld/closed page) once released.

import { classifyWithheldTabUrl } from "./extensionOriginBarrier.ts";
import { BridgeOperationError, PROTOCOL_VERSION, toErrorMessage } from "./protocol.ts";
import type { TabDebuggerState } from "./debuggerPolicy.ts";
import type { SessionHelperContext } from "./debuggerSessions.ts";

export const DEVTOOLS_CLOSE_POLL_MS = 1_000;

export function isDevtoolsTargetReleased(
  targets: readonly ChromeDebuggerTargetInfo[],
  tabId: number,
): boolean {
  const matching = targets.filter((t) => t.tabId === tabId);
  if (matching.length === 0) return false;
  return matching.some((t) => t.type === "page") && matching.every((t) => !t.attached);
}

export function isAnotherDebuggerAttachedError(err: unknown): boolean {
  return /Another debugger is already attached/iu.test(toErrorMessage(err));
}

type RecoveryOutcome = "none" | "detached_idle" | "withheld";

export class DevtoolsRecoveryTracker {
  private readonly getCtx: () => SessionHelperContext;
  private readonly pollIntervalMs: number;
  private readonly trackedTabs = new Set<number>();
  private readonly generations = new Map<number, number>();
  private readonly suppressedResumeTabs = new Set<number>();
  private pollTimer: ReturnType<typeof setTimeout> | null = null;
  private pollInFlight = false;

  constructor(getCtx: () => SessionHelperContext, pollIntervalMs: number = DEVTOOLS_CLOSE_POLL_MS) {
    this.getCtx = getCtx;
    this.pollIntervalMs = pollIntervalMs;
  }

  onStateChanged(tabId: number, state: TabDebuggerState): void {
    if (state === "devtools_open") {
      this.generations.set(tabId, this.genOf(tabId) + 1);
      this.suppressedResumeTabs.delete(tabId);
      this.track(tabId);
    } else {
      this.untrack(tabId);
    }
  }

  rearmAfterHandBack(tabId: number): void {
    this.suppressedResumeTabs.add(tabId);
    this.track(tabId);
  }

  forget(tabId: number): void {
    this.untrack(tabId);
    this.generations.delete(tabId);
    this.suppressedResumeTabs.delete(tabId);
  }

  track(tabId: number): void {
    this.trackedTabs.add(tabId);
    this.ensurePollScheduled();
  }

  untrack(tabId: number): void {
    this.trackedTabs.delete(tabId);
    if (this.trackedTabs.size === 0) this.clearPollTimer();
  }

  async tryRecoverLocked(tabId: number): Promise<number | null> {
    const ctx = this.getCtx();
    if (ctx.getTabState(tabId) !== "devtools_open") return null;
    const gen = this.genOf(tabId);
    const epoch = ctx.tabEpoch(tabId);
    const outcome = await this.recoverOrWithholdLocked(tabId, gen, epoch);
    return outcome === "none" ? null : gen;
  }

  async runWithRecoveryLocked<T>(tabId: number, op: () => Promise<T>): Promise<T> {
    const recoveredGen = await this.tryRecoverLocked(tabId);
    try {
      const result = await op();
      if (recoveredGen !== null) this.emitRecovered(tabId, recoveredGen);
      return result;
    } catch (err) {
      if (recoveredGen !== null) {
        const ctx = this.getCtx();
        const sameGen = this.genOf(tabId) === recoveredGen;
        const state = ctx.getTabState(tabId);
        if (sameGen && isAnotherDebuggerAttachedError(err)) {
          if (!this.isUserControlled(ctx, tabId) && state !== "closed") {
            ctx.setTabState(tabId, "devtools_open");
          }
          throw new BridgeOperationError({
            code: "devtools_open",
            message: "Chrome DevTools is open on this tab. Close DevTools before retrying.",
            nothingSent: true,
          });
        }
        if (sameGen && state !== "devtools_open" && state !== "closed") {
          this.emitRecovered(tabId, recoveredGen);
        }
      }
      throw err;
    }
  }

  emitRecovered(tabId: number, expectedGen?: number): void {
    const ctx = this.getCtx();
    if (expectedGen !== undefined && this.genOf(tabId) !== expectedGen) return;
    const state = ctx.getTabState(tabId);
    if (this.isUserControlled(ctx, tabId) || state === "devtools_open" || state === "closed") {
      return;
    }
    if (this.suppressedResumeTabs.delete(tabId)) return;
    ctx.callbacks.emitHumanResume?.({ v: PROTOCOL_VERSION, t: "human.resume", tabId });
  }

  async probeOpenTabs(onlyTabId?: number): Promise<readonly number[]> {
    const ctx = this.getCtx();
    const rawIds =
      onlyTabId !== undefined
        ? ctx.getTabState(onlyTabId) === "devtools_open"
          ? [onlyTabId]
          : []
        : [...this.trackedTabs];
    const candidates = rawIds.map((tabId) => ({
      tabId,
      gen: this.genOf(tabId),
      epoch: ctx.tabEpoch(tabId),
    }));
    if (candidates.length === 0) return [];

    const targets = await ctx.api.getTargets().catch(() => null);
    if (targets === null) return [];

    const recovered: number[] = [];
    for (const { tabId, gen, epoch } of candidates) {
      if (ctx.getTabState(tabId) !== "devtools_open") {
        this.untrack(tabId);
        continue;
      }
      if (isDevtoolsTargetReleased(targets, tabId)) {
        const done = await ctx.enqueueTabOp(tabId, async () => {
          const outcome = await this.recoverOrWithholdLocked(tabId, gen, epoch);
          if (outcome === "none") return false;
          this.emitRecovered(tabId, gen);
          return true;
        });
        if (done) recovered.push(tabId);
        continue;
      }
      if (onlyTabId === undefined && targets.length > 0 && !targets.some((t) => t.tabId === tabId)) {
        const liveTab = await ctx.api.getTab(tabId).catch(() => null);
        if (liveTab === null) {
          await ctx.enqueueTabOp(tabId, async () => {
            if (
              ctx.getTabState(tabId) === "devtools_open" &&
              this.genOf(tabId) === gen &&
              ctx.tabEpoch(tabId) === epoch
            ) {
              ctx.setTabState(tabId, "closed");
            }
          });
        }
      }
    }
    return recovered;
  }

  private genOf(tabId: number): number {
    return this.generations.get(tabId) ?? 0;
  }

  private isUserControlled(ctx: SessionHelperContext, tabId: number): boolean {
    return ctx.isUserCanceled(tabId) || ctx.humanYield.isPaused(tabId);
  }

  /**
   * Revalidates tab state, URL classification, and live `getTargets()` release inside the tab's
   * serialized queue immediately before committing the transition out of `devtools_open`.
   */
  private async recoverOrWithholdLocked(
    tabId: number,
    expectedGen: number,
    expectedEpoch: number,
  ): Promise<RecoveryOutcome> {
    const ctx = this.getCtx();
    const stillSame = (): boolean =>
      ctx.getTabState(tabId) === "devtools_open" &&
      this.genOf(tabId) === expectedGen &&
      ctx.tabEpoch(tabId) === expectedEpoch;
    if (!stillSame()) {
      if (ctx.getTabState(tabId) !== "devtools_open") this.untrack(tabId);
      return "none";
    }
    const tab = await ctx.api.getTab(tabId).catch(() => null);
    if (!stillSame()) return "none";
    if (tab === null) {
      ctx.setTabState(tabId, "closed");
      return "none";
    }
    const freshTargets = await ctx.api.getTargets().catch(() => null);
    if (!stillSame() || freshTargets === null || !isDevtoolsTargetReleased(freshTargets, tabId)) {
      return "none";
    }
    const pendingWithheld = classifyWithheldTabUrl(tab.pendingUrl).withheld;
    const currentWithheld = classifyWithheldTabUrl(tab.url).withheld;
    if (ctx.api.isDrivenTab?.(tabId) === true && (pendingWithheld || currentWithheld)) {
      ctx.markTabWithheld(tabId, pendingWithheld ? tab.pendingUrl : tab.url);
      this.untrack(tabId);
      return "withheld";
    }
    ctx.setTabState(tabId, "detached_idle");
    ctx.bumpSurfaceGeneration(tabId);
    return "detached_idle";
  }

  private ensurePollScheduled(): void {
    if (this.pollTimer !== null || this.trackedTabs.size === 0 || this.pollInFlight) return;
    this.pollTimer = this.getCtx().clock.setTimeout(() => {
      this.pollTimer = null;
      void this.runPollTick();
    }, this.pollIntervalMs);
  }

  private clearPollTimer(): void {
    if (this.pollTimer !== null) {
      this.getCtx().clock.clearTimeout(this.pollTimer);
      this.pollTimer = null;
    }
  }

  private async runPollTick(): Promise<void> {
    if (this.pollInFlight || this.trackedTabs.size === 0) return;
    this.pollInFlight = true;
    try {
      await this.probeOpenTabs();
    } finally {
      this.pollInFlight = false;
      this.ensurePollScheduled();
    }
  }
}
