// Per-tab ownership, unknown-effect latch (FA-P1-4), and cross-document-bound post-fill secret fence (FA-P0-1)
// for @goat2/browser-helper, matching Electron's AutomationCollabGuards + AutomationSecretFence.
import { DeliverySessions, type DeliveryVerdict } from "./deliverySession.ts";
import type { PageLike } from "./pageAdapter.ts";

export type TabController = "agent" | "human";

export interface UnknownEffectLatch {
  readonly requestId: string;
  readonly op: string;
  readonly at: number;
}

export interface DocumentReplaceCheck {
  readonly beforeUrl?: string;
  readonly afterUrl?: string;
  readonly beforeLoaderId?: string | null;
  readonly afterLoaderId?: string | null;
  readonly forceCrossDoc?: boolean;
}

const MAX_FILLED_SECRETS_PER_THREAD = 256;
const MAX_TAINTED_ORIGINS_PER_THREAD = 256;

interface TabGuardEntry {
  readonly threadKey: string;
  controller: TabController;
  docGeneration: number;
  needsFreshObserve: boolean;
  unknownEffect: UnknownEffectLatch | null;
  fencedDocGeneration: number | null;
  fencedOrigin: string | null;
  readonly fencedLoaderIds: Set<string>;
  /** Navigation history entries a secret was filled on: a back/forward return re-engages the fence. */
  readonly fencedHistoryEntryIds: Set<number>;
  /** Origins this tab ever held a filled secret on (kept across document replacement). */
  readonly fenceOrigins: Set<string>;
  /** A fill whose document could not be identified, or changed while it ran: fenced until the tab closes. */
  fenceFailClosed: boolean;
  readonly evaluateTaintedDocs: Map<number, Set<string>>;
  readonly evaluateTaintedLoaders: Map<string, Set<string>>;
}

/** The committed main-frame document: its CDP loaderId and its navigation history entry id. */
export interface DocIdentity {
  readonly loaderId: string | null;
  readonly historyEntryId: number | null;
}

export function originOfUrl(rawUrl: string): string | null {
  if (!rawUrl) return null;
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    return parsed.origin;
  } catch {
    return null;
  }
}

export function stripUrlHash(rawUrl: string): string {
  const hashIdx = rawUrl.indexOf("#");
  return hashIdx === -1 ? rawUrl : rawUrl.slice(0, hashIdx);
}

/** Reads the committed main-frame CDP loaderId when available; null when unsupported. */
export async function readMainFrameLoaderId(page: Pick<PageLike, "sendCdp">): Promise<string | null> {
  if (typeof page.sendCdp !== "function") return null;
  try {
    const res = (await page.sendCdp("Page.getFrameTree", {})) as
      | { frameTree?: { frame?: { loaderId?: unknown } } }
      | undefined;
    const loaderId = res?.frameTree?.frame?.loaderId;
    return typeof loaderId === "string" && loaderId.length > 0 ? loaderId : null;
  } catch {
    return null;
  }
}

/** Reads the current navigation history entry id (CDP Page.getNavigationHistory); null when unreadable. */
export async function readMainFrameHistoryEntryId(page: Pick<PageLike, "sendCdp">): Promise<number | null> {
  if (typeof page.sendCdp !== "function") return null;
  try {
    const res = (await page.sendCdp("Page.getNavigationHistory", {})) as
      | { currentIndex?: unknown; entries?: ReadonlyArray<{ id?: unknown }> }
      | undefined;
    const index = res?.currentIndex;
    if (typeof index !== "number" || !Array.isArray(res?.entries)) return null;
    const id = res.entries[index]?.id;
    return typeof id === "number" && Number.isSafeInteger(id) ? id : null;
  } catch {
    return null;
  }
}

export async function readDocIdentity(page: Pick<PageLike, "sendCdp">): Promise<DocIdentity> {
  const [loaderId, historyEntryId] = await Promise.all([readMainFrameLoaderId(page), readMainFrameHistoryEntryId(page)]);
  return { loaderId, historyEntryId };
}

/** The tab's navigation history entry ids in order and the current index (CDP Page.getNavigationHistory). */
export interface NavigationHistory {
  readonly currentIndex: number;
  readonly ids: ReadonlyArray<number | null>;
}

export async function readNavigationHistory(page: Pick<PageLike, "sendCdp">): Promise<NavigationHistory | null> {
  if (typeof page.sendCdp !== "function") return null;
  try {
    const res = (await page.sendCdp("Page.getNavigationHistory", {})) as
      | { currentIndex?: unknown; entries?: ReadonlyArray<{ id?: unknown }> }
      | undefined;
    if (typeof res?.currentIndex !== "number" || !Array.isArray(res.entries)) return null;
    return {
      currentIndex: res.currentIndex,
      ids: res.entries.map((entry) => (typeof entry?.id === "number" && Number.isSafeInteger(entry.id) ? entry.id : null)),
    };
  } catch {
    return null;
  }
}

export class TabGuardStore {
  private readonly tabs = new Map<string, TabGuardEntry>();
  private readonly secretsByThread = new Map<string, Set<string>>();
  private readonly taintedOriginsByThread = new Map<string, Set<string>>();
  private readonly gates = new Map<string, Promise<void>>();
  /** The cross-call delivery fence (deliverySession.ts). It belongs to the thread and outlives its tabs and contexts. */
  private readonly delivery = new DeliverySessions();

  registerTab(tabId: string, threadKey: string): void {
    this.tabs.set(tabId, {
      threadKey,
      controller: "agent",
      docGeneration: 1,
      needsFreshObserve: false,
      unknownEffect: null,
      fencedDocGeneration: null,
      fencedOrigin: null,
      fencedLoaderIds: new Set(),
      fencedHistoryEntryIds: new Set(),
      fenceOrigins: new Set(),
      fenceFailClosed: false,
      evaluateTaintedDocs: new Map(),
      evaluateTaintedLoaders: new Map(),
    });
  }

  deleteTab(tabId: string): void {
    this.tabs.delete(tabId);
  }

  clearThread(threadKey: string): void {
    for (const [tabId, entry] of this.tabs) {
      if (entry.threadKey === threadKey) this.tabs.delete(tabId);
    }
    this.secretsByThread.delete(threadKey);
    this.taintedOriginsByThread.delete(threadKey);
  }

  clearAll(): void {
    this.tabs.clear();
    this.secretsByThread.clear();
    this.taintedOriginsByThread.clear();
    this.delivery.clear();
  }

  /**
   * Runs work after every earlier work on the same (thread, origin) settled, so a secret fill and an evaluate on
   * the same origin can never interleave across their awaits (matching the desktop's withOriginGate).
   */
  async withOriginGate<T>(threadKey: string, origin: string | null, work: () => Promise<T>): Promise<T> {
    const key = `${threadKey}\u0000${origin ?? "*"}`;
    const prev = this.gates.get(key) ?? Promise.resolve();
    let release: () => void = () => undefined;
    const next = new Promise<void>((resolve) => {
      release = resolve;
    });
    const tail = prev.then(() => next);
    this.gates.set(key, tail);
    await prev;
    try {
      return await work();
    } finally {
      release();
      if (this.gates.get(key) === tail) this.gates.delete(key);
    }
  }

  controllerOf(tabId: string): TabController {
    return this.tabs.get(tabId)?.controller ?? "agent";
  }

  onHumanTakeControl(tabId: string): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    entry.controller = "human";
  }

  onHumanReleaseControl(tabId: string): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    // Sticky human controller until the agent explicitly calls claim (matching Electron AutomationActions.claimTab).
    entry.controller = "human";
    entry.needsFreshObserve = true;
  }

  /** Transitions controller to "agent"; returns true if ownership actually changed from "human". */
  claimByAgent(tabId: string): boolean {
    const entry = this.tabs.get(tabId);
    if (!entry) return false;
    const wasHuman = entry.controller === "human";
    entry.controller = "agent";
    if (wasHuman) entry.needsFreshObserve = true;
    return wasHuman;
  }

  /**
   * Advances document generation ONLY on verified cross-document replacements.
   * Same-document #hash jumps, history.pushState, and unchanged loaderIds NEVER clear fence or taint.
   */
  onDocumentReplaced(tabId: string, check?: DocumentReplaceCheck): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    const beforeLoader = check?.beforeLoaderId ?? null;
    const afterLoader = check?.afterLoaderId ?? null;
    if (beforeLoader !== null && afterLoader !== null && beforeLoader === afterLoader) {
      return;
    }
    if (
      check?.forceCrossDoc !== true &&
      typeof check?.beforeUrl === "string" &&
      typeof check?.afterUrl === "string" &&
      stripUrlHash(check.beforeUrl) === stripUrlHash(check.afterUrl) &&
      !(beforeLoader !== null && afterLoader !== null && beforeLoader !== afterLoader)
    ) {
      return;
    }
    entry.docGeneration += 1;
    entry.fencedDocGeneration = null;
    entry.fencedOrigin = null;
    entry.evaluateTaintedDocs.clear();
  }

  markObserved(tabId: string): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    entry.needsFreshObserve = false;
    entry.unknownEffect = null;
  }

  clearUnknownEffect(tabId: string): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    entry.unknownEffect = null;
  }

  latchUnknownEffect(tabId: string, requestId: string, op: string, at: number): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    entry.unknownEffect = { requestId, op, at };
  }

  /** Returns a refusal reason if a mutating op is currently blocked by ownership, latch, or stale observe. */
  checkMutationAllowed(
    tabId: string,
    options?: { readonly allowWhileHumanClaimable?: boolean; readonly allowDialogAnswer?: boolean },
  ): string | null {
    const entry = this.tabs.get(tabId);
    if (!entry) return null;
    if (!options?.allowWhileHumanClaimable && entry.controller === "human") {
      return "user_in_control";
    }
    if (entry.unknownEffect !== null) {
      return "unavailable";
    }
    if (!options?.allowDialogAnswer && entry.needsFreshObserve) {
      return "stale_generation";
    }
    return null;
  }

  recordEvaluate(tabId: string, origin: string | null, loaderId?: string | null): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    const originKey = origin ?? "*";
    let origins = entry.evaluateTaintedDocs.get(entry.docGeneration);
    if (!origins) {
      origins = new Set<string>();
      entry.evaluateTaintedDocs.set(entry.docGeneration, origins);
    }
    origins.add(originKey);
    if (loaderId) {
      let loaderOrigins = entry.evaluateTaintedLoaders.get(loaderId);
      if (!loaderOrigins) {
        loaderOrigins = new Set<string>();
        entry.evaluateTaintedLoaders.set(loaderId, loaderOrigins);
      }
      loaderOrigins.add(originKey);
    }
    // Persist origin taint at the thread BrowserContext level so closing the evaluated tab
    // (deleteTab) cannot wipe taint while ServiceWorkers / SharedWorkers / storage hooks survive.
    let threadOrigins = this.taintedOriginsByThread.get(entry.threadKey);
    if (!threadOrigins) {
      threadOrigins = new Set<string>();
      this.taintedOriginsByThread.set(entry.threadKey, threadOrigins);
    }
    if (!threadOrigins.has(originKey)) {
      if (threadOrigins.size >= MAX_TAINTED_ORIGINS_PER_THREAD) {
        threadOrigins.clear();
        threadOrigins.add("*");
      } else {
        threadOrigins.add(originKey);
      }
    }
  }

  isEvaluateTainted(
    tabId: string,
    threadKey: string,
    expectedOrigin: string,
    currentLoaderId?: string | null,
  ): boolean {
    const threadOrigins = this.taintedOriginsByThread.get(threadKey);
    if (threadOrigins && (threadOrigins.has(expectedOrigin) || threadOrigins.has("*"))) {
      return true;
    }
    for (const [candidateId, entry] of this.tabs) {
      if (entry.threadKey !== threadKey) continue;
      if (currentLoaderId) {
        const loaderOrigins = entry.evaluateTaintedLoaders.get(currentLoaderId);
        if (loaderOrigins && (candidateId === tabId || loaderOrigins.has(expectedOrigin) || loaderOrigins.has("*"))) {
          return true;
        }
      }
      const taintedOrigins = entry.evaluateTaintedDocs.get(entry.docGeneration);
      if (!taintedOrigins) continue;
      if (candidateId === tabId || taintedOrigins.has(expectedOrigin) || taintedOrigins.has("*")) {
        return true;
      }
    }
    return false;
  }

  /**
   * Records filled values: all of them join the per-reply masking set, and the `fenced` ones (by default all) join
   * the thread's delivery fence. false: a cap was hit and nothing may be filled (redaction_history_lost).
   */
  recordSecretValues(threadKey: string, values: ReadonlyArray<string>, fenced: ReadonlyArray<string> = values): boolean {
    if (!this.delivery.remember(threadKey, fenced)) return false;
    let set = this.secretsByThread.get(threadKey);
    if (!set) {
      set = new Set<string>();
      this.secretsByThread.set(threadKey, set);
    }
    for (const raw of values) {
      if (!raw || raw.length < 2) continue;
      if (!set.has(raw) && set.size >= MAX_FILLED_SECRETS_PER_THREAD) {
        return false;
      }
      set.add(raw);
    }
    return true;
  }

  secretsForThread(threadKey: string): ReadonlyArray<string> {
    const set = this.secretsByThread.get(threadKey);
    return set ? [...set] : [];
  }

  /** Admits one reply's strings for the thread through the delivery fence (deliverySession.ts). */
  admitDelivery(threadKey: string, texts: ReadonlyArray<string>): DeliveryVerdict {
    return this.delivery.admit(threadKey, texts);
  }

  activateSecretFence(tabId: string, origin: string, loaderId?: string | null): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    entry.fencedDocGeneration = entry.docGeneration;
    entry.fencedOrigin = origin;
    entry.fenceOrigins.add(origin);
    if (loaderId) entry.fencedLoaderIds.add(loaderId);
  }

  /**
   * Binds the post-fill fence to the documents before and after the fill. It fails closed (fenced until the tab
   * closes) when either document could not be identified, the main frame committed another document while the
   * fill ran, or the fill's own outcome is uncertain (matching the desktop's combinePrePostDoc).
   */
  recordFillFence(tabId: string, origin: string, pre: DocIdentity, post: DocIdentity, forceFailClosed: boolean): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    entry.fencedDocGeneration = entry.docGeneration;
    entry.fencedOrigin = origin;
    entry.fenceOrigins.add(origin);
    for (const doc of [pre, post]) {
      if (doc.loaderId) entry.fencedLoaderIds.add(doc.loaderId);
      if (doc.historyEntryId !== null && Number.isSafeInteger(doc.historyEntryId)) entry.fencedHistoryEntryIds.add(doc.historyEntryId);
    }
    if (
      forceFailClosed ||
      pre.loaderId === null ||
      post.loaderId === null ||
      pre.loaderId !== post.loaderId ||
      pre.historyEntryId === null ||
      post.historyEntryId === null
    ) {
      entry.fenceFailClosed = true;
    }
  }

  isSecretFenced(
    tabId: string,
    currentLoaderId?: string | null,
    currentOrigin?: string | null,
    currentHistoryEntryId?: number | null,
  ): boolean {
    const entry = this.tabs.get(tabId);
    if (!entry) return false;
    if (entry.fenceFailClosed) return true;
    const historyId = typeof currentHistoryEntryId === "number" ? currentHistoryEntryId : null;
    // A filled tab whose current document cannot be identified is treated as the filled one.
    if ((entry.fencedLoaderIds.size > 0 || entry.fencedHistoryEntryIds.size > 0) && !currentLoaderId) return true;
    if (currentLoaderId && entry.fencedLoaderIds.has(currentLoaderId)) {
      if (historyId !== null) entry.fencedHistoryEntryIds.add(historyId);
      return true;
    }
    // A tab with filled history entries whose current entry cannot be read is treated as on one of them
    // (the desktop's isRecordCurrentlyActive does the same).
    if (entry.fencedHistoryEntryIds.size > 0 && historyId === null) return true;
    // A back/forward return to a filled entry may restore the filled form under a new loaderId.
    if (historyId !== null && entry.fencedHistoryEntryIds.has(historyId)) {
      if (currentLoaderId) entry.fencedLoaderIds.add(currentLoaderId);
      return true;
    }
    if (entry.fencedDocGeneration !== null && entry.fencedDocGeneration === entry.docGeneration) return true;
    if (currentOrigin !== undefined) {
      for (const [otherId, other] of this.tabs) {
        if (otherId === tabId || other.threadKey !== entry.threadKey) continue;
        if (other.fenceFailClosed && (currentOrigin === null || other.fenceOrigins.has(currentOrigin))) return true;
        if (other.fencedDocGeneration === null || other.fencedDocGeneration !== other.docGeneration) continue;
        if (currentOrigin === null || other.fencedOrigin === null || other.fencedOrigin === currentOrigin) {
          return true;
        }
      }
    }
    return false;
  }

  /** Whether this tab holds a history-bound fill fence (so leaving its document must record the entries it added). */
  hasHistoryFence(tabId: string): boolean {
    const entry = this.tabs.get(tabId);
    return entry !== undefined && (entry.fencedHistoryEntryIds.size > 0 || entry.fenceFailClosed);
  }

  /** A navigation of a fenced document (`#hash`, pushState) adds its history entry to the fence. */
  learnFilledEntry(tabId: string, doc: DocIdentity): void {
    const entry = this.tabs.get(tabId);
    if (!entry || !doc.loaderId || doc.historyEntryId === null) return;
    if (entry.fencedLoaderIds.has(doc.loaderId)) entry.fencedHistoryEntryIds.add(doc.historyEntryId);
  }

  /**
   * Called after a fenced tab committed another document, with the history as it stands now. The filled document may
   * have added entries no check saw (a pushState right before leaving); returning to one could restore the filled
   * form. Going forward, the entries between the last known filled entry and the new one are fenced; going back, every
   * entry after the last known filled one is (they may be the filled document's or later ones: this fails closed).
   */
  fenceEntriesLeftBehind(tabId: string, history: NavigationHistory): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    let last = -1;
    history.ids.forEach((id, index) => {
      if (id !== null && entry.fencedHistoryEntryIds.has(id)) last = index;
    });
    if (last < 0) return;
    const end = history.currentIndex > last ? history.currentIndex : history.ids.length;
    for (let index = last + 1; index < end; index += 1) {
      const id = history.ids[index];
      if (typeof id === "number") entry.fencedHistoryEntryIds.add(id);
    }
  }
}
