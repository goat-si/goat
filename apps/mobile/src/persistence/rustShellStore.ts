/**
 * Unified Rust Shell Store adapter for mobile (`GoatConversationCache` -> `goat2-client-cache` SQLite WAL).
 *
 * Eliminates the 3-way mobile SQLite duplication by routing:
 * - Bounded KV metadata writes/reads into Rust `kv_entries` (paginated hydration, native clear, bounded L0 cache)
 * - Incremental per-card delta upserts/deletes into Rust `shell_cards` keyed by `(machineId, threadId)`
 *   with per-environment serialization, persisted reconciliation across restarts/partial chunks, and
 *   atomic cursor/manifest publication
 * - Cursor-paged filtered search/sort (`queryShellCards`) and O(machines) counts (`shellSummary`) into Rust
 *   indexed SQL + FTS5.
 *
 * Hermes-safe: zero Node-only imports; lazy Expo native module resolution with deterministic JS fallback.
 */

import {
  createRustShellKvAdapter,
  type RustShellKvAdapter,
} from "./rustShellKvAdapter";
import {
  RUST_SHELL_DEFAULT_PAGE_LIMIT,
  RUST_SHELL_ENV_KEYS_PREFIX,
  RUST_SHELL_MAX_CARDS_PER_TX,
  RUST_SHELL_MAX_PAGE_LIMIT,
  type RustCardQueryCursor,
  type RustCardQueryFilter,
  type RustShellCardKey,
  type RustShellCardRecord,
  type RustShellCardsPage,
  type RustShellKvEntry,
  type RustShellSaveOutcome,
  type RustShellStoreNative,
  type RustShellSummary,
  type RustShellTrimReport,
} from "./rustShellStoreTypes";

export * from "./rustShellStoreTypes";
export { createRustShellKvAdapter, type RustShellKvAdapter } from "./rustShellKvAdapter";

export interface RustShellCardSyncResult {
  readonly upserted: number;
  readonly deleted: number;
  readonly skipped: number;
  readonly outcome: RustShellSaveOutcome;
}

export interface RustShellSyncOptions {
  readonly kvPuts?: ReadonlyArray<RustShellKvEntry>;
  readonly kvDeletes?: ReadonlyArray<string>;
  readonly essential?: boolean;
  readonly nowMs?: number;
}

export interface RustShellCardSync {
  /**
   * Serializes per `environmentId`, tracks complete `(machineId, threadId)` primary keys (including
   * remote fleet cards hosted under `environmentId`), reconciles persisted keys after restart or
   * partial deferral, and publishes `kvPuts`/`kvDeletes` only once all card deltas succeed.
   */
  readonly syncMachineCards: (
    environmentId: string,
    cards: ReadonlyArray<RustShellCardRecord>,
    options?: RustShellSyncOptions,
  ) => Promise<RustShellCardSyncResult>;
  readonly clearMachine: (
    environmentId: string,
    options?: { readonly kvDeletes?: ReadonlyArray<string>; readonly essential?: boolean },
  ) => Promise<RustShellSaveOutcome>;
  readonly clearAll: (essential?: boolean) => Promise<RustShellSaveOutcome>;
  readonly flushPending: () => Promise<void>;
  readonly pendingCount: () => number;
  readonly hasPendingClear: (environmentId: string) => boolean;
  readonly drainInFlight: () => Promise<void>;
  readonly invalidateForGlobalClear: () => void;
  readonly resetTracking: (environmentId?: string) => void;
}

function compositeKey(machineId: string, threadId: string): string {
  return JSON.stringify([machineId, threadId]);
}

function parseCompositeKey(key: string): RustShellCardKey | null {
  try {
    const parsed: unknown = JSON.parse(key);
    if (
      Array.isArray(parsed) &&
      parsed.length === 2 &&
      typeof parsed[0] === "string" &&
      typeof parsed[1] === "string"
    ) {
      return { machineId: parsed[0], threadId: parsed[1] };
    }
  } catch {
    // Malformed key ignored.
  }
  return null;
}

function envKeysManifestKey(environmentId: string): string {
  return `${RUST_SHELL_ENV_KEYS_PREFIX}${environmentId}`;
}

function encodeOwnedKeysManifest(keys: ReadonlyMap<string, RustShellCardRecord | null>): string {
  const pairs: Array<readonly [string, string]> = [];
  for (const key of keys.keys()) {
    const parsed = parseCompositeKey(key);
    if (parsed !== null) pairs.push([parsed.machineId, parsed.threadId]);
  }
  return JSON.stringify({ v: 1, keys: pairs });
}

function decodeOwnedKeysManifest(raw: string): Array<RustShellCardKey> | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const obj = parsed as { readonly v?: unknown; readonly keys?: unknown };
    if (obj.v !== 1 || !Array.isArray(obj.keys)) return null;
    const out: Array<RustShellCardKey> = [];
    for (const item of obj.keys) {
      if (
        Array.isArray(item) &&
        item.length === 2 &&
        typeof item[0] === "string" &&
        typeof item[1] === "string"
      ) {
        out.push({ machineId: item[0], threadId: item[1] });
      }
    }
    return out;
  } catch {
    return null;
  }
}

function cardsEqual(a: RustShellCardRecord, b: RustShellCardRecord): boolean {
  if (a === b) return true;
  return (
    a.machineId === b.machineId &&
    a.threadId === b.threadId &&
    a.projectId === b.projectId &&
    (a.parentThreadId ?? null) === (b.parentThreadId ?? null) &&
    a.title === b.title &&
    a.status === b.status &&
    a.running === b.running &&
    a.needsYou === b.needsYou &&
    a.archived === b.archived &&
    a.updatedAtMs === b.updatedAtMs &&
    a.cardSeq === b.cardSeq &&
    (a.payload ?? "") === (b.payload ?? "")
  );
}

interface PendingEnvSync {
  readonly kind: "sync";
  readonly cards: ReadonlyArray<RustShellCardRecord>;
  readonly options?: RustShellSyncOptions;
}

interface PendingEnvClear {
  readonly kind: "clear";
  readonly kvDeletes: ReadonlyArray<string>;
}

/**
 * Incremental delta sync for `shell_cards`. Serialized per environment, tracks complete
 * `(machineId, threadId)` identities, reconciles persisted keys after cold restart or partial
 * chunk deferral, and commits cursor/manifest KV atomically only after every card chunk succeeds.
 */
export function createRustShellCardSync(
  native: RustShellStoreNative,
  options?: {
    readonly nowMs?: () => number;
    readonly onCommit?: () => void;
    readonly onError?: (op: string, cause: unknown) => void;
  },
): RustShellCardSync {
  const nowMs = options?.nowMs ?? (() => Date.now());
  // Map of envId -> Map<compositeKey(machineId, threadId), RustShellCardRecord | null>
  // `null` value means the key is known to exist in SQLite (loaded from persisted manifest) without
  // an in-memory record copy, so an incoming card with the same key will be upserted and a missing
  // card will be deleted with its exact `(machineId, threadId)`.
  const syncedByEnv = new Map<string, Map<string, RustShellCardRecord | null>>();
  const envQueues = new Map<string, Promise<void>>();
  const pendingByEnv = new Map<string, PendingEnvSync | PendingEnvClear>();
  let globalClearEpoch = 0;

  const runExclusive = <T>(environmentId: string, task: () => Promise<T>): Promise<T> => {
    const prev = envQueues.get(environmentId) ?? Promise.resolve();
    const next = prev.then(task);
    // Settled tail absorbs rejections so catching `next` never leaves a second unhandled rejection.
    const tail = next
      .then(
        () => undefined,
        () => undefined,
      )
      .finally(() => {
        if (envQueues.get(environmentId) === tail) {
          envQueues.delete(environmentId);
        }
      });
    envQueues.set(environmentId, tail);
    return next;
  };

  /** Discovers persisted `(machineId, threadId)` keys owned by `environmentId` on first use after restart. */
  const loadPersistedOwnedKeys = async (
    environmentId: string,
  ): Promise<Map<string, RustShellCardRecord | null>> => {
    const owned = new Map<string, RustShellCardRecord | null>();
    const manifestEntry = await native.getKv(envKeysManifestKey(environmentId), null);
    if (manifestEntry !== null) {
      const parsed = decodeOwnedKeysManifest(manifestEntry.value);
      if (parsed !== null) {
        for (const key of parsed) {
          owned.set(compositeKey(key.machineId, key.threadId), null);
        }
      }
    }
    // If no manifest exists yet (e.g. crash before manifest commit), scan only the injective local
    // tuple `JSON.stringify([environmentId, environmentId])` — never raw `environmentId`, which
    // could collide with another environment's encoded remote tuple (e.g. literal env `["A","B"]`).
    if (manifestEntry === null) {
      const localTupleId = JSON.stringify([environmentId, environmentId]);
      let cursor: RustCardQueryCursor | null = null;
      while (true) {
        const page = await native.queryShellCards(
          { machineId: localTupleId },
          cursor,
          RUST_SHELL_MAX_PAGE_LIMIT,
        );
        for (const card of page.cards) {
          owned.set(compositeKey(card.machineId, card.threadId), card);
        }
        cursor = page.nextCursor ?? null;
        if (!page.hasMore || cursor === null) break;
      }
    }
    return owned;
  };

  const ensureKnownState = async (
    environmentId: string,
    startEpoch: number,
  ): Promise<Map<string, RustShellCardRecord | null>> => {
    const existing = syncedByEnv.get(environmentId);
    if (existing !== undefined) return existing;
    const loaded = await loadPersistedOwnedKeys(environmentId);
    if (globalClearEpoch === startEpoch) {
      syncedByEnv.set(environmentId, loaded);
    }
    return loaded;
  };

  const executeSync = async (
    environmentId: string,
    cards: ReadonlyArray<RustShellCardRecord>,
    startEpoch: number,
    syncOptions?: RustShellSyncOptions,
  ): Promise<RustShellCardSyncResult> => {
    if (globalClearEpoch !== startEpoch) {
      return { upserted: 0, deleted: 0, skipped: 0, outcome: { status: "deferred", reason: "cleared" } };
    }
    let previous: Map<string, RustShellCardRecord | null>;
    try {
      previous = await ensureKnownState(environmentId, startEpoch);
    } catch (cause) {
      if (globalClearEpoch === startEpoch) {
        pendingByEnv.set(environmentId, {
          kind: "sync",
          cards,
          ...(syncOptions !== undefined ? { options: syncOptions } : {}),
        });
      }
      options?.onError?.("reconcile", cause);
      throw cause;
    }
    if (globalClearEpoch !== startEpoch) {
      return { upserted: 0, deleted: 0, skipped: 0, outcome: { status: "deferred", reason: "cleared" } };
    }
    const next = new Map<string, RustShellCardRecord>();
    const upserts: Array<RustShellCardRecord> = [];
    let skipped = 0;

    for (const card of cards) {
      const key = compositeKey(card.machineId, card.threadId);
      next.set(key, card);
      const prev = previous.get(key);
      if (prev !== undefined && prev !== null && cardsEqual(prev, card)) {
        skipped += 1;
      } else {
        upserts.push(card);
      }
    }

    const deletes: Array<RustShellCardKey> = [];
    for (const key of previous.keys()) {
      if (!next.has(key)) {
        const parsed = parseCompositeKey(key);
        if (parsed !== null) deletes.push(parsed);
      }
    }

    const kvPuts = syncOptions?.kvPuts ?? [];
    const kvDeletes = syncOptions?.kvDeletes ?? [];
    const essential = syncOptions?.essential ?? false;
    const ts = syncOptions?.nowMs ?? nowMs();

    if (upserts.length === 0 && deletes.length === 0 && kvPuts.length === 0 && kvDeletes.length === 0) {
      pendingByEnv.delete(environmentId);
      return { upserted: 0, deleted: 0, skipped, outcome: { status: "saved" } };
    }

    // Track owned keys in SQLite so cold restarts and partial deferrals never orphan remote cards.
    const workingState = new Map<string, RustShellCardRecord | null>(previous);
    const manifestEntry = (state: ReadonlyMap<string, RustShellCardRecord | null>): RustShellKvEntry => ({
      key: envKeysManifestKey(environmentId),
      value: encodeOwnedKeysManifest(state),
      version: 1,
      updatedAtMs: ts,
      expiresAtMs: null,
    });

    try {
      // Single atomic transaction when total card ops (upserts + deletes) fit within one transaction.
      if (upserts.length + deletes.length <= RUST_SHELL_MAX_CARDS_PER_TX) {
        if (globalClearEpoch !== startEpoch) {
          return { upserted: 0, deleted: 0, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        const finalKvPuts = [...kvPuts, manifestEntry(next)];
        const outcome = await native.syncShellDelta(upserts, deletes, finalKvPuts, kvDeletes, essential);
        if (globalClearEpoch !== startEpoch) {
          return { upserted: 0, deleted: 0, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        if (outcome.status === "saved") {
          syncedByEnv.set(environmentId, next);
          pendingByEnv.delete(environmentId);
          options?.onCommit?.();
          return { upserted: upserts.length, deleted: deletes.length, skipped, outcome };
        }
        pendingByEnv.set(environmentId, {
          kind: "sync",
          cards,
          ...(syncOptions !== undefined ? { options: syncOptions } : {}),
        });
        return { upserted: 0, deleted: 0, skipped, outcome };
      }

      // Large seed/update: chunk within 512 card ops per transaction.
      // Atomically invalidate caller `kvPuts` keys (e.g. baseline manifest/cursor) on the FIRST
      // intermediate chunk so an interrupted multi-chunk update can NEVER leave an old manifest
      // pointing at mixed new+old card rows, and republish `kvPuts` ONLY with the final chunk.
      const invalidatedKeysOnFirstChunk = kvPuts.map((entry) => entry.key);
      let committedUpserts = 0;
      let committedDeletes = 0;
      let isFirstChunk = true;
      const totalUpsertChunks = Math.ceil(upserts.length / RUST_SHELL_MAX_CARDS_PER_TX);
      const totalDeleteChunks = Math.ceil(deletes.length / RUST_SHELL_MAX_CARDS_PER_TX);

      for (let idx = 0; idx < totalUpsertChunks; idx++) {
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        const chunk = upserts.slice(
          idx * RUST_SHELL_MAX_CARDS_PER_TX,
          (idx + 1) * RUST_SHELL_MAX_CARDS_PER_TX,
        );
        for (const card of chunk) {
          workingState.set(compositeKey(card.machineId, card.threadId), card);
        }
        const isFinal = idx === totalUpsertChunks - 1 && totalDeleteChunks === 0;
        const chunkKvPuts = isFinal
          ? [...kvPuts, manifestEntry(workingState)]
          : [manifestEntry(workingState)];
        const chunkKvDeletes = isFinal
          ? kvDeletes
          : isFirstChunk
            ? invalidatedKeysOnFirstChunk
            : [];
        isFirstChunk = false;
        const outcome = await native.syncShellDelta(chunk, [], chunkKvPuts, chunkKvDeletes, essential);
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        if (outcome.status !== "saved") {
          // Roll back the uncommitted chunk from `workingState` while keeping all earlier committed chunks.
          for (const card of chunk) {
            const key = compositeKey(card.machineId, card.threadId);
            if (previous.has(key)) workingState.set(key, previous.get(key)!);
            else workingState.delete(key);
          }
          syncedByEnv.set(environmentId, workingState);
          pendingByEnv.set(environmentId, {
            kind: "sync",
            cards,
            ...(syncOptions !== undefined ? { options: syncOptions } : {}),
          });
          if (committedUpserts > 0) options?.onCommit?.();
          return {
            upserted: committedUpserts,
            deleted: committedDeletes,
            skipped,
            outcome,
          };
        }
        committedUpserts += chunk.length;
      }

      for (let idx = 0; idx < totalDeleteChunks; idx++) {
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        const chunk = deletes.slice(
          idx * RUST_SHELL_MAX_CARDS_PER_TX,
          (idx + 1) * RUST_SHELL_MAX_CARDS_PER_TX,
        );
        for (const key of chunk) {
          workingState.delete(compositeKey(key.machineId, key.threadId));
        }
        const isFinal = idx === totalDeleteChunks - 1;
        const chunkKvPuts = isFinal
          ? [...kvPuts, manifestEntry(workingState)]
          : [manifestEntry(workingState)];
        const chunkKvDeletes = isFinal
          ? kvDeletes
          : isFirstChunk
            ? invalidatedKeysOnFirstChunk
            : [];
        isFirstChunk = false;
        const outcome = await native.syncShellDelta([], chunk, chunkKvPuts, chunkKvDeletes, essential);
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        if (outcome.status !== "saved") {
          for (const key of chunk) {
            const ck = compositeKey(key.machineId, key.threadId);
            if (previous.has(ck)) workingState.set(ck, previous.get(ck)!);
          }
          syncedByEnv.set(environmentId, workingState);
          pendingByEnv.set(environmentId, {
            kind: "sync",
            cards,
            ...(syncOptions !== undefined ? { options: syncOptions } : {}),
          });
          if (committedUpserts > 0 || committedDeletes > 0) options?.onCommit?.();
          return {
            upserted: committedUpserts,
            deleted: committedDeletes,
            skipped,
            outcome,
          };
        }
        committedDeletes += chunk.length;
      }

      syncedByEnv.set(environmentId, next);
      pendingByEnv.delete(environmentId);
      options?.onCommit?.();
      return {
        upserted: committedUpserts,
        deleted: committedDeletes,
        skipped,
        outcome: { status: "saved" },
      };
    } catch (cause) {
      // Force persisted reconciliation on the next sync so partial progress is never lost.
      syncedByEnv.delete(environmentId);
      if (globalClearEpoch === startEpoch) {
        pendingByEnv.set(environmentId, {
          kind: "sync",
          cards,
          ...(syncOptions !== undefined ? { options: syncOptions } : {}),
        });
      }
      options?.onError?.("syncMachineCards", cause);
      throw cause;
    }
  };

  const executeClearMachine = async (
    environmentId: string,
    kvDeletes: ReadonlyArray<string>,
    essential: boolean,
    startEpoch: number,
  ): Promise<RustShellSaveOutcome> => {
    if (globalClearEpoch !== startEpoch) {
      return { status: "saved" };
    }
    // Supersede any older pending sync immediately so a failed or rejected clear can never replay it.
    pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
    try {
      const owned = await ensureKnownState(environmentId, startEpoch);
      if (globalClearEpoch !== startEpoch) {
        return { status: "saved" };
      }
      const deleteKeys: Array<RustShellCardKey> = [];
      for (const key of owned.keys()) {
        const parsed = parseCompositeKey(key);
        if (parsed !== null) deleteKeys.push(parsed);
      }
      const allKvDeletes = [...kvDeletes, envKeysManifestKey(environmentId)];
      const workingState = new Map<string, RustShellCardRecord | null>(owned);

      if (deleteKeys.length === 0) {
        const outcome = await native.syncShellDelta([], [], [], allKvDeletes, essential);
        if (globalClearEpoch !== startEpoch) return { status: "saved" };
        if (outcome.status === "saved") {
          syncedByEnv.set(environmentId, new Map());
          pendingByEnv.delete(environmentId);
          options?.onCommit?.();
        } else {
          pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
        }
        return outcome;
      }

      const totalChunks = Math.ceil(deleteKeys.length / RUST_SHELL_MAX_CARDS_PER_TX);
      for (let idx = 0; idx < totalChunks; idx++) {
        if (globalClearEpoch !== startEpoch) return { status: "saved" };
        const chunk = deleteKeys.slice(
          idx * RUST_SHELL_MAX_CARDS_PER_TX,
          (idx + 1) * RUST_SHELL_MAX_CARDS_PER_TX,
        );
        for (const key of chunk) {
          workingState.delete(compositeKey(key.machineId, key.threadId));
        }
        const isFirst = idx === 0;
        const isFinal = idx === totalChunks - 1;
        // Delete caller KV manifests on chunk 0 so partial clears never leave a readable cursor/manifest.
        const chunkKvDeletes = isFinal
          ? isFirst
            ? allKvDeletes
            : [envKeysManifestKey(environmentId)]
          : isFirst
            ? kvDeletes
            : [];
        const outcome = await native.syncShellDelta(
          [],
          chunk,
          isFinal
            ? []
            : [
                {
                  key: envKeysManifestKey(environmentId),
                  value: encodeOwnedKeysManifest(workingState),
                  version: 1,
                  updatedAtMs: nowMs(),
                  expiresAtMs: null,
                },
              ],
          chunkKvDeletes,
          essential,
        );
        if (globalClearEpoch !== startEpoch) return { status: "saved" };
        if (outcome.status !== "saved") {
          for (const key of chunk) {
            const ck = compositeKey(key.machineId, key.threadId);
            if (owned.has(ck)) workingState.set(ck, owned.get(ck)!);
          }
          syncedByEnv.set(environmentId, workingState);
          pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
          return outcome;
        }
      }
      syncedByEnv.set(environmentId, new Map());
      pendingByEnv.delete(environmentId);
      options?.onCommit?.();
      return { status: "saved" };
    } catch (cause) {
      syncedByEnv.delete(environmentId);
      if (globalClearEpoch === startEpoch) {
        pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
      }
      options?.onError?.("clearMachine", cause);
      throw cause;
    }
  };

  return {
    syncMachineCards: (environmentId, cards, syncOptions) => {
      const queuedEpoch = globalClearEpoch;
      return runExclusive(environmentId, () =>
        executeSync(environmentId, cards, queuedEpoch, syncOptions),
      );
    },
    clearMachine: (environmentId, clearOptions) => {
      const queuedEpoch = globalClearEpoch;
      return runExclusive(environmentId, () =>
        executeClearMachine(
          environmentId,
          clearOptions?.kvDeletes ?? [],
          clearOptions?.essential ?? true,
          queuedEpoch,
        ),
      );
    },
    clearAll: async (essential = true) => {
      globalClearEpoch += 1;
      pendingByEnv.clear();
      // Wait for in-flight per-env queues before wiping global shell state.
      await Promise.allSettled([...envQueues.values()]);
      const cardsOutcome = await native.clearAllShellCards(essential);
      if (cardsOutcome.status !== "saved") return cardsOutcome;
      const keysOutcome = await native.clearKvPrefix(RUST_SHELL_ENV_KEYS_PREFIX, essential);
      if (keysOutcome.status === "saved") {
        syncedByEnv.clear();
        pendingByEnv.clear();
        options?.onCommit?.();
      }
      return keysOutcome;
    },
    flushPending: async () => {
      const flushEpoch = globalClearEpoch;
      const entries = [...pendingByEnv.entries()];
      for (const [environmentId, pending] of entries) {
        if (globalClearEpoch !== flushEpoch) return;
        await runExclusive(environmentId, async () => {
          if (globalClearEpoch !== flushEpoch) return;
          const current = pendingByEnv.get(environmentId);
          if (current !== pending) return;
          if (current.kind === "clear") {
            await executeClearMachine(environmentId, current.kvDeletes, true, flushEpoch);
          } else {
            await executeSync(environmentId, current.cards, flushEpoch, {
              ...current.options,
              essential: true,
            });
          }
        });
      }
    },
    pendingCount: () => pendingByEnv.size,
    hasPendingClear: (environmentId) => pendingByEnv.get(environmentId)?.kind === "clear",
    drainInFlight: async () => {
      await Promise.allSettled([...envQueues.values()]);
    },
    invalidateForGlobalClear: () => {
      globalClearEpoch += 1;
      syncedByEnv.clear();
      pendingByEnv.clear();
    },
    resetTracking: (environmentId) => {
      if (environmentId === undefined) {
        syncedByEnv.clear();
        pendingByEnv.clear();
      } else {
        syncedByEnv.delete(environmentId);
        pendingByEnv.delete(environmentId);
      }
    },
  };
}

export interface RustShellQueryAdapter {
  readonly queryCards: (
    filter: RustCardQueryFilter,
    cursor?: RustCardQueryCursor | null,
    limit?: number,
  ) => Promise<RustShellCardsPage>;
  readonly shellSummary: () => Promise<RustShellSummary>;
  readonly trimMemory: () => Promise<RustShellTrimReport>;
}

export function createRustShellQueryAdapter(native: RustShellStoreNative): RustShellQueryAdapter {
  return {
    queryCards: (filter, cursor = null, limit = RUST_SHELL_DEFAULT_PAGE_LIMIT) =>
      native.queryShellCards(
        filter,
        cursor,
        Math.max(1, Math.min(RUST_SHELL_MAX_PAGE_LIMIT, Math.floor(limit))),
      ),
    shellSummary: () => native.shellSummary(),
    trimMemory: () => native.trimMemory(),
  };
}

export interface ActiveRustShellStore {
  readonly native: RustShellStoreNative;
  readonly kvAdapter: RustShellKvAdapter;
  readonly cardSync: RustShellCardSync;
  readonly query: RustShellQueryAdapter;
  readonly getRevision: () => number;
  readonly subscribe: (listener: () => void) => () => void;
}

let activeRustShellStore: ActiveRustShellStore | null = null;
const activeStoreListeners = new Set<() => void>();

function notifyActiveStoreListeners(): void {
  for (const listener of activeStoreListeners) {
    try {
      listener();
    } catch {
      // Listener errors must never break store activation.
    }
  }
}

export function getActiveRustShellStore(): ActiveRustShellStore | null {
  return activeRustShellStore;
}

export function setActiveRustShellStore(store: ActiveRustShellStore | null): void {
  if (activeRustShellStore === store) return;
  activeRustShellStore = store;
  notifyActiveStoreListeners();
}

export function subscribeActiveRustShellStore(listener: () => void): () => void {
  activeStoreListeners.add(listener);
  return () => {
    activeStoreListeners.delete(listener);
  };
}

export function createActiveRustShellStore(
  native: RustShellStoreNative,
  options?: {
    readonly nowMs?: () => number;
    readonly isEssential?: () => boolean;
    readonly onError?: (op: string, cause: unknown) => void;
  },
): ActiveRustShellStore {
  let revision = 0;
  const revListeners = new Set<() => void>();
  const bumpRevision = () => {
    revision += 1;
    for (const listener of revListeners) {
      try {
        listener();
      } catch {
        // Best-effort revision notification.
      }
    }
  };
  return {
    native,
    kvAdapter: createRustShellKvAdapter(native, options),
    cardSync: createRustShellCardSync(native, {
      ...(options?.nowMs !== undefined ? { nowMs: options.nowMs } : {}),
      ...(options?.onError !== undefined ? { onError: options.onError } : {}),
      onCommit: bumpRevision,
    }),
    query: createRustShellQueryAdapter(native),
    getRevision: () => revision,
    subscribe: (listener) => {
      revListeners.add(listener);
      return () => {
        revListeners.delete(listener);
      };
    },
  };
}
