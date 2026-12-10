import * as NodeCrypto from "node:crypto";
import { discoverBrowserExecutable, type BrowserDiscoveryOptions, type BrowserDiscoveryResult, type BrowserExecutableSource } from "./browserDiscovery.ts";
import { startEgressPolicyProxy, type EgressPolicyProxy } from "./egressPolicy.ts";
import { isSandboxDisabled, launchArgsForPlatform } from "./launchPolicy.ts";
import { cleanupAllUploadStaging, cleanupTabUploadStaging, sweepOrphanUploadStaging } from "./uploadSecurity.ts";
export { isSandboxDisabled, launchArgsForPlatform };
import {
  redactText,
  redactUrl,
  type AgentTabRef,
  type AgentTabSummary,
  type ScreenTabOutcome,
} from "./observation.ts";
import {
  playwrightBrowserLauncher,
  type BrowserContextLike,
  type BrowserLauncher,
  type BrowserLike,
  type PageLike,
} from "./pageAdapter.ts";
import { runPageNavWithAbort } from "./abortUtils.ts";
import { fenceReply } from "./deliverySession.ts";
import { isHumanTakeoverActive } from "./liveControl.ts";
import { ThreadReceiptLedger } from "./receiptLedger.ts";
import { TabGuardStore } from "./tabGuards.ts";
import {
  buildManagedTabSummary,
  createLiveTabHandle,
  selectOwnedManagedTab,
  wireManagedTabPageEvents,
  type ManagedTabRecord as ManagedTab,
} from "./tabHandle.ts";
import { managedPopupTabId, popupRootTabId, resolveOpenerTabId } from "./tabPopups.ts";
import { EFFECTING_OPS, KNOWN_OPS, dispatchedOk, executeTabOp, fitsValueBudget, isAllowedNavigationUrl, refused, type LiveTabHandle } from "./tabActions.ts";
import { filterQueryReply, openProfileOf } from "./tabExtraActions.ts";
export const DEFAULT_MAX_TABS_PER_THREAD = 8;
export const DEFAULT_MAX_TABS_TOTAL = 32;
export const DEFAULT_IDLE_TIMEOUT_MS = 5 * 60 * 1000;
const DEFAULT_BUDGET_MS = 30_000;
const DEFAULT_VIEWPORT = { width: 1440, height: 900 } as const;
const MAX_CLOSED_TABS = 4096;
const EPOCH_PREFIX_RE = /^([0-9a-f]{32})\./;
class BrowserLaunchError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "BrowserLaunchError";
  }
}
export interface TabManagerOptions {
  readonly executablePath?: string;
  readonly maxTabsPerThread?: number;
  readonly maxTabsTotal?: number;
  readonly idleTimeoutMs?: number;
  readonly maxKeptTtlMs?: number;
  readonly sweepIntervalMs?: number;
  readonly allowedUploadRoots?: ReadonlyArray<string>;
  readonly allowLoopbackEgress?: boolean;
  readonly sandboxEnv?: Readonly<Record<string, string | undefined>>;
  readonly egressProxyFactory?: () => Promise<EgressPolicyProxy>;
  readonly discoveryOptions?: BrowserDiscoveryOptions;
  readonly browserLauncher?: BrowserLauncher;
  readonly wallNow?: () => number;
  readonly monotonicNow?: () => number;
  readonly platform?: NodeJS.Platform;
  readonly epoch?: string;
}
export interface TabRequestEnvelope {
  readonly id: string;
  readonly threadKey: string;
  readonly budgetMs?: number;
  readonly deadlineAtMs?: number;
  readonly allowedUploadRoots?: ReadonlyArray<string>;
  readonly signal?: AbortSignal;
  readonly request: Readonly<Record<string, unknown>>;
}
export interface TabRequestResult {
  readonly outcome: ScreenTabOutcome;
  readonly detail?: { readonly message: string; readonly installHint?: string };
}
export interface ProbeStatus {
  readonly available: boolean;
  readonly executablePath?: string;
  readonly source?: BrowserExecutableSource;
  readonly errorCode?: "browser_not_installed";
  readonly message?: string;
  readonly installHint?: string;
  readonly openTabs: number;
  readonly browserRunning: boolean;
}
function isAgentTabRef(value: unknown): value is AgentTabRef {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const obj = value as Record<string, unknown>;
  return (
    typeof obj["threadId"] === "string" &&
    obj["threadId"].length > 0 &&
    typeof obj["tabId"] === "string" &&
    obj["tabId"].length > 0 &&
    typeof obj["generation"] === "number" &&
    Number.isSafeInteger(obj["generation"]) &&
    obj["generation"] >= 1
  );
}
function stableFingerprint(threadKey: string, op: string, request: Readonly<Record<string, unknown>>): string {
  const hash = NodeCrypto.createHash("sha256");
  hash.update(threadKey);
  hash.update("\0");
  hash.update(op);
  hash.update("\0");
  hash.update(JSON.stringify(request));
  return hash.digest("hex");
}
function defaultMonotonicNow(): number {
  return Math.floor(performance.now());
}
/**
 * Manages lazy headless Chromium lifecycle, per-thread isolated BrowserContexts,
 * tab caps, idle reaping, crash recovery, deadlines, and requestId receipt idempotency.
 */
export class TabManager {
  readonly epoch: string;
  private executablePath: string | undefined;
  private chromeHeadlessShellDir: string | undefined;
  private maxTabsPerThread: number;
  private maxTabsTotal: number;
  private idleTimeoutMs: number;
  private maxKeptTtlMs: number;
  private readonly sweepIntervalOverride: number | undefined;
  private allowedUploadRoots: ReadonlyArray<string>;
  private readonly allowLoopbackEgress: boolean;
  private readonly sandboxEnv: Readonly<Record<string, string | undefined>>;
  private readonly egressProxyFactory: (() => Promise<EgressPolicyProxy>) | undefined;
  private readonly discoveryOptions: BrowserDiscoveryOptions | undefined;
  private readonly browserLauncher: BrowserLauncher;
  private readonly wallNow: () => number;
  private readonly monotonicNow: () => number;
  private readonly platform: NodeJS.Platform;
  private egressProxy: EgressPolicyProxy | null = null;
  private browser: BrowserLike | null = null;
  private browserLaunchPromise: Promise<BrowserLike> | null = null;
  private browserShutdownPromise: Promise<void> | null = null;
  private readonly contexts = new Map<string, BrowserContextLike>();
  private readonly pendingContexts = new Map<string, Promise<BrowserContextLike>>();
  private readonly tabs = new Map<string, ManagedTab>();
  private readonly guards = new TabGuardStore();
  private readonly closedTabs = new Map<string, { readonly threadKey: string; readonly generation: number }>();
  private readonly receiptLedger = new ThreadReceiptLedger();
  private readonly activeRequests = new Map<
    string,
    Set<{ readonly threadKey: string; readonly controller: AbortController }>
  >();
  private pendingOpensTotal = 0;
  private readonly pendingOpensByThread = new Map<string, number>();
  private nextTabSeq = 1;
  private readonly popupSeqByOpener = new Map<string, number>();
  private sweepTimer: ReturnType<typeof setInterval> | null = null;
  private disposed = false;
  constructor(options?: TabManagerOptions) {
    void sweepOrphanUploadStaging().catch(() => undefined);
    this.epoch = options?.epoch ?? NodeCrypto.randomBytes(16).toString("hex");
    this.executablePath = options?.executablePath;
    this.maxTabsPerThread = options?.maxTabsPerThread ?? DEFAULT_MAX_TABS_PER_THREAD;
    this.maxTabsTotal = options?.maxTabsTotal ?? DEFAULT_MAX_TABS_TOTAL;
    this.idleTimeoutMs = options?.idleTimeoutMs ?? DEFAULT_IDLE_TIMEOUT_MS;
    this.maxKeptTtlMs = options?.maxKeptTtlMs ?? 60 * 60_000;
    this.sweepIntervalOverride = options?.sweepIntervalMs;
    this.allowedUploadRoots = options?.allowedUploadRoots ? [...options.allowedUploadRoots] : [];
    this.allowLoopbackEgress = options?.allowLoopbackEgress ?? true;
    this.sandboxEnv = options?.sandboxEnv ?? process.env;
    this.egressProxyFactory = options?.egressProxyFactory;
    this.discoveryOptions = options?.discoveryOptions;
    this.browserLauncher = options?.browserLauncher ?? playwrightBrowserLauncher;
    this.wallNow = options?.wallNow ?? Date.now;
    this.monotonicNow = options?.monotonicNow ?? defaultMonotonicNow;
    this.platform = options?.platform ?? process.platform;
    this.scheduleSweep();
  }
  private scheduleSweep(): void {
    if (this.sweepTimer) clearInterval(this.sweepTimer);
    this.sweepTimer = null;
    if (this.disposed) return;
    const intervalMs = this.sweepIntervalOverride ?? Math.min(60_000, Math.max(1000, Math.floor(Math.min(this.idleTimeoutMs, this.maxKeptTtlMs) / 4)));
    if (intervalMs > 0) {
      this.sweepTimer = setInterval(() => {
        void this.sweepIdle();
      }, intervalMs);
      this.sweepTimer.unref();
    }
  }
  /** Applies runtime limits from `initialize` without launching Chromium. */
  configure(options: { readonly executablePath?: string; readonly chromeHeadlessShellDir?: string; readonly maxTabsPerThread?: number; readonly maxTabsTotal?: number; readonly idleTimeoutMs?: number; readonly maxKeptTtlMs?: number; readonly allowedUploadRoots?: ReadonlyArray<string> }): void {
    if (options.executablePath !== undefined) this.executablePath = options.executablePath;
    if (options.chromeHeadlessShellDir !== undefined) this.chromeHeadlessShellDir = options.chromeHeadlessShellDir;
    if (options.maxTabsPerThread !== undefined) this.maxTabsPerThread = options.maxTabsPerThread;
    if (options.maxTabsTotal !== undefined) this.maxTabsTotal = options.maxTabsTotal;
    if (options.idleTimeoutMs !== undefined) this.idleTimeoutMs = options.idleTimeoutMs;
    if (options.maxKeptTtlMs !== undefined) this.maxKeptTtlMs = options.maxKeptTtlMs;
    if (options.idleTimeoutMs !== undefined || options.maxKeptTtlMs !== undefined) this.scheduleSweep();
    if (options.allowedUploadRoots !== undefined) this.allowedUploadRoots = [...options.allowedUploadRoots];
  }
  /** Discovers browser availability without launching Chromium. */
  discoverBrowser(overrideExecutablePath?: string): BrowserDiscoveryResult {
    const chosen = overrideExecutablePath ?? this.executablePath;
    return discoverBrowserExecutable({ ...(this.discoveryOptions ?? {}), ...(this.chromeHeadlessShellDir !== undefined ? { chromeHeadlessShellDir: this.chromeHeadlessShellDir } : {}), ...(chosen !== undefined ? { executablePath: chosen } : {}) });
  }
  /** Reports browser discovery status and live tab counts without launching Chromium. */
  probe(overrideExecutablePath?: string): ProbeStatus {
    const discovery = this.discoverBrowser(overrideExecutablePath);
    const openTabs = this.tabs.size;
    const browserRunning = this.browser !== null && this.browser.isConnected();
    if (discovery.available) {
      return {
        available: true,
        executablePath: discovery.executablePath,
        source: discovery.source,
        openTabs,
        browserRunning,
      };
    }
    return {
      available: false,
      errorCode: discovery.errorCode,
      message: discovery.message,
      installHint: discovery.installHint,
      openTabs,
      browserRunning,
    };
  }
  get openTabCount(): number {
    return this.tabs.size;
  }
  get isBrowserRunning(): boolean {
    return this.browser !== null && this.browser.isConnected();
  }
  /** Reaps tabs idle for at least `idleTimeoutMs` (excluding `kept` tabs) and shuts down Chromium when 0 tabs remain. */
  async sweepIdle(nowMs: number = this.wallNow()): Promise<{ readonly closedTabs: number; readonly browserClosed: boolean }> {
    let closedTabs = 0;
    for (const tab of this.tabs.values()) {
      await this.enqueueTabOp(tab, async () => {
        if (this.tabs.get(tab.tabId) !== tab || (tab.kept ? nowMs - tab.keptAt < this.maxKeptTtlMs : nowMs - tab.lastUsedAt < this.idleTimeoutMs)) return;
        await this.closeTabInternal(tab);
        closedTabs += 1;
      });
    }
    let browserClosed = false;
    if (this.tabs.size === 0 && this.pendingOpensTotal === 0 && this.browser !== null) {
      await this.shutdownBrowser();
      browserClosed = true;
    }
    return { closedTabs, browserClosed };
  }
  /** Closes all tabs, contexts, timers, and the Chromium browser process cleanly. */
  async shutdown(): Promise<void> {
    this.disposed = true;
    if (this.sweepTimer !== null) {
      clearInterval(this.sweepTimer);
      this.sweepTimer = null;
    }
    await this.closeTabsWhere(() => true);
    for (const ctx of this.contexts.values()) {
      await ctx.close().catch(() => undefined);
    }
    this.contexts.clear();
    this.pendingContexts.clear();
    cleanupAllUploadStaging();
    await this.shutdownBrowser();
  }
  /** Closes the tabs whose page URL matches (shutdown; Track 6A-2 browser policy changes); returns how many. */
  async closeTabsWhere(match: (url: string) => boolean): Promise<number> {
    const doomed = [...this.tabs.values()].filter((tab) => match(tab.page.url() || tab.lastUrl));
    for (const tab of doomed) await this.closeTabInternal(tab);
    return doomed.length;
  }
  /** Cancels active in-flight tab requests by requestId, optionally scoped to one threadKey. */
  cancelRequest(requestId: string, threadKey?: string): boolean {
    const entries = this.activeRequests.get(requestId);
    if (!entries || entries.size === 0) return false;
    let cancelled = false;
    for (const entry of entries) {
      if (threadKey !== undefined && entry.threadKey !== threadKey) continue;
      if (!entry.controller.signal.aborted) {
        entry.controller.abort();
        cancelled = true;
      }
    }
    return cancelled;
  }
  /** Handles one `ScreenTabRequest` envelope with deadline, ownership, cap, and ledger enforcement. */
  async handleTabRequest(envelope: TabRequestEnvelope): Promise<TabRequestResult> {
    if (this.disposed) {
      return { outcome: refused("disconnected") };
    }
    const arrived = this.monotonicNow();
    const { id: requestId, threadKey, request, signal: externalSignal } = envelope;
    const op = request["op"];
    if (typeof op !== "string" || !KNOWN_OPS.has(op)) {
      return { outcome: refused("unsupported_op") };
    }
    if (op === "receipt") {
      return { outcome: this.lookupReceipt(threadKey, request["requestId"]) };
    }
    const internalController = new AbortController();
    const onExternalAbort = (): void => {
      internalController.abort();
    };
    if (externalSignal) {
      if (externalSignal.aborted) {
        internalController.abort();
      } else {
        externalSignal.addEventListener("abort", onExternalAbort, { once: true });
      }
    }
    const activeEntry = { threadKey, controller: internalController };
    let activeSet = this.activeRequests.get(requestId);
    if (!activeSet) {
      activeSet = new Set();
      this.activeRequests.set(requestId, activeSet);
    }
    activeSet.add(activeEntry);
    try {
      const signal = internalController.signal;
      const deadline = this.computeDeadline(arrived, envelope.budgetMs, envelope.deadlineAtMs);
      if (this.receiptLedger.hasExpired(threadKey, requestId)) {
        return { outcome: refused("expired") };
      }
      if (signal.aborted || this.monotonicNow() >= deadline) {
        this.receiptLedger.rememberExpired(threadKey, requestId);
        return { outcome: refused("expired") };
      }
      const effecting = EFFECTING_OPS.has(op);
      if (effecting) {
        const epochCheck = this.checkRequestEpoch(requestId);
        if (epochCheck !== null) return { outcome: epochCheck };
        const fingerprint = stableFingerprint(threadKey, op, request);
        const existing = this.receiptLedger.getRecorded(threadKey, requestId);
        if (existing !== undefined) {
          if (existing.fingerprint !== fingerprint) {
            return { outcome: refused("request_id_reused") };
          }
          return { outcome: existing.outcome };
        }
        const inFlightFp = this.receiptLedger.getInFlight(threadKey, requestId);
        if (inFlightFp !== undefined) {
          return {
            outcome: inFlightFp === fingerprint ? { kind: "unknown", reason: "lost_channel" } : refused("request_id_reused"),
          };
        }
        this.receiptLedger.markInFlight(threadKey, requestId, fingerprint);
        try {
          const result = await this.dispatchOperation(
            op,
            requestId,
            threadKey,
            request,
            deadline,
            signal,
            envelope.allowedUploadRoots,
          );
          this.receiptLedger.clearInFlight(threadKey, requestId);
          if (result.outcome.kind === "refused" && result.outcome.reason === "expired") {
            this.receiptLedger.rememberExpired(threadKey, requestId);
          }
          this.receiptLedger.record(threadKey, requestId, fingerprint, result.outcome);
          return result;
        } catch {
          this.receiptLedger.clearInFlight(threadKey, requestId);
          const outcome: ScreenTabOutcome = { kind: "unknown", reason: "lost_channel" };
          this.receiptLedger.record(threadKey, requestId, fingerprint, outcome);
          return { outcome };
        }
      }
      try {
        const result = await this.dispatchOperation(
          op,
          requestId,
          threadKey,
          request,
          deadline,
          signal,
          envelope.allowedUploadRoots,
        );
        if (result.outcome.kind === "refused" && result.outcome.reason === "expired") {
          this.receiptLedger.rememberExpired(threadKey, requestId);
        }
        return result;
      } catch {
        return { outcome: signal.aborted ? refused("expired") : refused("unavailable") };
      }
    } finally {
      if (externalSignal) {
        externalSignal.removeEventListener("abort", onExternalAbort);
      }
      activeSet.delete(activeEntry);
      if (activeSet.size === 0 && this.activeRequests.get(requestId) === activeSet) {
        this.activeRequests.delete(requestId);
      }
    }
  }
  private computeDeadline(arrived: number, budgetMs?: number, deadlineAtMs?: number): number {
    const hasBudget = typeof budgetMs === "number" && Number.isFinite(budgetMs);
    const hasAt = typeof deadlineAtMs === "number" && Number.isFinite(deadlineAtMs);
    if (!hasBudget && !hasAt) {
      return arrived + DEFAULT_BUDGET_MS;
    }
    const safeBudget = hasBudget ? Math.max(0, budgetMs) : DEFAULT_BUDGET_MS;
    if (!hasAt) {
      return arrived + safeBudget;
    }
    const wallLeft = deadlineAtMs - this.wallNow();
    if (!hasBudget) {
      return arrived + Math.max(0, wallLeft);
    }
    const left = wallLeft > safeBudget + 50 ? 0 : Math.min(safeBudget, Math.max(0, wallLeft));
    return arrived + Math.max(0, left);
  }
  private checkRequestEpoch(requestId: string): ScreenTabOutcome | null {
    const match = EPOCH_PREFIX_RE.exec(requestId);
    const prefix = match?.[1];
    if (prefix !== undefined && prefix !== this.epoch) {
      return { kind: "unknown", reason: "epoch_changed" };
    }
    return null;
  }
  private lookupReceipt(threadKey: string, rawRequestId: unknown): ScreenTabOutcome {
    if (typeof rawRequestId !== "string" || rawRequestId.length === 0) {
      return refused("params_not_allowed");
    }
    const epochCheck = this.checkRequestEpoch(rawRequestId);
    if (epochCheck !== null) return epochCheck;
    return this.receiptLedger.lookupReceipt(threadKey, rawRequestId);
  }
  private rememberClosedTab(tabId: string, threadKey: string, generation: number): void {
    this.closedTabs.set(tabId, { threadKey, generation });
    if (this.closedTabs.size > MAX_CLOSED_TABS) {
      const oldest = this.closedTabs.keys().next().value;
      if (oldest !== undefined) this.closedTabs.delete(oldest);
    }
  }
  private enqueueTabOp<T>(
    tab: ManagedTab,
    fn: () => Promise<T>,
    abortFallback?: { readonly signal: AbortSignal; readonly value: T },
  ): Promise<T> {
    if (!abortFallback) {
      const run = tab.opChain.then(fn, fn);
      tab.opChain = run.then(
        () => undefined,
        () => undefined,
      );
      return run;
    }
    const { signal, value: abortedValue } = abortFallback;
    if (signal.aborted) {
      return Promise.resolve(abortedValue);
    }
    let started = false;
    let onAbort: (() => void) | undefined;
    const run = tab.opChain.then(async () => {
      if (signal.aborted) {
        return abortedValue;
      }
      started = true;
      if (onAbort) {
        signal.removeEventListener("abort", onAbort);
        onAbort = undefined;
      }
      return fn();
    });
    tab.opChain = run.then(
      () => undefined,
      () => undefined,
    );
    return new Promise<T>((resolve, reject) => {
      let settled = false;
      onAbort = () => {
        if (settled || started) return;
        settled = true;
        resolve(abortedValue);
      };
      if (signal.aborted) {
        onAbort();
        return;
      }
      signal.addEventListener("abort", onAbort, { once: true });
      run.then(
        (val) => {
          if (onAbort) {
            signal.removeEventListener("abort", onAbort);
            onAbort = undefined;
          }
          if (!settled) {
            settled = true;
            resolve(val);
          }
        },
        (err) => {
          if (onAbort) {
            signal.removeEventListener("abort", onAbort);
            onAbort = undefined;
          }
          if (!settled) {
            settled = true;
            reject(err);
          }
        },
      );
    });
  }
  private async dispatchOperation(
    op: string,
    requestId: string,
    threadKey: string,
    request: Readonly<Record<string, unknown>>,
    deadline: number,
    signal: AbortSignal,
    requestUploadRoots?: ReadonlyArray<string>,
  ): Promise<TabRequestResult> {
    const result = await this.dispatchOperationUnfenced(op, requestId, threadKey, request, deadline, signal, requestUploadRoots);
    // Every reply passes the thread's delivery fence before it is recorded or sent (deliverySession.ts).
    // An observe query's name/text part runs after the fence on the delivered values (tabExtraActions.ts).
    const outcome = filterQueryReply(op, request, fenceReply(op, EFFECTING_OPS.has(op), result.outcome, (texts) => this.guards.admitDelivery(threadKey, texts)));
    return { ...result, outcome };
  }
  private async dispatchOperationUnfenced(
    op: string,
    requestId: string,
    threadKey: string,
    request: Readonly<Record<string, unknown>>,
    deadline: number,
    signal: AbortSignal,
    requestUploadRoots?: ReadonlyArray<string>,
  ): Promise<TabRequestResult> {
    if (signal.aborted) return { outcome: refused("expired") };
    if (op === "open" || op === "open_with_profile") return this.handleOpen(requestId, threadKey, request, deadline, signal);
    if (op === "list_tabs") return { outcome: await this.handleListTabs(threadKey) };
    if (op === "select_tab") return { outcome: await this.handleSelectTab(threadKey, request) };
    const rawRef = request["tabRef"];
    if (!isAgentTabRef(rawRef)) {
      return { outcome: refused("params_not_allowed") };
    }
    const resolved = this.resolveTab(threadKey, rawRef);
    if ("kind" in resolved) {
      return { outcome: resolved };
    }
    return this.enqueueTabOp(
      resolved,
      async () => {
        if (this.disposed) {
          return { outcome: refused("disconnected") };
        }
        if (resolved.closed || resolved.page.isClosed()) {
          return { outcome: refused("tab_closed") };
        }
        if (signal.aborted || this.monotonicNow() >= deadline) {
          return { outcome: refused("expired") };
        }
        if (op === "close") {
          if (isHumanTakeoverActive(resolved.page)) return { outcome: refused("user_in_control") };
          await this.closeTabInternal(resolved);
          return { outcome: dispatchedOk(requestId, { _verification: { verdict: "confirmed", evidence: ["observed:tab_closed"] } }) };
        }
        const handle = this.toLiveTabHandle(resolved);
        const outcome = await executeTabOp({
          tab: handle,
          op,
          requestId,
          request,
          deadline,
          monotonicNow: this.monotonicNow,
          allowedUploadRoots: requestUploadRoots ?? this.allowedUploadRoots,
          allowLoopbackEgress: this.allowLoopbackEgress,
          signal,
        });
        resolved.lastUsedAt = this.wallNow();
        return { outcome };
      },
      { signal, value: { outcome: refused("expired") } },
    );
  }
  private resolveTab(threadKey: string, ref: AgentTabRef): ManagedTab | ScreenTabOutcome {
    if (ref.threadId !== threadKey) {
      return refused("not_owner");
    }
    const tab = this.tabs.get(ref.tabId);
    if (!tab) {
      const closed = this.closedTabs.get(ref.tabId);
      if (closed && closed.threadKey !== threadKey) {
        return refused("not_owner");
      }
      return refused("tab_closed");
    }
    if (tab.threadKey !== threadKey) {
      return refused("not_owner");
    }
    if (tab.closed || tab.page.isClosed()) {
      return refused("tab_closed");
    }
    if (tab.generation !== ref.generation) {
      return refused("stale_generation");
    }
    return tab;
  }
  private countTabsForThread(threadKey: string): number {
    let count = 0;
    for (const tab of this.tabs.values()) {
      if (tab.threadKey === threadKey && !tab.closed) count += 1;
    }
    return count;
  }
  private reserveOpenSlot(threadKey: string): boolean {
    const total = this.tabs.size + this.pendingOpensTotal;
    const perThread = this.countTabsForThread(threadKey) + (this.pendingOpensByThread.get(threadKey) ?? 0);
    if (total >= this.maxTabsTotal || perThread >= this.maxTabsPerThread) {
      return false;
    }
    this.pendingOpensTotal += 1;
    this.pendingOpensByThread.set(threadKey, (this.pendingOpensByThread.get(threadKey) ?? 0) + 1);
    return true;
  }
  private releaseOpenSlot(threadKey: string): void {
    this.pendingOpensTotal = Math.max(0, this.pendingOpensTotal - 1);
    const current = this.pendingOpensByThread.get(threadKey) ?? 0;
    if (current <= 1) {
      this.pendingOpensByThread.delete(threadKey);
    } else {
      this.pendingOpensByThread.set(threadKey, current - 1);
    }
  }
  private async ensureBrowser(timeoutMs: number): Promise<
    { readonly ok: true; readonly browser: BrowserLike } | { readonly ok: false; readonly discovery: Extract<BrowserDiscoveryResult, { available: false }> }
  > {
    if (this.browserShutdownPromise) await this.browserShutdownPromise;
    if (this.disposed) throw new BrowserLaunchError("disposed");
    if (this.browser !== null && this.browser.isConnected()) {
      return { ok: true, browser: this.browser };
    }
    const discovery = this.discoverBrowser();
    if (!discovery.available) {
      return { ok: false, discovery };
    }
    if (this.browserLaunchPromise === null) {
      const boundedTimeout = Math.max(100, timeoutMs);
      const chromiumSandbox = !isSandboxDisabled(this.sandboxEnv);
      this.browserLaunchPromise = (async () => {
        if (this.egressProxy === null) {
          this.egressProxy = this.egressProxyFactory
            ? await this.egressProxyFactory()
            : await startEgressPolicyProxy({ allowLoopback: false });
        }
        const args = launchArgsForPlatform(this.platform, { proxyUrl: this.egressProxy.proxyUrl });
        let launched: BrowserLike;
        try {
          launched = await this.browserLauncher({ executablePath: discovery.executablePath, args, chromiumSandbox, timeoutMs: boundedTimeout });
        } catch (err) {
          const proxy = this.egressProxy; this.egressProxy = null;
          await proxy?.close().catch(() => undefined);
          throw err;
        }
        if (this.disposed) {
          await launched.close().catch(() => undefined);
          const proxy = this.egressProxy; this.egressProxy = null;
          await proxy?.close().catch(() => undefined);
          throw new Error("disposed");
        }
        this.browser = launched;
        launched.onDisconnected(() => {
          if (this.browser === launched) {
            this.handleBrowserDisconnected();
          }
        });
        return launched;
      })().finally(() => {
        this.browserLaunchPromise = null;
      });
    }
    try {
      const browser = await this.browserLaunchPromise;
      return { ok: true, browser };
    } catch (err) {
      throw err instanceof BrowserLaunchError
        ? err
        : new BrowserLaunchError(err instanceof Error ? err.message : String(err));
    }
  }
  private handleBrowserDisconnected(): void {
    this.browser = null;
    const proxy = this.egressProxy; this.egressProxy = null;
    if (proxy) void proxy.close().catch(() => undefined);
    for (const tab of this.tabs.values()) {
      tab.closed = true;
      tab.pendingDialog = null;
      this.rememberClosedTab(tab.tabId, tab.threadKey, tab.generation);
    }
    this.tabs.clear();
    this.contexts.clear();
    this.pendingContexts.clear();
    this.receiptLedger.retireAllContexts();
    this.guards.clearAll();
    cleanupAllUploadStaging();
  }
  private async ensureContext(browser: BrowserLike, threadKey: string): Promise<BrowserContextLike> {
    const existing = this.contexts.get(threadKey);
    if (existing) return existing;
    const pending = this.pendingContexts.get(threadKey);
    if (pending) return pending;
    const creating = browser
      .newContext({ viewport: { ...DEFAULT_VIEWPORT }, allowLoopbackEgress: this.allowLoopbackEgress })
      .then((created) => {
        if (this.disposed || this.browser !== browser) {
          void created.close().catch(() => undefined);
          throw new Error("browser_disconnected");
        }
        this.contexts.set(threadKey, created);
        this.receiptLedger.markThreadActive(threadKey);
        created.onPopup?.((popupPage, openerPage) => this.registerPopupPage(threadKey, popupPage, openerPage));
        return created;
      })
      .finally(() => {
        if (this.pendingContexts.get(threadKey) === creating) {
          this.pendingContexts.delete(threadKey);
        }
      });
    this.pendingContexts.set(threadKey, creating);
    return creating;
  }
  private async newEphemeralContext(browser: BrowserLike, threadKey: string): Promise<BrowserContextLike> {
    const created = await browser.newContext({ viewport: { ...DEFAULT_VIEWPORT }, allowLoopbackEgress: this.allowLoopbackEgress });
    if (this.disposed || this.browser !== browser) { await created.close().catch(() => undefined); throw new Error("browser_disconnected"); }
    this.receiptLedger.markThreadActive(threadKey);
    created.onPopup?.((popupPage, openerPage) => this.registerPopupPage(threadKey, popupPage, openerPage, created));
    return created;
  }
  private async handleOpen(
    requestId: string,
    threadKey: string,
    request: Readonly<Record<string, unknown>>,
    deadline: number,
    signal: AbortSignal,
  ): Promise<TabRequestResult> {
    if (this.disposed) return { outcome: refused("disconnected") };
    const isExpired = (): boolean => signal.aborted || this.monotonicNow() >= deadline;
    const url = request["url"];
    if (typeof url !== "string" || !isAllowedNavigationUrl(url, { allowLoopback: this.allowLoopbackEgress })) {
      return { outcome: refused("params_not_allowed") };
    }
    const profile = openProfileOf(request);
    if (typeof profile === "object") return { outcome: profile };
    if (isExpired()) {
      return { outcome: refused("expired") };
    }
    if (!this.reserveOpenSlot(threadKey)) {
      return { outcome: refused("tab_limit") };
    }
    let slotReserved = true;
    const releaseSlot = (): void => {
      if (slotReserved) {
        slotReserved = false;
        this.releaseOpenSlot(threadKey);
      }
    };
    let tabCreated = false;
    let tab: ManagedTab;
    let ephemeral: BrowserContextLike | undefined;
    try {
      if (isExpired()) {
        return { outcome: refused("expired") };
      }
      let ensured: Awaited<ReturnType<TabManager["ensureBrowser"]>>;
      try {
        ensured = await this.ensureBrowser(Math.max(100, deadline - this.monotonicNow()));
      } catch (err) {
        if (err instanceof BrowserLaunchError) {
          return { outcome: refused("unavailable") };
        }
        throw err;
      }
      if (!ensured.ok) {
        return {
          outcome: refused("browser_not_installed"),
          detail: {
            message: ensured.discovery.message,
            installHint: ensured.discovery.installHint,
          },
        };
      }
      if (isExpired()) {
        return { outcome: refused("expired") };
      }
      // An incognito tab gets its own context: no cookie or storage is shared, and it closes with the tab.
      const context = profile === "incognito" ? (ephemeral = await this.newEphemeralContext(ensured.browser, threadKey)) : await this.ensureContext(ensured.browser, threadKey);
      if (isExpired()) {
        return { outcome: refused("expired") };
      }
      const page = await context.newPage();
      if (this.disposed || this.browser !== ensured.browser) {
        await page.close().catch(() => undefined); await context.close().catch(() => undefined);
        return { outcome: refused("disconnected") };
      }
      if (isExpired()) {
        await page.close().catch(() => undefined);
        return { outcome: refused("expired") };
      }
      const tabId = `tab-${this.epoch.slice(0, 8)}-${this.nextTabSeq}`;
      this.nextTabSeq += 1;
      tab = {
        tabId, threadKey, generation: 1, page, surfaceGeneration: 1, navPhase: "loading",
        lastUrl: url, lastTitle: "", history: [url], historyIndex: 0, navigatingByHelper: true,
        kept: false, keptAt: 0, keptReason: undefined, pendingDialog: null,
        logs: [], nextLogSeq: 1, droppedLogs: 0, lastUsedAt: this.wallNow(), closed: false, opChain: Promise.resolve(),
        ...(ephemeral ? { ephemeralContext: ephemeral } : {}),
      };
      this.wirePageEvents(tab);
      this.tabs.set(tabId, tab);
      this.guards.registerTab(tabId, threadKey);
      tabCreated = true;
      releaseSlot();
    } finally {
      releaseSlot();
      if (!tabCreated) {
        await ephemeral?.close().catch(() => undefined);
        await this.closeEmptyContext(threadKey);
      }
    }
    if (isExpired()) {
      tab.navigatingByHelper = false;
      await this.closeTabInternal(tab);
      return { outcome: refused("expired") };
    }
    try {
      const remaining = Math.max(100, deadline - this.monotonicNow());
      if (url.toLowerCase() !== "about:blank") {
        await runPageNavWithAbort(tab.page, () => tab.page.goto(url, remaining, signal), signal);
      }
      if (signal.aborted) {
        tab.navigatingByHelper = false;
        await this.closeTabInternal(tab);
        return { outcome: { kind: "unknown", reason: "lost_channel" } };
      }
      const finalUrl = tab.page.url() || url;
      const title = await tab.page.title().catch(() => "");
      if (this.disposed || tab.closed) {
        await this.closeTabInternal(tab);
        return { outcome: refused("disconnected") };
      }
      if (signal.aborted) {
        tab.navigatingByHelper = false;
        await this.closeTabInternal(tab);
        return { outcome: { kind: "unknown", reason: "lost_channel" } };
      }
      tab.lastUrl = finalUrl;
      tab.lastTitle = title;
      tab.history = [finalUrl];
      tab.historyIndex = 0;
      tab.navPhase = "loaded";
      tab.navigatingByHelper = false;
      tab.lastUsedAt = this.wallNow();
      const tabRef: AgentTabRef = {
        threadId: threadKey,
        tabId: tab.tabId,
        generation: tab.generation,
      };
      return {
        outcome: {
          kind: "ok",
          tabRef,
          value: {
            url: redactUrl(finalUrl),
            title: redactText(title),
            _verification: { verdict: "confirmed", evidence: ["observed:tab_opened"] },
          },
          receipt: { kind: "dispatched", requestId },
        },
      };
    } catch {
      tab.navigatingByHelper = false;
      await this.closeTabInternal(tab);
      return { outcome: { kind: "unknown", reason: "lost_channel" } };
    }
  }
  private wirePageEvents(tab: ManagedTab): void {
    wireManagedTabPageEvents({
      tab,
      wallNow: this.wallNow,
      guards: this.guards,
      onPageClosed: (closedTab) => {
        void this.closeTabInternal(closedTab).then(() => {
          if (this.tabs.size === 0 && this.pendingOpensTotal === 0) return this.shutdownBrowser();
        });
      },
    });
  }
  private async closeTabInternal(tab: ManagedTab): Promise<void> {
    if (tab.closed) return;
    tab.closed = true;
    cleanupTabUploadStaging(tab.tabId);
    this.tabs.delete(tab.tabId);
    this.guards.deleteTab(tab.tabId);
    this.rememberClosedTab(tab.tabId, tab.threadKey, tab.generation);
    const dialog = tab.pendingDialog;
    tab.pendingDialog = null;
    if (dialog) {
      await dialog.dismiss().catch(() => undefined);
    }
    await tab.page.close().catch(() => undefined);
    // An incognito context closes with its last page (the tab or a popup it opened).
    const ephemeral = tab.ephemeralContext;
    if (ephemeral && ![...this.tabs.values()].some((other) => other.ephemeralContext === ephemeral)) await ephemeral.close().catch(() => undefined);
    await this.closeEmptyContext(tab.threadKey);
  }
  private async closeEmptyContext(threadKey: string): Promise<void> {
    if (this.countTabsForThread(threadKey) === 0 && (this.pendingOpensByThread.get(threadKey) ?? 0) === 0) {
      const ctx = this.contexts.get(threadKey);
      if (ctx) {
        this.contexts.delete(threadKey);
        await ctx.close().catch(() => undefined);
      }
      if (!this.contexts.has(threadKey) && !this.pendingContexts.has(threadKey)) {
        this.receiptLedger.retireContext(threadKey); this.guards.clearThread(threadKey);
      }
    }
  }
  private shutdownBrowser(): Promise<void> {
    if (this.browserShutdownPromise) return this.browserShutdownPromise;
    const closing = this.closeBrowserResources();
    this.browserShutdownPromise = closing.finally(() => { this.browserShutdownPromise = null; });
    return this.browserShutdownPromise;
  }
  private async closeBrowserResources(): Promise<void> {
    const active = this.browser;
    const proxy = this.egressProxy;
    this.browser = null;
    this.egressProxy = null;
    this.contexts.clear();
    this.pendingContexts.clear();
    this.receiptLedger.retireAllContexts();
    this.guards.clearAll();
    cleanupAllUploadStaging();
    if (active) {
      await active.close().catch(() => undefined);
    }
    if (proxy) {
      await proxy.close().catch(() => undefined);
    }
  }
  private buildSummary(tab: ManagedTab): Promise<AgentTabSummary> {
    return buildManagedTabSummary(tab, this.guards);
  }
  private async handleListTabs(threadKey: string): Promise<ScreenTabOutcome> {
    const summaries: AgentTabSummary[] = [];
    for (const tab of this.tabs.values()) {
      if (tab.threadKey !== threadKey || tab.closed || tab.page.isClosed()) continue;
      summaries.push(await this.buildSummary(tab));
    }
    const value = { tabs: summaries };
    return fitsValueBudget(value) ? { kind: "ok", value } : refused("unavailable");
  }
  private handleSelectTab(
    threadKey: string,
    request: Readonly<Record<string, unknown>>,
  ): Promise<ScreenTabOutcome> {
    return selectOwnedManagedTab({
      tabs: this.tabs.values(),
      threadKey,
      request,
      wallNow: this.wallNow,
      buildSummary: (tab) => this.buildSummary(tab),
    });
  }
  private registerPopupPage(threadKey: string, page: PageLike, openerPage?: PageLike | null, ephemeral?: BrowserContextLike): void {
    if (this.disposed || page.isClosed()) return;
    if (this.tabs.size + this.pendingOpensTotal >= this.maxTabsTotal || this.countTabsForThread(threadKey) + (this.pendingOpensByThread.get(threadKey) ?? 0) >= this.maxTabsPerThread) {
      void page.close().catch(() => undefined);
      return;
    }
    const openerTabId = resolveOpenerTabId(this.tabs.values(), threadKey, openerPage);
    const tabId = openerTabId !== undefined ? managedPopupTabId(openerTabId, this.popupSeqByOpener) : `tab-${this.epoch.slice(0, 8)}-${this.nextTabSeq++}`;
    const initialUrl = page.url() || "about:blank";
    const tab: ManagedTab = {
      tabId, threadKey, generation: 1, page, surfaceGeneration: 1, navPhase: "loaded",
      lastUrl: initialUrl, lastTitle: "", history: [initialUrl], historyIndex: 0,
      navigatingByHelper: false, kept: false, keptAt: 0, keptReason: undefined,
      pendingDialog: null, logs: [], nextLogSeq: 1, droppedLogs: 0,
      lastUsedAt: this.wallNow(), closed: false, isPopup: true, adopted: false,
      ...(openerTabId !== undefined ? { openerTabId: popupRootTabId(openerTabId) } : {}), opChain: Promise.resolve(), ...(ephemeral ? { ephemeralContext: ephemeral } : {}),
    };
    this.wirePageEvents(tab);
    this.tabs.set(tabId, tab);
    this.guards.registerTab(tabId, threadKey);
    void page.title().then((title) => { if (!tab.closed && title) tab.lastTitle = title; }).catch(() => undefined);
  }
  private toLiveTabHandle(tab: ManagedTab): LiveTabHandle {
    return createLiveTabHandle({
      tab,
      wallNow: this.wallNow,
      guards: this.guards,
      allowLoopbackEgress: this.allowLoopbackEgress,
      buildSummary: (target) => this.buildSummary(target),
    });
  }
}
