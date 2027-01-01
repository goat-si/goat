// Per-tab serialized chrome.debugger 1.3 manager, Chrome 125+ flat OOPIF sessions,
// lazy attach + 30s idle detach + turn-end detach, onDetach FSM (COOP Reattaching <= 2s,
// withheld PDF/internal ownership preservation, explicit user-cancel persistence),
// extension origin barrier, and vault permission gate.

import { attachTabLockedHelper, executeSendCommandLocked, handleTabUrlChangedLocked, type CommandExecContext } from "./debuggerCommandExec.ts";
import { CAPTURE_SCREENSHOT_TIMEOUT_MS, CDP_PROTOCOL_VERSION, FILE_ACCESS_NEXT_STEP, IDLE_DETACH_MS, MAX_IFRAMES_PER_TAB, MAX_OOPIF_DEPTH, ORPHAN_RECONCILE_GRACE_MS, REATTACH_BACKOFF_MS, REATTACH_DEADLINE_MS, isForeignExtensionConflictError, newAttachedTabRuntime, type AttachedTabRuntime, type DebuggerChromeApi, type DebuggerManagerCallbacks, type PendingDialogMeta, type TabDebuggerState } from "./debuggerPolicy.ts";
import { attachWithForeignIframeMitigationHelper, reconcileOrphanAttachmentsHelper } from "./debuggerRecovery.ts";
import { isLatePassiveCleanupCall, isLiveViewReadCall, PassivePreviewLeases, releaseAgentControlOp, startPassivePreviewOp, stopPassivePreviewOp, switchFollowActiveOp, type PassiveLeaseHost } from "./passivePreviewLease.ts";
import { evaluateInIsolatedWorldHelper, handleDebuggerDetachHelper, handleDebuggerEventHelper, rearmAttachedDomainsAndOverlayHelper, type SessionHelperContext } from "./debuggerSessions.ts";
import { watchAttachedTab } from "./takeoverGuards.ts";
import type { HumanYieldManager } from "./humanYield.ts";
import type { WatchedFrame } from "./takeoverGuards.ts";
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";
import {
  BridgeOperationError,
  toErrorMessage,
  type CallTerms,
  type DetachReason,
} from "./protocol.ts";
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
  private readonly previewLeases = new PassivePreviewLeases();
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

  hasActivePreviewViewers(): boolean { return this.previewLeases.hasActivePreviewViewers(); }
  isFollowActiveEnabled(): boolean { return this.previewLeases.isFollowActiveEnabled(); }
  isPassiveMirrored(tabId: number): boolean { return !this.userCanceledTabs.has(tabId) && this.previewLeases.isPassiveMirrored(tabId); }
  isAgentLeased(tabId: number): boolean { return this.previewLeases.isAgentLeased(tabId); }
  startPassivePreview(tabId: number): Promise<{ readonly externalTabId: number; readonly surfaceGeneration: number }> { return startPassivePreviewOp(this.passiveLeaseHost(), tabId); }
  stopPassivePreview(tabId?: number): Promise<void> { return stopPassivePreviewOp(this.passiveLeaseHost(), tabId); }
  async setFollowActivePreview(enabled: boolean, activeTabId?: number | null): Promise<void> {
    this.previewLeases.followActivePreview = enabled;
    await this.switchFollowActiveTab(enabled ? (activeTabId ?? this.previewLeases.followActiveTabId) : null);
  }
  switchFollowActiveTab(nextTabId: number | null): Promise<void> { return switchFollowActiveOp(this.passiveLeaseHost(), nextTabId); }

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
  }

  clearTab(tabId: number): void {
    this.purgePerTabMaps(tabId);
    this.previewLeases.clearTab(tabId);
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

  async handleTabUrlChanged(
    tabId: number,
    tab: chrome.tabs.Tab,
    mimeType?: string,
  ): Promise<void> {
    // Always enforce vault origin-drift revocation on ANY tab navigation (driven or not).
    this.revokeVaultForTabExceptUrl(tabId, tab.pendingUrl ?? tab.url);
    if (this.api.isDrivenTab?.(tabId) !== true) {
      return;
    }
    await this.queue.run(tabId, () =>
      handleTabUrlChangedLocked(this.commandContext(), tabId, tab, mimeType),
    );
  }

  async attachTab(tabId: number): Promise<{ readonly externalTabId: number; readonly surfaceGeneration: number }> {
    if (!this.humanYield.isPaused(tabId)) {
      this.humanYield.frames.turnGoesOn(tabId);
    }
    return this.queue.run(tabId, () => attachTabLockedHelper(this.commandContext(), tabId));
  }

  async detachTab(tabId: number): Promise<void> {
    this.previewLeases.agentLeasedTabs.delete(tabId);
    // The commands of a page that asks something wait for the answer, and letting go of it must not wait for them.
    if (this.getPendingDialogs(tabId).length > 0) {
      this.queue.dropTabCommands(tabId);
      return this.detachLocked(tabId);
    }
    await this.queue.run(tabId, () => this.detachLocked(tabId));
  }

  releaseAgentControl(tabId: number, options?: { readonly respectDialogs?: boolean }): Promise<void> {
    return releaseAgentControlOp(this.passiveLeaseHost(), tabId, options);
  }

  private passiveLeaseHost(): PassiveLeaseHost {
    return {
      leases: this.previewLeases, isPassiveMirrored: (id) => this.isPassiveMirrored(id), isWithheld: (id) => this.withheldTabs.has(id),
      hasAttached: (id) => this.attachedTabs.get(id), pendingDialogCount: (id) => this.getPendingDialogs(id).length,
      runQueued: (id, op) => this.queue.run(id, op), dropTabCommands: (id) => this.queue.dropTabCommands(id),
      attachPassiveLocked: (id) => attachTabLockedHelper(this.commandContext(), id, { passiveOnly: true }),
      detachTab: (id) => this.detachTab(id), detachLocked: (id) => this.detachLocked(id),
      resetIdleTimer: (r) => this.resetIdleTimer(r), clearIdleTimer: (r) => this.clearIdleTimer(r),
      revokeVaultForTab: (id) => this.vaultGate?.revokeForTab(id), releaseHumanFrames: (id) => { this.previewLeases.watchedTabs.delete(id); this.humanYield.frames.released(id); this.humanYield.frames.stop(id); },
      removeOverlay: (id) => this.humanYield.removeOverlay(id),
    };
  }

  private async ensureAgentLeaseLocked(tabId: number, armWatch = true): Promise<void> {
    const alreadyWatched = this.previewLeases.watchedTabs.has(tabId);
    this.previewLeases.agentLeasedTabs.add(tabId);
    if (armWatch && this.attachedTabs.has(tabId) && !alreadyWatched) {
      await watchAttachedTab(this.sessionContext(), tabId);
    }
  }

  private isHeld(tabId: number): boolean {
    return ["attached", "reattaching"].includes(this.tabStates.get(tabId) ?? "");
  }

  private async detachLocked(tabId: number): Promise<void> {
    this.previewLeases.agentLeasedTabs.delete(tabId);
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
    await this.releaseAgentControl(tabId, { respectDialogs: true });
  }

  async detachAll(): Promise<void> {
    this.previewLeases.resetAll();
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
    const lateCleanup = isLatePassiveCleanupCall(method, terms?.effect, sessionId);
    if (lateCleanup && !this.attachedTabs.has(tabId)) return {};
    const isLiveRead = isLiveViewReadCall(method, terms?.effect, sessionId);
    if (!sessionId && !isLiveRead && !this.humanYield.isPaused(tabId)) this.humanYield.frames.turnGoesOn(tabId);
    if (method === "Page.handleJavaScriptDialog") {
      return answerDialog(this.commandContext(), tabId, params, sessionId);
    }
    return this.queue.run(tabId, (assertWanted) =>
      executeSendCommandLocked(
        this.commandContext(),
        tabId,
        method,
        params,
        sessionId,
        effectiveBudgetMs,
        terms,
        assertWanted,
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

  private async attachAndRearmDomains(tabId: number, passiveOnly = false): Promise<void> {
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

    const isTaken = (): boolean =>
      this.userCanceledTabs.has(tabId) || (!passiveOnly && this.humanYield.isPaused(tabId));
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
    if (!passiveOnly || this.previewLeases.agentLeasedTabs.has(tabId)) {
      this.resetIdleTimer(runtime);
    }

    await rearmAttachedDomainsAndOverlayHelper(this.sessionContext(), tabId, passiveOnly);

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
    this.previewLeases.agentLeasedTabs.delete(tabId);
    this.previewLeases.watchedTabs.delete(tabId);
    this.clearWithheldFlag(tabId);
    this.vaultGate?.revokeForTab(tabId);
    if (added) {
      this.callbacks.onUserCanceledChanged?.(this.getUserCanceledTabIds());
    }
  }

  private markTabWithheld(tabId: number, withheldUrl?: string): void {
    if (this.userCanceledTabs.has(tabId)) return;
    this.previewLeases.agentLeasedTabs.delete(tabId);
    this.previewLeases.watchedTabs.delete(tabId);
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
      clock: this.clock, api: this.api, urlGuard: this.urlGuard, humanYield: this.humanYield, vaultGate: this.vaultGate,
      attachedTabs: this.attachedTabs, userCanceledTabs: this.userCanceledTabs, withheldTabs: this.withheldTabs,
      withheldUrlByTab: this.withheldUrlByTab, reattachWaiters: this.reattachWaiters,
      getTabState: (id) => this.getTabState(id), setTabState: (id, state) => this.tabStates.set(id, state),
      getSurfaceGeneration: (id) => this.getSurfaceGeneration(id), isPassiveMirrored: (id) => this.isPassiveMirrored(id),
      isAgentLeased: (id) => this.isAgentLeased(id), ensureAgentLease: (id, armWatch) => this.ensureAgentLeaseLocked(id, armWatch),
      rollbackAgentLease: (id) => { this.previewLeases.agentLeasedTabs.delete(id); this.previewLeases.watchedTabs.delete(id); },
      attachAndRearmDomains: (id, passiveOnly) => this.attachAndRearmDomains(id, passiveOnly),
      resetIdleTimer: (runtime) => this.resetIdleTimer(runtime), purgePerTabMaps: (id) => this.purgePerTabMaps(id),
      notifyAttachedChanged: () => this.notifyAttachedChanged(), bumpSurfaceGeneration: (id, opts) => this.bumpSurfaceGeneration(id, opts),
      enterWithheldLocked: (id, url) => this.enterWithheldLocked(id, url), clearWithheldFlag: (id) => this.clearWithheldFlag(id),
      sessionContext: () => this.sessionContext(),
    };
  }

  private sessionContext(): SessionHelperContext {
    return {
      api: this.api, urlGuard: this.urlGuard, humanYield: this.humanYield, callbacks: this.callbacks, clock: this.clock,
      attachedTabs: this.attachedTabs, reattachWaiters: this.reattachWaiters, recentLosses: this.recentLosses,
      getTabState: (id) => this.getTabState(id), isUserCanceled: (id) => this.userCanceledTabs.has(id),
      isPassiveMirrored: (id) => this.isPassiveMirrored(id), isAgentLeased: (id) => this.isAgentLeased(id),
      markAgentLeased: (id) => { this.previewLeases.agentLeasedTabs.add(id); }, rollbackAgentLease: (id) => { this.previewLeases.agentLeasedTabs.delete(id); this.previewLeases.watchedTabs.delete(id); },
      markWatched: (id) => { this.previewLeases.watchedTabs.add(id); },
      recordUserCancel: (id) => this.recordUserCancel(id), markTabWithheld: (id, url) => this.markTabWithheld(id, url),
      enterWithheldFromEvent: (id, url) => { this.markTabWithheld(id, url); void this.queue.run(id, () => this.enterWithheldLocked(id, url)); },
      revokeVaultForTab: (id) => this.vaultGate?.revokeForTab(id), revokeVaultForTabExceptUrl: (id, url) => this.revokeVaultForTabExceptUrl(id, url),
      tabEpoch: (id) => this.tabEpoch(id), bumpTabEpoch: (id) => this.bumpTabEpoch(id),
      bumpSurfaceGeneration: (id, opts) => this.bumpSurfaceGeneration(id, opts), nextDialogSeq: () => this.nextDialogSeq++,
      purgePerTabMaps: (id) => this.purgePerTabMaps(id), attachAndRearmDomains: (id, passiveOnly) => this.attachAndRearmDomains(id, passiveOnly),
      resetIdleTimer: (runtime) => this.resetIdleTimer(runtime), setTabState: (id, state) => this.tabStates.set(id, state),
      notifyAttachedChanged: () => this.notifyAttachedChanged(), enqueueTabOp: (id, op) => this.queue.run(id, op),
      sleepMs: (ms) => this.sleepMs(ms),
    };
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
    this.previewLeases.watchedTabs.delete(tabId);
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
