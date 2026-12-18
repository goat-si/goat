// Domain re-arming, OOPIF child session attachment, isolated-world evaluation,
// orphan attachment reconciliation, and bounded screenshot capture helpers for DebuggerManager.

import { ISOLATED_WORLD_NAME, type HumanYieldManager } from "./humanYield.ts";
import type { ClockAdapter } from "./nativePort.ts";
import { BridgeOperationError, isRecord, toErrorMessage } from "./protocol.ts";
import type { UrlGuard } from "./urlGuard.ts";
import {
  CAPTURE_SCREENSHOT_TIMEOUT_MS,
  CDP_PROTOCOL_VERSION,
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
  type OrphanCandidate,
  type TabDebuggerState,
} from "./debuggerPolicy.ts";
import { PROTOCOL_VERSION, type DetachReason } from "./protocol.ts";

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

export async function attachOrReleaseStaleHelper(
  ctx: SessionHelperContext,
  tabId: number,
): Promise<void> {
  try {
    await ctx.api.attach({ tabId }, CDP_PROTOCOL_VERSION);
  } catch (err) {
    if (!/Another debugger is already attached/iu.test(toErrorMessage(err)) || ctx.attachedTabs.has(tabId)) {
      throw err;
    }
    if (!(await releaseAttachmentHelper(ctx.api, tabId))) {
      throw err;
    }
    await ctx.api.attach({ tabId }, CDP_PROTOCOL_VERSION);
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
  // Enable Page domain & zero-buffer Network domain (for DNS-rebinding remoteIPAddress checks,
  // never passing enableDurableMessages and never forwarding unsubscribed Network.* events).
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

  // Chrome 125+ flat OOPIF auto-attach with unfiltered fallback for derivative browsers
  await armFlatAutoAttachHelper(ctx.api, { tabId });

  // Mount isolated-world control bar & trusted input watcher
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

  // Unfiltered Target.setAutoAttach fallback may attach workers/other targets -> detach immediately.
  if (targetType !== "iframe") {
    detachUnwantedChild();
    return;
  }

  // Fail-closed URL check for child OOPIF targets (blocks chrome-extension://, blocked hosts, SSRF).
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
  // Arm zero-buffer Network + Page domains on child OOPIF sessions so cross-origin iframes
  // cannot bypass DNS-rebinding or blocked-host navigation defense.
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

export async function reconcileOrphanAttachmentsHelper(
  ctx: SessionHelperContext,
  trackedTabIds: ReadonlySet<number>,
  isHostConnected: () => boolean,
  graceMs: number,
): Promise<{ readonly adopted: readonly number[]; readonly detached: readonly number[] }> {
  const extId = ctx.api.getExtensionId();
  const targets = await ctx.api.getTargets().catch(() => []);
  const orphans: OrphanCandidate[] = [];
  for (const t of targets) {
    if (!t.attached || t.tabId === undefined) continue;
    if (t.extensionId !== undefined && t.extensionId !== extId) continue;
    if (ctx.attachedTabs.has(t.tabId)) continue;
    orphans.push({ tabId: t.tabId, epoch: ctx.tabEpoch(t.tabId) });
  }
  if (orphans.length === 0) {
    return { adopted: [], detached: [] };
  }

  const orphanUnchanged = (orphan: OrphanCandidate): boolean =>
    ctx.tabEpoch(orphan.tabId) === orphan.epoch && !ctx.attachedTabs.has(orphan.tabId);

  const registerAdoptedRuntime = async (tabId: number): Promise<boolean> => {
    if (ctx.attachedTabs.has(tabId)) return false;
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
    const epoch = ctx.bumpTabEpoch(tabId);
    ctx.attachedTabs.set(tabId, runtime);
    ctx.setTabState(tabId, "attached");
    ctx.resetIdleTimer(runtime);
    await rearmAttachedDomainsAndOverlayHelper(ctx, tabId);
    return ctx.tabEpoch(tabId) === epoch && ctx.attachedTabs.get(tabId) === runtime;
  };

  const adopted: number[] = [];
  const detached: number[] = [];
  const candidatesToAdopt: OrphanCandidate[] = [];

  for (const orphan of orphans) {
    if (trackedTabIds.has(orphan.tabId)) {
      candidatesToAdopt.push(orphan);
    } else if (
      await ctx.enqueueTabOp(orphan.tabId, async () => {
        if (!orphanUnchanged(orphan)) return false;
        return releaseAttachmentHelper(ctx.api, orphan.tabId);
      })
    ) {
      detached.push(orphan.tabId);
    }
  }

  if (candidatesToAdopt.length === 0) {
    return { adopted, detached };
  }

  if (!isHostConnected() && graceMs > 0) {
    const stepMs = Math.min(250, graceMs);
    const started = ctx.clock.monoNow();
    while (!isHostConnected() && ctx.clock.monoNow() - started < graceMs) {
      await ctx.sleepMs(stepMs);
    }
  }

  for (const orphan of candidatesToAdopt) {
    const outcome = await ctx.enqueueTabOp(orphan.tabId, async (): Promise<"adopted" | "detached" | "left"> => {
      if (!orphanUnchanged(orphan)) return "left";
      const mayAdopt = (): boolean => ctx.getTabState(orphan.tabId) === "detached_idle";
      if (isHostConnected() && mayAdopt()) {
        let probed = false;
        try {
          await ctx.api.sendCommand({ tabId: orphan.tabId }, "Target.getTargetInfo");
          probed = true;
        } catch {
          // Probe failed; release below.
        }
        if (!orphanUnchanged(orphan)) return "left";
        if (probed && mayAdopt()) {
          return (await registerAdoptedRuntime(orphan.tabId)) ? "adopted" : "left";
        }
      }
      if (!(await releaseAttachmentHelper(ctx.api, orphan.tabId))) return "left";
      return "detached";
    });
    if (outcome === "adopted") {
      adopted.push(orphan.tabId);
    } else if (outcome === "detached") {
      detached.push(orphan.tabId);
    }
  }

  if (adopted.length > 0) {
    ctx.notifyAttachedChanged();
  }
  return { adopted, detached };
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
    ctx.setTabState(tabId, "user_in_control");
    await ctx.humanYield.triggerYield(tabId, "canceled_by_user", { alreadyDetached: true });
    ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason });
    return;
  }

  if (reason === "replaced_with_devtools") {
    ctx.setTabState(tabId, "devtools_open");
    ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason });
    return;
  }

  const aliveTab = await ctx.api.getTab(tabId).catch(() => null);
  if (!aliveTab) {
    ctx.setTabState(tabId, "closed");
    ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason: "target_closed" });
    ctx.callbacks.emitTabRemoved({ v: PROTOCOL_VERSION, t: "tab.removed", tabId });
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
      if (ctx.humanYield.isPaused(tabId)) {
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
        ctx.bumpSurfaceGeneration(tabId);
        reattached = true;
        return;
      } catch (err) {
        if (isFatalAttachRefusal(err)) {
          break;
        }
      }
    }

    const finalTab = tabStillAlive ? await ctx.api.getTab(tabId).catch(() => null) : null;
    if (!finalTab) {
      ctx.setTabState(tabId, "closed");
      ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason: "target_closed" });
      ctx.callbacks.emitTabRemoved({ v: PROTOCOL_VERSION, t: "tab.removed", tabId });
    } else {
      ctx.setTabState(tabId, "detached_idle");
      ctx.callbacks.emitCdpDetach({ v: PROTOCOL_VERSION, t: "cdp.detach", tabId, reason: "target_closed" });
    }
  } finally {
    ctx.reattachWaiters.delete(tabId);
    resolveWaiter(reattached);
  }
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
    if (method.startsWith("Network.") && !runtime.hostEnabledNetwork) {
      return;
    }
    if (method === "Target.attachedToTarget") {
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
        ctx.bumpSurfaceGeneration(tabId, { markMustLookAgain: isBfCacheRestore });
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
    }
  }

  ctx.callbacks.emitCdpEvent({
    v: PROTOCOL_VERSION,
    t: "cdp.event",
    tabId,
    ...(source.sessionId !== undefined ? { sessionId: source.sessionId } : {}),
    method,
    params: safeParams,
  });
}
