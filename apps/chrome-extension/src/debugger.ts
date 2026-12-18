// Per-tab serialized chrome.debugger 1.3 manager, Chrome 125+ flat OOPIF sessions,
// lazy attach + 30s idle detach + turn-end detach, onDetach 3-branch FSM (COOP Reattaching <= 2s),
// BFCache generation bumping, non-focus-stealing tab activation intercept, and fail-closed error mapping.

import { redactAxTreePasswords } from "./axPasswordMask.ts";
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
  activateTabWithoutFocusSteal,
  assertActivationTargetMatchesTab,
  isForbiddenCdpMethod,
  isForeignExtensionConflictError,
  isNonFocusStealingActivationMethod,
  mapCdpCommandError,
  type AttachedTabRuntime,
  type DebuggerChromeApi,
  type DebuggerManagerCallbacks,
  type PendingDialogMeta,
  type TabDebuggerState,
} from "./debuggerPolicy.ts";
import {
  attachOrReleaseStaleHelper,
  evaluateInIsolatedWorldHelper,
  executeCaptureScreenshotHelper,
  handleDebuggerDetachHelper,
  handleDebuggerEventHelper,
  rearmAttachedDomainsAndOverlayHelper,
  reconcileOrphanAttachmentsHelper,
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

  private readonly attachedTabs = new Map<number, AttachedTabRuntime>();
  private readonly tabStates = new Map<number, TabDebuggerState>();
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
  ) {
    this.api = api;
    this.urlGuard = urlGuard;
    this.humanYield = humanYield;
    this.callbacks = callbacks;
    this.clock = clock;
  }

  getTabState(tabId: number): TabDebuggerState {
    if (this.humanYield.isPaused(tabId)) {
      return "user_in_control";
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
    if (this.tabStates.get(tabId) === "user_in_control") {
      this.tabStates.set(tabId, "detached_idle");
    }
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

  /**
   * Send a CDP command to a tab (or flat Chrome 125+ child OOPIF `sessionId`), serialized
   * through the per-tab queue so Input.* windows, screenshots, attach, and detach never race.
   * Intercepts `Page.bringToFront` and `Target.activateTarget` before `chrome.debugger.sendCommand`
   * and translates them to `chrome.tabs.update(tabId, { active: true })` (never focusing the window).
   */
  async sendCommand(
    tabId: number,
    method: string,
    params?: Record<string, unknown>,
    sessionId?: string,
    effectiveBudgetMs?: number,
  ): Promise<Record<string, unknown>> {
    return this.enqueueTabOp(tabId, async () => {
      if (isForbiddenCdpMethod(method, params)) {
        throw new BridgeOperationError({
          code: "restricted_cdp_method",
          message: `CDP method "${method}" is blocked by extension firewall.`,
          nothingSent: true,
        });
      }

      this.humanYield.assertCommandAllowed(tabId, method, params);

      const waiter = this.reattachWaiters.get(tabId);
      if (waiter !== undefined) {
        const recovered = await waiter.promise;
        if (!recovered) {
          const postState = this.getTabState(tabId);
          throw new BridgeOperationError({
            code: postState === "closed" ? "tab_closed" : "restricted_url",
            message:
              postState === "closed"
                ? `Tab ${tabId} closed during navigation reattach.`
                : `Tab ${tabId} could not be reattached after navigation.`,
            nothingSent: true,
          });
        }
      }

      const state = this.getTabState(tabId);
      if (state === "devtools_open") {
        throw new BridgeOperationError({
          code: "devtools_open",
          message: "Chrome DevTools is attached to this tab.",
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

      if (method === "DOM.setFileInputFiles" && sessionId !== undefined && sessionId.length > 0) {
        throw new BridgeOperationError({
          code: "unsupported_oopif_upload",
          message: "File upload inside a cross-origin iframe (OOPIF) is not supported.",
          nothingSent: true,
        });
      }

      const allowFileScheme = await this.api.isAllowedFileSchemeAccess().catch(() => false);

      if (method === "Page.navigate") {
        const navUrl = typeof params?.["url"] === "string" ? params["url"] : undefined;
        const navDecision = this.urlGuard.checkUrl(navUrl, {
          allowFileScheme,
          allowAboutBlank: true,
        });
        if (!navDecision.allowed) {
          throw new BridgeOperationError({
            code: navDecision.code,
            message: navDecision.message,
            nothingSent: true,
          });
        }
      }

      if (!this.attachedTabs.has(tabId)) {
        await this.attachTabLocked(tabId);
      }

      const runtime = this.attachedTabs.get(tabId);
      if (!runtime) {
        throw new BridgeOperationError({
          code: "tab_closed",
          message: `Tab ${tabId} is not attached.`,
          nothingSent: true,
        });
      }

      this.resetIdleTimer(runtime);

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

      const currentUrlDecision = this.urlGuard.checkTab(tab, {
        allowFileScheme,
        allowAboutBlank: true,
      });
      if (!currentUrlDecision.allowed) {
        throw new BridgeOperationError({
          code: currentUrlDecision.code,
          message: currentUrlDecision.message,
          nothingSent: true,
        });
      }

      // Intercept focus-stealing CDP activation methods before chrome.debugger.sendCommand.
      // Activate the tab inside its window without ever calling chrome.windows.update({ focused: true }).
      if (isNonFocusStealingActivationMethod(method)) {
        await assertActivationTargetMatchesTab(this.api, tabId, method, params);
        try {
          await activateTabWithoutFocusSteal(tabId, this.api.updateTab);
          return {};
        } catch (err) {
          throw mapCdpCommandError(method, err);
        }
      }

      if (method === "Page.captureScreenshot") {
        return executeCaptureScreenshotHelper(
          this.sessionContext(),
          tab,
          params,
          sessionId,
          effectiveBudgetMs,
        );
      }

      const target: ChromeDebuggee =
        sessionId !== undefined && sessionId.length > 0 ? { tabId, sessionId } : { tabId };

      const isInputMethod = method.startsWith("Input.");
      if (isInputMethod) {
        await this.humanYield.setAgentInputWindow(tabId, true);
      }

      try {
        if (method === "Network.disable") {
          runtime.hostEnabledNetwork = false;
          return {};
        }
        const result = await this.api.sendCommand(target, method, params);
        if (method === "Network.enable") {
          runtime.hostEnabledNetwork = true;
        }
        this.humanYield.recordObservationCompleted(tabId, method);
        return method.startsWith("Accessibility.") ? redactAxTreePasswords(result ?? {}) : (result ?? {});
      } catch (err) {
        if (
          /debugger is not attached/iu.test(toErrorMessage(err)) &&
          this.attachedTabs.get(tabId) === runtime
        ) {
          this.purgePerTabMaps(tabId);
          if (this.tabStates.get(tabId) === "attached") {
            this.tabStates.set(tabId, "detached_idle");
          }
          this.notifyAttachedChanged();
        }
        throw mapCdpCommandError(method, err);
      } finally {
        if (isInputMethod) {
          await this.humanYield.setAgentInputWindow(tabId, false);
        }
      }
    });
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
      await attachOrReleaseStaleHelper(this.sessionContext(), tabId);
    } catch (err) {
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
