// Passive owner mirror lease state, CDP read-only gate, and preview lifecycle helpers.
// Keeps passive local-owner preview leases separate from agent control leases without editing humanYield.ts.

import { judgePage } from "./cdpAllowlist.ts";
import type { AttachedTabRuntime, DebuggerChromeApi } from "./debuggerPolicy.ts";
import { BridgeOperationError, type CommandEffect, type LifecycleReqFrame } from "./protocol.ts";
import { classifySensitivePageUrl, sensitiveSurfaceRefusal } from "./sensitiveSurface.ts";

const PASSIVE_PREVIEW_METHODS: ReadonlySet<string> = new Set([
  "Page.startScreencast",
  "Page.stopScreencast",
  "Page.screencastFrameAck",
  "Page.captureScreenshot",
  "Page.getLayoutMetrics",
  "Page.getFrameTree",
]);

const PASSIVE_CLEANUP_METHODS: ReadonlySet<string> = new Set([
  "Page.stopScreencast",
  "Page.screencastFrameAck",
]);

export function isLatePassiveCleanupCall(
  method: string,
  effect: CommandEffect | undefined,
  sessionId: string | undefined,
): boolean {
  return sessionId === undefined && effect === "read" && PASSIVE_CLEANUP_METHODS.has(method);
}

export function isLiveViewReadCall(
  method: string,
  effect: CommandEffect | undefined,
  sessionId: string | undefined,
): boolean {
  return sessionId === undefined && effect === "read" && PASSIVE_PREVIEW_METHODS.has(method);
}

export async function attachWithAgentLease(
  ctx: {
    readonly isAgentLeased?: (tabId: number) => boolean;
    readonly ensureAgentLease?: (tabId: number, armWatch?: boolean) => Promise<void>;
    readonly rollbackAgentLease?: (tabId: number) => void;
    readonly attachAndRearmDomains: (tabId: number, passiveOnly?: boolean) => Promise<void>;
  },
  tabId: number,
  passiveOnly: boolean,
): Promise<void> {
  const hadLease = ctx.isAgentLeased?.(tabId) === true;
  if (!passiveOnly) await ctx.ensureAgentLease?.(tabId, false);
  try {
    await ctx.attachAndRearmDomains(tabId, passiveOnly);
  } catch (err) {
    if (!passiveOnly && !hadLease) ctx.rollbackAgentLease?.(tabId);
    throw err;
  }
}

export function assertLiveViewAttachAllowed(liveViewRead: boolean, passiveRead: boolean): void {
  if (liveViewRead && !passiveRead) {
    throw new BridgeOperationError({
      code: "capture_surface_unavailable",
      message: "Passive preview mirror is not active for this tab.",
      nothingSent: true,
    });
  }
}

export function classifyPassiveReadSend(
  ctx: { readonly attachedTabs: ReadonlyMap<number, unknown>; readonly isPassiveMirrored?: (tabId: number) => boolean },
  tabId: number,
  method: string,
  effect: CommandEffect | undefined,
  sessionId: string | undefined,
): { readonly lateCleanup: boolean; readonly liveViewRead: boolean; readonly skipDetached: boolean; readonly passiveRead: boolean } {
  const liveViewRead = isLiveViewReadCall(method, effect, sessionId);
  const lateCleanup = isLatePassiveCleanupCall(method, effect, sessionId);
  const mirrored = ctx.isPassiveMirrored?.(tabId) === true;
  const attached = ctx.attachedTabs.has(tabId);
  if (!attached && !lateCleanup) assertLiveViewAttachAllowed(liveViewRead, mirrored);
  const skipDetached = lateCleanup && !attached;
  const passiveRead = lateCleanup || (liveViewRead && mirrored);
  return { lateCleanup, liveViewRead, skipDetached, passiveRead };
}

function classifyTabSensitiveUrls(tab: {
  readonly url?: string | undefined;
  readonly pendingUrl?: string | undefined;
}): ReturnType<typeof classifySensitivePageUrl> {
  return classifySensitivePageUrl(tab.url) ?? classifySensitivePageUrl(tab.pendingUrl);
}

export function assertPassiveAttachSafe(tab: chrome.tabs.Tab): void {
  const sensitiveKind = classifyTabSensitiveUrls(tab);
  if (sensitiveKind !== null) {
    throw sensitiveSurfaceRefusal(sensitiveKind);
  }
}

export function judgeTabUrls(
  runtime: AttachedTabRuntime,
  tab: { readonly url?: string | undefined; readonly pendingUrl?: string | undefined },
  nowMs: number,
): void {
  const committed = typeof tab.url === "string" && tab.url.trim().length > 0 ? tab.url.trim() : undefined;
  const pending = typeof tab.pendingUrl === "string" && tab.pendingUrl.trim().length > 0 ? tab.pendingUrl.trim() : undefined;
  // Sensitive if EITHER the painted committed URL or the pending destination is sensitive;
  // never let a harmless pendingUrl clear sensitivePage while a payment/OAuth page is still painted.
  if (committed && classifySensitivePageUrl(committed) !== null) {
    judgePage(runtime, committed, nowMs);
    return;
  }
  if (pending && classifySensitivePageUrl(pending) !== null) {
    judgePage(runtime, pending, nowMs);
    return;
  }
  const effective = committed ?? pending;
  if (effective !== undefined) judgePage(runtime, effective, nowMs);
}

export function assertPassiveCaptureAllowed(
  passiveRead: boolean,
  method: string,
  tab: chrome.tabs.Tab,
): void {
  if (!passiveRead) return;
  if (method === "Page.startScreencast" || method === "Page.captureScreenshot") {
    assertPassiveAttachSafe(tab);
  }
}

export function assertAgentCommandIfNotPassive(
  humanYield: { assertCommandAllowed: (tabId: number, method: string, params?: Record<string, unknown>, effect?: CommandEffect) => void },
  tabId: number,
  method: string,
  params: Record<string, unknown> | undefined,
  effect: CommandEffect,
  passiveRead: boolean,
): void {
  if (!passiveRead) humanYield.assertCommandAllowed(tabId, method, params, effect);
}

export function recordAgentObservation(
  humanYield: { recordObservationCompleted: (tabId: number, method: string, effect: CommandEffect) => void },
  tabId: number,
  method: string,
  effect: CommandEffect,
  sessionId: string | undefined,
  passiveRead: boolean,
  result: Record<string, unknown> | undefined,
): void {
  if (!passiveRead && !sessionId && result?.["exceptionDetails"] === undefined) {
    humanYield.recordObservationCompleted(tabId, method, effect);
  }
}

export interface PassiveLeaseHost {
  readonly leases: PassivePreviewLeases;
  readonly isPassiveMirrored: (tabId: number) => boolean;
  readonly isWithheld: (tabId: number) => boolean;
  readonly hasAttached: (tabId: number) => AttachedTabRuntime | undefined;
  readonly pendingDialogCount: (tabId: number) => number;
  readonly runQueued: <T>(tabId: number, op: () => Promise<T>) => Promise<T>;
  readonly dropTabCommands: (tabId: number) => void;
  readonly attachPassiveLocked: (tabId: number) => Promise<{ readonly externalTabId: number; readonly surfaceGeneration: number }>;
  readonly detachTab: (tabId: number) => Promise<void>;
  readonly detachLocked: (tabId: number) => Promise<void>;
  readonly resetIdleTimer: (runtime: AttachedTabRuntime) => void;
  readonly clearIdleTimer: (runtime: AttachedTabRuntime) => void;
  readonly revokeVaultForTab: (tabId: number) => void;
  readonly releaseHumanFrames: (tabId: number) => void;
  readonly removeOverlay: (tabId: number) => Promise<void>;
}

export async function startPassivePreviewOp(
  host: PassiveLeaseHost,
  tabId: number,
): Promise<{ readonly externalTabId: number; readonly surfaceGeneration: number }> {
  host.leases.passiveMirrorTabs.add(tabId);
  try {
    return await host.runQueued(tabId, () => host.attachPassiveLocked(tabId));
  } catch (err) {
    host.leases.passiveMirrorTabs.delete(tabId);
    throw err;
  }
}

export async function stopPassivePreviewOp(host: PassiveLeaseHost, tabId?: number): Promise<void> {
  if (tabId !== undefined) {
    if (host.leases.stopSingleTab(tabId)) await host.detachTab(tabId);
    return;
  }
  await Promise.all(host.leases.collectAllPassiveForStop().map((id) => host.detachTab(id)));
}

export async function switchFollowActiveOp(host: PassiveLeaseHost, nextTabId: number | null): Promise<void> {
  const epoch = ++host.leases.followEpoch;
  const prev = host.leases.switchFollowActive(nextTabId);
  if (prev !== null) await host.detachTab(prev);
  if (nextTabId === null || !host.leases.followActivePreview || host.leases.followEpoch !== epoch) {
    return;
  }
  await host.runQueued(nextTabId, () => host.attachPassiveLocked(nextTabId)).catch(() => {});
  // Recheck after awaiting attach: a fast switch (1->2->3) or disable during attach must detach immediately.
  if (
    host.leases.followEpoch !== epoch ||
    !host.leases.followActivePreview ||
    host.leases.followActiveTabId !== nextTabId
  ) {
    if (!host.isPassiveMirrored(nextTabId) && !host.leases.isAgentLeased(nextTabId)) {
      await host.detachTab(nextTabId);
    }
  }
}

export async function releaseAgentControlOp(
  host: PassiveLeaseHost,
  tabId: number,
  options: { readonly respectDialogs?: boolean } = {},
): Promise<void> {
  const kept = (): boolean => {
    const runtime = options.respectDialogs === true ? host.hasAttached(tabId) : undefined;
    if (!runtime || runtime.pendingDialogs.length === 0) return false;
    host.resetIdleTimer(runtime);
    return true;
  };
  if (kept()) return;
  host.leases.agentLeasedTabs.delete(tabId);
  host.leases.watchedTabs.delete(tabId);
  const runLocked = async (): Promise<void> => {
    host.leases.agentLeasedTabs.delete(tabId);
    host.leases.watchedTabs.delete(tabId);
    const runtime = host.hasAttached(tabId);
    if (runtime) host.releaseHumanFrames(tabId);
    if (runtime && host.isPassiveMirrored(tabId) && !host.isWithheld(tabId)) {
      host.revokeVaultForTab(tabId);
      host.clearIdleTimer(runtime);
      if (host.pendingDialogCount(tabId) === 0) await host.removeOverlay(tabId);
      return;
    }
    await host.detachLocked(tabId);
  };
  if (options.respectDialogs !== true && host.pendingDialogCount(tabId) > 0) {
    host.dropTabCommands(tabId);
    return runLocked();
  }
  await host.runQueued(tabId, async () => { if (!kept()) await runLocked(); });
}

export async function seedRuntimePageJudge(
  api: DebuggerChromeApi,
  runtime: AttachedTabRuntime | undefined,
  tabId: number,
  nowMs: number,
): Promise<void> {
  if (!runtime) return;
  const tab = await api.getTab(tabId).catch(() => null);
  if (tab) judgeTabUrls(runtime, tab, nowMs);
}

export class PassivePreviewLeases {
  readonly passiveMirrorTabs = new Set<number>();
  readonly agentLeasedTabs = new Set<number>();
  readonly watchedTabs = new Set<number>();
  followActivePreview = false;
  followActiveTabId: number | null = null;
  followEpoch = 0;

  isPassiveMirrored(tabId: number): boolean {
    return this.passiveMirrorTabs.has(tabId) || this.followActiveTabId === tabId;
  }

  isAgentLeased(tabId: number): boolean {
    return this.agentLeasedTabs.has(tabId);
  }

  hasActivePreviewViewers(): boolean {
    return this.followActivePreview || this.passiveMirrorTabs.size > 0;
  }

  isFollowActiveEnabled(): boolean {
    return this.followActivePreview;
  }

  clearTab(tabId: number): void {
    this.passiveMirrorTabs.delete(tabId);
    this.agentLeasedTabs.delete(tabId);
    this.watchedTabs.delete(tabId);
    if (this.followActiveTabId === tabId) this.followActiveTabId = null;
  }

  resetAll(): void {
    this.followEpoch += 1;
    this.passiveMirrorTabs.clear();
    this.followActivePreview = false;
    this.followActiveTabId = null;
  }

  collectAllPassiveForStop(): number[] {
    const release = new Set<number>(this.passiveMirrorTabs);
    if (this.followActiveTabId !== null) release.add(this.followActiveTabId);
    this.resetAll();
    return [...release].filter((id) => !this.agentLeasedTabs.has(id));
  }

  stopSingleTab(tabId: number): boolean {
    this.passiveMirrorTabs.delete(tabId);
    return !this.agentLeasedTabs.has(tabId) && this.followActiveTabId !== tabId;
  }

  switchFollowActive(nextTabId: number | null): number | null {
    const prev = this.followActiveTabId;
    this.followActiveTabId = nextTabId;
    if (
      prev !== null &&
      prev !== nextTabId &&
      !this.passiveMirrorTabs.has(prev) &&
      !this.agentLeasedTabs.has(prev)
    ) {
      return prev;
    }
    return null;
  }
}

export interface PreviewLifecycleRouteDeps {
  readonly hasDebugger: boolean;
  readonly unsupportedDebuggerError: (op: string) => BridgeOperationError;
  readonly startPassivePreview: (tabId: number) => Promise<unknown>;
  readonly stopPassivePreview: (tabId?: number) => Promise<void>;
  readonly setPreviewFollowActive?: ((enabled: boolean) => Promise<Record<string, unknown>>) | undefined;
  readonly setFollowActiveFallback: (enabled: boolean) => Promise<void>;
}

export async function handlePreviewLifecycleOp(
  deps: PreviewLifecycleRouteDeps,
  req: LifecycleReqFrame,
): Promise<{ readonly handled: true; readonly result: unknown } | { readonly handled: false }> {
  const payload = req.payload ?? {};
  if (req.op === "preview.start") {
    const raw = payload["externalTabId"] ?? payload["tabId"];
    if (typeof raw !== "number" || !Number.isFinite(raw)) {
      throw new BridgeOperationError({
        code: "invalid_params",
        message: "Missing required numeric parameter: externalTabId",
        nothingSent: true,
      });
    }
    if (!deps.hasDebugger) throw deps.unsupportedDebuggerError("preview.start");
    return { handled: true, result: await deps.startPassivePreview(raw) };
  }
  if (req.op === "preview.stop") {
    const raw = payload["externalTabId"] ?? payload["tabId"];
    const tabId = typeof raw === "number" && Number.isFinite(raw) ? raw : undefined;
    await deps.stopPassivePreview(tabId);
    return { handled: true, result: { stopped: true } };
  }
  if (req.op === "preview.follow_active") {
    const enabled = payload["enabled"] === true;
    if (enabled && !deps.hasDebugger) throw deps.unsupportedDebuggerError("preview.follow_active");
    if (deps.setPreviewFollowActive) {
      return { handled: true, result: await deps.setPreviewFollowActive(enabled) };
    }
    await deps.setFollowActiveFallback(enabled);
    return { handled: true, result: { enabled } };
  }
  return { handled: false };
}
