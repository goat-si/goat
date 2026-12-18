// Per-tab serialized chrome.debugger 1.3 manager, Chrome 125+ flat OOPIF sessions,
// lazy attach + 30s idle detach + turn-end detach, onDetach FSM (COOP Reattaching <= 2s,
// withheld PDF/internal ownership preservation, explicit user-cancel persistence),
// extension origin barrier, vault permission gate, and non-focus-stealing tab activation.

import {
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
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";
import {
  BridgeOperationError,
  toErrorMessage,
  type DetachReason,
} from "./protocol.ts";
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
  private readonly surfaceGenerations = new Map<number, number>();
  private readonly tabQueues = new Map<number, Promise<void>>();
  private readonly tabEpochs = new Map<number, number>();
  private readonly reattachWaiters = new Map<
    number,
    { readonly promise: Promise<boolean>; readonly resolve: (ok: boolean) => void }
  >();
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

  setTabPinnedForSession(tabId: number, pinned: boolean): void {
    const runtime = this.attachedTabs.get(tabId);
    if (!runtime) return;
    runtime.pinned = pinned;
    if (pinned) {
      this.clearIdleTimer(runtime);
    } else {
      this.resetIdleTimer(runtime);
    }
  }

  resetTabControlStateAfterHandBack(tabId: number): void {
    this.grantUserReconsent(tabId);
  }

  clearTab(tabId: number): void {
    this.purgePerTabMaps(tabId);
    const canceledChanged = this.userCanceledTabs.delete(tabId);
    const withheldChanged = this.withheldTabs.delete(tabId);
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
    if (this.api.isDrivenTab?.(tabId) !== true) {
      return;
    }
    await this.enqueueTabOp(tabId, () =>
      handleTabUrlChangedLocked(this.commandContext(), tabId, tab, mimeType),
    );
  }

  async attachTab(tabId: number): Promise<{ readonly externalTabId: number; readonly surfaceGeneration: number }> {
    return this.enqueueTabOp(tabId, () => this.attachTabLocked(tabId));
  }

  private async attachTabLocked(
    tabId: number,
  ): Promise<{ readonly externalTabId: number; readonly surfaceGeneration: number }> {
    const state = this.getTabState(tabId);
    if (state === "user_in_control") {
      throw new BridgeOperationError({
        code: "user_in_control",
        message: "User took control of this tab. Wait for Hand back before reattaching.",
        nothingSent: true,
      });
    }
    if (state === "withheld") {
      throw new BridgeOperationError({
        code: "tab_withheld",
        message: `Tab ${tabId} is withheld on a PDF viewer or browser internal page. Ownership is retained until returning to http(s).`,
        nothingSent: true,
      });
    }
    if (state === "devtools_open") {
      throw new BridgeOperationError({
        code: "devtools_open",
        message: "Chrome DevTools is open on this tab. Close DevTools before retrying.",
        nothingSent: true,
      });
    }
    if (state === "closed") {
      throw new BridgeOperationError({
        code: "tab_closed",
        message: `Tab ${tabId} is closed.`,
        nothingSent: true,
      });
    }

    const existing = this.attachedTabs.get(tabId);
    if (existing) {
      this.resetIdleTimer(existing);
      return { externalTabId: tabId, surfaceGeneration: this.getSurfaceGeneration(tabId) };
    }

    const tab = await this.api.getTab(tabId);
    if (!tab) {
      this.tabStates.set(tabId, "closed");
      throw new BridgeOperationError({
        code: "tab_closed",
        message: `Tab ${tabId} no longer exists.`,
        nothingSent: true,
      });
    }
    if (tab.discarded === true) {
      throw new BridgeOperationError({
        code: "tab_discarded",
        message: `Tab ${tabId} is discarded. Reload or navigate before interacting.`,
        nothingSent: true,
      });
    }

    const allowFileScheme = await this.api.isAllowedFileSchemeAccess().catch(() => false);
    const urlDecision = this.urlGuard.checkTab(tab, {
      allowFileScheme,
      allowAboutBlank: true,
    });
    if (!urlDecision.allowed) {
      throw new BridgeOperationError({
        code: urlDecision.code,
        message: urlDecision.message,
        nothingSent: true,
      });
    }

    await this.attachAndRearmDomains(tabId);
    return { externalTabId: tabId, surfaceGeneration: this.getSurfaceGeneration(tabId) };
  }

  async detachTab(tabId: number): Promise<void> {
    await this.enqueueTabOp(tabId, async () => {
      const runtime = this.attachedTabs.get(tabId);
      if (!runtime) return;
      await this.humanYield.removeOverlay(tabId).catch(() => {});
      this.purgePerTabMaps(tabId);
      if (this.tabStates.get(tabId) === "attached") {
        this.tabStates.set(tabId, "detached_idle");
      }
      try {
        await this.api.detach({ tabId });
      } catch {
        // Tab may already be detached or closed.
      }
      this.notifyAttachedChanged();
    });
  }

  async detachAll(): Promise<void> {
    const tabIds = this.getAttachedTabIds();
    await Promise.all(tabIds.map((id) => this.detachTab(id)));
  }

  async notifyTurnEnded(tabIds?: readonly number[]): Promise<void> {
    const candidates = tabIds ?? this.getAttachedTabIds();
    for (const tabId of candidates) {
      const runtime = this.attachedTabs.get(tabId);
      if (runtime && !runtime.pinned) {
        await this.detachTab(tabId);
      }
    }
  }

  async sendCommand(
    tabId: number,
    method: string,
    params?: Record<string, unknown>,
    sessionId?: string,
    effectiveBudgetMs?: number,
  ): Promise<Record<string, unknown>> {
    return this.enqueueTabOp(tabId, () =>
      executeSendCommandLocked(
        this.commandContext(),
        tabId,
        method,
        params,
        sessionId,
        effectiveBudgetMs,
      ),
    );
  }

  async evaluateInIsolatedWorld(
    tabId: number,
    expression: string,
    awaitPromise: boolean,
  ): Promise<unknown> {
    return evaluateInIsolatedWorldHelper(this.sessionContext(), tabId, expression, awaitPromise);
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

    if (this.userCanceledTabs.has(tabId) || this.humanYield.isPaused(tabId)) {
      await this.api.detach({ tabId }).catch(() => {});
      throw new BridgeOperationError({
        code: "user_in_control",
        message: "User cancelled debugging while attach was in flight.",
        nothingSent: true,
      });
    }

    const runtime: AttachedTabRuntime = {
      tabId,
      childSessions: new Map(),
      isolatedWorlds: new Map(),
      pendingDialogs: [],
      idleTimer: null,
      pinned: false,
      mainFrameId: null,
      hostEnabledNetwork: false,
    };
    this.bumpTabEpoch(tabId);
    this.attachedTabs.set(tabId, runtime);
    this.tabStates.set(tabId, "attached");
    this.resetIdleTimer(runtime);

    await rearmAttachedDomainsAndOverlayHelper(this.sessionContext(), tabId);
    this.notifyAttachedChanged();
  }

  private async enterWithheldLocked(tabId: number): Promise<void> {
    this.markTabWithheld(tabId);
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

  private markTabWithheld(tabId: number): void {
    if (this.userCanceledTabs.has(tabId)) return;
    const added = !this.withheldTabs.has(tabId);
    this.withheldTabs.add(tabId);
    this.tabStates.set(tabId, "withheld");
    if (added) {
      this.callbacks.onWithheldTabsChanged?.(this.getWithheldTabIds());
    }
  }

  private clearWithheldFlag(tabId: number): void {
    if (this.withheldTabs.delete(tabId)) {
      this.callbacks.onWithheldTabsChanged?.(this.getWithheldTabIds());
    }
  }

  private commandContext(): CommandExecContext {
    return {
      api: this.api,
      urlGuard: this.urlGuard,
      humanYield: this.humanYield,
      vaultGate: this.vaultGate,
      attachedTabs: this.attachedTabs,
      userCanceledTabs: this.userCanceledTabs,
      withheldTabs: this.withheldTabs,
      reattachWaiters: this.reattachWaiters,
      getTabState: (id) => this.getTabState(id),
      setTabState: (id, state) => this.tabStates.set(id, state),
      attachTabLocked: (id) => this.attachTabLocked(id),
      resetIdleTimer: (runtime) => this.resetIdleTimer(runtime),
      purgePerTabMaps: (id) => this.purgePerTabMaps(id),
      notifyAttachedChanged: () => this.notifyAttachedChanged(),
      bumpSurfaceGeneration: (id, opts) => this.bumpSurfaceGeneration(id, opts),
      enterWithheldLocked: (id) => this.enterWithheldLocked(id),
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
      getTabState: (id) => this.getTabState(id),
      isUserCanceled: (id) => this.userCanceledTabs.has(id),
      recordUserCancel: (id) => this.recordUserCancel(id),
      markTabWithheld: (id) => this.markTabWithheld(id),
      enterWithheldFromEvent: (id) => {
        this.markTabWithheld(id);
        void this.enqueueTabOp(id, () => this.enterWithheldLocked(id));
      },
      tabEpoch: (id) => this.tabEpoch(id),
      bumpTabEpoch: (id) => this.bumpTabEpoch(id),
      bumpSurfaceGeneration: (id, opts) => this.bumpSurfaceGeneration(id, opts),
      nextDialogSeq: () => this.nextDialogSeq++,
      purgePerTabMaps: (id) => this.purgePerTabMaps(id),
      attachAndRearmDomains: (id) => this.attachAndRearmDomains(id),
      resetIdleTimer: (runtime) => this.resetIdleTimer(runtime),
      setTabState: (id, state) => this.tabStates.set(id, state),
      notifyAttachedChanged: () => this.notifyAttachedChanged(),
      enqueueTabOp: (id, op) => this.enqueueTabOp(id, op),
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
    if (runtime.pinned) return;
    runtime.idleTimer = this.clock.setTimeout(() => {
      runtime.idleTimer = null;
      void this.detachTab(runtime.tabId);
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

  private enqueueTabOp<T>(tabId: number, op: () => Promise<T>): Promise<T> {
    const prev = this.tabQueues.get(tabId) ?? Promise.resolve();
    const next = prev.then(op, op);
    const settled = next.then(
      () => undefined,
      () => undefined,
    );
    this.tabQueues.set(tabId, settled);
    void settled.finally(() => {
      if (this.tabQueues.get(tabId) === settled) {
        this.tabQueues.delete(tabId);
      }
    });
    return next;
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
