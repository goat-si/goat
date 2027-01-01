// Per-tab CDP command execution pipeline and driven-tab withheld URL state transitions
// extracted from DebuggerManager to keep each module focused and <= 550 lines.

import { redactAxTreePasswords } from "@goat2/browser-core/passwordAxMask";
import { guardPage, isAllowedCdpMethod, touchesClipboard } from "./cdpAllowlist.ts";
import { assertAgentCommandIfNotPassive, assertLiveViewAttachAllowed, assertPassiveAttachSafe, assertPassiveCaptureAllowed, attachWithAgentLease, classifyPassiveReadSend, judgeTabUrls, recordAgentObservation } from "./passivePreviewLease.ts";
import {
  mapCdpCommandError,
  type AttachedTabRuntime,
  type DebuggerChromeApi,
  type TabDebuggerState,
} from "./debuggerPolicy.ts";
import {
  executeCaptureScreenshotHelper,
  type SessionHelperContext,
} from "./debuggerSessions.ts";
import {
  checkCdpExtensionOriginBarrier,
  historyEntryUrl,
  classifyWithheldTabUrl,
} from "./extensionOriginBarrier.ts";
import type { HumanYieldManager } from "./humanYield.ts";
import { BridgeOperationError, toErrorMessage, isRecord, type CallTerms, type CommandEffect } from "./protocol.ts";
import type { ClockAdapter } from "./nativePort.ts";
import type { AssertWanted } from "./tabCommandQueue.ts";
import type { UrlGuard } from "./urlGuard.ts";
import {
  isCredentialForwardingCdpCommand,
  type VaultPermissionGate,
} from "./vaultPermissionGate.ts";

export interface CommandExecContext {
  readonly clock: ClockAdapter;
  readonly api: DebuggerChromeApi;
  readonly urlGuard: UrlGuard;
  readonly humanYield: HumanYieldManager;
  readonly vaultGate: VaultPermissionGate | undefined;
  readonly attachedTabs: Map<number, AttachedTabRuntime>;
  readonly userCanceledTabs: Set<number>;
  readonly withheldTabs: Set<number>;
  readonly withheldUrlByTab: Map<number, string>;
  readonly reattachWaiters: Map<
    number,
    { readonly promise: Promise<boolean>; readonly resolve: (ok: boolean) => void }
  >;
  readonly getTabState: (tabId: number) => TabDebuggerState;
  readonly setTabState: (tabId: number, state: TabDebuggerState) => void;
  readonly getSurfaceGeneration: (tabId: number) => number;
  readonly isPassiveMirrored?: (tabId: number) => boolean;
  readonly isAgentLeased?: (tabId: number) => boolean;
  readonly ensureAgentLease?: (tabId: number, armWatch?: boolean) => Promise<void>;
  readonly rollbackAgentLease?: (tabId: number) => void;
  readonly attachAndRearmDomains: (tabId: number, passiveOnly?: boolean) => Promise<void>;
  readonly resetIdleTimer: (runtime: AttachedTabRuntime) => void;
  readonly purgePerTabMaps: (tabId: number) => void;
  readonly notifyAttachedChanged: () => void;
  readonly bumpSurfaceGeneration: (
    tabId: number,
    options?: { readonly markMustLookAgain?: boolean },
  ) => void;
  readonly enterWithheldLocked: (tabId: number, withheldUrl?: string) => Promise<void>;
  readonly clearWithheldFlag: (tabId: number) => void;
  readonly sessionContext: () => SessionHelperContext;
}

function normalizeTrackUrl(rawUrl: string | undefined): string | undefined {
  if (typeof rawUrl !== "string") return undefined;
  const trimmed = rawUrl.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

export async function attachTabLockedHelper(
  ctx: CommandExecContext,
  tabId: number,
  options: { readonly passiveOnly?: boolean } = {},
): Promise<{ readonly externalTabId: number; readonly surfaceGeneration: number }> {
  const passiveOnly = options.passiveOnly === true;
  await waitForReattach(ctx, tabId);
  const state = ctx.getTabState(tabId);
  if (state === "user_in_control" && (!passiveOnly || ctx.userCanceledTabs.has(tabId))) {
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

  const existing = ctx.attachedTabs.get(tabId);
  if (existing) {
    if (!passiveOnly) {
      await ctx.ensureAgentLease?.(tabId);
      ctx.resetIdleTimer(existing);
    }
    return { externalTabId: tabId, surfaceGeneration: ctx.getSurfaceGeneration(tabId) };
  }

  const tab = await ctx.api.getTab(tabId);
  if (!tab) {
    ctx.setTabState(tabId, "closed");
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

  const allowFileScheme = await ctx.api.isAllowedFileSchemeAccess().catch(() => false);
  const urlDecision = ctx.urlGuard.checkTab(tab, {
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

  if (passiveOnly) assertPassiveAttachSafe(tab);
  await attachWithAgentLease(ctx, tabId, passiveOnly);
  return { externalTabId: tabId, surfaceGeneration: ctx.getSurfaceGeneration(tabId) };
}

export async function handleTabUrlChangedLocked(
  ctx: CommandExecContext,
  tabId: number,
  tab: chrome.tabs.Tab,
  mimeType?: string,
): Promise<void> {
  const passiveMirror = ctx.isPassiveMirrored?.(tabId) === true;
  const attachedRuntime = ctx.attachedTabs.get(tabId);
  if (attachedRuntime) judgeTabUrls(attachedRuntime, tab, ctx.clock.wallNow());
  if (
    ctx.userCanceledTabs.has(tabId) ||
    (!passiveMirror && ctx.humanYield.isPaused(tabId)) ||
    ctx.getTabState(tabId) === "closed" ||
    ctx.getTabState(tabId) === "devtools_open"
  ) {
    return;
  }

  const pendingUrl = normalizeTrackUrl(tab.pendingUrl);
  const currentUrl = normalizeTrackUrl(tab.url);
  const effectiveUrl = pendingUrl ?? currentUrl;

  const pendingWithheld = pendingUrl !== undefined && classifyWithheldTabUrl(pendingUrl, mimeType).withheld;
  const currentWithheld = currentUrl !== undefined && classifyWithheldTabUrl(currentUrl, mimeType).withheld;
  if (pendingWithheld || currentWithheld || classifyWithheldTabUrl(undefined, mimeType).withheld) {
    await ctx.enterWithheldLocked(tabId, pendingWithheld ? pendingUrl : (currentUrl ?? pendingUrl));
    return;
  }

  if (!ctx.withheldTabs.has(tabId)) {
    return;
  }

  // Must have a valid http(s) URL (and if pendingUrl is set, it must also be http(s))
  if (effectiveUrl === undefined || !/^https?:\/\//iu.test(effectiveUrl)) {
    return;
  }
  if (currentUrl !== undefined && !/^https?:\/\//iu.test(currentUrl)) {
    return;
  }

  // Extensionless PDFs (e.g. Content-Type: application/pdf) fire subsequent tabs.onUpdated events
  // for the exact same URL without mimeType; stay withheld until navigating to a different URL.
  const recordedWithheldUrl = ctx.withheldUrlByTab.get(tabId);
  if (recordedWithheldUrl !== undefined && effectiveUrl === recordedWithheldUrl) {
    return;
  }

  const allowFileScheme = await ctx.api.isAllowedFileSchemeAccess().catch(() => false);
  const decision = ctx.urlGuard.checkTab(tab, { allowFileScheme, allowAboutBlank: false });
  if (!decision.allowed) {
    return;
  }

  ctx.clearWithheldFlag(tabId);
  if (ctx.getTabState(tabId) === "withheld") {
    ctx.setTabState(tabId, "detached_idle");
  }
  try {
    await attachTabLockedHelper(ctx, tabId, {
      passiveOnly: passiveMirror && ctx.isAgentLeased?.(tabId) !== true,
    });
    ctx.bumpSurfaceGeneration(tabId);
  } catch {
    // Leave fail-closed if re-attach fails (e.g. tab closed or navigated away).
  }
}

/** A page can keep an attempt waiting without end, and what lets go of the tab waits behind this command. */
const REATTACH_WAIT_MS = 10_000;

/** Waits for a reattach under way, and refuses with nothing sent when it ended without the tab. */
async function waitForReattach(ctx: CommandExecContext, tabId: number): Promise<void> {
  const waiter = ctx.reattachWaiters.get(tabId);
  if (waiter !== undefined) {
    const gaveUp = ctx.sessionContext().sleepMs(REATTACH_WAIT_MS).then(() => null);
    const recovered = await Promise.race([waiter.promise, gaveUp]);
    if (recovered === null) {
      const message = "The page does not let the tab be taken back. The command was not sent.";
      throw new BridgeOperationError({ code: "timeout", message, nothingSent: true });
    }
    if (!recovered) {
      const postState = ctx.getTabState(tabId);
      if (postState === "devtools_open") return;
      throw new BridgeOperationError({
        code:
          postState === "user_in_control"
            ? "user_in_control"
            : postState === "closed"
              ? "tab_closed"
              : postState === "withheld"
                ? "tab_withheld"
                : "restricted_url",
        message:
          postState === "user_in_control"
            ? `Tab ${tabId} was cancelled or taken over by the user during reattach.`
            : postState === "closed"
              ? `Tab ${tabId} closed during navigation reattach.`
              : postState === "withheld"
                ? `Tab ${tabId} entered withheld state on a PDF or browser internal page.`
                : `Tab ${tabId} could not be reattached after navigation.`,
        nothingSent: true,
      });
    }
    if (ctx.userCanceledTabs.has(tabId)) {
      throw new BridgeOperationError({
        code: "user_in_control",
        message: `Tab ${tabId} was cancelled by the user. Explicit re-consent is required before resuming.`,
        nothingSent: true,
      });
    }
  }
}

/** History leads only to a page GOAT may open: the entry is looked up, never taken from the caller. */
async function assertHistoryEntryAllowed(
  ctx: CommandExecContext,
  runtime: AttachedTabRuntime,
  sessionId: string | undefined,
  entryId: unknown,
  allowFileScheme: boolean,
): Promise<void> {
  const target = { tabId: runtime.tabId };
  const history = await ctx.api.sendCommand(target, "Page.getNavigationHistory").catch(() => undefined);
  const url = sessionId ? null : historyEntryUrl(history, entryId);
  if (url === null || !ctx.urlGuard.checkUrl(url, { allowFileScheme, allowAboutBlank: true }).allowed) {
    throw new BridgeOperationError({
      code: "restricted_url",
      message: "This history entry is not a page GOAT may open in this tab.",
      nothingSent: true,
    });
  }
  runtime.wentThroughHistoryAt = ctx.clock.monoNow();
}

/** A target is described to the host only when it is the attached tab's own. */
async function assertTargetInfoOfTab(ctx: CommandExecContext, tabId: number, targetId: unknown): Promise<void> {
  if (typeof targetId !== "string" || targetId.length === 0) return;
  const targets = await ctx.api.getTargets().catch(() => []);
  if (targets.find((target) => target.id === targetId)?.tabId === tabId) return;
  throw new BridgeOperationError({
    code: "restricted_cdp_method",
    message: `Target.getTargetInfo targetId "${targetId}" does not match attached tab ${tabId}.`,
    nothingSent: true,
  });
}

/** The tab's history without the titles and typed addresses of pages the person visited. */
function withoutTitles(history: Record<string, unknown> | undefined): Record<string, unknown> {
  const entries = Array.isArray(history?.["entries"]) ? history["entries"].filter(isRecord) : [];
  return { currentIndex: history?.["currentIndex"], entries: entries.map(({ id, url }) => ({ id, url })) };
}

/** What is refused by the command alone, whatever the tab shows. */
function assertCommandShape(method: string, params: Record<string, unknown> | undefined, actor: CallTerms["actor"]): void {
  if (!isAllowedCdpMethod(method, params)) {
    throw new BridgeOperationError({
      code: "restricted_cdp_method",
      message: `CDP method "${method}" is blocked by extension firewall.`,
      nothingSent: true,
    });
  }

  if (actor === "agent" && touchesClipboard(method, params)) {
    throw new BridgeOperationError({
      code: "clipboard_blocked",
      message: "The agent may not copy, cut, paste or middle-click in the person's browser, because that uses their clipboard.",
      nothingSent: true,
    });
  }

  const barrier = checkCdpExtensionOriginBarrier(method, params);
  if (!barrier.allowed) {
    throw new BridgeOperationError({
      code: barrier.code,
      message: barrier.message,
      nothingSent: true,
    });
  }
}

async function ensureAttachedForSend(ctx: CommandExecContext, tabId: number, passiveRead: boolean, liveViewRead: boolean): Promise<AttachedTabRuntime> {
  if (!ctx.attachedTabs.has(tabId)) {
    assertLiveViewAttachAllowed(liveViewRead, passiveRead);
    await attachTabLockedHelper(ctx, tabId, { passiveOnly: passiveRead });
  } else if (!passiveRead && !liveViewRead) await ctx.ensureAgentLease?.(tabId);
  const runtime = ctx.attachedTabs.get(tabId);
  if (!runtime) throw new BridgeOperationError({ code: "tab_closed", message: `Tab ${tabId} is not attached.`, nothingSent: true });
  if (!liveViewRead || ctx.isAgentLeased?.(tabId) === true) ctx.resetIdleTimer(runtime);
  return runtime;
}

async function sendToPage(ctx: CommandExecContext, target: ChromeDebuggee, tabId: number, method: string, params: Record<string, unknown> | undefined, effect: CommandEffect, passiveRead: boolean) {
  const send = () => {
    assertAgentCommandIfNotPassive(ctx.humanYield, tabId, method, params, effect, passiveRead);
    return ctx.api.sendCommand(target, method, params);
  };
  const result = effect === "hit_test" && target.sessionId === undefined ? await ctx.humanYield.runThroughOverlay(tabId, send) : await send();
  // What a person who took the tab does meanwhile is not for the agent to see.
  if (method === "Page.printToPDF") ctx.humanYield.assertCommandAllowed(tabId, method, params, effect);
  return result;
}

export async function executeSendCommandLocked(
  ctx: CommandExecContext,
  tabId: number,
  method: string,
  params?: Record<string, unknown>,
  sessionId?: string,
  effectiveBudgetMs?: number,
  { effect = "act", actor, loaderId }: CallTerms = {},
  assertWanted: AssertWanted = () => {},
): Promise<Record<string, unknown>> {
  assertCommandShape(method, params, actor);
  const { lateCleanup, liveViewRead, skipDetached, passiveRead } = classifyPassiveReadSend(ctx, tabId, method, effect, sessionId);
  if (skipDetached) return {};

  if (ctx.userCanceledTabs.has(tabId)) {
    throw new BridgeOperationError({
      code: "user_in_control",
      message: `Tab ${tabId} was cancelled by the user. Explicit re-consent is required before resuming.`,
      nothingSent: true,
    });
  }

  assertAgentCommandIfNotPassive(ctx.humanYield, tabId, method, params, effect, passiveRead);
  await waitForReattach(ctx, tabId);
  if (lateCleanup && !ctx.attachedTabs.has(tabId)) return {};
  assertAgentCommandIfNotPassive(ctx.humanYield, tabId, method, params, effect, passiveRead);

  const state = ctx.getTabState(tabId);
  if (state === "withheld") {
    throw new BridgeOperationError({
      code: "tab_withheld",
      message: `Tab ${tabId} is withheld on a PDF viewer or browser internal page.`,
      nothingSent: true,
    });
  }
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

  const allowFileScheme = await ctx.api.isAllowedFileSchemeAccess().catch(() => false);

  if (method === "Page.navigate") {
    const navUrl = typeof params?.["url"] === "string" ? params["url"] : undefined;
    const navDecision = ctx.urlGuard.checkUrl(navUrl, {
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

  const runtime = await ensureAttachedForSend(ctx, tabId, passiveRead, liveViewRead);

  const tab = await ctx.api.getTab(tabId);
  if (ctx.userCanceledTabs.has(tabId)) {
    throw new BridgeOperationError({
      code: "user_in_control",
      message: `Tab ${tabId} was cancelled by the user. Explicit re-consent is required before resuming.`,
      nothingSent: true,
    });
  }
  if (!passiveRead) ctx.humanYield.assertCommandAllowed(tabId, method, params, effect);
  if (!tab) {
    ctx.setTabState(tabId, "closed");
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

  const currentUrlDecision = ctx.urlGuard.checkTab(tab, {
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
  assertPassiveCaptureAllowed(passiveRead, method, tab);

  if (sessionId !== undefined && sessionId.length > 0 && !runtime.childSessions.has(sessionId)) {
    throw new BridgeOperationError({
      code: "restricted_cdp_method",
      message: `CDP sessionId "${sessionId}" is not an admitted child iframe session for tab ${tabId}.`,
      nothingSent: true,
    });
  }

  if (method === "Target.getTargetInfo") await assertTargetInfoOfTab(ctx, tabId, params?.["targetId"]);

  if (method === "Page.navigateToHistoryEntry") {
    await assertHistoryEntryAllowed(ctx, runtime, sessionId, params?.["entryId"], allowFileScheme);
  }

  if (isCredentialForwardingCdpCommand(method, params)) {
    if (sessionId !== undefined && sessionId.length > 0) {
      throw new BridgeOperationError({
        code: "vault_permission_denied",
        message: "Refused credential forwarding into a cross-origin child iframe session.",
        nothingSent: true,
      });
    }
    if (!ctx.vaultGate) {
      throw new BridgeOperationError({
        code: "vault_permission_denied",
        message: "Refused credential forwarding: vault permission gate is not authorized.",
        nothingSent: true,
      });
    }
    ctx.vaultGate.assertAuthorizedForForward({
      tabId,
      origin: currentUrlDecision.normalizedOrigin,
    });
  }

  // The person keeps the tab they look at. A tab in the background takes input and pictures as well.
  if (method === "Page.bringToFront") return {};

  if (method === "Page.captureScreenshot") {
    return executeCaptureScreenshotHelper(
      ctx.sessionContext(),
      tab,
      params,
      sessionId,
      effectiveBudgetMs,
      effect,
    );
  }

  const target: ChromeDebuggee =
    sessionId !== undefined && sessionId.length > 0 ? { tabId, sessionId } : { tabId };

  const lookAtPage = guardPage(ctx, runtime, tab.url, target, { method, params, effect, loaderId });
  // Before the page is told to expect the agent's press: one that never comes would hide a person's.
  await lookAtPage();
  const isInputMethod = method.startsWith("Input.");
  if (isInputMethod) {
    await ctx.humanYield.openAgentInputWindow(tabId, method, params);
  }

  try {
    assertAgentCommandIfNotPassive(ctx.humanYield, tabId, method, params, effect, passiveRead);
    await lookAtPage();
    assertWanted();
    assertAgentCommandIfNotPassive(ctx.humanYield, tabId, method, params, effect, passiveRead);
    const result = await sendToPage(ctx, target, tabId, method, params, effect, passiveRead);
    if (method === "Network.enable") runtime.hostEnabledNetwork = true;
    recordAgentObservation(ctx.humanYield, tabId, method, effect, sessionId, passiveRead, result);
    if (method === "Page.getNavigationHistory") return withoutTitles(result);
    return method.startsWith("Accessibility.") ? redactAxTreePasswords(result ?? {}) : (result ?? {});
  } catch (err) {
    if (
      /debugger is not attached/iu.test(toErrorMessage(err)) &&
      ctx.attachedTabs.get(tabId) === runtime
    ) {
      ctx.purgePerTabMaps(tabId);
      if (ctx.getTabState(tabId) === "attached") {
        ctx.setTabState(tabId, "detached_idle");
      }
      ctx.notifyAttachedChanged();
    }
    throw mapCdpCommandError(method, err);
  } finally {
    if (isInputMethod) {
      await ctx.humanYield.closeAgentInputWindow(tabId);
    }
  }
}
