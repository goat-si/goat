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
  cardsEqual,
  dedupeKeys,
  executeClearMachine,
  executeClearManifestOnly,
  executeUpsertLiveCards,
  groupDeleteKeysByShard,
  type EnvSyncState,
  type PendingEnvOp,
  type RustShellCardSyncContext,
  type RustShellCardSyncResult,
  type RustShellSyncOptions,
} from "./rustShellCardSyncExecutors";
import {
  createRustShellKvAdapter,
  type RustShellKvAdapter,
} from "./rustShellKvAdapter";
import {
  EnvOwnedKeysIndex,
  RUST_SHELL_ENV_KEYS_MAX_TX_BYTES,
  RUST_SHELL_ENV_KEYS_MAX_TX_OPS,
  compositeCardKey,
  loadPersistedEnvOwnedKeys,
  parseCompositeCardKey,
} from "./rustShellOwnedKeys";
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
  type RustShellSaveOutcome,
  type RustShellStoreNative,
  type RustShellSummary,
  type RustShellTrimReport,
} from "./rustShellStoreTypes";

export * from "./rustShellStoreTypes";
export { createRustShellKvAdapter, type RustShellKvAdapter } from "./rustShellKvAdapter";
export type { RustShellCardSyncResult, RustShellSyncOptions } from "./rustShellCardSyncExecutors";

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
  /**
   * Clears ONLY resumable KV manifests for `environmentId` (e.g. partial project subscriptions)
   * inside the serialized per-environment queue, superseding any pending deferred baseline save so
   * stale cursors can never resurrect on `flushPending()`, while leaving live `shell_cards` intact.
   */
  readonly clearManifestOnly?: (
    environmentId: string,
    kvDeletes: ReadonlyArray<string>,
    essential?: boolean,
  ) => Promise<RustShellSaveOutcome>;
  /**
   * Incrementally upserts/deletes live UI shell cards under `environmentId`'s serialized queue and
   * updates the sharded owned-keys index for `environmentId` atomically so `clearMachine(environmentId)`
   * removes 100% of live-only local and remote cards (zero surviving cards after environment clear/logout).
   */
  readonly upsertLiveCards?: (
    environmentId: string,
    upserts: ReadonlyArray<RustShellCardRecord>,
    deletes: ReadonlyArray<RustShellCardKey>,
    essential?: boolean,
    expectedClearRevision?: number,
  ) => Promise<RustShellSaveOutcome>;
  readonly clearAll: (essential?: boolean) => Promise<RustShellSaveOutcome>;
  /** Acquires a global-clear barrier blocking concurrent card/manifest writes until `endGlobalClear()`. */
  readonly beginGlobalClear?: () => Promise<void>;
  /** Releases the global-clear barrier acquired by `beginGlobalClear()`. */
  readonly endGlobalClear?: () => void;
  readonly flushPending: () => Promise<void>;
  readonly pendingCount: () => number;
  readonly hasPendingClear: (environmentId: string) => boolean;
  readonly hasPendingManifestClear?: (environmentId: string) => boolean;
  readonly drainInFlight: () => Promise<void>;
  readonly invalidateForGlobalClear: () => void;
  readonly resetTracking: (environmentId?: string) => void;
}

/**
 * Incremental delta sync for `shell_cards`. Serialized per environment, tracks complete
 * `(machineId, threadId)` identities, reconciles persisted keys after cold restart or partial
 * chunk deferral, and commits cursor/manifest KV atomically only after every card chunk succeeds.
 */
/** Module-level global-clear barrier inherited even by stores lazily activated mid-clear. */
let moduleGlobalClearsInFlight = 0;

export function createRustShellCardSync(
  native: RustShellStoreNative,
  options?: {
    readonly nowMs?: () => number;
    readonly onCommit?: () => void;
    readonly onClear?: (environmentId: string | null) => void;
    readonly getClearRevision?: () => number;
    readonly getClearedEnvironmentsSince?: (sinceRevision: number) => "all" | ReadonlySet<string>;
    readonly onError?: (op: string, cause: unknown) => void;
  },
): RustShellCardSync {
  const nowMs = options?.nowMs ?? (() => Date.now());
  // Map of envId -> { cards, index }
  // `null` card value means the key is known to exist in SQLite (loaded from persisted shards/legacy
  // manifest) without an in-memory record copy, so an incoming card with the same key will be
  // upserted and a missing card will be deleted with its exact `(machineId, threadId)`.
  const syncedByEnv = new Map<string, EnvSyncState>();
  const envQueues = new Map<string, Promise<void>>();
  const pendingByEnv = new Map<string, PendingEnvOp>();
  let globalClearEpoch = 0;
  let activeGlobalClears = 0;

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

  const ensureKnownState = async (
    environmentId: string,
    startEpoch: number,
  ): Promise<EnvSyncState> => {
    const existing = syncedByEnv.get(environmentId);
    if (existing !== undefined) return existing;
    const loaded = await loadPersistedEnvOwnedKeys(native, environmentId);
    if (globalClearEpoch === startEpoch) {
      syncedByEnv.set(environmentId, loaded);
    }
    return loaded;
  };

  const executorCtx: RustShellCardSyncContext = {
    native,
    nowMs,
    syncedByEnv,
    pendingByEnv,
    ensureKnownState,
    getGlobalClearEpoch: () => globalClearEpoch,
    isGlobalClearBlocked: () => activeGlobalClears > 0 || moduleGlobalClearsInFlight > 0,
    ...(options?.onCommit !== undefined ? { onCommit: options.onCommit } : {}),
    ...(options?.onClear !== undefined ? { onClear: options.onClear } : {}),
    ...(options?.getClearRevision !== undefined ? { getClearRevision: options.getClearRevision } : {}),
    ...(options?.getClearedEnvironmentsSince !== undefined
      ? { getClearedEnvironmentsSince: options.getClearedEnvironmentsSince }
      : {}),
    ...(options?.onError !== undefined ? { onError: options.onError } : {}),
  };

  const executeSync = async (
    environmentId: string,
    cards: ReadonlyArray<RustShellCardRecord>,
    startEpoch: number,
    syncOptions?: RustShellSyncOptions,
  ): Promise<RustShellCardSyncResult> => {
    if (activeGlobalClears > 0 || moduleGlobalClearsInFlight > 0 || globalClearEpoch !== startEpoch) {
      return { upserted: 0, deleted: 0, skipped: 0, outcome: { status: "deferred", reason: "cleared" } };
    }
    let knownState: EnvSyncState;
    try {
      knownState = await ensureKnownState(environmentId, startEpoch);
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
    if (activeGlobalClears > 0 || moduleGlobalClearsInFlight > 0 || globalClearEpoch !== startEpoch) {
      return { upserted: 0, deleted: 0, skipped: 0, outcome: { status: "deferred", reason: "cleared" } };
    }
    const previous = knownState.cards;
    const index = knownState.index;
    const next = new Map<string, RustShellCardRecord>();
    const upserts: Array<RustShellCardRecord> = [];
    const upsertedCompositeKeys = new Set<string>();
    let skipped = 0;

    for (const card of cards) {
      const key = compositeCardKey(card.machineId, card.threadId);
      next.set(key, card);
      const prev = previous.get(key);
      if (prev !== undefined && prev !== null && cardsEqual(prev, card)) {
        skipped += 1;
      } else {
        upserts.push(card);
        upsertedCompositeKeys.add(key);
      }
    }

    const rawDeletes: Array<RustShellCardKey> = [];
    for (const key of previous.keys()) {
      if (!next.has(key)) {
        const parsed = parseCompositeCardKey(key);
        if (parsed !== null) rawDeletes.push(parsed);
      }
    }
    const deletes = groupDeleteKeysByShard(rawDeletes, index);

    const survivingUnsharded: Array<RustShellCardKey> = [];
    for (const ck of index.unshardedKeys) {
      if (next.has(ck) && !upsertedCompositeKeys.has(ck)) {
        const parsed = parseCompositeCardKey(ck);
        if (parsed !== null) survivingUnsharded.push(parsed);
      }
    }

    const kvPuts = syncOptions?.kvPuts ?? [];
    const kvDeletes = syncOptions?.kvDeletes ?? [];
    const essential = syncOptions?.essential ?? false;
    const ts = syncOptions?.nowMs ?? nowMs();

    if (
      upserts.length === 0 &&
      deletes.length === 0 &&
      kvPuts.length === 0 &&
      kvDeletes.length === 0 &&
      !index.hasPendingMigrationOrCleanup()
    ) {
      pendingByEnv.delete(environmentId);
      return { upserted: 0, deleted: 0, skipped, outcome: { status: "saved" } };
    }

    const workingCards = new Map<string, RustShellCardRecord | null>(previous);

    try {
      // Single atomic transaction when total card ops AND bounded shard KV ops fit in one tx.
      if (upserts.length + deletes.length <= RUST_SHELL_MAX_CARDS_PER_TX) {
        const singleStager = index.beginTx();
        for (const card of upserts) singleStager.stageAdd(card.machineId, card.threadId);
        for (const key of survivingUnsharded) singleStager.stageAdd(key.machineId, key.threadId);
        for (const key of deletes) singleStager.stageRemove(key.machineId, key.threadId);
        for (const stray of index.strayShardKeys) singleStager.stageDeleteStrayShard(stray);
        const plan = singleStager.buildPlan(ts);
        if (
          plan.shardBytes <= RUST_SHELL_ENV_KEYS_MAX_TX_BYTES &&
          plan.kvOpCount + kvPuts.length + kvDeletes.length <= RUST_SHELL_ENV_KEYS_MAX_TX_OPS
        ) {
          if (globalClearEpoch !== startEpoch) {
            return { upserted: 0, deleted: 0, skipped, outcome: { status: "deferred", reason: "cleared" } };
          }
          const finalKvPuts = [...kvPuts, ...plan.kvPuts];
          const finalKvDeletes = dedupeKeys([...kvDeletes, ...plan.kvDeletes]);
          const outcome = await native.syncShellDelta(upserts, deletes, finalKvPuts, finalKvDeletes, essential);
          if (globalClearEpoch !== startEpoch) {
            return { upserted: 0, deleted: 0, skipped, outcome: { status: "deferred", reason: "cleared" } };
          }
          if (outcome.status === "saved") {
            plan.commit();
            syncedByEnv.set(environmentId, { cards: next, index });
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
      }

      // Large seed/update: chunk within <= 512 card ops, <= 512 KV ops, and <= 1 MiB shard payload
      // per transaction. Atomically invalidate caller `kvPuts` keys on the FIRST intermediate chunk
      // so an interrupted multi-chunk update can NEVER leave an old manifest pointing at mixed rows,
      // and republish `kvPuts` ONLY with the final chunk.
      const invalidatedKeysOnFirstChunk = kvPuts.map((entry) => entry.key);
      const reservedCallerOps = Math.max(
        kvPuts.length + kvDeletes.length,
        invalidatedKeysOnFirstChunk.length,
      ) + 1;
      const maxShardOpsPerChunk = Math.max(1, RUST_SHELL_ENV_KEYS_MAX_TX_OPS - reservedCallerOps);

      let committedUpserts = 0;
      let committedDeletes = 0;
      let isFirstChunk = true;
      let publishedFinalCallerKv = false;
      let upsertIdx = 0;
      let deleteIdx = 0;
      let unshardedIdx = 0;

      const stageAvailableStrays = (stager: ReturnType<EnvOwnedKeysIndex["beginTx"]>) => {
        for (const stray of index.strayShardKeys) {
          if (stager.kvOpCount + 1 > maxShardOpsPerChunk) break;
          stager.stageDeleteStrayShard(stray);
        }
      };

      const handleDeferral = (outcome: RustShellSaveOutcome): RustShellCardSyncResult => {
        syncedByEnv.set(environmentId, { cards: workingCards, index });
        pendingByEnv.set(environmentId, {
          kind: "sync",
          cards,
          ...(syncOptions !== undefined ? { options: syncOptions } : {}),
        });
        if (committedUpserts > 0 || committedDeletes > 0) options?.onCommit?.();
        return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome };
      };

      while (upsertIdx < upserts.length) {
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        const stager = index.beginTx();
        const chunk: Array<RustShellCardRecord> = [];
        while (upsertIdx < upserts.length && chunk.length < RUST_SHELL_MAX_CARDS_PER_TX) {
          const card = upserts[upsertIdx];
          if (card === undefined) break;
          const cost = stager.estimateAddCost(card.machineId, card.threadId);
          if (
            chunk.length > 0 &&
            (stager.kvOpCount + cost.ops > maxShardOpsPerChunk ||
              stager.shardBytes + cost.bytes > RUST_SHELL_ENV_KEYS_MAX_TX_BYTES)
          ) {
            break;
          }
          stager.stageAdd(card.machineId, card.threadId);
          chunk.push(card);
          upsertIdx += 1;
        }
        const hasMoreAfter =
          upsertIdx < upserts.length ||
          deleteIdx < deletes.length ||
          unshardedIdx < survivingUnsharded.length ||
          index.strayShardKeys.size > 0;
        const isFinal = !hasMoreAfter;
        const plan = stager.buildPlan(ts);
        const chunkKvPuts = isFinal ? [...kvPuts, ...plan.kvPuts] : plan.kvPuts;
        const chunkKvDeletes = dedupeKeys([
          ...(isFinal ? kvDeletes : isFirstChunk ? invalidatedKeysOnFirstChunk : []),
          ...plan.kvDeletes,
        ]);
        isFirstChunk = false;
        const outcome = await native.syncShellDelta(chunk, [], chunkKvPuts, chunkKvDeletes, essential);
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        if (outcome.status !== "saved") {
          return handleDeferral(outcome);
        }
        plan.commit();
        for (const card of chunk) {
          workingCards.set(compositeCardKey(card.machineId, card.threadId), card);
        }
        committedUpserts += chunk.length;
        if (isFinal) publishedFinalCallerKv = true;
      }

      while (deleteIdx < deletes.length) {
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        const stager = index.beginTx();
        const chunk: Array<RustShellCardKey> = [];
        while (deleteIdx < deletes.length && chunk.length < RUST_SHELL_MAX_CARDS_PER_TX) {
          const key = deletes[deleteIdx];
          if (key === undefined) break;
          const cost = stager.estimateRemoveCost(key.machineId, key.threadId);
          if (
            chunk.length > 0 &&
            (stager.kvOpCount + cost.ops > maxShardOpsPerChunk ||
              stager.shardBytes + cost.bytes > RUST_SHELL_ENV_KEYS_MAX_TX_BYTES)
          ) {
            break;
          }
          stager.stageRemove(key.machineId, key.threadId);
          chunk.push(key);
          deleteIdx += 1;
        }
        const hasMoreAfter =
          deleteIdx < deletes.length ||
          unshardedIdx < survivingUnsharded.length ||
          index.strayShardKeys.size > 0;
        const isFinal = !hasMoreAfter;
        const plan = stager.buildPlan(ts);
        const chunkKvPuts = isFinal ? [...kvPuts, ...plan.kvPuts] : plan.kvPuts;
        const chunkKvDeletes = dedupeKeys([
          ...(isFinal ? kvDeletes : isFirstChunk ? invalidatedKeysOnFirstChunk : []),
          ...plan.kvDeletes,
        ]);
        isFirstChunk = false;
        const outcome = await native.syncShellDelta([], chunk, chunkKvPuts, chunkKvDeletes, essential);
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        if (outcome.status !== "saved") {
          return handleDeferral(outcome);
        }
        plan.commit();
        for (const key of chunk) {
          workingCards.delete(compositeCardKey(key.machineId, key.threadId));
        }
        committedDeletes += chunk.length;
        if (isFinal) publishedFinalCallerKv = true;
      }

      // Drain any remaining unsharded migration keys, stray empty shards, or final caller KV puts.
      while (
        unshardedIdx < survivingUnsharded.length ||
        index.strayShardKeys.size > 0 ||
        !publishedFinalCallerKv
      ) {
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        const stager = index.beginTx();
        let stagedInChunk = 0;
        while (unshardedIdx < survivingUnsharded.length) {
          const key = survivingUnsharded[unshardedIdx];
          if (key === undefined) break;
          const cost = stager.estimateAddCost(key.machineId, key.threadId);
          if (
            stagedInChunk > 0 &&
            (stager.kvOpCount + cost.ops > maxShardOpsPerChunk ||
              stager.shardBytes + cost.bytes > RUST_SHELL_ENV_KEYS_MAX_TX_BYTES)
          ) {
            break;
          }
          stager.stageAdd(key.machineId, key.threadId);
          stagedInChunk += 1;
          unshardedIdx += 1;
        }
        stageAvailableStrays(stager);
        const plan = stager.buildPlan(ts);
        const straysRemaining = index.strayShardKeys.size - plan.kvDeletes.filter((k) => index.strayShardKeys.has(k)).length;
        const isFinal = unshardedIdx >= survivingUnsharded.length && straysRemaining <= 0;
        const chunkKvPuts = isFinal ? [...kvPuts, ...plan.kvPuts] : plan.kvPuts;
        const chunkKvDeletes = dedupeKeys([
          ...(isFinal ? kvDeletes : isFirstChunk ? invalidatedKeysOnFirstChunk : []),
          ...plan.kvDeletes,
        ]);
        isFirstChunk = false;
        const outcome = await native.syncShellDelta([], [], chunkKvPuts, chunkKvDeletes, essential);
        if (globalClearEpoch !== startEpoch) {
          return { upserted: committedUpserts, deleted: committedDeletes, skipped, outcome: { status: "deferred", reason: "cleared" } };
        }
        if (outcome.status !== "saved") {
          return handleDeferral(outcome);
        }
        plan.commit();
        if (isFinal) publishedFinalCallerKv = true;
      }

      syncedByEnv.set(environmentId, { cards: next, index });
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

  return {
    syncMachineCards: (environmentId, cards, syncOptions) => {
      const queuedEpoch = globalClearEpoch;
      return runExclusive(environmentId, () =>
        executeSync(environmentId, cards, queuedEpoch, syncOptions),
      );
    },
    clearMachine: (environmentId, clearOptions) => {
      options?.onClear?.(environmentId);
      const queuedEpoch = globalClearEpoch;
      return runExclusive(environmentId, () =>
        executeClearMachine(
          executorCtx,
          environmentId,
          clearOptions?.kvDeletes ?? [],
          clearOptions?.essential ?? true,
          queuedEpoch,
        ),
      );
    },
    clearManifestOnly: (environmentId, kvDeletes, essential = true) => {
      const queuedEpoch = globalClearEpoch;
      return runExclusive(environmentId, () =>
        executeClearManifestOnly(executorCtx, environmentId, kvDeletes, essential, queuedEpoch),
      );
    },
    upsertLiveCards: (environmentId, upserts, deletes, essential = false, expectedClearRevision) => {
      const queuedEpoch = globalClearEpoch;
      return runExclusive(environmentId, () =>
        executeUpsertLiveCards(
          executorCtx,
          environmentId,
          upserts,
          deletes,
          essential,
          queuedEpoch,
          expectedClearRevision,
        ),
      );
    },
    beginGlobalClear: async () => {
      activeGlobalClears += 1;
      globalClearEpoch += 1;
      pendingByEnv.clear();
      syncedByEnv.clear();
      options?.onClear?.(null);
      await Promise.allSettled([...envQueues.values()]);
    },
    endGlobalClear: () => {
      activeGlobalClears = Math.max(0, activeGlobalClears - 1);
      syncedByEnv.clear();
      pendingByEnv.clear();
      options?.onClear?.(null);
    },
    clearAll: async (essential = true) => {
      activeGlobalClears += 1;
      globalClearEpoch += 1;
      pendingByEnv.clear();
      syncedByEnv.clear();
      options?.onClear?.(null);
      try {
        await Promise.allSettled([...envQueues.values()]);
        const cardsOutcome = await native.clearAllShellCards(essential);
        if (cardsOutcome.status !== "saved") return cardsOutcome;
        const keysOutcome = await native.clearKvPrefix(RUST_SHELL_ENV_KEYS_PREFIX, essential);
        if (keysOutcome.status === "saved") {
          syncedByEnv.clear();
          pendingByEnv.clear();
          options?.onClear?.(null);
          options?.onCommit?.();
        }
        return keysOutcome;
      } finally {
        activeGlobalClears = Math.max(0, activeGlobalClears - 1);
        options?.onClear?.(null);
      }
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
            await executeClearMachine(executorCtx, environmentId, current.kvDeletes, true, flushEpoch);
          } else if (current.kind === "clear-manifest") {
            await executeClearManifestOnly(executorCtx, environmentId, current.kvDeletes, true, flushEpoch);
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
    hasPendingManifestClear: (environmentId) => {
      const kind = pendingByEnv.get(environmentId)?.kind;
      return kind === "clear" || kind === "clear-manifest";
    },
    drainInFlight: async () => {
      await Promise.allSettled([...envQueues.values()]);
    },
    invalidateForGlobalClear: () => {
      globalClearEpoch += 1;
      syncedByEnv.clear();
      pendingByEnv.clear();
      options?.onClear?.(null);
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
  readonly getShellCards?: (
    keys: ReadonlyArray<RustShellCardKey>,
  ) => Promise<ReadonlyArray<RustShellCardRecord>>;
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
    ...(typeof native.getShellCards === "function"
      ? {
          getShellCards: (keys: ReadonlyArray<RustShellCardKey>) => native.getShellCards!(keys),
        }
      : {}),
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
  readonly getClearRevision?: () => number;
  readonly getClearedEnvironmentsSince?: (sinceRevision: number) => "all" | ReadonlySet<string>;
  readonly bumpRevision: () => void;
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

/** Acquires the module-level global-clear barrier (blocks even stores lazily activated mid-clear). */
export async function beginRustShellGlobalClearBarrier(): Promise<void> {
  moduleGlobalClearsInFlight += 1;
  await activeRustShellStore?.cardSync.beginGlobalClear?.();
}

/** Releases the module-level global-clear barrier and notifies any currently active store. */
export function endRustShellGlobalClearBarrier(): void {
  moduleGlobalClearsInFlight = Math.max(0, moduleGlobalClearsInFlight - 1);
  activeRustShellStore?.cardSync.endGlobalClear?.();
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
  let clearRevision = 0;
  const clearLog: Array<{ readonly rev: number; readonly envId: string | null }> = [];
  const revListeners = new Set<() => void>();
  const bumpRevision = () => {
    revision += 1;
    for (const listener of revListeners) {
      try { listener(); } catch { /* best-effort */ }
    }
  };
  const getClearedEnvironmentsSince = (sinceRevision: number): "all" | ReadonlySet<string> => {
    if (sinceRevision >= clearRevision) return new Set<string>();
    const oldest = clearLog[0];
    if (oldest === undefined || oldest.rev > sinceRevision + 1) return "all";
    const cleared = new Set<string>();
    for (const entry of clearLog) {
      if (entry.rev <= sinceRevision) continue;
      if (entry.envId === null) return "all";
      cleared.add(entry.envId);
    }
    return cleared;
  };
  return {
    native,
    kvAdapter: createRustShellKvAdapter(native, { ...options, preserveDurableKeys: true }),
    cardSync: createRustShellCardSync(native, {
      ...(options?.nowMs !== undefined ? { nowMs: options.nowMs } : {}),
      ...(options?.onError !== undefined ? { onError: options.onError } : {}),
      onClear: (envId) => {
        clearRevision += 1;
        clearLog.push({ rev: clearRevision, envId });
        if (clearLog.length > 64) clearLog.shift();
      },
      getClearRevision: () => clearRevision,
      getClearedEnvironmentsSince,
      onCommit: bumpRevision,
    }),
    query: createRustShellQueryAdapter(native),
    getRevision: () => revision,
    getClearRevision: () => clearRevision,
    getClearedEnvironmentsSince,
    bumpRevision,
    subscribe: (listener) => {
      revListeners.add(listener);
      return () => {
        revListeners.delete(listener);
      };
    },
  };
}
