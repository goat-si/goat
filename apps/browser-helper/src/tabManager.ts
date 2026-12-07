import * as NodeCrypto from "node:crypto";
import { discoverBrowserExecutable, type BrowserDiscoveryOptions, type BrowserDiscoveryResult, type BrowserExecutableSource } from "./browserDiscovery.ts";
import { startEgressPolicyProxy, type EgressPolicyProxy } from "./egressPolicy.ts";
import { isSandboxDisabled, launchArgsForPlatform } from "./launchPolicy.ts";
import { cleanupAllUploadStaging, cleanupTabUploadStaging, sweepOrphanUploadStaging } from "./uploadSecurity.ts";
export { isSandboxDisabled, launchArgsForPlatform };
import {
  LOG_BUFFER_LIMIT,
  redactText,
  redactUrl,
  type AgentTabRef,
  type AgentTabSummary,
  type LogEntry,
  type LogKind,
  type ScreenTabOutcome,
  type TabNavPhase,
} from "./observation.ts";
import {
  playwrightBrowserLauncher,
  type BrowserContextLike,
  type BrowserLauncher,
  type BrowserLike,
  type PageDialogHandle,
  type PageLike,
} from "./pageAdapter.ts";
import { isHumanTakeoverActive } from "./liveControl.ts";
import { ThreadReceiptLedger } from "./receiptLedger.ts";
import { TabGuardStore } from "./tabGuards.ts";
import { handleAdoptPopup, handleListPopups, resolveOpenerTabId, scrubPopupUrl } from "./tabPopups.ts";
import {
  EFFECTING_OPS,
  KNOWN_OPS,
  dispatchedOk,
  executeTabOp,
  fitsValueBudget,
  isAllowedNavigationUrl,
  refused,
  type LiveTabHandle,
} from "./tabActions.ts";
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
interface ManagedTab {
  readonly tabId: string;
  readonly threadKey: string;
  readonly generation: number;
  readonly page: PageLike;
  surfaceGeneration: number;
  navPhase: TabNavPhase;
  lastUrl: string;
  lastTitle: string;
  history: string[];
  historyIndex: number;
  navigatingByHelper: boolean;
  kept: boolean;
  keptAt: number;
  keptReason: string | undefined;
  pendingDialog: PageDialogHandle | null;
  readonly logs: LogEntry[];
  nextLogSeq: number;
  droppedLogs: number;
  lastUsedAt: number;
  closed: boolean;
  isPopup?: boolean;
  openerTabId?: string;
  adopted?: boolean;
  opChain: Promise<void>;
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
  private pendingOpensTotal = 0;
  private readonly pendingOpensByThread = new Map<string, number>();
  private nextTabSeq = 1;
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
    const allTabs = [...this.tabs.values()];
    for (const tab of allTabs) {
      await this.closeTabInternal(tab);
    }
    for (const ctx of this.contexts.values()) {
      await ctx.close().catch(() => undefined);
    }
    this.contexts.clear();
    this.pendingContexts.clear();
    cleanupAllUploadStaging();
    await this.shutdownBrowser();
  }
  /** Handles one `ScreenTabRequest` envelope with deadline, ownership, cap, and ledger enforcement. */
  async handleTabRequest(envelope: TabRequestEnvelope): Promise<TabRequestResult> {
    if (this.disposed) {
      return { outcome: refused("disconnected") };
    }
    const arrived = this.monotonicNow();
    const { id: requestId, threadKey, request } = envelope;
    const op = request["op"];
    if (typeof op !== "string" || !KNOWN_OPS.has(op)) {
      return { outcome: refused("unsupported_op") };
    }
    if (op === "receipt") {
      return { outcome: this.lookupReceipt(threadKey, request["requestId"]) };
    }
    const deadline = this.computeDeadline(arrived, envelope.budgetMs, envelope.deadlineAtMs);
    if (this.receiptLedger.hasExpired(threadKey, requestId)) {
      return { outcome: refused("expired") };
    }
    if (this.monotonicNow() >= deadline) {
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
        envelope.allowedUploadRoots,
      );
      if (result.outcome.kind === "refused" && result.outcome.reason === "expired") {
        this.receiptLedger.rememberExpired(threadKey, requestId);
      }
      return result;
    } catch {
      return { outcome: refused("unavailable") };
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
  private enqueueTabOp<T>(tab: ManagedTab, fn: () => Promise<T>): Promise<T> {
    const run = tab.opChain.then(fn, fn);
    tab.opChain = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }
  private async dispatchOperation(
    op: string,
    requestId: string,
    threadKey: string,
    request: Readonly<Record<string, unknown>>,
    deadline: number,
    requestUploadRoots?: ReadonlyArray<string>,
  ): Promise<TabRequestResult> {
    if (op === "open") return this.handleOpen(requestId, threadKey, request, deadline);
    if (op === "list_tabs") return { outcome: await this.handleListTabs(threadKey) };
    if (op === "select_tab") return { outcome: await this.handleSelectTab(threadKey, request) };
    if (op === "list_popups") return { outcome: await handleListPopups(this.popupOpsDeps(), threadKey, request) };
    if (op === "adopt_popup") return { outcome: await handleAdoptPopup(this.popupOpsDeps(), threadKey, request) };
    const rawRef = request["tabRef"];
    if (!isAgentTabRef(rawRef)) {
      return { outcome: refused("params_not_allowed") };
    }
    const resolved = this.resolveTab(threadKey, rawRef);
    if ("kind" in resolved) {
      return { outcome: resolved };
    }
    return this.enqueueTabOp(resolved, async () => {
      if (this.disposed) {
        return { outcome: refused("disconnected") };
      }
      if (resolved.closed || resolved.page.isClosed()) {
        return { outcome: refused("tab_closed") };
      }
      if (this.monotonicNow() >= deadline) {
        return { outcome: refused("expired") };
      }
      if (op === "close") {
        if (isHumanTakeoverActive(resolved.page)) return { outcome: refused("user_in_control") };
        await this.closeTabInternal(resolved);
        return { outcome: dispatchedOk(requestId) };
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
      });
      resolved.lastUsedAt = this.wallNow();
      return { outcome };
    });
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
  private async handleOpen(
    requestId: string,
    threadKey: string,
    request: Readonly<Record<string, unknown>>,
    deadline: number,
  ): Promise<TabRequestResult> {
    if (this.disposed) return { outcome: refused("disconnected") };
    const url = request["url"];
    if (typeof url !== "string" || !isAllowedNavigationUrl(url, { allowLoopback: this.allowLoopbackEgress })) {
      return { outcome: refused("params_not_allowed") };
    }
    if (this.monotonicNow() >= deadline) {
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
    try {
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
      if (this.monotonicNow() >= deadline) {
        return { outcome: refused("expired") };
      }
      const context = await this.ensureContext(ensured.browser, threadKey);
      if (this.monotonicNow() >= deadline) {
        return { outcome: refused("expired") };
      }
      const page = await context.newPage();
      if (this.disposed || this.browser !== ensured.browser) {
        await page.close().catch(() => undefined); await context.close().catch(() => undefined);
        return { outcome: refused("disconnected") };
      }
      const tabId = `tab-${this.epoch.slice(0, 8)}-${this.nextTabSeq}`;
      this.nextTabSeq += 1;
      tab = {
        tabId, threadKey, generation: 1, page, surfaceGeneration: 1, navPhase: "loading",
        lastUrl: url, lastTitle: "", history: [url], historyIndex: 0, navigatingByHelper: true,
        kept: false, keptAt: 0, keptReason: undefined, pendingDialog: null,
        logs: [], nextLogSeq: 1, droppedLogs: 0, lastUsedAt: this.wallNow(), closed: false, opChain: Promise.resolve(),
      };
      this.wirePageEvents(tab);
      this.tabs.set(tabId, tab);
      this.guards.registerTab(tabId, threadKey);
      tabCreated = true;
      releaseSlot();
    } finally {
      releaseSlot();
      if (!tabCreated) {
        await this.closeEmptyContext(threadKey);
      }
    }
    try {
      const remaining = Math.max(100, deadline - this.monotonicNow());
      if (url.toLowerCase() !== "about:blank") {
        await tab.page.goto(url, remaining);
      }
      const finalUrl = tab.page.url() || url;
      const title = await tab.page.title().catch(() => "");
      if (this.disposed || tab.closed) {
        await this.closeTabInternal(tab);
        return { outcome: refused("disconnected") };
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
    const pushLog = (kind: LogKind, text: string, network?: LogEntry["network"]): void => {
      const entry: LogEntry = {
        seq: tab.nextLogSeq,
        timestamp: this.wallNow(),
        kind,
        text,
        ...(network ? { network } : {}),
      };
      tab.nextLogSeq += 1;
      tab.logs.push(entry);
      if (tab.logs.length > LOG_BUFFER_LIMIT) {
        tab.logs.shift();
        tab.droppedLogs += 1;
      }
    };
    tab.page.onConsole((kind, text) => {
      pushLog(kind, text);
    });
    tab.page.onPageError((message) => {
      pushLog("exception", message);
    });
    tab.page.onRequestFailed((info) => {
      pushLog("network_failed", info.failureText, {
        method: info.method,
        url: info.url,
        ...(info.status !== undefined ? { status: info.status } : {}),
      });
    });
    tab.page.onDialog((dialog) => {
      tab.pendingDialog = dialog;
    });
    tab.page.onMainFrameNavigated((url) => {
      if (tab.navigatingByHelper) return;
      tab.lastUrl = url;
      tab.surfaceGeneration += 1;
      const current = tab.history[tab.historyIndex];
      if (current !== url) {
        tab.history = tab.history.slice(0, tab.historyIndex + 1);
        tab.history.push(url);
        if (tab.history.length > 512) tab.history.shift();
        tab.historyIndex = tab.history.length - 1;
      }
    });
    tab.page.onDocumentReplaced?.(() => { this.guards.onDocumentReplaced(tab.tabId, { forceCrossDoc: true }); });
    tab.page.onClose(() => {
      if (!tab.closed) {
        void this.closeTabInternal(tab).then(() => {
          if (this.tabs.size === 0 && this.pendingOpensTotal === 0) return this.shutdownBrowser();
        });
      }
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
  private async buildSummary(tab: ManagedTab): Promise<AgentTabSummary> {
    const rawUrl = tab.page.isClosed() ? tab.lastUrl : tab.page.url() || tab.lastUrl;
    const rawTitle = tab.page.isClosed() || tab.pendingDialog !== null ? tab.lastTitle : await tab.page.title().catch(() => tab.lastTitle);
    tab.lastUrl = rawUrl;
    tab.lastTitle = rawTitle;
    return {
      tabId: tab.tabId,
      url: tab.isPopup ? scrubPopupUrl(rawUrl) : redactUrl(rawUrl),
      title: redactText(rawTitle),
      loading: tab.navPhase === "loading",
      canGoBack: tab.historyIndex > 0,
      canGoForward: tab.historyIndex < tab.history.length - 1,
      controller: isHumanTakeoverActive(tab.page) ? "human" : this.guards.controllerOf(tab.tabId),
      navPhase: tab.navPhase,
      surfaceGeneration: tab.surfaceGeneration,
      kept: tab.kept,
      ...(tab.keptReason !== undefined ? { keptReason: tab.keptReason } : {}),
      ...(tab.isPopup ? { isPopup: true, adopted: tab.adopted === true } : {}),
      ...(tab.openerTabId !== undefined ? { openerTabId: tab.openerTabId } : {}),
    };
  }
  private popupOpsDeps() {
    return {
      tabs: this.tabs,
      wallNow: this.wallNow,
      buildSummary: (tab: ManagedTab) => this.buildSummary(tab),
      secretsForThread: (threadKey: string) => this.guards.secretsForThread(threadKey),
    };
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
  private async handleSelectTab(
    threadKey: string,
    request: Readonly<Record<string, unknown>>,
  ): Promise<ScreenTabOutcome> {
    const tabId = request["tabId"];
    const url = request["url"];
    if ((tabId !== undefined && typeof tabId !== "string") || (url !== undefined && typeof url !== "string")) {
      return refused("params_not_allowed");
    }
    const wantTabId = typeof tabId === "string" && tabId.length > 0 ? tabId : undefined;
    const wantUrl = typeof url === "string" && url.length > 0 ? url : undefined;
    if (!wantTabId && !wantUrl) return refused("params_not_allowed");
    const owned = [...this.tabs.values()].filter((t) => t.threadKey === threadKey && !t.closed && !t.page.isClosed());
    let chosen: { readonly tab: ManagedTab; readonly summary: AgentTabSummary } | undefined;
    if (wantTabId !== undefined) {
      const candidate = owned.find((t) => t.tabId === wantTabId);
      if (candidate) {
        const summary = await this.buildSummary(candidate);
        if (wantUrl === undefined || summary.url === wantUrl || summary.url.includes(wantUrl)) {
          chosen = { tab: candidate, summary };
        }
      }
    } else if (wantUrl !== undefined) {
      let partial: { readonly tab: ManagedTab; readonly summary: AgentTabSummary } | undefined;
      for (const candidate of owned) {
        const summary = await this.buildSummary(candidate);
        if (summary.url === wantUrl) {
          chosen = { tab: candidate, summary };
          break;
        }
        if (!partial && summary.url.includes(wantUrl)) partial = { tab: candidate, summary };
      }
      chosen ??= partial;
    }
    if (!chosen) return refused("tab_closed");
    if (chosen.tab.isPopup) chosen.tab.adopted = true;
    chosen.tab.lastUsedAt = this.wallNow();
    return {
      kind: "ok",
      tabRef: { threadId: threadKey, tabId: chosen.tab.tabId, generation: chosen.tab.generation },
      value: { owner: threadKey, url: chosen.summary.url, title: chosen.summary.title },
    };
  }
  private registerPopupPage(threadKey: string, page: PageLike, openerPage?: PageLike | null): void {
    if (this.disposed || page.isClosed()) return;
    if (this.tabs.size + this.pendingOpensTotal >= this.maxTabsTotal || this.countTabsForThread(threadKey) + (this.pendingOpensByThread.get(threadKey) ?? 0) >= this.maxTabsPerThread) {
      void page.close().catch(() => undefined);
      return;
    }
    const openerTabId = resolveOpenerTabId(this.tabs.values(), threadKey, openerPage);
    const tabId = `tab-${this.epoch.slice(0, 8)}-${this.nextTabSeq}`;
    this.nextTabSeq += 1;
    const initialUrl = page.url() || "about:blank";
    const tab: ManagedTab = {
      tabId, threadKey, generation: 1, page, surfaceGeneration: 1, navPhase: "loaded",
      lastUrl: initialUrl, lastTitle: "", history: [initialUrl], historyIndex: 0,
      navigatingByHelper: false, kept: false, keptAt: 0, keptReason: undefined,
      pendingDialog: null, logs: [], nextLogSeq: 1, droppedLogs: 0,
      lastUsedAt: this.wallNow(), closed: false, isPopup: true, adopted: false,
      ...(openerTabId !== undefined ? { openerTabId } : {}), opChain: Promise.resolve(),
    };
    this.wirePageEvents(tab);
    this.tabs.set(tabId, tab);
    this.guards.registerTab(tabId, threadKey);
    void page.title().then((title) => { if (!tab.closed && title) tab.lastTitle = title; }).catch(() => undefined);
  }
  private toLiveTabHandle(tab: ManagedTab): LiveTabHandle {
    const { wallNow, guards, allowLoopbackEgress } = this;
    const buildSummary = () => this.buildSummary(tab);
    return {
      ref: { threadId: tab.threadKey, tabId: tab.tabId, generation: tab.generation },
      page: tab.page, allowLoopbackEgress, guards,
      bumpSurfaceGeneration() { tab.surfaceGeneration += 1; },
      get surfaceGeneration() { return tab.surfaceGeneration; },
      get navPhase() { return tab.navPhase; },
      get canGoBack() { return tab.historyIndex > 0; },
      get canGoForward() { return tab.historyIndex < tab.history.length - 1; },
      get kept() { return tab.kept; },
      get keptReason() { return tab.keptReason; },
      get pendingDialog() { return tab.pendingDialog; },
      get lastTitle() { return tab.lastTitle; },
      get logs() { return tab.logs; },
      get droppedLogs() { return tab.droppedLogs; },
      touch() { tab.lastUsedAt = wallNow(); },
      setNavState(phase, url, title) {
        tab.navPhase = phase; tab.navigatingByHelper = phase === "loading";
        if (url !== undefined) tab.lastUrl = url;
        if (title !== undefined) tab.lastTitle = title;
      },
      recordNavigation(url) {
        tab.surfaceGeneration += 1; tab.history = tab.history.slice(0, tab.historyIndex + 1); tab.history.push(url);
        if (tab.history.length > 512) tab.history.shift();
        tab.historyIndex = tab.history.length - 1;
      },
      stepHistory(direction, url) {
        tab.surfaceGeneration += 1;
        if (direction === "back" && tab.historyIndex > 0) tab.historyIndex -= 1;
        else if (direction === "forward" && tab.historyIndex < tab.history.length - 1) tab.historyIndex += 1;
        tab.history[tab.historyIndex] = url;
      },
      setKept(reason) { tab.kept = true; tab.keptAt = wallNow(); tab.keptReason = reason; },
      clearPendingDialog() { tab.pendingDialog = null; },
      getSummary: buildSummary,
    };
  }
}
