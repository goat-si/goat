// Foreign-extension inline iframe attach mitigation (driven tabs only) and non-blocking
// MV3 service-worker restart orphan reconciliation using browser-process CDP commands.

import {
  CDP_PROTOCOL_VERSION,
  SW_RECOVERY_PROBE_TIMEOUT_MS,
  isForeignExtensionConflictError,
  type AttachedTabRuntime,
  type DebuggerChromeApi,
  type OrphanCandidate,
  newAttachedTabRuntime,
} from "./debuggerPolicy.ts";
import {
  FOREIGN_IFRAME_RETRY_BACKOFF_MS,
  classifyWithheldTabUrl,
} from "./extensionOriginBarrier.ts";
import { BridgeOperationError, toErrorMessage } from "./protocol.ts";
import { classifySensitivePageUrl } from "./sensitiveSurface.ts";
import { attachInTime, watchAttachedTab } from "./takeoverGuards.ts";
import {
  armFlatAutoAttachHelper,
  releaseAttachmentHelper,
  type SessionHelperContext,
} from "./debuggerSessions.ts";

async function sendBrowserCommandBounded(
  ctx: SessionHelperContext,
  target: ChromeDebuggee,
  method: string,
  params: Record<string, unknown> | undefined,
  timeoutMs: number,
): Promise<Record<string, unknown> | undefined> {
  let timer: ReturnType<typeof setTimeout> | null = null;
  try {
    const timeoutPromise = new Promise<never>((_, reject) => {
      timer = ctx.clock.setTimeout(() => {
        reject(new Error(`Browser-process CDP probe "${method}" timed out after ${timeoutMs}ms.`));
      }, timeoutMs);
    });
    return await Promise.race([ctx.api.sendCommand(target, method, params), timeoutPromise]);
  } finally {
    if (timer !== null) {
      ctx.clock.clearTimeout(timer);
    }
  }
}

export async function attachOrReleaseStaleHelper(
  ctx: SessionHelperContext,
  tabId: number,
): Promise<void> {
  try {
    await attachInTime(ctx.api, ctx.clock, tabId, CDP_PROTOCOL_VERSION);
  } catch (err) {
    if (!/Another debugger is already attached/iu.test(toErrorMessage(err)) || ctx.attachedTabs.has(tabId)) {
      throw err;
    }
    if (!(await releaseAttachmentHelper(ctx.api, tabId))) {
      throw err;
    }
    await attachInTime(ctx.api, ctx.clock, tabId, CDP_PROTOCOL_VERSION);
  }
}

/**
 * Attach to `tabId`, applying transient `srcdoc=""` foreign-extension iframe mitigation and
 * bounded [50, 100, 200, 400] ms retries STRICTLY on automation-driven tabs.
 * Normal non-driven user tabs are never mutated and fail closed immediately.
 */
export async function attachWithForeignIframeMitigationHelper(
  ctx: SessionHelperContext,
  tabId: number,
): Promise<void> {
  try {
    await attachOrReleaseStaleHelper(ctx, tabId);
    return;
  } catch (initialErr) {
    const initialMsg = toErrorMessage(initialErr);
    const mitigate = ctx.api.mitigateForeignExtensionIframes;
    const isDriven = ctx.api.isDrivenTab?.(tabId) === true;
    if (!isForeignExtensionConflictError(initialMsg) || !isDriven || !mitigate) {
      throw initialErr;
    }

    if (ctx.isUserCanceled(tabId) || ctx.humanYield.isPaused(tabId)) {
      throw new BridgeOperationError({
        code: "user_in_control",
        message: "User cancelled or took control of this tab before attach retry.",
        nothingSent: true,
      });
    }

    let lastErr: unknown = initialErr;
    let shouldRestore = false;
    try {
      shouldRestore = true;
      const hiddenCount = await mitigate(tabId);
      if (hiddenCount <= 0) {
        throw initialErr;
      }

      for (const delayMs of FOREIGN_IFRAME_RETRY_BACKOFF_MS) {
        await ctx.sleepMs(delayMs);
        if (ctx.isUserCanceled(tabId) || ctx.humanYield.isPaused(tabId)) {
          throw new BridgeOperationError({
            code: "user_in_control",
            message: "User cancelled or took control of this tab during attach retry.",
            nothingSent: true,
          });
        }
        const tab = await ctx.api.getTab(tabId).catch(() => null);
        if (!tab) {
          throw new BridgeOperationError({
            code: "tab_closed",
            message: `Tab ${tabId} closed during foreign-extension iframe attach retry.`,
            nothingSent: true,
          });
        }
        const allowFileScheme = await ctx.api.isAllowedFileSchemeAccess().catch(() => false);
        const urlDecision = ctx.urlGuard.checkTab(tab, { allowFileScheme, allowAboutBlank: true });
        if (!urlDecision.allowed) {
          throw new BridgeOperationError({
            code: urlDecision.code,
            message: urlDecision.message,
            nothingSent: true,
          });
        }
        try {
          await attachOrReleaseStaleHelper(ctx, tabId);
          return;
        } catch (retryErr) {
          lastErr = retryErr;
          if (!isForeignExtensionConflictError(toErrorMessage(retryErr))) {
            throw retryErr;
          }
        }
      }
      throw lastErr;
    } catch (mitigateErr) {
      if (mitigateErr instanceof BridgeOperationError) {
        throw mitigateErr;
      }
      throw lastErr;
    } finally {
      if (shouldRestore) {
        await ctx.api.restoreForeignExtensionIframes?.(tabId).catch(() => {});
      }
    }
  }
}

/**
 * Kick off renderer-handled CDP domain enablement & overlay mounting asynchronously so a hung
 * renderer process cannot block MV3 service-worker restart ownership recovery.
 */
function rearmRendererDomainsNonBlocking(
  ctx: SessionHelperContext,
  tabId: number,
  expectedEpoch: number,
  expectedRuntime: AttachedTabRuntime,
): void {
  const stillOwned = (): boolean =>
    ctx.tabEpoch(tabId) === expectedEpoch &&
    ctx.attachedTabs.get(tabId) === expectedRuntime &&
    ctx.isAgentLeased?.(tabId) !== false &&
    !ctx.isUserCanceled(tabId) &&
    !ctx.humanYield.isPaused(tabId);

  if (!stillOwned()) return;

  // Dispatch synchronously (without awaiting) so responsive renderers receive enablement
  // immediately while hung renderers never block SW restart recovery.
  const pageEnable = ctx.api.sendCommand({ tabId }, "Page.enable").catch(() => {});
  void ctx.api
    .sendCommand({ tabId }, "Network.enable", { maxTotalBufferSize: 0, maxResourceBufferSize: 0 })
    .catch(() => {});
  void ctx.api
    .sendCommand({ tabId }, "Page.setWebLifecycleState", { state: "active" })
    .catch(() => {});
  void ctx.api
    .sendCommand({ tabId }, "Emulation.setFocusEmulationEnabled", { enabled: true })
    .catch(() => {});

  void pageEnable.then(() => {
    if (!stillOwned()) return;
    void watchAttachedTab(ctx, tabId).catch(() => {});
  });
}

async function probeAdoptedTabBrowserProcess(
  api: DebuggerChromeApi,
  ctx: SessionHelperContext,
  tabId: number,
): Promise<boolean> {
  try {
    // Target.getTargetInfo is handled directly by Chromium's browser process (never renderer).
    await sendBrowserCommandBounded(
      ctx,
      { tabId },
      "Target.getTargetInfo",
      undefined,
      SW_RECOVERY_PROBE_TIMEOUT_MS,
    );
    return true;
  } catch {
    void api;
    return false;
  }
}

const sensitivePageOf = (tab: chrome.tabs.Tab) => classifySensitivePageUrl(tab.url) ?? classifySensitivePageUrl(tab.pendingUrl);

async function registerAdoptedRuntime(
  ctx: SessionHelperContext,
  tabId: number,
  tab: chrome.tabs.Tab,
): Promise<boolean> {
  if (ctx.attachedTabs.has(tabId)) return false;
  const runtime: AttachedTabRuntime = newAttachedTabRuntime(tabId);
  // A screencast can outlive the worker that started it.
  runtime.sensitivePage = sensitivePageOf(tab);
  const epoch = ctx.bumpTabEpoch(tabId);
  ctx.markAgentLeased?.(tabId);
  ctx.attachedTabs.set(tabId, runtime);
  ctx.setTabState(tabId, "attached");
  ctx.resetIdleTimer(runtime);

  // Arm browser-process Target.setAutoAttach (bounded) and start renderer domains non-blockingly.
  await Promise.race([
    armFlatAutoAttachHelper(ctx.api, { tabId }),
    ctx.sleepMs(SW_RECOVERY_PROBE_TIMEOUT_MS),
  ]).catch(() => {});
  rearmRendererDomainsNonBlocking(ctx, tabId, epoch, runtime);
  const adopted = ctx.tabEpoch(tabId) === epoch && ctx.attachedTabs.get(tabId) === runtime;
  if (adopted) ctx.markWatched?.(tabId);
  else ctx.rollbackAgentLease?.(tabId);
  return adopted;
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

  const outcomes = await Promise.all(
    candidatesToAdopt.map(async (orphan) => {
      const outcome = await ctx.enqueueTabOp(
        orphan.tabId,
        async (): Promise<"adopted" | "detached" | "left"> => {
          if (!orphanUnchanged(orphan)) return "left";
          const mayAdopt = (): boolean =>
            !ctx.isUserCanceled(orphan.tabId) &&
            !ctx.humanYield.isPaused(orphan.tabId) &&
            ctx.getTabState(orphan.tabId) === "detached_idle";

          if (isHostConnected() && mayAdopt()) {
            const tab = await ctx.api.getTab(orphan.tabId).catch(() => null);
            if (!tab) {
              await releaseAttachmentHelper(ctx.api, orphan.tabId);
              return "detached";
            }
            const tabUrl = tab.pendingUrl ?? tab.url;
            if (
              ctx.api.isDrivenTab?.(orphan.tabId) === true &&
              (classifyWithheldTabUrl(tab.pendingUrl).withheld ||
                classifyWithheldTabUrl(tab.url).withheld)
            ) {
              ctx.markTabWithheld(orphan.tabId, tabUrl);
              await releaseAttachmentHelper(ctx.api, orphan.tabId);
              return "detached";
            }
            const allowFileScheme = await ctx.api.isAllowedFileSchemeAccess().catch(() => false);
            const urlDecision = ctx.urlGuard.checkTab(tab, {
              allowFileScheme,
              allowAboutBlank: true,
            });
            if (!urlDecision.allowed) {
              await releaseAttachmentHelper(ctx.api, orphan.tabId);
              return "detached";
            }

            const probed = await probeAdoptedTabBrowserProcess(ctx.api, ctx, orphan.tabId);
            // The tab may have moved on during the probe, and nothing followed it.
            const now = (await ctx.api.getTab(orphan.tabId).catch(() => null)) ?? tab;
            if (!orphanUnchanged(orphan)) return "left";
            if (probed && mayAdopt()) {
              return (await registerAdoptedRuntime(ctx, orphan.tabId, now)) ? "adopted" : "left";
            }
          }
          if (!(await releaseAttachmentHelper(ctx.api, orphan.tabId))) return "left";
          return "detached";
        },
      );
      return { tabId: orphan.tabId, outcome };
    }),
  );

  for (const item of outcomes) {
    if (item.outcome === "adopted") {
      adopted.push(item.tabId);
    } else if (item.outcome === "detached") {
      detached.push(item.tabId);
    }
  }

  if (adopted.length > 0) {
    ctx.notifyAttachedChanged();
  }
  return { adopted, detached };
}
