import type { ScreenTabOutcome } from "./observation.ts";
import { refused } from "./tabActions.ts";

export const MAX_LEDGER_ENTRIES_PER_THREAD = 4096;
export const MAX_EXPIRED_IDS_PER_THREAD = 4096;
export const MAX_TRACKED_THREADS = 1024;
export const MAX_TOTAL_LEDGER_ENTRIES = 16384;
const EXPIRED_OUTCOME = refused("expired");

export interface LedgerEntry {
  readonly fingerprint: string;
  readonly outcome: ScreenTabOutcome;
}

interface ThreadLedgerState {
  readonly ledger: Map<string, LedgerEntry>;
  readonly inFlight: Map<string, string>;
  readonly expiredIds: Set<string>;
  retired: boolean;
}

/**
 * Per-thread receipt, in-flight, and expired requestId ledger.
 * Scopes idempotency and receipt lookups strictly to the owning `threadKey` so threads
 * cannot inspect or evict each other's receipts.
 */
export class ThreadReceiptLedger {
  private readonly threads = new Map<string, ThreadLedgerState>();
  private readonly maxEntriesPerThread: number;
  private readonly maxExpiredPerThread: number;
  private readonly maxTrackedThreads: number;
  private readonly maxTotalEntries: number;
  private readonly payloadEntries = new Map<string, { threadKey: string; requestId: string }>();
  private readonly retiredThreads = new Set<string>();

  constructor(options?: {
    readonly maxEntriesPerThread?: number;
    readonly maxExpiredPerThread?: number;
    readonly maxTrackedThreads?: number;
    readonly maxTotalEntries?: number;
  }) {
    this.maxEntriesPerThread = options?.maxEntriesPerThread ?? MAX_LEDGER_ENTRIES_PER_THREAD;
    this.maxExpiredPerThread = options?.maxExpiredPerThread ?? MAX_EXPIRED_IDS_PER_THREAD;
    this.maxTrackedThreads = options?.maxTrackedThreads ?? MAX_TRACKED_THREADS;
    this.maxTotalEntries = options?.maxTotalEntries ?? MAX_TOTAL_LEDGER_ENTRIES;
  }

  hasExpired(threadKey: string, requestId: string): boolean {
    const state = this.threads.get(threadKey);
    return state !== undefined && state.expiredIds.has(requestId);
  }

  markThreadActive(threadKey: string): void {
    const state = this.getOrCreate(threadKey);
    state.retired = false;
    this.retiredThreads.delete(threadKey);
  }

  rememberExpired(threadKey: string, requestId: string): void {
    const state = this.getOrCreate(threadKey);
    state.expiredIds.add(requestId);
    if (state.expiredIds.size > this.maxExpiredPerThread) {
      const oldest = state.expiredIds.values().next().value;
      if (oldest !== undefined) {
        state.expiredIds.delete(oldest);
      }
    }
  }

  getRecorded(threadKey: string, requestId: string): LedgerEntry | undefined {
    const state = this.threads.get(threadKey);
    if (!state) return undefined;
    this.touchThread(threadKey, state);
    return state.ledger.get(requestId);
  }

  getInFlight(threadKey: string, requestId: string): string | undefined {
    return this.threads.get(threadKey)?.inFlight.get(requestId);
  }

  markInFlight(threadKey: string, requestId: string, fingerprint: string): void {
    const state = this.getOrCreate(threadKey);
    state.inFlight.set(requestId, fingerprint);
  }

  clearInFlight(threadKey: string, requestId: string): void {
    const state = this.threads.get(threadKey);
    if (!state) return;
    state.inFlight.delete(requestId);
    if (state.retired && state.inFlight.size === 0) {
      this.evictExcessRetired(threadKey);
    }
  }

  record(threadKey: string, requestId: string, fingerprint: string, outcome: ScreenTabOutcome): void {
    const state = this.getOrCreate(threadKey);
    state.ledger.set(requestId, { fingerprint, outcome });
    if (state.ledger.size > this.maxEntriesPerThread) {
      const oldest = state.ledger.keys().next().value;
      if (oldest !== undefined) {
        state.ledger.delete(oldest);
        this.payloadEntries.delete(JSON.stringify([threadKey, oldest]));
      }
    }
    const key = JSON.stringify([threadKey, requestId]);
    this.payloadEntries.delete(key);
    if (outcome !== EXPIRED_OUTCOME && state.ledger.has(requestId)) {
      this.payloadEntries.set(key, { threadKey, requestId });
    }
    this.compactPayloads(threadKey);
  }

  private compactPayloads(threadKey: string): void {
    while (this.payloadEntries.size > this.maxTotalEntries) {
      let ownFirst: [string, { threadKey: string; requestId: string }] | undefined;
      let ownCount = 0;
      for (const pair of this.payloadEntries) {
        if (pair[1].threadKey === threadKey) {
          if (ownFirst === undefined) ownFirst = pair;
          ownCount += 1;
          if (ownCount > 1) break;
        }
      }
      const oldest = ownCount > 1 && ownFirst !== undefined ? ownFirst : this.payloadEntries.entries().next().value;
      if (oldest === undefined) break;
      const [key, { threadKey: owner, requestId }] = oldest;
      this.payloadEntries.delete(key);
      const state = this.threads.get(owner);
      const entry = state?.ledger.get(requestId);
      if (state && entry) state.ledger.set(requestId, { fingerprint: entry.fingerprint, outcome: EXPIRED_OUTCOME });
    }
  }

  retireContext(threadKey: string): void {
    const state = this.threads.get(threadKey);
    if (!state) return;
    state.retired = true;
    this.retiredThreads.delete(threadKey);
    this.retiredThreads.add(threadKey);
    for (const [requestId, entry] of state.ledger) {
      state.ledger.set(requestId, { fingerprint: entry.fingerprint, outcome: EXPIRED_OUTCOME });
      this.payloadEntries.delete(JSON.stringify([threadKey, requestId]));
    }
    this.evictExcessRetired(threadKey);
  }

  retireAllContexts(): void {
    for (const [threadKey, state] of this.threads) {
      if (!state.retired) this.retireContext(threadKey);
    }
  }

  evictThread(threadKey: string): void {
    const state = this.threads.get(threadKey);
    if (!state) return;
    for (const requestId of state.ledger.keys()) this.payloadEntries.delete(JSON.stringify([threadKey, requestId]));
    state.ledger.clear();
    state.expiredIds.clear();
    if (state.inFlight.size === 0) {
      this.threads.delete(threadKey);
      this.retiredThreads.delete(threadKey);
    }
  }

  lookupReceipt(threadKey: string, requestId: string): ScreenTabOutcome {
    const state = this.threads.get(threadKey);
    if (!state) {
      return { kind: "unknown", reason: "not_in_ledger" };
    }
    this.touchThread(threadKey, state);
    const stored = state.ledger.get(requestId);
    if (stored !== undefined) return stored.outcome;
    if (state.inFlight.has(requestId)) {
      return { kind: "unknown", reason: "lost_channel" };
    }
    if (state.expiredIds.has(requestId)) {
      return refused("expired");
    }
    return { kind: "unknown", reason: "not_in_ledger" };
  }

  private touchThread(threadKey: string, state: ThreadLedgerState): void {
    this.threads.delete(threadKey);
    this.threads.set(threadKey, state);
    if (state.retired) {
      this.retiredThreads.delete(threadKey);
      this.retiredThreads.add(threadKey);
    }
  }

  private evictExcessRetired(protectedThreadKey: string): void {
    if (this.threads.size <= this.maxTrackedThreads) return;
    for (const candidateKey of this.retiredThreads) {
      if (this.threads.size <= this.maxTrackedThreads) break;
      if (candidateKey === protectedThreadKey) continue;
      const candidateState = this.threads.get(candidateKey);
      if (!candidateState) {
        this.retiredThreads.delete(candidateKey);
        continue;
      }
      if (candidateState.inFlight.size === 0) {
        this.evictThread(candidateKey);
      }
    }
  }

  private getOrCreate(threadKey: string): ThreadLedgerState {
    const existing = this.threads.get(threadKey);
    if (existing) {
      this.touchThread(threadKey, existing);
      return existing;
    }
    const created: ThreadLedgerState = {
      ledger: new Map<string, LedgerEntry>(),
      inFlight: new Map<string, string>(),
      expiredIds: new Set<string>(),
      retired: true,
    };
    this.threads.set(threadKey, created);
    this.retiredThreads.add(threadKey);
    this.evictExcessRetired(threadKey);
    return created;
  }
}
