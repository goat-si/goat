// Per-tab serialized chrome.debugger 1.3 manager, Chrome 125+ flat OOPIF sessions,
// lazy attach + 30s idle detach + turn-end detach, onDetach 3-branch FSM (COOP Reattaching <= 2s),
// BFCache generation bumping, and fail-closed CDP/upload/screenshot error mapping.

import {
  BridgeOperationError,
  PROTOCOL_VERSION,
  isRecord,
  toErrorMessage,
  type CdpDetachFrame,
  type CdpEventFrame,
  type DetachReason,
  type HumanYieldFrame,
  type TabRemovedFrame,
} from "./protocol.ts";
import { redactAxTreePasswords } from "./axPasswordMask.ts";
import { ISOLATED_WORLD_NAME, type HumanYieldManager } from "./humanYield.ts";
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";
import type { UrlGuard } from "./urlGuard.ts";

export const CDP_PROTOCOL_VERSION = "1.3";
export const IDLE_DETACH_MS = 30_000;
export const REATTACH_DEADLINE_MS = 2_000;
export const REATTACH_BACKOFF_MS: readonly number[] = [50, 150, 400, 600];
export const CAPTURE_SCREENSHOT_TIMEOUT_MS = 3_000;
export const MAX_IFRAMES_PER_TAB = 100;
export const MAX_OOPIF_DEPTH = 5;
export const ORPHAN_RECONCILE_GRACE_MS = 10_000;

export type TabDebuggerState =
  | "detached_idle"
  | "attached"
  | "reattaching"
  | "user_in_control"
  | "devtools_open"
  | "closed";

export const FILE_ACCESS_NEXT_STEP =
  "Open chrome://extensions -> GOAT Browser Bridge -> Details and enable 'Allow access to file URLs', then retry.";

export interface DebuggerChromeApi {
  readonly attach: (target: ChromeDebuggee, version: string) => Promise<void>;
  readonly detach: (target: ChromeDebuggee) => Promise<void>;
  readonly sendCommand: (
    target: ChromeDebuggee,
    method: string,
    params?: Record<string, unknown>,
  ) => Promise<Record<string, unknown> | undefined>;
  readonly getTargets: () => Promise<ChromeDebuggerTargetInfo[]>;
  readonly getTab: (tabId: number) => Promise<chrome.tabs.Tab | null>;
  readonly getWindow: (windowId: number) => Promise<chrome.windows.Window | null>;
  readonly isAllowedFileSchemeAccess: () => Promise<boolean>;
  readonly getExtensionId: () => string;
}

export interface DebuggerManagerCallbacks {
  readonly emitCdpEvent: (frame: CdpEventFrame) => void;
  readonly emitCdpDetach: (frame: CdpDetachFrame) => void;
  readonly emitHumanYield: (frame: HumanYieldFrame) => void;
  readonly emitTabRemoved: (frame: TabRemovedFrame) => void;
  readonly onAttachedTabsChanged?: (attachedTabIds: readonly number[]) => void;
  readonly onCdpNetworkInspect?: (
    tabId: number,
    method: string,
    params: Readonly<Record<string, unknown>>,
  ) => boolean | void;
}

interface ChildSessionMeta {
  readonly targetId: string;
  readonly depth: number;
}

/** A debugger attachment found after a worker restart, with the tab's epoch when it was found. */
interface OrphanCandidate {
  readonly tabId: number;
  readonly epoch: number;
}

interface PendingDialogMeta {
  readonly dialogSeq: number;
  readonly type: string;
  readonly message: string;
}

interface AttachedTabRuntime {
  readonly tabId: number;
  readonly childSessions: Map<string, ChildSessionMeta>;
  readonly isolatedWorlds: Map<string, number>;
  readonly pendingDialogs: PendingDialogMeta[];
  idleTimer: ReturnType<typeof setTimeout> | null;
  pinned: boolean;
  mainFrameId: string | null;
  hostEnabledNetwork: boolean;
}

// Debugger.* can pause the page and rewrite its scripts; the host never uses it.
const FORBIDDEN_CDP_DOMAINS = ["WebAuthn.", "CacheStorage.", "Database.", "Debugger."];

/** A drag carrying files or a URI list drops local files or links on the page (the desktop's lease schema refuses both). */
function dragCarriesFilesOrLinks(params?: Record<string, unknown>): boolean {
  const data = params?.["data"];
  if (!data || typeof data !== "object") return false;
  const record = data as { readonly files?: unknown; readonly items?: unknown };
  if (record.files !== undefined) return true;
  return (
    Array.isArray(record.items) &&
    record.items.some((item: unknown) => {
      const mime = item && typeof item === "object" ? (item as { readonly mimeType?: unknown }).mimeType : undefined;
      return typeof mime === "string" && mime.toLowerCase() === "text/uri-list";
    })
  );
}

function isForbiddenCdpMethod(method: string, params?: Record<string, unknown>): boolean {
  // A script added for every new document outlives the call that added it and runs before the page's own code.
  if (method === "Page.setBypassCSP" || method === "Page.addScriptToEvaluateOnNewDocument") return true;
  if (method === "Page.createIsolatedWorld") {
    if (params?.["grantUniveralAccess"] === true || params?.["grantUniversalAccess"] === true) {
      return true;
    }
  }
  if (method === "Input.dispatchDragEvent" && dragCarriesFilesOrLinks(params)) return true;
  if (method === "Network.enable" && params?.["enableDurableMessages"] === true) {
    return true;
  }
  for (const prefix of FORBIDDEN_CDP_DOMAINS) {
    if (method.startsWith(prefix)) return true;
  }
  return false;
}

function isForeignExtensionConflictError(message: string): boolean {
  return (
    /Cannot access a chrome-extension:\/\/ URL/iu.test(message) ||
    /Cannot attach to this target/iu.test(message)
  );
}

function isFileAccessDeniedError(message: string): boolean {
  return /-32000/u.test(message) && /Not allowed/iu.test(message);
}

function isFatalAttachRefusal(err: unknown): boolean {
  const msg = toErrorMessage(err);
  return (
    isForeignExtensionConflictError(msg) ||
    /Cannot access contents of url/iu.test(msg) ||
    /Another debugger is already attached/iu.test(msg)
  );
}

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
  /**
   * Bumped whenever this manager's hold on a tab changes: an attach, a detach, a lost attachment
   * or any `chrome.debugger.onDetach` event. Orphan reconciliation compares it after every await.
   */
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

  /**
   * Lazily attach chrome.debugger 1.3 to `tabId` (serialized per tab).
   */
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

  /**
   * Detach chrome.debugger cleanly (serialized per tab).
   */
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

  /**
   * Immediately detach non-pinned tabs when an agent turn completes.
   */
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

      // Fail-closed human yield & mustLookAgain fences
      this.humanYield.assertCommandAllowed(tabId, method, params);

      // Wait for bounded COOP reattachment if currently reattaching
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

      // OOPIF file upload is unsupported in Chrome MV3 debugger -> fail-closed immediately.
      if (method === "DOM.setFileInputFiles" && sessionId !== undefined && sessionId.length > 0) {
        throw new BridgeOperationError({
          code: "unsupported_oopif_upload",
          message: "File upload inside a cross-origin iframe (OOPIF) is not supported.",
          nothingSent: true,
        });
      }

      const allowFileScheme = await this.api.isAllowedFileSchemeAccess().catch(() => false);

      // Validate target URL on Page.navigate BEFORE attaching or dispatching!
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

      // Lazy attach if not yet attached (inside the same per-tab lock to avoid deadlock)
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

      // Re-check tab existence, discarded state, AND dual UrlGuard on every command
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

      if (method === "Page.captureScreenshot") {
        return this.executeCaptureScreenshot(tab, params, sessionId, effectiveBudgetMs);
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
        // Never replay a failed delivery; forget a lost attachment (not a human yield) so a later command re-attaches.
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

  /**
   * Evaluate a helper expression in the tab's dedicated `goat2-isolated` world
   * without ever calling `Runtime.enable`.
   */
  async evaluateInIsolatedWorld(
    tabId: number,
    expression: string,
    awaitPromise: boolean,
  ): Promise<unknown> {
    const runtime = this.attachedTabs.get(tabId);
    if (!runtime) {
      throw new Error(`Tab ${tabId} is not attached`);
    }
    let frameId = runtime.mainFrameId;
    if (!frameId) {
      const tree = await this.api.sendCommand({ tabId }, "Page.getFrameTree");
      const frameTree = tree && isRecord(tree["frameTree"]) ? tree["frameTree"] : undefined;
      const frame = frameTree && isRecord(frameTree["frame"]) ? frameTree["frame"] : undefined;
      if (frame && typeof frame["id"] === "string") {
        frameId = frame["id"];
        runtime.mainFrameId = frameId;
      }
    }
    if (!frameId) {
      throw new Error("Unable to resolve main frame id");
    }

    let contextId = runtime.isolatedWorlds.get(frameId);
    if (contextId === undefined) {
      const created = await this.api.sendCommand({ tabId }, "Page.createIsolatedWorld", {
        frameId,
        worldName: ISOLATED_WORLD_NAME,
        grantUniveralAccess: false,
      });
      const executionContextId = created?.["executionContextId"];
      if (typeof executionContextId !== "number") {
        throw new Error("Failed to create isolated world");
      }
      contextId = executionContextId;
      runtime.isolatedWorlds.set(frameId, contextId);
    }

    return this.api.sendCommand({ tabId }, "Runtime.evaluate", {
      contextId,
      expression,
      awaitPromise,
      returnByValue: true,
    });
  }

  /**
   * Handle inbound `chrome.debugger.onEvent` preserving Chrome 125+ flat `sessionId`.
   */
  handleDebuggerEvent(
    source: ChromeDebuggee,
    method: string,
    params?: Record<string, unknown>,
  ): void {
    const tabId = source.tabId;
    if (tabId === undefined) return;
    const runtime = this.attachedTabs.get(tabId);
    const safeParams = params ?? {};

    if (!runtime) {
      // Suppress late internal Network.* events that race after detach/purge.
      if (method.startsWith("Network.")) {
        return;
      }
    } else {
      if (this.callbacks.onCdpNetworkInspect?.(tabId, method, safeParams) === true) {
        // Violation triggered fail-closed detach: do not remount overlay or emit violating event.
        return;
      }
      if (method.startsWith("Network.") && !runtime.hostEnabledNetwork) {
        return;
      }
      if (method === "Target.attachedToTarget") {
        this.handleChildTargetAttached(runtime, source.sessionId, safeParams);
      } else if (method === "Target.detachedFromTarget") {
        const detachedSid = safeParams["sessionId"];
        if (typeof detachedSid === "string") {
          runtime.childSessions.delete(detachedSid);
        }
      } else if (method === "Page.frameNavigated") {
        const frame = isRecord(safeParams["frame"]) ? safeParams["frame"] : undefined;
        const mainFrameId =
          source.sessionId === undefined &&
          frame !== undefined &&
          frame["parentId"] === undefined &&
          typeof frame["id"] === "string"
            ? frame["id"]
            : undefined;
        const isBfCacheRestore = safeParams["type"] === "BackForwardCacheRestore";
        if (mainFrameId !== undefined) {
          runtime.mainFrameId = mainFrameId;
          runtime.isolatedWorlds.clear();
          // Main-frame navigation (including COOP reloads/swaps that survive without onDetach)
          // replaces the document surface: bump surfaceGeneration and remount the overlay.
          this.bumpSurfaceGeneration(tabId, { markMustLookAgain: isBfCacheRestore });
          this.humanYield.resetOverlayForNavigation(tabId);
          void this.humanYield.mountOverlayAndWatch(tabId);
        } else if (isBfCacheRestore) {
          this.bumpSurfaceGeneration(tabId, { markMustLookAgain: true });
        }
      } else if (method === "Page.javascriptDialogOpening") {
        // Record dialog with monotonic seq; NEVER auto-accept JS dialogs.
        const dialogSeq = this.nextDialogSeq++;
        runtime.pendingDialogs.push({
          dialogSeq,
          type: typeof safeParams["type"] === "string" ? safeParams["type"] : "alert",
          message: typeof safeParams["message"] === "string" ? safeParams["message"] : "",
        });
        this.callbacks.emitCdpEvent({
          v: PROTOCOL_VERSION,
          t: "cdp.event",
          tabId,
          ...(source.sessionId !== undefined ? { sessionId: source.sessionId } : {}),
          method,
          params: { ...safeParams, dialogSeq },
        });
        return;
      }
    }

    this.callbacks.emitCdpEvent({
      v: PROTOCOL_VERSION,
      t: "cdp.event",
      tabId,
      ...(source.sessionId !== undefined ? { sessionId: source.sessionId } : {}),
      method,
      params: safeParams,
    });
  }

  /**
   * Exact 3-branch `chrome.debugger.onDetach` FSM with atomic per-tab map purge:
   * 1. `canceled_by_user` -> NEVER auto-reattach; mark `user_in_control`, emit `human.yield` + `cdp.detach`.
   * 2. `replaced_with_devtools` -> NEVER compete with DevTools; mark `devtools_open`, emit `cdp.detach`.
   * 3. `target_closed` -> check `chrome.tabs.get(tabId)`:
   *    - absent -> mark `closed`, emit `cdp.detach` + `tab.removed`
   *    - alive -> bounded `Reattaching` (<= 2,000 ms, [50, 150, 400, 600] ms backoff), rearm domains,
   *      bump `surfaceGeneration`.
   */
  async handleDebuggerDetach(
    source: ChromeDebuggee,
    reason: DetachReason,
  ): Promise<void> {
    const tabId = source.tabId;
    if (tabId === undefined) return;

    // 1) Atomic per-tab runtime map purge
    this.purgePerTabMaps(tabId);
    this.notifyAttachedChanged();

    if (reason === "canceled_by_user") {
      this.tabStates.set(tabId, "user_in_control");
      await this.humanYield.triggerYield(tabId, "canceled_by_user", { alreadyDetached: true });
      this.callbacks.emitCdpDetach({
        v: PROTOCOL_VERSION,
        t: "cdp.detach",
        tabId,
        reason,
      });
      return;
    }

    if (reason === "replaced_with_devtools") {
      this.tabStates.set(tabId, "devtools_open");
      this.callbacks.emitCdpDetach({
        v: PROTOCOL_VERSION,
        t: "cdp.detach",
        tabId,
        reason,
      });
      return;
    }

    // reason === "target_closed": distinguish COOP/renderer swap from actual tab close
    const aliveTab = await this.api.getTab(tabId).catch(() => null);
    if (!aliveTab) {
      this.tabStates.set(tabId, "closed");
      this.callbacks.emitCdpDetach({
        v: PROTOCOL_VERSION,
        t: "cdp.detach",
        tabId,
        reason: "target_closed",
      });
      this.callbacks.emitTabRemoved({
        v: PROTOCOL_VERSION,
        t: "tab.removed",
        tabId,
      });
      return;
    }

    // Tab still alive -> bounded Reattaching (<= 2,000 ms)
    const reattachStart = this.clock.monoNow();
    this.tabStates.set(tabId, "reattaching");
    let resolveWaiter: (ok: boolean) => void = () => {};
    const waiterPromise = new Promise<boolean>((resolve) => {
      resolveWaiter = resolve;
    });
    this.reattachWaiters.set(tabId, { promise: waiterPromise, resolve: resolveWaiter });

    let reattached = false;
    let tabStillAlive = true;
    try {
      for (const delayMs of REATTACH_BACKOFF_MS) {
        if (this.clock.monoNow() - reattachStart + delayMs > REATTACH_DEADLINE_MS) {
          break;
        }
        await this.sleepMs(delayMs);
        if (this.humanYield.isPaused(tabId)) {
          this.tabStates.set(tabId, "user_in_control");
          return;
        }
        const stillAlive = await this.api.getTab(tabId).catch(() => null);
        if (!stillAlive) {
          tabStillAlive = false;
          break;
        }
        if (stillAlive.discarded === true) {
          break;
        }
        // Fail-closed dual UrlGuard check before reattaching after COOP navigation
        const allowFileScheme = await this.api.isAllowedFileSchemeAccess().catch(() => false);
        const urlDecision = this.urlGuard.checkTab(stillAlive, {
          allowFileScheme,
          allowAboutBlank: true,
        });
        if (!urlDecision.allowed) {
          break;
        }
        try {
          await this.attachAndRearmDomains(tabId);
          this.bumpSurfaceGeneration(tabId);
          reattached = true;
          return;
        } catch (err) {
          if (isFatalAttachRefusal(err)) {
            break;
          }
        }
      }

      // Check final tab liveness: only emit tab.removed when tab actually closed (not on URL guard/refusal).
      const finalTab = tabStillAlive ? await this.api.getTab(tabId).catch(() => null) : null;
      if (!finalTab) {
        this.tabStates.set(tabId, "closed");
        this.callbacks.emitCdpDetach({
          v: PROTOCOL_VERSION,
          t: "cdp.detach",
          tabId,
          reason: "target_closed",
        });
        this.callbacks.emitTabRemoved({
          v: PROTOCOL_VERSION,
          t: "tab.removed",
          tabId,
        });
      } else {
        this.tabStates.set(tabId, "detached_idle");
        this.callbacks.emitCdpDetach({
          v: PROTOCOL_VERSION,
          t: "cdp.detach",
          tabId,
          reason: "target_closed",
        });
      }
    } finally {
      this.reattachWaiters.delete(tabId);
      resolveWaiter(reattached);
    }
  }

  /**
   * Reconcile any debugger targets left attached across Service Worker restarts.
   * Tracked tabs are adopted if the host reconnects within `graceMs` (10 s); all other
   * orphan attachments are detached immediately so stale yellow banners disappear.
   *
   * Each tab's adopt or release runs in that tab's queue, so no attach, command or detach of the
   * manager interleaves with it. `onDetach` events are not queued (a person's cancel must land at
   * once), so after every await the tab must still be as it was found: same epoch and not held
   * by the manager. Otherwise reconciliation leaves the tab alone, so a person's cancel always
   * wins. Only a `detached_idle` tab is adopted; a tab a person controls is released instead.
   */
  async reconcileOrphanAttachments(
    trackedTabIds: ReadonlySet<number>,
    isHostConnected: () => boolean,
    graceMs: number = ORPHAN_RECONCILE_GRACE_MS,
  ): Promise<{ readonly adopted: readonly number[]; readonly detached: readonly number[] }> {
    const extId = this.api.getExtensionId();
    const targets = await this.api.getTargets().catch(() => []);
    // Chrome names page targets by tab only (`extensionId` is set for background pages), so an
    // attached tab may be this extension's or another debugger's. Chrome settles it: only the
    // extension that attached may send to or detach a tab, so a foreign one is left alone.
    const orphans: OrphanCandidate[] = [];
    for (const t of targets) {
      if (!t.attached || t.tabId === undefined) continue;
      if (t.extensionId !== undefined && t.extensionId !== extId) continue;
      if (this.attachedTabs.has(t.tabId)) continue;
      orphans.push({ tabId: t.tabId, epoch: this.tabEpoch(t.tabId) });
    }
    if (orphans.length === 0) {
      return { adopted: [], detached: [] };
    }

    const adopted: number[] = [];
    const detached: number[] = [];
    const candidatesToAdopt: OrphanCandidate[] = [];

    for (const orphan of orphans) {
      if (trackedTabIds.has(orphan.tabId)) {
        candidatesToAdopt.push(orphan);
      } else if (await this.enqueueTabOp(orphan.tabId, () => this.releaseOrphanLocked(orphan))) {
        detached.push(orphan.tabId);
      }
    }

    if (candidatesToAdopt.length === 0) {
      return { adopted, detached };
    }

    // Wait up to graceMs for host reconnect if not yet connected
    if (!isHostConnected() && graceMs > 0) {
      const stepMs = Math.min(250, graceMs);
      const started = this.clock.monoNow();
      while (!isHostConnected() && this.clock.monoNow() - started < graceMs) {
        await this.sleepMs(stepMs);
      }
    }

    for (const orphan of candidatesToAdopt) {
      const outcome = await this.enqueueTabOp(orphan.tabId, () =>
        this.adoptOrReleaseOrphanLocked(orphan, isHostConnected),
      );
      if (outcome === "adopted") {
        adopted.push(orphan.tabId);
      } else if (outcome === "detached") {
        detached.push(orphan.tabId);
      }
    }

    if (adopted.length > 0) {
      this.notifyAttachedChanged();
    }
    return { adopted, detached };
  }

  /** True while `orphan` is as reconciliation found it (see reconcileOrphanAttachments). */
  private orphanUnchanged(orphan: OrphanCandidate): boolean {
    return this.tabEpoch(orphan.tabId) === orphan.epoch && !this.attachedTabs.has(orphan.tabId);
  }

  /** Runs in the tab's queue: releases an untracked orphan unless the tab changed meanwhile. */
  private async releaseOrphanLocked(orphan: OrphanCandidate): Promise<boolean> {
    if (!this.orphanUnchanged(orphan)) return false;
    return this.releaseAttachment(orphan.tabId);
  }

  /**
   * Runs in the tab's queue: adopts a tracked orphan once the host is back and Chrome still lets
   * this extension talk to it and no person controls the tab, else releases it; a tab that
   * changed during any await is left as it now is.
   */
  private async adoptOrReleaseOrphanLocked(
    orphan: OrphanCandidate,
    isHostConnected: () => boolean,
  ): Promise<"adopted" | "detached" | "left"> {
    if (!this.orphanUnchanged(orphan)) return "left";
    const mayAdopt = (): boolean => this.getTabState(orphan.tabId) === "detached_idle";
    if (isHostConnected() && mayAdopt()) {
      let probed = false;
      try {
        await this.api.sendCommand({ tabId: orphan.tabId }, "Target.getTargetInfo");
        probed = true;
      } catch {
        // Probe failed; release below.
      }
      if (!this.orphanUnchanged(orphan)) return "left";
      if (probed && mayAdopt()) {
        return (await this.registerAdoptedRuntime(orphan.tabId)) ? "adopted" : "left";
      }
    }
    if (!(await this.releaseAttachment(orphan.tabId))) return "left";
    return "detached";
  }

  private async attachAndRearmDomains(tabId: number): Promise<void> {
    try {
      await this.attachOrReleaseStale(tabId);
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
      throw new BridgeOperationError({
        code: "attach_failed",
        message: msg,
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

    await this.rearmAttachedDomainsAndOverlay(tabId);
    this.notifyAttachedChanged();
  }

  /**
   * Attach once. When Chrome reports a debugger already attached to a tab this manager does not
   * hold, it may be this extension's own, left by an earlier service worker: only the extension
   * that attached can detach, so a successful detach proves that, and one more attach follows.
   * Another debugger makes the detach fail and the first error stands; nothing retries further.
   */
  private async attachOrReleaseStale(tabId: number): Promise<void> {
    try {
      await this.api.attach({ tabId }, CDP_PROTOCOL_VERSION);
    } catch (err) {
      if (!/Another debugger is already attached/iu.test(toErrorMessage(err)) || this.attachedTabs.has(tabId)) {
        throw err;
      }
      if (!(await this.releaseAttachment(tabId))) {
        throw err;
      }
      await this.api.attach({ tabId }, CDP_PROTOCOL_VERSION);
    }
  }

  /** Detaches this extension's attachment to `tabId`; false when it holds none there. */
  private async releaseAttachment(tabId: number): Promise<boolean> {
    try {
      await this.api.detach({ tabId });
      return true;
    } catch {
      return false;
    }
  }

  private async rearmAttachedDomainsAndOverlay(tabId: number): Promise<void> {
    // Enable Page domain & zero-buffer Network domain (for DNS-rebinding remoteIPAddress checks,
    // never passing enableDurableMessages and never forwarding unsubscribed Network.* events).
    await this.api.sendCommand({ tabId }, "Page.enable").catch(() => {});
    await this.api
      .sendCommand({ tabId }, "Network.enable", { maxTotalBufferSize: 0, maxResourceBufferSize: 0 })
      .catch(() => {});
    await this.api
      .sendCommand({ tabId }, "Page.setWebLifecycleState", { state: "active" })
      .catch(() => {});
    await this.api
      .sendCommand({ tabId }, "Emulation.setFocusEmulationEnabled", { enabled: true })
      .catch(() => {});

    // Chrome 125+ flat OOPIF auto-attach with unfiltered fallback for derivative browsers
    await this.armFlatAutoAttach({ tabId });

    // Mount isolated-world control bar & trusted input watcher
    await this.humanYield.mountOverlayAndWatch(tabId);
  }

  /**
   * Holds an orphan attachment this extension still owns. False when an `onDetach` (a person's
   * cancel, DevTools, a closed tab) arrived while its domains were re-armed: that event's state
   * stands and the tab is not reported adopted.
   */
  private async registerAdoptedRuntime(tabId: number): Promise<boolean> {
    if (this.attachedTabs.has(tabId)) return false;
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
    const epoch = this.bumpTabEpoch(tabId);
    this.attachedTabs.set(tabId, runtime);
    this.tabStates.set(tabId, "attached");
    this.resetIdleTimer(runtime);
    await this.rearmAttachedDomainsAndOverlay(tabId);
    return this.tabEpoch(tabId) === epoch && this.attachedTabs.get(tabId) === runtime;
  }

  private async armFlatAutoAttach(target: ChromeDebuggee): Promise<void> {
    try {
      await this.api.sendCommand(target, "Target.setAutoAttach", {
        autoAttach: true,
        waitForDebuggerOnStart: false,
        flatten: true,
        filter: [{ type: "iframe", exclude: false }],
      });
    } catch {
      await this.api
        .sendCommand(target, "Target.setAutoAttach", {
          autoAttach: true,
          waitForDebuggerOnStart: false,
          flatten: true,
        })
        .catch(() => {});
    }
  }

  private handleChildTargetAttached(
    runtime: AttachedTabRuntime,
    parentSessionId: string | undefined,
    params: Record<string, unknown>,
  ): void {
    const childSessionId = params["sessionId"];
    const targetInfo = isRecord(params["targetInfo"]) ? params["targetInfo"] : undefined;
    const targetId =
      targetInfo && typeof targetInfo["targetId"] === "string" ? targetInfo["targetId"] : "";
    const targetType =
      targetInfo && typeof targetInfo["type"] === "string" ? targetInfo["type"] : "";
    const targetUrl =
      targetInfo && typeof targetInfo["url"] === "string" ? targetInfo["url"] : "";
    if (typeof childSessionId !== "string") {
      return;
    }

    const detachUnwantedChild = (): void => {
      void this.api
        .sendCommand({ tabId: runtime.tabId }, "Target.detachFromTarget", {
          sessionId: childSessionId,
        })
        .catch(() => {});
    };

    // Unfiltered Target.setAutoAttach fallback may attach workers/other targets -> detach immediately.
    if (targetType !== "iframe") {
      detachUnwantedChild();
      return;
    }

    // Fail-closed URL check for child OOPIF targets (blocks chrome-extension://, blocked hosts, SSRF).
    if (targetUrl.length > 0) {
      const urlDecision = this.urlGuard.checkUrl(targetUrl, { allowAboutBlank: true });
      if (!urlDecision.allowed) {
        detachUnwantedChild();
        return;
      }
    }

    const parentDepth =
      parentSessionId !== undefined ? (runtime.childSessions.get(parentSessionId)?.depth ?? 0) : 0;
    const nextDepth = parentDepth + 1;
    if (nextDepth > MAX_OOPIF_DEPTH || runtime.childSessions.size >= MAX_IFRAMES_PER_TAB) {
      detachUnwantedChild();
      return;
    }

    runtime.childSessions.set(childSessionId, { targetId, depth: nextDepth });
    const childTarget: ChromeDebuggee = { tabId: runtime.tabId, sessionId: childSessionId };
    // Arm zero-buffer Network + Page domains on child OOPIF sessions so cross-origin iframes
    // cannot bypass DNS-rebinding or blocked-host navigation defense.
    void this.api
      .sendCommand(childTarget, "Page.enable")
      .catch(() => {});
    void this.api
      .sendCommand(childTarget, "Network.enable", {
        maxTotalBufferSize: 0,
        maxResourceBufferSize: 0,
      })
      .catch(() => {});
    if (nextDepth < MAX_OOPIF_DEPTH) {
      void this.armFlatAutoAttach(childTarget);
    }
  }

  private async executeCaptureScreenshot(
    tab: chrome.tabs.Tab,
    params: Record<string, unknown> | undefined,
    sessionId: string | undefined,
    effectiveBudgetMs: number | undefined,
  ): Promise<Record<string, unknown>> {
    const tabId = tab.id;
    if (tabId === undefined) {
      throw new BridgeOperationError({
        code: "tab_closed",
        message: "Tab id unavailable.",
        nothingSent: true,
      });
    }
    const win = await this.api.getWindow(tab.windowId).catch(() => null);
    if (win?.state === "minimized") {
      throw new BridgeOperationError({
        code: "capture_surface_unavailable",
        message:
          "Browser window is minimized so screenshot capture is unavailable. observe() and read() continue to work.",
        nothingSent: true,
      });
    }

    const timeoutMs =
      effectiveBudgetMs !== undefined
        ? Math.min(CAPTURE_SCREENSHOT_TIMEOUT_MS, effectiveBudgetMs)
        : CAPTURE_SCREENSHOT_TIMEOUT_MS;

    await this.humanYield.setOverlayHiddenForScreenshot(tabId, true);
    let timer: ReturnType<typeof setTimeout> | null = null;
    try {
      const target: ChromeDebuggee =
        sessionId !== undefined && sessionId.length > 0 ? { tabId, sessionId } : { tabId };

      const timeoutPromise = new Promise<never>((_, reject) => {
        timer = this.clock.setTimeout(() => {
          reject(
            new BridgeOperationError({
              code: "capture_surface_unavailable",
              message: `Screenshot capture timed out after ${timeoutMs}ms (compositor surface unavailable).`,
              nothingSent: true,
            }),
          );
        }, timeoutMs);
      });

      const result = await Promise.race([
        this.api.sendCommand(target, "Page.captureScreenshot", params),
        timeoutPromise,
      ]);
      this.humanYield.recordObservationCompleted(tabId, "Page.captureScreenshot");
      return result ?? {};
    } catch (err) {
      if (err instanceof BridgeOperationError) throw err;
      throw mapCdpCommandError("Page.captureScreenshot", err);
    } finally {
      if (timer !== null) {
        this.clock.clearTimeout(timer);
      }
      await this.humanYield.setOverlayHiddenForScreenshot(tabId, false);
    }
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

function mapCdpCommandError(method: string, err: unknown): BridgeOperationError {
  if (err instanceof BridgeOperationError) return err;
  const msg = toErrorMessage(err);
  if (method === "DOM.setFileInputFiles" && isFileAccessDeniedError(msg)) {
    return new BridgeOperationError({
      code: "file_access_not_enabled",
      cdpCode: -32000,
      message: "Chrome denied local file access for file upload (-32000 Not allowed).",
      nothingSent: true,
      nextStep: FILE_ACCESS_NEXT_STEP,
    });
  }
  if (isForeignExtensionConflictError(msg)) {
    return new BridgeOperationError({
      code: "foreign_extension_conflict",
      message: msg,
      nothingSent: true,
    });
  }
  return new BridgeOperationError({
    code: "cdp_error",
    message: msg,
    nothingSent: false,
  });
}
