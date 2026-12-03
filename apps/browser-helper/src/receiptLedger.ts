import type { ScreenTabOutcome } from "./observation.ts";
import { refused } from "./tabActions.ts";

export const MAX_LEDGER_ENTRIES_PER_THREAD = 4096;
export const MAX_EXPIRED_IDS_PER_THREAD = 4096;
export const MAX_TRACKED_THREADS = 1024;

export interface LedgerEntry {
  readonly fingerprint: string;
  readonly outcome: ScreenTabOutcome;
}

interface ThreadLedgerState {
  readonly ledger: Map<string, LedgerEntry>;
  readonly inFlight: Map<string, string>;
  readonly expiredIds: Set<string>;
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

  constructor(options?: {
    readonly maxEntriesPerThread?: number;
    readonly maxExpiredPerThread?: number;
    readonly maxTrackedThreads?: number;
  }) {
    this.maxEntriesPerThread = options?.maxEntriesPerThread ?? MAX_LEDGER_ENTRIES_PER_THREAD;
    this.maxExpiredPerThread = options?.maxExpiredPerThread ?? MAX_EXPIRED_IDS_PER_THREAD;
    this.maxTrackedThreads = options?.maxTrackedThreads ?? MAX_TRACKED_THREADS;
  }

  hasExpired(threadKey: string, requestId: string): boolean {
    const state = this.threads.get(threadKey);
    return state !== undefined && state.expiredIds.has(requestId);
  }

  rememberExpired(threadKey: string, requestId: string): void {
    const state = this.getOrCreate(threadKey);
    state.expiredIds.add(requestId);
    if (state.expiredIds.size > this.maxExpiredPerThread) {
      const oldest = state.expiredIds.values().next().value;
      if (oldest !== undefined) state.expiredIds.delete(oldest);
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
    this.threads.get(threadKey)?.inFlight.delete(requestId);
  }

  record(threadKey: string, requestId: string, fingerprint: string, outcome: ScreenTabOutcome): void {
    const state = this.getOrCreate(threadKey);
    state.ledger.set(requestId, { fingerprint, outcome });
    if (state.ledger.size > this.maxEntriesPerThread) {
      const oldest = state.ledger.keys().next().value;
      if (oldest !== undefined) state.ledger.delete(oldest);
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
    };
    this.threads.set(threadKey, created);
    if (this.threads.size > this.maxTrackedThreads) {
      for (const [candidateKey, candidateState] of this.threads) {
        if (candidateKey !== threadKey && candidateState.inFlight.size === 0) {
          this.threads.delete(candidateKey);
          break;
        }
      }
    }
    return created;
  }
}
