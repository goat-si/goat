// Per-tab ownership, unknown-effect latch (FA-P1-4), and cross-document-bound post-fill secret fence (FA-P0-1)
// for @goat2/browser-helper, matching Electron's AutomationCollabGuards + AutomationSecretFence.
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
  readonly evaluateTaintedDocs: Map<number, Set<string>>;
  readonly evaluateTaintedLoaders: Map<string, Set<string>>;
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

export class TabGuardStore {
  private readonly tabs = new Map<string, TabGuardEntry>();
  private readonly secretsByThread = new Map<string, Set<string>>();
  private readonly taintedOriginsByThread = new Map<string, Set<string>>();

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

  recordSecretValues(threadKey: string, values: ReadonlyArray<string>): boolean {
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

  activateSecretFence(tabId: string, origin: string, loaderId?: string | null): void {
    const entry = this.tabs.get(tabId);
    if (!entry) return;
    entry.fencedDocGeneration = entry.docGeneration;
    entry.fencedOrigin = origin;
    if (loaderId) entry.fencedLoaderIds.add(loaderId);
  }

  isSecretFenced(tabId: string, currentLoaderId?: string | null, currentOrigin?: string | null): boolean {
    const entry = this.tabs.get(tabId);
    if (!entry) return false;
    if (currentLoaderId && entry.fencedLoaderIds.has(currentLoaderId)) return true;
    if (entry.fencedDocGeneration !== null && entry.fencedDocGeneration === entry.docGeneration) return true;
    if (currentOrigin !== undefined) {
      for (const [otherId, other] of this.tabs) {
        if (otherId === tabId || other.threadKey !== entry.threadKey) continue;
        if (other.fencedDocGeneration === null || other.fencedDocGeneration !== other.docGeneration) continue;
        if (currentOrigin === null || other.fencedOrigin === null || other.fencedOrigin === currentOrigin) {
          return true;
        }
      }
    }
    return false;
  }
}
