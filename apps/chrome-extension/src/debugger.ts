// Per-tab serialized chrome.debugger 1.3 manager, Chrome 125+ flat OOPIF sessions,
// lazy attach + 30s idle detach + turn-end detach, onDetach FSM (COOP Reattaching <= 2s,
// withheld PDF/internal ownership preservation, explicit user-cancel persistence),
// extension origin barrier, and vault permission gate.

import {
  attachTabLockedHelper,
  executeSendCommandLocked,
  handleTabUrlChangedLocked,
  type CommandExecContext,
} from "./debuggerCommandExec.ts";
import {
  CAPTURE_SCREENSHOT_TIMEOUT_MS,
  CDP_PROTOCOL_VERSION,
  FILE_ACCESS_NEXT_STEP,
  IDLE_DETACH_MS,
  MAX_IFRAMES_PER_TAB,
  MAX_OOPIF_DEPTH,
  ORPHAN_RECONCILE_GRACE_MS,
  REATTACH_BACKOFF_MS,
  REATTACH_DEADLINE_MS,
  isForeignExtensionConflictError,
  newAttachedTabRuntime,
  type AttachedTabRuntime,
  type DebuggerChromeApi,
  type DebuggerManagerCallbacks,
  type PendingDialogMeta,
  type TabDebuggerState,
} from "./debuggerPolicy.ts";
import {
  attachWithForeignIframeMitigationHelper,
  reconcileOrphanAttachmentsHelper,
} from "./debuggerRecovery.ts";
import {
  evaluateInIsolatedWorldHelper,
  handleDebuggerDetachHelper,
  handleDebuggerEventHelper,
  rearmAttachedDomainsAndOverlayHelper,
  type SessionHelperContext,
} from "./debuggerSessions.ts";
import type { HumanYieldManager } from "./humanYield.ts";
import type { WatchedFrame } from "./takeoverGuards.ts";
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";
import { DevtoolsRecoveryTracker } from "./devtoolsRecovery.ts";
import { BridgeOperationError, toErrorMessage, type CallTerms, type DetachReason } from "./protocol.ts";
import { TabCommandQueue, answerDialog } from "./tabCommandQueue.ts";
import type { UrlGuard } from "./urlGuard.ts";
import type { VaultPermissionGate } from "./vaultPermissionGate.ts";

export {
  CAPTURE_SCREENSHOT_TIMEOUT_MS,
  CDP_PROTOCOL_VERSION,
  FILE_ACCESS_NEXT_STEP,
  IDLE_DETACH_MS,
  MAX_IFRAMES_PER_TAB,
  MAX_OOPIF_DEPTH,
  ORPHAN_RECONCILE_GRACE_MS,
  REATTACH_BACKOFF_MS,
  REATTACH_DEADLINE_MS,
  type DebuggerChromeApi,
  type DebuggerManagerCallbacks,
  type TabDebuggerState,
};

export class DebuggerManager {
  private readonly api: DebuggerChromeApi;
  private readonly urlGuard: UrlGuard;
  private readonly humanYield: HumanYieldManager;
  private readonly callbacks: DebuggerManagerCallbacks;
  private readonly clock: ClockAdapter;
  private readonly vaultGate: VaultPermissionGate | undefined;

  private readonly attachedTabs = new Map<number, AttachedTabRuntime>();
  private readonly tabStates = new Map<number, TabDebuggerState>();
  private readonly userCanceledTabs = new Set<number>();
  private readonly withheldTabs = new Set<number>();
  private readonly withheldUrlByTab = new Map<number, string>();
  private readonly surfaceGenerations = new Map<number, number>();
  private readonly queue: TabCommandQueue;
  private readonly tabEpochs = new Map<number, number>();
  private readonly reattachWaiters = new Map<
    number,
    { readonly promise: Promise<boolean>; readonly resolve: (ok: boolean) => void }
  >();
  private readonly recentLosses = new Map<number, readonly number[]>();
  private readonly devtoolsRecovery: DevtoolsRecoveryTracker;
  private nextDialogSeq = 1;

  constructor(
    api: DebuggerChromeApi,
    urlGuard: UrlGuard,
    humanYield: HumanYieldManager,
    callbacks: DebuggerManagerCallbacks,
    clock: ClockAdapter = SYSTEM_CLOCK,
    vaultGate?: VaultPermissionGate,
  ) {
    this.api = api;
    this.urlGuard = urlGuard;
    this.humanYield = humanYield;
    this.callbacks = callbacks;
    this.clock = clock;
    this.queue = new TabCommandQueue(clock);
    this.vaultGate = vaultGate;
    this.devtoolsRecovery = new DevtoolsRecoveryTracker(() => this.sessionContext());
  }

  getTabState(tabId: number): TabDebuggerState {
    if (this.userCanceledTabs.has(tabId) || this.humanYield.isPaused(tabId)) {
      return "user_in_control";
    }
    if (this.withheldTabs.has(tabId)) {
      return "withheld";
    }
    return this.tabStates.get(tabId) ?? "detached_idle";
  }

  getSurfaceGeneration(tabId: number): number {
    return this.surfaceGenerations.get(tabId) ?? 0;
  }

  getAttachedTabIds(): number[] {
    return [...this.attachedTabs.keys()];
  }

  /** Whether this tab, or any, lost its debugger and is being taken back. */
  isReattaching(tabId?: number): boolean {
    return tabId === undefined ? this.reattachWaiters.size > 0 : this.reattachWaiters.has(tabId);
  }

  isAttached(tabId: number): boolean {
    return this.attachedTabs.has(tabId);
  }

  isUserCanceled(tabId: number): boolean {
    return this.userCanceledTabs.has(tabId);
  }

  getUserCanceledTabIds(): number[] {
    return [...this.userCanceledTabs];
  }

  rehydrateUserCanceledTabs(tabIds: readonly number[]): void {
    for (const tabId of tabIds) {
      this.userCanceledTabs.add(tabId);
      this.tabStates.set(tabId, "user_in_control");
    }
  }

  grantUserReconsent(tabId: number): void {
    const changed = this.userCanceledTabs.delete(tabId);
    if (this.tabStates.get(tabId) === "user_in_control") {
      this.tabStates.set(tabId, "detached_idle");
    }
    if (changed) {
      this.callbacks.onUserCanceledChanged?.(this.getUserCanceledTabIds());
    }
  }

  isWithheld(tabId: number): boolean {
    return this.withheldTabs.has(tabId);
  }

  getWithheldTabIds(): number[] {
    return [...this.withheldTabs];
  }

  rehydrateWithheldTabs(tabIds: readonly number[]): void {
    for (const tabId of tabIds) {
      if (!this.userCanceledTabs.has(tabId)) {
        this.withheldTabs.add(tabId);
        this.tabStates.set(tabId, "withheld");
      }
    }
  }

  getChildSessionCount(tabId: number): number {
    return this.attachedTabs.get(tabId)?.childSessions.size ?? 0;
  }

  getPendingDialogs(tabId: number): readonly PendingDialogMeta[] {
    return this.attachedTabs.get(tabId)?.pendingDialogs ?? [];
  }

  resetTabControlStateAfterHandBack(tabId: number): void {
    this.grantUserReconsent(tabId);
    if (this.tabStates.get(tabId) === "devtools_open") this.devtoolsRecovery.rearmAfterHandBack(tabId);
  }

  clearTab(tabId: number): void {
    this.purgePerTabMaps(tabId);
    this.devtoolsRecovery.forget(tabId);
    const canceledChanged = this.userCanceledTabs.delete(tabId);
    const withheldChanged = this.withheldTabs.delete(tabId);
    this.withheldUrlByTab.delete(tabId);
    this.recentLosses.delete(tabId);
    this.tabStates.delete(tabId);
    this.vaultGate?.revokeForTab(tabId);
    if (canceledChanged) {
      this.callbacks.onUserCanceledChanged?.(this.getUserCanceledTabIds());
    }
    if (withheldChanged) {
      this.callbacks.onWithheldTabsChanged?.(this.getWithheldTabIds());
    }
  }

  async probeDevtoolsClosed(tabId?: number): Promise<readonly number[]> {
    return this.devtoolsRecovery.probeOpenTabs(tabId);
  }

  async handleTabUrlChanged(tabId: number, tab: chrome.tabs.Tab, mimeType?: string): Promise<void> {
    this.revokeVaultForTabExceptUrl(tabId, tab.pendingUrl ?? tab.url);
    if (this.api.isDrivenTab?.(tabId) !== true) return;
    await this.queue.run(tabId, async () => {
      const recoveredGen = await this.devtoolsRecovery.tryRecoverLocked(tabId);
      if (recoveredGen !== null) this.devtoolsRecovery.emitRecovered(tabId, recoveredGen);
      await handleTabUrlChangedLocked(this.commandContext(), tabId, tab, mimeType);
    });
  }

  async attachTab(tabId: number): Promise<{ readonly externalTabId: number; readonly surfaceGeneration: number }> {
    this.humanYield.frames.turnGoesOn(tabId);
    return this.queue.run(tabId, () =>
      this.devtoolsRecovery.runWithRecoveryLocked(tabId, () => attachTabLockedHelper(this.commandContext(), tabId)),
    );
  }

  async detachTab(tabId: number): Promise<void> {
    // The commands of a page that asks something wait for the answer, and letting go of it must not wait for them.
    if (this.getPendingDialogs(tabId).length > 0) {
      this.queue.dropTabCommands(tabId);
      return this.detachLocked(tabId);
    }
    await this.queue.run(tabId, () => this.detachLocked(tabId));
  }

  private isHeld(tabId: number): boolean {
    return ["attached", "reattaching"].includes(this.tabStates.get(tabId) ?? "");
  }

  private async detachLocked(tabId: number): Promise<void> {
    this.vaultGate?.revokeForTab(tabId);
    // An attempt to take the tab back ends too, one that begins during the wait below as well.
    const isAttached = this.attachedTabs.has(tabId);
    if (!isAttached && !(this.isHeld(tabId) && this.isReattaching(tabId))) return;
    if (isAttached && this.getPendingDialogs(tabId).length === 0) await this.humanYield.removeOverlay(tabId);
    this.purgePerTabMaps(tabId);
    if (this.isHeld(tabId)) this.tabStates.set(tabId, "detached_idle");
    // The tab may already be detached or closed.
    await this.api.detach({ tabId }).catch(() => {});
    this.notifyAttachedChanged();
  }

  /** An open question keeps the tab, because nobody could answer it otherwise. */
  private async releaseTab(tabId: number): Promise<void> {
    const kept = (): boolean => {
      const runtime = this.attachedTabs.get(tabId);
      if (runtime === undefined || runtime.pendingDialogs.length === 0) return false;
      this.resetIdleTimer(runtime);
      return true;
    };
    if (kept()) return;
    await this.queue.run(tabId, async () => {
      if (kept()) return;
      if (this.attachedTabs.has(tabId)) this.humanYield.frames.released(tabId);
      await this.detachLocked(tabId);
    });
  }

  async detachAll(): Promise<void> {
    const tabIds = new Set([...this.attachedTabs.keys(), ...this.reattachWaiters.keys()]);
    await Promise.all([...tabIds].map((id) => this.detachTab(id)));
  }

  async notifyTurnEnded(tabIds?: readonly number[]): Promise<void> {
    this.humanYield.frames.forget(tabIds);
    await Promise.all((tabIds ?? this.getAttachedTabIds()).map((tabId) => this.releaseTab(tabId)));
  }

  /** The host went away: nothing it still waited for may run later, and no turn goes on. */
  dropHostCommands(): void {
    this.queue.dropHostCommands();
    this.humanYield.frames.forget();
  }

  async sendCommand(
    tabId: number,
    method: string,
    params?: Record<string, unknown>,
    sessionId?: string,
    effectiveBudgetMs?: number,
    terms?: CallTerms,
  ): Promise<Record<string, unknown>> {
    // The host sets up each new frame's session by itself, also when no turn goes on.
    if (!sessionId) this.humanYield.frames.turnGoesOn(tabId);
    if (method === "Page.handleJavaScriptDialog") {
      return answerDialog(this.commandContext(), tabId, params, sessionId);
    }
    return this.queue.run(tabId, (assertWanted) =>
      this.devtoolsRecovery.runWithRecoveryLocked(tabId, () =>
        executeSendCommandLocked(this.commandContext(), tabId, method, params, sessionId, effectiveBudgetMs, terms, assertWanted),
      ),
      effectiveBudgetMs,
    );
  }

  async evaluateInIsolatedWorld(
    tabId: number,
    expression: string,
    awaitPromise: boolean,
    frame?: WatchedFrame,
  ): Promise<unknown> {
    return evaluateInIsolatedWorldHelper(this.sessionContext(), tabId, expression, awaitPromise, frame);
  }

  handleDebuggerEvent(
    source: ChromeDebuggee,
    method: string,
    params?: Record<string, unknown>,
  ): void {
    handleDebuggerEventHelper(this.sessionContext(), source, method, params);
  }

  async handleDebuggerDetach(source: ChromeDebuggee, reason: DetachReason): Promise<void> {
    return handleDebuggerDetachHelper(this.sessionContext(), source, reason);
  }

  async reconcileOrphanAttachments(
    trackedTabIds: ReadonlySet<number>,
    isHostConnected: () => boolean,
    graceMs: number = ORPHAN_RECONCILE_GRACE_MS,
  ): Promise<{ readonly adopted: readonly number[]; readonly detached: readonly number[] }> {
    return reconcileOrphanAttachmentsHelper(this.sessionContext(), trackedTabIds, isHostConnected, graceMs);
  }

  private async attachAndRearmDomains(tabId: number): Promise<void> {
    const wantedAt = this.tabEpoch(tabId);
    try {
      await attachWithForeignIframeMitigationHelper(this.sessionContext(), tabId);
    } catch (err) {
      if (err instanceof BridgeOperationError) throw err;
      const msg = toErrorMessage(err);
      if (isForeignExtensionConflictError(msg)) {
        throw new BridgeOperationError({
          code: "foreign_extension_conflict",
          message:
            "Another browser extension injected a restricted frame on this tab. Disable that extension on this site or switch to the built-in browser.",
          nothingSent: true,
        });
      }
      throw new BridgeOperationError({ code: "attach_failed", message: msg, nothingSent: true });
    }

    const isTaken = (): boolean => this.userCanceledTabs.has(tabId) || this.humanYield.isPaused(tabId);
    const isStale = this.tabEpoch(tabId) !== wantedAt;
    if (isTaken() || this.withheldTabs.has(tabId) || isStale) {
      // Lost once more and held again, the tab is a newer attempt's.
      if (!isStale || !this.isHeld(tabId)) await this.api.detach({ tabId }).catch(() => {});
      throw new BridgeOperationError({
        code: isTaken() ? "user_in_control" : this.withheldTabs.has(tabId) ? "tab_withheld" : "attach_failed",
        message: "The tab was taken, let go or went to a protected page while attach was in flight.",
        nothingSent: true,
      });
    }

    const runtime = newAttachedTabRuntime(tabId);
    const epoch = this.bumpTabEpoch(tabId);
    this.attachedTabs.set(tabId, runtime);
    this.tabStates.set(tabId, "attached");
    this.resetIdleTimer(runtime);

    await rearmAttachedDomainsAndOverlayHelper(this.sessionContext(), tabId);

    // Close cancel/detach race occurring during domain/overlay setup.
    const isOurs = this.attachedTabs.get(tabId) === runtime;
    if (isTaken() || this.tabEpoch(tabId) !== epoch || !isOurs) {
      // Whoever ended this attachment also detached it. A newer one is not ours to end.
      if (isOurs) {
        this.purgePerTabMaps(tabId);
        await this.api.detach({ tabId }).catch(() => {});
        this.notifyAttachedChanged();
      }
      throw new BridgeOperationError({
        code: isTaken() ? "user_in_control" : "attach_failed",
        message: "The tab was taken or lost during domain setup.",
        nothingSent: true,
      });
    }
    this.notifyAttachedChanged();
  }

  private async enterWithheldLocked(tabId: number, withheldUrl?: string): Promise<void> {
    this.markTabWithheld(tabId, withheldUrl);
    this.vaultGate?.revokeForTab(tabId);
    const runtime = this.attachedTabs.get(tabId);
    if (runtime) {
      await this.humanYield.removeOverlay(tabId).catch(() => {});
      this.purgePerTabMaps(tabId);
      await this.api.detach({ tabId }).catch(() => {});
      this.notifyAttachedChanged();
    }
  }

  private recordUserCancel(tabId: number): void {
    const added = !this.userCanceledTabs.has(tabId);
    this.userCanceledTabs.add(tabId);
    this.clearWithheldFlag(tabId);
    this.vaultGate?.revokeForTab(tabId);
    if (added) {
      this.callbacks.onUserCanceledChanged?.(this.getUserCanceledTabIds());
    }
  }

  private markTabWithheld(tabId: number, withheldUrl?: string): void {
    if (this.userCanceledTabs.has(tabId)) return;
    const added = !this.withheldTabs.has(tabId);
    this.withheldTabs.add(tabId);
    if (typeof withheldUrl === "string" && withheldUrl.trim().length > 0) {
      this.withheldUrlByTab.set(tabId, withheldUrl.trim());
    }
    this.tabStates.set(tabId, "withheld");
    if (added) {
      this.callbacks.onWithheldTabsChanged?.(this.getWithheldTabIds());
    }
  }

  private clearWithheldFlag(tabId: number): void {
    this.withheldUrlByTab.delete(tabId);
    if (this.withheldTabs.delete(tabId)) {
      this.callbacks.onWithheldTabsChanged?.(this.getWithheldTabIds());
    }
  }

  private revokeVaultForTabExceptUrl(tabId: number, rawUrl: string | undefined): void {
    if (!this.vaultGate) return;
    if (!rawUrl || rawUrl.trim().length === 0) {
      this.vaultGate.revokeForTab(tabId);
      return;
    }
    try {
      const origin = new URL(rawUrl).origin.toLowerCase();
      this.vaultGate.revokeForTabExceptOrigin(tabId, origin);
    } catch {
      this.vaultGate.revokeForTab(tabId);
    }
  }

  private commandContext(): CommandExecContext {
    return {
      clock: this.clock,
      api: this.api,
      urlGuard: this.urlGuard,
      humanYield: this.humanYield,
      vaultGate: this.vaultGate,
      attachedTabs: this.attachedTabs,
      userCanceledTabs: this.userCanceledTabs,
      withheldTabs: this.withheldTabs,
      withheldUrlByTab: this.withheldUrlByTab,
      reattachWaiters: this.reattachWaiters,
      getTabState: (id) => this.getTabState(id),
      setTabState: (id, state) => this.setTabState(id, state),
      getSurfaceGeneration: (id) => this.getSurfaceGeneration(id),
      attachAndRearmDomains: (id) => this.attachAndRearmDomains(id),
      resetIdleTimer: (runtime) => this.resetIdleTimer(runtime),
      purgePerTabMaps: (id) => this.purgePerTabMaps(id),
      notifyAttachedChanged: () => this.notifyAttachedChanged(),
      bumpSurfaceGeneration: (id, opts) => this.bumpSurfaceGeneration(id, opts),
      enterWithheldLocked: (id, url) => this.enterWithheldLocked(id, url),
      clearWithheldFlag: (id) => this.clearWithheldFlag(id),
      sessionContext: () => this.sessionContext(),
    };
  }

  private sessionContext(): SessionHelperContext {
    return {
      api: this.api,
      urlGuard: this.urlGuard,
      humanYield: this.humanYield,
      callbacks: this.callbacks,
      clock: this.clock,
      attachedTabs: this.attachedTabs,
      reattachWaiters: this.reattachWaiters,
      recentLosses: this.recentLosses,
      getTabState: (id) => this.getTabState(id),
      isUserCanceled: (id) => this.userCanceledTabs.has(id),
      recordUserCancel: (id) => this.recordUserCancel(id),
      markTabWithheld: (id, url) => this.markTabWithheld(id, url),
      enterWithheldFromEvent: (id, url) => {
        this.markTabWithheld(id, url);
        void this.queue.run(id, () => this.enterWithheldLocked(id, url));
      },
      revokeVaultForTab: (id) => this.vaultGate?.revokeForTab(id),
      revokeVaultForTabExceptUrl: (id, url) => this.revokeVaultForTabExceptUrl(id, url),
      tabEpoch: (id) => this.tabEpoch(id),
      bumpTabEpoch: (id) => this.bumpTabEpoch(id),
      bumpSurfaceGeneration: (id, opts) => this.bumpSurfaceGeneration(id, opts),
      nextDialogSeq: () => this.nextDialogSeq++,
      purgePerTabMaps: (id) => this.purgePerTabMaps(id),
      attachAndRearmDomains: (id) => this.attachAndRearmDomains(id),
      resetIdleTimer: (runtime) => this.resetIdleTimer(runtime),
      setTabState: (id, state) => this.setTabState(id, state),
      notifyAttachedChanged: () => this.notifyAttachedChanged(),
      enqueueTabOp: (id, op) => this.queue.run(id, op),
      sleepMs: (ms) => this.sleepMs(ms),
    };
  }

  private setTabState(tabId: number, state: TabDebuggerState): void {
    this.tabStates.set(tabId, state);
    this.devtoolsRecovery.onStateChanged(tabId, state);
  }

  private bumpSurfaceGeneration(
    tabId: number,
    options: { readonly markMustLookAgain?: boolean } = { markMustLookAgain: true },
  ): void {
    const next = (this.surfaceGenerations.get(tabId) ?? 0) + 1;
    this.surfaceGenerations.set(tabId, next);
    if (options.markMustLookAgain !== false) {
      this.humanYield.markMustLookAgain(tabId);
    }
  }

  private purgePerTabMaps(tabId: number): void {
    this.bumpTabEpoch(tabId);
    const runtime = this.attachedTabs.get(tabId);
    if (runtime) {
      this.clearIdleTimer(runtime);
      runtime.childSessions.clear();
      runtime.isolatedWorlds.clear();
      runtime.pendingDialogs.length = 0;
      this.attachedTabs.delete(tabId);
    }
  }

  private resetIdleTimer(runtime: AttachedTabRuntime): void {
    this.clearIdleTimer(runtime);
    runtime.idleTimer = this.clock.setTimeout(() => {
      runtime.idleTimer = null;
      void this.releaseTab(runtime.tabId);
    }, IDLE_DETACH_MS);
  }

  private clearIdleTimer(runtime: AttachedTabRuntime): void {
    if (runtime.idleTimer !== null) {
      this.clock.clearTimeout(runtime.idleTimer);
      runtime.idleTimer = null;
    }
  }

  private notifyAttachedChanged(): void {
    this.callbacks.onAttachedTabsChanged?.(this.getAttachedTabIds());
  }

  private tabEpoch(tabId: number): number {
    return this.tabEpochs.get(tabId) ?? 0;
  }

  private bumpTabEpoch(tabId: number): number {
    const next = this.tabEpoch(tabId) + 1;
    this.tabEpochs.set(tabId, next);
    return next;
  }

  private sleepMs(ms: number): Promise<void> {
    return new Promise((resolve) => {
      this.clock.setTimeout(resolve, ms);
    });
  }
}
