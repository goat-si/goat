// Domain re-arming, OOPIF child session attachment, isolated-world evaluation,
// onDetach state transitions, and bounded screenshot capture helpers for DebuggerManager.

import { capConsoleEvent } from "./consoleEventCaps.ts";
import { ISOLATED_WORLD_NAME } from "./controlBar.ts";
import type { HumanYieldManager } from "./humanYield.ts";
import type { ClockAdapter } from "./nativePort.ts";
import { BridgeOperationError, PROTOCOL_VERSION, isRecord, type DetachReason } from "./protocol.ts";
import type { UrlGuard } from "./urlGuard.ts";
import { classifyWithheldTabUrl } from "./extensionOriginBarrier.ts";
import {
  CAPTURE_SCREENSHOT_TIMEOUT_MS,
  MAX_IFRAMES_PER_TAB,
  MAX_OOPIF_DEPTH,
  REATTACH_BACKOFF_MS,
  REATTACH_DEADLINE_MS,
  isFatalAttachRefusal,
  mapCdpCommandError,
  sanitizeCdpDialogLocation,
  type AttachedTabRuntime,
  type DebuggerChromeApi,
  type DebuggerManagerCallbacks,
  type TabDebuggerState,
} from "./debuggerPolicy.ts";

export interface SessionHelperContext {
  readonly api: DebuggerChromeApi;
  readonly urlGuard: UrlGuard;
  readonly humanYield: HumanYieldManager;
  readonly callbacks: DebuggerManagerCallbacks;
  readonly clock: ClockAdapter;
  readonly attachedTabs: Map<number, AttachedTabRuntime>;
  readonly reattachWaiters: Map<
    number,
    { readonly promise: Promise<boolean>; readonly resolve: (ok: boolean) => void }
  >;
  readonly getTabState: (tabId: number) => TabDebuggerState;
  readonly isUserCanceled: (tabId: number) => boolean;
  readonly recordUserCancel: (tabId: number) => void;
  readonly markTabWithheld: (tabId: number, withheldUrl?: string) => void;
  readonly enterWithheldFromEvent?: (tabId: number, withheldUrl?: string) => void;
  readonly revokeVaultForTab?: (tabId: number) => void;
  readonly revokeVaultForTabExceptUrl?: (tabId: number, url: string | undefined) => void;
  readonly tabEpoch: (tabId: number) => number;
  readonly bumpTabEpoch: (tabId: number) => number;
  readonly bumpSurfaceGeneration: (tabId: number, options?: { readonly markMustLookAgain?: boolean }) => void;
  readonly nextDialogSeq: () => number;
  readonly purgePerTabMaps: (tabId: number) => void;
  readonly attachAndRearmDomains: (tabId: number) => Promise<void>;
  readonly resetIdleTimer: (runtime: AttachedTabRuntime) => void;
  readonly setTabState: (tabId: number, state: TabDebuggerState) => void;
  readonly notifyAttachedChanged: () => void;
  readonly enqueueTabOp: <T>(tabId: number, op: () => Promise<T>) => Promise<T>;
  readonly sleepMs: (ms: number) => Promise<void>;
}

export async function evaluateInIsolatedWorldHelper(
  ctx: SessionHelperContext,
  tabId: number,
  expression: string,
  awaitPromise: boolean,
): Promise<unknown> {
  const runtime = ctx.attachedTabs.get(tabId);
  if (!runtime) {
    throw new Error(`Tab ${tabId} is not attached`);
  }
  let frameId = runtime.mainFrameId;
  if (!frameId) {
    const tree = await ctx.api.sendCommand({ tabId }, "Page.getFrameTree");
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
    const created = await ctx.api.sendCommand({ tabId }, "Page.createIsolatedWorld", {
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

  return ctx.api.sendCommand({ tabId }, "Runtime.evaluate", {
    contextId,
    expression,
    awaitPromise,
    returnByValue: true,
  });
}

export async function releaseAttachmentHelper(api: DebuggerChromeApi, tabId: number): Promise<boolean> {
  try {
    await api.detach({ tabId });
    return true;
  } catch {
    return false;
  }
}

export async function armFlatAutoAttachHelper(
  api: DebuggerChromeApi,
  target: ChromeDebuggee,
): Promise<void> {
  try {
    await api.sendCommand(target, "Target.setAutoAttach", {
      autoAttach: true,
      waitForDebuggerOnStart: false,
      flatten: true,
      filter: [{ type: "iframe", exclude: false }],
    });
  } catch {
    await api
      .sendCommand(target, "Target.setAutoAttach", {
        autoAttach: true,
        waitForDebuggerOnStart: false,
        flatten: true,
      })
      .catch(() => {});
  }
}

export async function rearmAttachedDomainsAndOverlayHelper(
  ctx: SessionHelperContext,
  tabId: number,
): Promise<void> {
  await ctx.api.sendCommand({ tabId }, "Page.enable").catch(() => {});
  await ctx.api
    .sendCommand({ tabId }, "Network.enable", { maxTotalBufferSize: 0, maxResourceBufferSize: 0 })
    .catch(() => {});
  await ctx.api
    .sendCommand({ tabId }, "Page.setWebLifecycleState", { state: "active" })
    .catch(() => {});
  await ctx.api
    .sendCommand({ tabId }, "Emulation.setFocusEmulationEnabled", { enabled: true })
    .catch(() => {});

  await armFlatAutoAttachHelper(ctx.api, { tabId });
  await ctx.humanYield.mountOverlayAndWatch(tabId);
}

export function handleChildTargetAttachedHelper(
  ctx: SessionHelperContext,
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
    void ctx.api
      .sendCommand({ tabId: runtime.tabId }, "Target.detachFromTarget", {
        sessionId: childSessionId,
      })
      .catch(() => {});
  };

  if (targetType !== "iframe") {
    detachUnwantedChild();
    return;
  }

  if (targetUrl.length > 0) {
    const urlDecision = ctx.urlGuard.checkUrl(targetUrl, { allowAboutBlank: true });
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
  void ctx.api.sendCommand(childTarget, "Page.enable").catch(() => {});
  void ctx.api
    .sendCommand(childTarget, "Network.enable", {
      maxTotalBufferSize: 0,
      maxResourceBufferSize: 0,
    })
    .catch(() => {});
  if (nextDepth < MAX_OOPIF_DEPTH) {
    void armFlatAutoAttachHelper(ctx.api, childTarget);
  }
}

export async function executeCaptureScreenshotHelper(
  ctx: SessionHelperContext,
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
  const win = await ctx.api.getWindow(tab.windowId).catch(() => null);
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

  await ctx.humanYield.setOverlayHiddenForScreenshot(tabId, true);
  let timer: ReturnType<typeof setTimeout> | null = null;
  try {
    const target: ChromeDebuggee =
      sessionId !== undefined && sessionId.length > 0 ? { tabId, sessionId } : { tabId };

    const timeoutPromise = new Promise<never>((_, reject) => {
      timer = ctx.clock.setTimeout(() => {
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
      ctx.api.sendCommand(target, "Page.captureScreenshot", params),
      timeoutPromise,
    ]);
    ctx.humanYield.recordObservationCompleted(tabId, "Page.captureScreenshot");
    return result ?? {};
  } catch (err) {
    if (err instanceof BridgeOperationError) throw err;
    throw mapCdpCommandError("Page.captureScreenshot", err);
  } finally {
    if (timer !== null) {
      ctx.clock.clearTimeout(timer);
    }
    await ctx.humanYield.setOverlayHiddenForScreenshot(tabId, false);
  }
}

export async function handleDebuggerDetachHelper(
  ctx: SessionHelperContext,
  source: ChromeDebuggee,
  reason: DetachReason,
): Promise<void> {
  const tabId = source.tabId;
  if (tabId === undefined) return;

  ctx.purgePerTabMaps(tabId);
  ctx.notifyAttachedChanged();

  if (reason === "canceled_by_user") {
    ctx.recordUserCancel(tabId);
    ctx.setTabState(tabId, "user_in_control");
    await ctx.humanYield.triggerYield(tabId, "canceled_by_user", { alreadyDetached: true });
    ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason });
    return;
  }

  if (reason === "replaced_with_devtools") {
    ctx.revokeVaultForTab?.(tabId);
    ctx.setTabState(tabId, "devtools_open");
    ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason });
    return;
  }

  const aliveTab = await ctx.api.getTab(tabId).catch(() => null);
  if (!aliveTab) {
    ctx.revokeVaultForTab?.(tabId);
    ctx.setTabState(tabId, "closed");
    ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason: "target_closed" });
    ctx.callbacks.emitTabRemoved({ v: PROTOCOL_VERSION, t: "tab.removed", tabId });
    return;
  }

  // If a driven tab navigated onto an embedded PDF viewer or browser internal page,
  // retain ownership fail-closed in `withheld` state without attempting reattach.
  const aliveUrl = aliveTab.pendingUrl ?? aliveTab.url;
  if (
    ctx.api.isDrivenTab?.(tabId) === true &&
    (classifyWithheldTabUrl(aliveTab.pendingUrl).withheld ||
      classifyWithheldTabUrl(aliveTab.url).withheld)
  ) {
    ctx.markTabWithheld(tabId, aliveUrl);
    ctx.revokeVaultForTab?.(tabId);
    ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason: "target_closed" });
    return;
  }

  const reattachStart = ctx.clock.monoNow();
  ctx.setTabState(tabId, "reattaching");
  let resolveWaiter: (ok: boolean) => void = () => {};
  const waiterPromise = new Promise<boolean>((resolve) => {
    resolveWaiter = resolve;
  });
  ctx.reattachWaiters.set(tabId, { promise: waiterPromise, resolve: resolveWaiter });

  let reattached = false;
  let tabStillAlive = true;
  try {
    for (const delayMs of REATTACH_BACKOFF_MS) {
      if (ctx.clock.monoNow() - reattachStart + delayMs > REATTACH_DEADLINE_MS) {
        break;
      }
      await ctx.sleepMs(delayMs);
      if (ctx.isUserCanceled(tabId) || ctx.humanYield.isPaused(tabId)) {
        ctx.setTabState(tabId, "user_in_control");
        return;
      }
      const stillAlive = await ctx.api.getTab(tabId).catch(() => null);
      if (!stillAlive) {
        tabStillAlive = false;
        break;
      }
      if (stillAlive.discarded === true) {
        break;
      }
      const allowFileScheme = await ctx.api.isAllowedFileSchemeAccess().catch(() => false);
      const urlDecision = ctx.urlGuard.checkTab(stillAlive, { allowFileScheme, allowAboutBlank: true });
      if (!urlDecision.allowed) {
        break;
      }
      try {
        await ctx.attachAndRearmDomains(tabId);
        if (ctx.isUserCanceled(tabId) || ctx.humanYield.isPaused(tabId)) {
          ctx.setTabState(tabId, "user_in_control");
          return;
        }
        ctx.bumpSurfaceGeneration(tabId);
        reattached = true;
        return;
      } catch (err) {
        if (
          (err instanceof BridgeOperationError && err.code === "user_in_control") ||
          ctx.isUserCanceled(tabId) ||
          ctx.humanYield.isPaused(tabId)
        ) {
          ctx.setTabState(tabId, "user_in_control");
          return;
        }
        if (isFatalAttachRefusal(err)) {
          break;
        }
      }
    }

    if (ctx.isUserCanceled(tabId) || ctx.humanYield.isPaused(tabId)) {
      ctx.setTabState(tabId, "user_in_control");
      return;
    }

    const finalTab = tabStillAlive ? await ctx.api.getTab(tabId).catch(() => null) : null;
    if (!finalTab) {
      ctx.revokeVaultForTab?.(tabId);
      ctx.setTabState(tabId, "closed");
      ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason: "target_closed" });
      ctx.callbacks.emitTabRemoved({ v: PROTOCOL_VERSION, t: "tab.removed", tabId });
    } else if (
      ctx.api.isDrivenTab?.(tabId) === true &&
      (classifyWithheldTabUrl(finalTab.pendingUrl).withheld ||
        classifyWithheldTabUrl(finalTab.url).withheld)
    ) {
      ctx.markTabWithheld(tabId, finalTab.pendingUrl ?? finalTab.url);
      ctx.revokeVaultForTab?.(tabId);
      ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason: "target_closed" });
    } else {
      ctx.setTabState(tabId, "detached_idle");
      ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason: "target_closed" });
    }
  } finally {
    ctx.reattachWaiters.delete(tabId);
    resolveWaiter(reattached);
  }
}

/** Longest a page takes to come back after the agent went to it in the history. */
const HISTORY_RESTORE_MS = 5_000;

/** Whether a page came back from the cache without the agent asking for it. */
function restoredUnasked(ctx: SessionHelperContext, runtime: AttachedTabRuntime, isRestore: boolean): boolean {
  const askedAt = runtime.wentThroughHistoryAt;
  runtime.wentThroughHistoryAt = null;
  return isRestore && (askedAt === null || ctx.clock.monoNow() - askedAt > HISTORY_RESTORE_MS);
}

export function handleDebuggerEventHelper(
  ctx: SessionHelperContext,
  source: ChromeDebuggee,
  method: string,
  params?: Record<string, unknown>,
): void {
  const tabId = source.tabId;
  if (tabId === undefined) return;
  const runtime = ctx.attachedTabs.get(tabId);
  const safeParams = params ?? {};

  if (!runtime) {
    if (method.startsWith("Network.")) {
      return;
    }
  } else {
    if (ctx.callbacks.onCdpNetworkInspect?.(tabId, method, safeParams) === true) {
      return;
    }
    if (
      method === "Network.responseReceived" &&
      safeParams["type"] === "Document" &&
      source.sessionId === undefined &&
      ctx.api.isDrivenTab?.(tabId) === true
    ) {
      const resp = isRecord(safeParams["response"]) ? safeParams["response"] : undefined;
      const mimeType = typeof resp?.["mimeType"] === "string" ? resp["mimeType"] : undefined;
      const respUrl = typeof resp?.["url"] === "string" ? resp["url"] : undefined;
      if (classifyWithheldTabUrl(undefined, mimeType).withheld) {
        ctx.enterWithheldFromEvent?.(tabId, respUrl);
        return;
      }
    }
    if (method.startsWith("Network.") && !runtime.hostEnabledNetwork) {
      return;
    }
    if (method === "Page.downloadWillBegin") {
      const guid = typeof safeParams["guid"] === "string" ? safeParams["guid"] : undefined;
      const url = typeof safeParams["url"] === "string" ? safeParams["url"] : undefined;
      const suggestedFilename =
        typeof safeParams["suggestedFilename"] === "string"
          ? safeParams["suggestedFilename"]
          : undefined;
      ctx.callbacks.onDownloadWillBegin?.({
        tabId,
        ...(guid !== undefined ? { guid } : {}),
        ...(url !== undefined ? { url } : {}),
        ...(suggestedFilename !== undefined ? { suggestedFilename } : {}),
      });
    } else if (method === "Target.attachedToTarget") {
      handleChildTargetAttachedHelper(ctx, runtime, source.sessionId, safeParams);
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
        const frameUrl = typeof frame?.["url"] === "string" ? frame["url"] : undefined;
        ctx.revokeVaultForTabExceptUrl?.(tabId, frameUrl);
        ctx.bumpSurfaceGeneration(tabId, { markMustLookAgain: restoredUnasked(ctx, runtime, isBfCacheRestore) });
        ctx.humanYield.resetOverlayForNavigation(tabId);
        void ctx.humanYield.mountOverlayAndWatch(tabId);
      } else if (isBfCacheRestore) {
        ctx.bumpSurfaceGeneration(tabId, { markMustLookAgain: true });
      }
    } else if (method === "Page.javascriptDialogOpening") {
      const dialogSeq = ctx.nextDialogSeq();
      const location = sanitizeCdpDialogLocation(safeParams["url"]);
      runtime.pendingDialogs.push({
        dialogSeq,
        ...(source.sessionId !== undefined ? { sessionId: source.sessionId } : {}),
        type: typeof safeParams["type"] === "string" ? safeParams["type"] : "alert",
        message: typeof safeParams["message"] === "string" ? safeParams["message"] : "",
        ...(location.origin !== undefined ? { origin: location.origin } : {}),
        ...(location.url !== undefined ? { url: location.url } : {}),
      });
      ctx.callbacks.emitCdpEvent({
        v: PROTOCOL_VERSION,
        t: "cdp.event",
        tabId,
        ...(source.sessionId !== undefined ? { sessionId: source.sessionId } : {}),
        method,
        params: { ...safeParams, dialogSeq },
      });
      return;
    } else if (method === "Page.javascriptDialogClosed") {
      // Only the question this session asked first: the next one may be open already.
      const closed = runtime.pendingDialogs.findIndex((dialog) => dialog.sessionId === source.sessionId);
      if (closed !== -1) runtime.pendingDialogs.splice(closed, 1);
    }
  }

  ctx.callbacks.emitCdpEvent({
    v: PROTOCOL_VERSION,
    t: "cdp.event",
    tabId,
    ...(source.sessionId !== undefined ? { sessionId: source.sessionId } : {}),
    method,
    params: capConsoleEvent(method, safeParams),
  });
}
