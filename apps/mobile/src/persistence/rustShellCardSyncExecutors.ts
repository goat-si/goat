import {
  EnvOwnedKeysIndex,
  RUST_SHELL_ENV_KEYS_MAX_TX_BYTES,
  RUST_SHELL_ENV_KEYS_MAX_TX_OPS,
  compositeCardKey,
  parseCompositeCardKey,
} from "./rustShellOwnedKeys";
import {
  RUST_SHELL_MAX_CARDS_PER_TX,
  type RustShellCardKey,
  type RustShellCardRecord,
  type RustShellKvEntry,
  type RustShellSaveOutcome,
  type RustShellStoreNative,
} from "./rustShellStoreTypes";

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

export interface EnvSyncState {
  readonly cards: Map<string, RustShellCardRecord | null>;
  readonly index: EnvOwnedKeysIndex;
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

interface PendingEnvManifestClear {
  readonly kind: "clear-manifest";
  readonly kvDeletes: ReadonlyArray<string>;
}

export type PendingEnvOp = PendingEnvSync | PendingEnvClear | PendingEnvManifestClear;

export interface RustShellCardSyncContext {
  readonly native: RustShellStoreNative;
  readonly nowMs: () => number;
  readonly syncedByEnv: Map<string, EnvSyncState>;
  readonly pendingByEnv: Map<string, PendingEnvOp>;
  readonly ensureKnownState: (environmentId: string, startEpoch: number) => Promise<EnvSyncState>;
  readonly getGlobalClearEpoch: () => number;
  readonly isGlobalClearBlocked: () => boolean;
  readonly onCommit?: () => void;
  readonly onClear?: (environmentId: string | null) => void;
  readonly getClearRevision?: () => number;
  readonly getClearedEnvironmentsSince?: (sinceRevision: number) => "all" | ReadonlySet<string>;
  readonly onError?: (op: string, cause: unknown) => void;
}

export function dedupeKeys(keys: ReadonlyArray<string>): Array<string> {
  if (keys.length <= 1) return [...keys];
  return [...new Set(keys)];
}

export function groupDeleteKeysByShard(
  keys: ReadonlyArray<RustShellCardKey>,
  index: EnvOwnedKeysIndex,
): Array<RustShellCardKey> {
  if (keys.length <= 1) return [...keys];
  const byShard = new Map<string, Array<RustShellCardKey>>();
  for (const key of keys) {
    const bucketKey = index.shardKeyFor(compositeCardKey(key.machineId, key.threadId)) ?? "";
    let list = byShard.get(bucketKey);
    if (list === undefined) {
      list = [];
      byShard.set(bucketKey, list);
    }
    list.push(key);
  }
  const ordered: Array<RustShellCardKey> = [];
  for (const list of byShard.values()) {
    for (const key of list) ordered.push(key);
  }
  return ordered;
}

export function cardsEqual(a: RustShellCardRecord, b: RustShellCardRecord): boolean {
  if (a === b) return true;
  return (
    a.machineId === b.machineId &&
    a.threadId === b.threadId &&
    a.projectId === b.projectId &&
    (a.parentThreadId ?? null) === (b.parentThreadId ?? null) &&
    (a.launcherKey ?? null) === (b.launcherKey ?? null) &&
    (a.isRoot ?? true) === (b.isRoot ?? true) &&
    (a.priorityFlags ?? 0) === (b.priorityFlags ?? 0) &&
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

export async function executeClearMachine(
  ctx: RustShellCardSyncContext,
  environmentId: string,
  kvDeletes: ReadonlyArray<string>,
  essential: boolean,
  startEpoch: number,
): Promise<RustShellSaveOutcome> {
  if (ctx.getGlobalClearEpoch() !== startEpoch) {
    return { status: "saved" };
  }
  // Supersede any older pending sync immediately so a failed or rejected clear can never replay it.
  ctx.pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
  try {
    const knownState = await ctx.ensureKnownState(environmentId, startEpoch);
    if (ctx.getGlobalClearEpoch() !== startEpoch) {
      return { status: "saved" };
    }
    const owned = knownState.cards;
    const index = knownState.index;
    const rawDeleteKeys: Array<RustShellCardKey> = [];
    for (const key of owned.keys()) {
      const parsed = parseCompositeCardKey(key);
      if (parsed !== null) rawDeleteKeys.push(parsed);
    }
    const deleteKeys = groupDeleteKeysByShard(rawDeleteKeys, index);
    const workingCards = new Map<string, RustShellCardRecord | null>(owned);

    if (deleteKeys.length === 0) {
      const allDeletes = dedupeKeys([
        ...kvDeletes,
        ...index.shards.keys(),
        ...index.strayShardKeys,
        ...(index.legacyKey !== null ? [index.legacyKey] : []),
      ]);
      for (let offset = 0; offset < allDeletes.length; offset += RUST_SHELL_ENV_KEYS_MAX_TX_OPS) {
        const slice = allDeletes.slice(offset, offset + RUST_SHELL_ENV_KEYS_MAX_TX_OPS);
        const outcome = await ctx.native.syncShellDelta([], [], [], slice, essential);
        if (ctx.getGlobalClearEpoch() !== startEpoch) return { status: "saved" };
        if (outcome.status !== "saved") {
          ctx.pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
          return outcome;
        }
        for (const key of slice) {
          index.shards.delete(key);
          index.strayShardKeys.delete(key);
          if (key === index.legacyKey) index.hasLegacyManifest = false;
        }
      }
      index.clear();
      ctx.syncedByEnv.set(environmentId, { cards: new Map(), index });
      ctx.pendingByEnv.delete(environmentId);
      ctx.onClear?.(environmentId);
      ctx.onCommit?.();
      return { status: "saved" };
    }

    const maxShardOpsPerChunk = Math.max(
      1,
      RUST_SHELL_ENV_KEYS_MAX_TX_OPS - kvDeletes.length - 1,
    );
    let deleteIdx = 0;
    let isFirst = true;
    let clearedLegacy = false;

    while (deleteIdx < deleteKeys.length) {
      if (ctx.getGlobalClearEpoch() !== startEpoch) return { status: "saved" };
      const stager = index.beginTx();
      const chunk: Array<RustShellCardKey> = [];
      while (deleteIdx < deleteKeys.length && chunk.length < RUST_SHELL_MAX_CARDS_PER_TX) {
        const key = deleteKeys[deleteIdx];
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
      const isFinalCardChunk = deleteIdx >= deleteKeys.length;
      if (isFinalCardChunk) {
        for (const stray of index.strayShardKeys) {
          if (stager.kvOpCount + 1 > maxShardOpsPerChunk) break;
          stager.stageDeleteStrayShard(stray);
        }
      }
      const plan = stager.buildPlan(ctx.nowMs(), { forceDeleteLegacyKey: isFinalCardChunk });
      // Delete caller KV manifests on chunk 0 so partial clears never leave a readable cursor/manifest.
      const chunkKvDeletes = dedupeKeys([
        ...(isFirst ? kvDeletes : []),
        ...plan.kvDeletes,
      ]);
      isFirst = false;
      const outcome = await ctx.native.syncShellDelta([], chunk, plan.kvPuts, chunkKvDeletes, essential);
      if (ctx.getGlobalClearEpoch() !== startEpoch) return { status: "saved" };
      if (outcome.status !== "saved") {
        ctx.syncedByEnv.set(environmentId, { cards: workingCards, index });
        ctx.pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
        return outcome;
      }
      plan.commit();
      for (const key of chunk) {
        workingCards.delete(compositeCardKey(key.machineId, key.threadId));
      }
      if (isFinalCardChunk && (index.legacyKey === null || chunkKvDeletes.includes(index.legacyKey))) {
        clearedLegacy = true;
      }
    }

    // Sweep any residual stray shards or legacy key if they exceeded a single final chunk's op cap.
    const residualDeletes = dedupeKeys([
      ...index.shards.keys(),
      ...index.strayShardKeys,
      ...(!clearedLegacy && index.legacyKey !== null ? [index.legacyKey] : []),
    ]);
    for (let offset = 0; offset < residualDeletes.length; offset += RUST_SHELL_ENV_KEYS_MAX_TX_OPS) {
      if (ctx.getGlobalClearEpoch() !== startEpoch) return { status: "saved" };
      const slice = residualDeletes.slice(offset, offset + RUST_SHELL_ENV_KEYS_MAX_TX_OPS);
      const outcome = await ctx.native.syncShellDelta([], [], [], slice, essential);
      if (ctx.getGlobalClearEpoch() !== startEpoch) return { status: "saved" };
      if (outcome.status !== "saved") {
        ctx.syncedByEnv.set(environmentId, { cards: workingCards, index });
        ctx.pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
        return outcome;
      }
      for (const key of slice) {
        index.shards.delete(key);
        index.strayShardKeys.delete(key);
        if (key === index.legacyKey) index.hasLegacyManifest = false;
      }
    }

    index.clear();
    ctx.syncedByEnv.set(environmentId, { cards: new Map(), index });
    ctx.pendingByEnv.delete(environmentId);
    ctx.onClear?.(environmentId);
    ctx.onCommit?.();
    return { status: "saved" };
  } catch (cause) {
    ctx.syncedByEnv.delete(environmentId);
    if (ctx.getGlobalClearEpoch() === startEpoch) {
      ctx.pendingByEnv.set(environmentId, { kind: "clear", kvDeletes });
    }
    ctx.onError?.("clearMachine", cause);
    throw cause;
  }
}

export async function executeClearManifestOnly(
  ctx: RustShellCardSyncContext,
  environmentId: string,
  kvDeletes: ReadonlyArray<string>,
  essential: boolean,
  startEpoch: number,
): Promise<RustShellSaveOutcome> {
  if (ctx.getGlobalClearEpoch() !== startEpoch) {
    return { status: "saved" };
  }
  // NEVER downgrade a pending full environment purge (`kind: "clear"`) into a manifest-only clear!
  const existingPending = ctx.pendingByEnv.get(environmentId);
  if (existingPending?.kind === "clear") {
    const mergedDeletes = [...new Set([...existingPending.kvDeletes, ...kvDeletes])];
    return executeClearMachine(ctx, environmentId, mergedDeletes, essential, startEpoch);
  }
  // Supersede any older pending baseline save immediately so `flushPending()` cannot resurrect a stale cursor.
  ctx.pendingByEnv.set(environmentId, { kind: "clear-manifest", kvDeletes });
  try {
    const outcome = await ctx.native.syncShellDelta([], [], [], kvDeletes, essential);
    if (ctx.getGlobalClearEpoch() !== startEpoch) return { status: "saved" };
    if (outcome.status === "saved") {
      ctx.pendingByEnv.delete(environmentId);
    } else {
      ctx.pendingByEnv.set(environmentId, { kind: "clear-manifest", kvDeletes });
    }
    return outcome;
  } catch (cause) {
    if (ctx.getGlobalClearEpoch() === startEpoch) {
      ctx.pendingByEnv.set(environmentId, { kind: "clear-manifest", kvDeletes });
    }
    ctx.onError?.("clearManifestOnly", cause);
    throw cause;
  }
}

export async function executeUpsertLiveCards(
  ctx: RustShellCardSyncContext,
  environmentId: string,
  upserts: ReadonlyArray<RustShellCardRecord>,
  deletes: ReadonlyArray<RustShellCardKey>,
  essential: boolean,
  startEpoch: number,
  expectedClearRevision?: number,
): Promise<RustShellSaveOutcome> {
  const isStaleClearRev = () => {
    if (expectedClearRevision === undefined || ctx.getClearRevision === undefined) return false;
    if (ctx.getClearRevision() === expectedClearRevision) return false;
    const scope = ctx.getClearedEnvironmentsSince?.(expectedClearRevision) ?? "all";
    return scope === "all" || scope.has(environmentId);
  };
  const isBlocked = () =>
    ctx.isGlobalClearBlocked() || ctx.getGlobalClearEpoch() !== startEpoch || isStaleClearRev();

  if (isBlocked()) {
    return { status: "deferred", reason: "stale-clear-revision" };
  }
  if (upserts.length === 0 && deletes.length === 0) {
    return { status: "saved" };
  }
  const knownState = await ctx.ensureKnownState(environmentId, startEpoch);
  if (isBlocked()) {
    return { status: "deferred", reason: "stale-clear-revision" };
  }
  const workingCards = new Map<string, RustShellCardRecord | null>(knownState.cards);
  const index = knownState.index;
  const orderedDeletes = groupDeleteKeysByShard(deletes, index);
  const maxShardOpsPerChunk = Math.max(1, RUST_SHELL_ENV_KEYS_MAX_TX_OPS - 1);

  try {
    // Single atomic transaction when combined live upserts + deletes and bounded shard KV ops fit in one tx.
    if (upserts.length + orderedDeletes.length <= RUST_SHELL_MAX_CARDS_PER_TX) {
      const singleStager = index.beginTx();
      for (const card of upserts) singleStager.stageAdd(card.machineId, card.threadId);
      for (const key of orderedDeletes) singleStager.stageRemove(key.machineId, key.threadId);
      const plan = singleStager.buildPlan(ctx.nowMs());
      if (
        plan.shardBytes <= RUST_SHELL_ENV_KEYS_MAX_TX_BYTES &&
        plan.kvOpCount <= RUST_SHELL_ENV_KEYS_MAX_TX_OPS
      ) {
        if (isBlocked()) {
          return { status: "deferred", reason: "stale-clear-revision" };
        }
        const outcome = await ctx.native.syncShellDelta(
          upserts,
          orderedDeletes,
          plan.kvPuts,
          plan.kvDeletes,
          essential,
        );
        if (outcome.status !== "saved") return outcome;
        plan.commit();
        for (const card of upserts) {
          // Store `null` for live index-only records so a subsequent full baseline sync still writes full payload.
          const ck = compositeCardKey(card.machineId, card.threadId);
          if (!workingCards.has(ck)) workingCards.set(ck, null);
        }
        for (const key of orderedDeletes) {
          workingCards.delete(compositeCardKey(key.machineId, key.threadId));
        }
        // Record committed keys in `syncedByEnv` BEFORE checking stale clearRevision so a queued
        // `clearMachine` running next in `runExclusive` always sees and deletes what just committed!
        if (ctx.getGlobalClearEpoch() === startEpoch) {
          ctx.syncedByEnv.set(environmentId, { cards: new Map(workingCards), index });
        }
        if (ctx.getGlobalClearEpoch() !== startEpoch || isStaleClearRev()) {
          return { status: "deferred", reason: "stale-clear-revision" };
        }
        ctx.onCommit?.();
        return { status: "saved" };
      }
    }

    let upsertIdx = 0;
    while (upsertIdx < upserts.length) {
      if (isBlocked()) {
        return { status: "deferred", reason: "stale-clear-revision" };
      }
      const stager = index.beginTx();
      const upChunk: Array<RustShellCardRecord> = [];
      while (upsertIdx < upserts.length && upChunk.length < RUST_SHELL_MAX_CARDS_PER_TX) {
        const card = upserts[upsertIdx];
        if (card === undefined) break;
        const cost = stager.estimateAddCost(card.machineId, card.threadId);
        if (
          upChunk.length > 0 &&
          (stager.kvOpCount + cost.ops > maxShardOpsPerChunk ||
            stager.shardBytes + cost.bytes > RUST_SHELL_ENV_KEYS_MAX_TX_BYTES)
        ) {
          break;
        }
        stager.stageAdd(card.machineId, card.threadId);
        upChunk.push(card);
        upsertIdx += 1;
      }
      const plan = stager.buildPlan(ctx.nowMs());
      const outcome = await ctx.native.syncShellDelta(
        upChunk,
        [],
        plan.kvPuts,
        plan.kvDeletes,
        essential,
      );
      if (outcome.status !== "saved") return outcome;
      plan.commit();
      for (const card of upChunk) {
        // Store `null` for live index-only records so a subsequent full baseline sync still writes full payload.
        const ck = compositeCardKey(card.machineId, card.threadId);
        if (!workingCards.has(ck)) workingCards.set(ck, null);
      }
      if (ctx.getGlobalClearEpoch() === startEpoch) {
        ctx.syncedByEnv.set(environmentId, { cards: new Map(workingCards), index });
      }
      if (ctx.getGlobalClearEpoch() !== startEpoch || isStaleClearRev()) {
        return { status: "deferred", reason: "stale-clear-revision" };
      }
    }

    let deleteIdx = 0;
    while (deleteIdx < orderedDeletes.length) {
      if (isBlocked()) {
        return { status: "deferred", reason: "stale-clear-revision" };
      }
      const stager = index.beginTx();
      const delChunk: Array<RustShellCardKey> = [];
      while (deleteIdx < orderedDeletes.length && delChunk.length < RUST_SHELL_MAX_CARDS_PER_TX) {
        const key = orderedDeletes[deleteIdx];
        if (key === undefined) break;
        const cost = stager.estimateRemoveCost(key.machineId, key.threadId);
        if (
          delChunk.length > 0 &&
          (stager.kvOpCount + cost.ops > maxShardOpsPerChunk ||
            stager.shardBytes + cost.bytes > RUST_SHELL_ENV_KEYS_MAX_TX_BYTES)
        ) {
          break;
        }
        stager.stageRemove(key.machineId, key.threadId);
        delChunk.push(key);
        deleteIdx += 1;
      }
      const plan = stager.buildPlan(ctx.nowMs());
      const outcome = await ctx.native.syncShellDelta(
        [],
        delChunk,
        plan.kvPuts,
        plan.kvDeletes,
        essential,
      );
      if (outcome.status !== "saved") return outcome;
      plan.commit();
      for (const key of delChunk) {
        workingCards.delete(compositeCardKey(key.machineId, key.threadId));
      }
      if (ctx.getGlobalClearEpoch() === startEpoch) {
        ctx.syncedByEnv.set(environmentId, { cards: new Map(workingCards), index });
      }
      if (ctx.getGlobalClearEpoch() !== startEpoch || isStaleClearRev()) {
        return { status: "deferred", reason: "stale-clear-revision" };
      }
    }

    ctx.onCommit?.();
    return { status: "saved" };
  } catch (cause) {
    // Force persisted reconciliation on the next sync so partial progress is never lost.
    ctx.syncedByEnv.delete(environmentId);
    ctx.onError?.("upsertLiveCards", cause);
    throw cause;
  }
}
