import {
  ORCHESTRATION_CACHE_SCHEMA_VERSION,
  makeShellCacheRecord,
  shellFromCacheRecord,
  COMPACT_THREAD_CACHE_SCHEMA_VERSION,
  decodeStoredThreadSnapshot,
  encodeStoredThreadSnapshot,
  Persistence,
  makeStoredShellSnapshotEncoder,
} from "@goat2/client-runtime/platform";
import {
  type EnvironmentId,
  type OrchestrationV2ThreadDetailSnapshot,
  ServerConfig,
  type ThreadId,
  VcsListRefsResult,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import { ownedCacheWrite, resumeCacheBlocked, resumeEpoch } from "./resumeCacheRetirement";
import { scopedThreadKey } from "../lib/scopedEntities";
import { readHotShellSnapshotSync } from "../persistence/hot-shell-store";
import * as MobileDatabase from "../persistence/mobile-database";
import {
  attachProjectFaviconDatabase,
  projectFaviconDatabaseCache,
} from "../lib/projectFaviconDatabaseCache";
import { appAtomRegistry } from "../state/atom-registry";
import { threadOutboxManager } from "../state/thread-outbox";
import { decodeStoredShellSnapshot, decodeStoredShellSnapshotValue } from "./shell-cache-decoding";
import { assembleShellRows, planShellRowsWrite, type ShellRowsState } from "./shell-cache-rows";

const ShellMetaJson = Schema.fromJsonString(Persistence.ShellSnapshotMeta);
const decodeShellMeta = Schema.decodeUnknownEffect(ShellMetaJson);
const encodeShellMeta = Schema.encodeEffect(ShellMetaJson);

const SERVER_CONFIG_CACHE_SCHEMA_VERSION = 1;
const VCS_REFS_CACHE_SCHEMA_VERSION = 1;

const StoredServerConfig = Schema.Struct({
  schemaVersion: Schema.Literal(SERVER_CONFIG_CACHE_SCHEMA_VERSION),
  environmentId: Schema.String,
  config: ServerConfig,
});
const StoredVcsRefs = Schema.Struct({
  schemaVersion: Schema.Literal(VCS_REFS_CACHE_SCHEMA_VERSION),
  environmentId: Schema.String,
  cwd: Schema.String,
  refs: VcsListRefsResult,
});

const decodeStoredServerConfig = Schema.decodeUnknownEffect(
  Schema.fromJsonString(StoredServerConfig),
);
const encodeStoredServerConfig = Schema.encodeEffect(Schema.fromJsonString(StoredServerConfig));
const decodeStoredVcsRefs = Schema.decodeUnknownEffect(Schema.fromJsonString(StoredVcsRefs));
const encodeStoredVcsRefs = Schema.encodeEffect(Schema.fromJsonString(StoredVcsRefs));

type CacheOperation = Persistence.ConnectionPersistenceError["operation"];

function persistenceError(operation: CacheOperation, cause: unknown) {
  return new Persistence.ConnectionPersistenceError({
    operation,
    message: `Could not ${operation.replaceAll("-", " ")}: ${String(cause)}`,
  });
}

function mapDatabaseError(operation: CacheOperation) {
  return (error: MobileDatabase.MobileDatabaseError) => persistenceError(operation, error);
}

function loadDecodedCache<A, B>(input: {
  readonly database: MobileDatabase.MobileDatabase["Service"];
  readonly environmentId: EnvironmentId;
  readonly kind: MobileDatabase.ClientCacheKind;
  readonly cacheKey: string;
  readonly operation: CacheOperation;
  readonly decode: (raw: string) => Effect.Effect<A, unknown>;
  readonly select: (value: A) => Option.Option<B>;
}): Effect.Effect<Option.Option<B>, Persistence.ConnectionPersistenceError> {
  if (resumeCacheBlocked(input.environmentId)) return Effect.succeedNone;
  const epoch = resumeEpoch(input.environmentId);
  return input.database.loadCache(input.environmentId, input.kind, input.cacheKey).pipe(
    Effect.mapError(mapDatabaseError(input.operation)),
    Effect.flatMap(
      Option.match({
        onNone: () => Effect.succeed(Option.none<B>()),
        onSome: (raw) =>
          input.decode(raw).pipe(
            Effect.map((record) => epoch === resumeEpoch(input.environmentId) ? input.select(record) : Option.none<B>()),
            Effect.catch((cause) =>
              Effect.logWarning("Discarding corrupt mobile client cache record.", {
                environmentId: input.environmentId,
                kind: input.kind,
                cacheKey: input.cacheKey,
                cause: String(cause),
              }).pipe(
                Effect.andThen(
                  input.database
                    .removeCache(input.environmentId, input.kind, input.cacheKey)
                    .pipe(Effect.catch(() => Effect.void)),
                ),
                Effect.as(Option.none<B>()),
              ),
            ),
          ),
      }),
    ),
  );
}

export const DEFAULT_PRUNE_EVERY_WRITES = 25;
export const DEFAULT_PRUNE_INTERVAL_MS = 60_000;

export interface ProtectedThreadKeysProvider {
  readonly pinnedBotThreadKeys?: Iterable<string>;
  readonly needsYouThreadKeys?: Iterable<string>;
  readonly queuedOutboxThreadKeys?: Iterable<string>;
}

export interface MakeEnvironmentCacheStoreOptions {
  readonly pruneEveryWrites?: number;
  readonly pruneIntervalMs?: number;
  readonly maxBytes?: number;
  readonly maxThreads?: number;
  readonly now?: () => number;
  readonly getProtectedThreadKeys?: () => ProtectedThreadKeysProvider;
}

export const make = Effect.fn("MobileEnvironmentCacheStore.make")(function* (
  options?: MakeEnvironmentCacheStoreOptions,
) {
  const database = yield* MobileDatabase.MobileDatabase;
  attachProjectFaviconDatabase(database);
  const encodeStoredShellSnapshot = makeStoredShellSnapshotEncoder();

  const pruneEveryWrites = Math.max(1, Math.floor(options?.pruneEveryWrites ?? DEFAULT_PRUNE_EVERY_WRITES));
  const pruneIntervalMs = Math.max(0, Math.floor(options?.pruneIntervalMs ?? DEFAULT_PRUNE_INTERVAL_MS));
  const now = options?.now ?? Date.now;
  let writesSincePrune = 0;
  let lastPruneAtMs = now();
  let pruning = false;

  const pinnedKeysByEnv = new Map<EnvironmentId, Set<string>>();
  const needsYouKeysByEnv = new Map<EnvironmentId, Set<string>>();
  // What the per-row shell cache holds for each environment, so a save writes only changed rows.
  // Unknown (first save of this process, or after a failed write) means replace every row.
  const shellRowsByEnv = new Map<EnvironmentId, ShellRowsState>();

  const discardShellRows = (environmentId: EnvironmentId, reason: string) => {
    shellRowsByEnv.delete(environmentId);
    return Effect.logWarning("Discarding corrupt mobile shell cache rows.", {
      environmentId,
      cause: reason,
    }).pipe(
      Effect.andThen(
        database.saveShellRows?.({ environmentId, replaceAll: true, upserts: [], deletes: [] }) ??
          Effect.void,
      ),
      Effect.catch(() => Effect.void),
    );
  };

  const loadLegacyShell = (environmentId: EnvironmentId) =>
    loadDecodedCache({
      database,
      environmentId,
      kind: "shell",
      cacheKey: "snapshot",
      operation: "load-shell",
      decode: decodeStoredShellSnapshot,
      select: (stored) =>
        stored.environmentId === environmentId
          ? Option.some(shellFromCacheRecord(stored))
          : Option.none(),
    });

  const loadShellFromRows = Effect.fn("MobileEnvironmentCache.loadShellFromRows")(function* (
    environmentId: EnvironmentId,
    loadShellRows: NonNullable<MobileDatabase.MobileDatabase["Service"]["loadShellRows"]>,
  ) {
    const rows = yield* loadShellRows(environmentId).pipe(
      Effect.mapError(mapDatabaseError("load-shell")),
    );
    const assembled = assembleShellRows(rows);
    if (assembled._tag === "Empty") return yield* loadLegacyShell(environmentId);
    if (assembled._tag === "Corrupt") {
      yield* discardShellRows(environmentId, assembled.reason);
      return Option.none();
    }
    const decoded = yield* decodeStoredShellSnapshotValue(assembled.record).pipe(
      Effect.map(Option.some),
      Effect.catch((cause) =>
        discardShellRows(environmentId, String(cause)).pipe(Effect.as(Option.none())),
      ),
    );
    if (Option.isNone(decoded)) return Option.none();
    if (decoded.value.environmentId !== environmentId) return Option.none();
    shellRowsByEnv.set(environmentId, assembled.state);
    return Option.some(shellFromCacheRecord(decoded.value));
  });

  const saveShellRows = Effect.fn("MobileEnvironmentCache.saveShellRows")(function* (
    saveRows: NonNullable<MobileDatabase.MobileDatabase["Service"]["saveShellRows"]>,
    environmentId: EnvironmentId,
    snapshot: Parameters<typeof makeShellCacheRecord>[1],
    origin: Parameters<typeof makeShellCacheRecord>[2],
  ) {
    const epoch = resumeEpoch(environmentId);
    const write = (previous: ShellRowsState | undefined) =>
      planShellRowsWrite(previous, environmentId, snapshot, origin).pipe(
        Effect.mapError((cause) => persistenceError("save-shell", cause)),
        Effect.flatMap((planned) =>
          epoch !== resumeEpoch(environmentId) ? Effect.succeed({ result: "retired", next: planned.next }) :
          saveRows(planned.write).pipe(
            Effect.tapError(() => Effect.sync(() => shellRowsByEnv.delete(environmentId))),
            Effect.mapError(mapDatabaseError("save-shell")),
            Effect.map((result) => ({ result, next: planned.next })),
          ),
        ),
      );
    let saved = yield* write(shellRowsByEnv.get(environmentId));
    // The rows were cleared behind this store (Settings clears through MobileDatabase): rewrite all.
    if (saved.result === "stale") saved = yield* write(undefined);
    if (epoch === resumeEpoch(environmentId)) shellRowsByEnv.set(environmentId, saved.next);
  });

  const collectProtectedKeys = () => {
    const pinnedBotThreadKeys = new Set<string>();
    const needsYouThreadKeys = new Set<string>();
    const queuedOutboxThreadKeys = new Set<string>();

    for (const keys of pinnedKeysByEnv.values()) {
      for (const key of keys) pinnedBotThreadKeys.add(key);
    }
    for (const keys of needsYouKeysByEnv.values()) {
      for (const key of keys) needsYouThreadKeys.add(key);
    }
    const extra = options?.getProtectedThreadKeys?.();
    if (extra !== undefined) {
      for (const key of extra.pinnedBotThreadKeys ?? []) pinnedBotThreadKeys.add(key);
      for (const key of extra.needsYouThreadKeys ?? []) needsYouThreadKeys.add(key);
      for (const key of extra.queuedOutboxThreadKeys ?? []) queuedOutboxThreadKeys.add(key);
    }
    return { pinnedBotThreadKeys, needsYouThreadKeys, queuedOutboxThreadKeys };
  };

  const maybePruneAfterWrite = Effect.fn("MobileEnvironmentCache.maybePruneAfterWrite")(
    function* () {
      if (database.pruneLruCache === undefined) return;
      writesSincePrune += 1;
      const currentMs = now();
      if (
        pruning ||
        (writesSincePrune < pruneEveryWrites && currentMs - lastPruneAtMs < pruneIntervalMs)
      ) {
        return;
      }
      pruning = true;
      writesSincePrune = 0;
      lastPruneAtMs = currentMs;
      const protectedKeys = collectProtectedKeys();
      yield* pruneEnvironmentCache(database, {
        ...(options?.maxBytes !== undefined ? { maxBytes: options.maxBytes } : {}),
        ...(options?.maxThreads !== undefined ? { maxThreads: options.maxThreads } : {}),
        ...protectedKeys,
      }).pipe(
        Effect.catch((cause) =>
          Effect.logWarning("Throttled mobile SQLite cache prune failed.", {
            cause: String(cause),
          }),
        ),
        Effect.ensuring(
          Effect.sync(() => {
            pruning = false;
          }),
        ),
        Effect.asVoid,
      );
    },
  );

  const store = Persistence.EnvironmentCacheStore.of({
    loadShellMeta: (environmentId) =>
      loadDecodedCache({
        database,
        environmentId,
        kind: "shell",
        cacheKey: "meta",
        operation: "load-shell",
        decode: decodeShellMeta,
        select: (meta) => Option.some(meta),
      }),
    saveShellMeta: (environmentId, meta) =>
      encodeShellMeta(meta).pipe(
        Effect.flatMap((raw) => database.saveCache(environmentId, "shell", "meta", 1, raw)),
        Effect.mapError((cause) => persistenceError("save-shell", cause)),
      ),
    loadShell: Effect.fn("MobileEnvironmentCache.loadShell")((environmentId) => {
      if (resumeCacheBlocked(environmentId)) return Effect.succeedNone;
      const epoch = resumeEpoch(environmentId);
      return (database.loadShellRows === undefined
        ? loadLegacyShell(environmentId)
        : loadShellFromRows(environmentId, database.loadShellRows)
      ).pipe(
        Effect.zipWith(
          Effect.promise(() => projectFaviconDatabaseCache.hydrate()),
          (snapshot) => epoch === resumeEpoch(environmentId) ? snapshot : Option.none(),
          { concurrent: true },
        ),
      );
    }),
    saveShell: Effect.fn("MobileEnvironmentCache.saveShell")(
      function* (environmentId, snapshot, origin) {
        if (resumeCacheBlocked(environmentId)) return;
        const epoch = resumeEpoch(environmentId);
        if (database.saveShellRows !== undefined) {
          yield* saveShellRows(database.saveShellRows, environmentId, snapshot, origin);
        } else {
          const payload = yield* encodeStoredShellSnapshot(
            makeShellCacheRecord(environmentId, snapshot, origin),
          ).pipe(Effect.mapError((cause) => persistenceError("save-shell", cause)));
          if (epoch !== resumeEpoch(environmentId)) return;
          yield* database
            .saveCache(
              environmentId,
              "shell",
              "snapshot",
              ORCHESTRATION_CACHE_SCHEMA_VERSION,
              payload,
            )
            .pipe(Effect.mapError(mapDatabaseError("save-shell")));
        }
        const pinned = new Set<string>();
        const needsYou = new Set<string>();
        for (const thread of snapshot.threads) {
          if (thread.archivedAt !== null || thread.deletedAt !== null) continue;
          const scopedKey = `${environmentId}:${thread.id}`;
          if (thread.pinnedAt !== null && thread.pinnedAt !== undefined) {
            pinned.add(scopedKey);
          }
          if (
            thread.pendingRuntimeRequest !== null ||
            thread.hasActionableProposedPlan ||
            thread.activityRunStatus === "waiting"
          ) {
            needsYou.add(scopedKey);
          }
        }
        pinnedKeysByEnv.set(environmentId, pinned);
        needsYouKeysByEnv.set(environmentId, needsYou);
        yield* maybePruneAfterWrite();
      },
    ),
    loadThread: Effect.fn("MobileEnvironmentCache.loadThread")((environmentId, threadId) =>
      loadDecodedCache({
        database,
        environmentId,
        kind: "thread",
        cacheKey: threadId,
        operation: "load-thread",
        decode: decodeStoredThreadSnapshot,
        select: (stored) =>
          stored.environmentId === environmentId && stored.threadId === threadId
            ? Option.some(stored.snapshot)
            : Option.none(),
      }),
    ),
    saveThread: Effect.fn("MobileEnvironmentCache.saveThread")(function* (environmentId, snapshot) {
      if (resumeCacheBlocked(environmentId)) return;
      const epoch = resumeEpoch(environmentId);
      const threadId = snapshot.projection.thread.id;
      const payload = yield* encodeStoredThreadSnapshot({
        environmentId,
        threadId,
        snapshot,
      }).pipe(Effect.mapError((cause) => persistenceError("save-thread", cause)));
      if (epoch !== resumeEpoch(environmentId)) return;
      yield* database
        .saveCache(environmentId, "thread", threadId, COMPACT_THREAD_CACHE_SCHEMA_VERSION, payload)
        .pipe(Effect.mapError(mapDatabaseError("save-thread")));
      const scopedKey = `${environmentId}:${threadId}`;
      const hasPendingRequest = snapshot.projection.runtimeRequests.some(
        (request) => request.status === "pending",
      );
      if (hasPendingRequest) {
        let envNeedsYou = needsYouKeysByEnv.get(environmentId);
        if (envNeedsYou === undefined) {
          envNeedsYou = new Set<string>();
          needsYouKeysByEnv.set(environmentId, envNeedsYou);
        }
        envNeedsYou.add(scopedKey);
      }
      yield* maybePruneAfterWrite();
    }),
    removeThread: Effect.fn("MobileEnvironmentCache.removeThread")((environmentId, threadId) => {
      const scopedKey = `${environmentId}:${threadId}`;
      pinnedKeysByEnv.get(environmentId)?.delete(scopedKey);
      needsYouKeysByEnv.get(environmentId)?.delete(scopedKey);
      return database
        .removeCache(environmentId, "thread", threadId)
        .pipe(Effect.mapError(mapDatabaseError("remove-thread")));
    }),
    loadServerConfig: Effect.fn("MobileEnvironmentCache.loadServerConfig")((environmentId) =>
      loadDecodedCache({
        database,
        environmentId,
        kind: "server-config",
        cacheKey: "config",
        operation: "load-server-config",
        decode: decodeStoredServerConfig,
        select: (stored) =>
          stored.environmentId === environmentId ? Option.some(stored.config) : Option.none(),
      }),
    ),
    saveServerConfig: Effect.fn("MobileEnvironmentCache.saveServerConfig")(
      function* (environmentId, config) {
        const payload = yield* encodeStoredServerConfig({
          schemaVersion: SERVER_CONFIG_CACHE_SCHEMA_VERSION,
          environmentId,
          config,
        }).pipe(Effect.mapError((cause) => persistenceError("save-server-config", cause)));
        yield* database
          .saveCache(
            environmentId,
            "server-config",
            "config",
            SERVER_CONFIG_CACHE_SCHEMA_VERSION,
            payload,
          )
          .pipe(Effect.mapError(mapDatabaseError("save-server-config")));
      },
    ),
    loadVcsRefs: Effect.fn("MobileEnvironmentCache.loadVcsRefs")((environmentId, cwd) =>
      loadDecodedCache({
        database,
        environmentId,
        kind: "vcs-refs",
        cacheKey: cwd,
        operation: "load-vcs-refs",
        decode: decodeStoredVcsRefs,
        select: (stored) =>
          stored.environmentId === environmentId && stored.cwd === cwd
            ? Option.some(stored.refs)
            : Option.none(),
      }),
    ),
    saveVcsRefs: Effect.fn("MobileEnvironmentCache.saveVcsRefs")(
      function* (environmentId, cwd, refs) {
        const payload = yield* encodeStoredVcsRefs({
          schemaVersion: VCS_REFS_CACHE_SCHEMA_VERSION,
          environmentId,
          cwd,
          refs,
        }).pipe(Effect.mapError((cause) => persistenceError("save-vcs-refs", cause)));
        yield* database
          .saveCache(environmentId, "vcs-refs", cwd, VCS_REFS_CACHE_SCHEMA_VERSION, payload)
          .pipe(Effect.mapError(mapDatabaseError("save-vcs-refs")));
      },
    ),
    removeVcsRefs: Effect.fn("MobileEnvironmentCache.removeVcsRefs")((environmentId, cwd) =>
      database
        .removeCache(environmentId, "vcs-refs", cwd)
        .pipe(Effect.mapError(mapDatabaseError("remove-vcs-refs"))),
    ),
    clearVcsRefs: Effect.fn("MobileEnvironmentCache.clearVcsRefs")((environmentId) =>
      database
        .clearCacheKind(environmentId, "vcs-refs")
        .pipe(Effect.mapError(mapDatabaseError("clear-vcs-refs"))),
    ),
    clear: Effect.fn("MobileEnvironmentCache.clear")((environmentId) => {
      pinnedKeysByEnv.delete(environmentId);
      needsYouKeysByEnv.delete(environmentId);
      shellRowsByEnv.delete(environmentId);
      return Effect.promise(() => projectFaviconDatabaseCache.clearEnvironment(environmentId)).pipe(
        Effect.andThen(database.clearEnvironmentCache(environmentId)),
        Effect.mapError(mapDatabaseError("clear-environment")),
      );
    }),
  });
  return Persistence.EnvironmentCacheStore.of({
    ...store,
    saveShell: ownedCacheWrite(store.saveShell),
    saveShellMeta: ownedCacheWrite(store.saveShellMeta),
    saveThread: ownedCacheWrite(store.saveThread),
    saveServerConfig: ownedCacheWrite(store.saveServerConfig),
    saveVcsRefs: ownedCacheWrite(store.saveVcsRefs),
  });
});

export interface CachedThreadTailEntry {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly updatedAt: number;
  readonly snapshot: OrchestrationV2ThreadDetailSnapshot;
}

export interface PruneEnvironmentCacheInput {
  readonly maxBytes?: number;
  readonly maxThreads?: number;
  readonly pinnedBotThreadKeys?: Iterable<string>;
  readonly needsYouThreadKeys?: Iterable<string>;
  readonly queuedOutboxThreadKeys?: Iterable<string>;
}

/**
 * Loads up to 50 newest cached thread snapshots via the indexed SQLite tail query.
 */
export const loadTailThreadPage = Effect.fn("MobileEnvironmentCache.loadTailThreadPage")(
  function* (
    database: MobileDatabase.MobileDatabase["Service"],
    input?: {
      readonly environmentId?: EnvironmentId;
      readonly limit?: number;
      readonly beforeUpdatedAt?: number;
    },
  ) {
    if (database.loadTailCachePage === undefined) {
      return [] as ReadonlyArray<CachedThreadTailEntry>;
    }
    const rows = yield* database
      .loadTailCachePage({
        kind: "thread",
        ...(input?.environmentId !== undefined ? { environmentId: input.environmentId } : {}),
        limit: input?.limit ?? MobileDatabase.SQLITE_TAIL_PAGE_LIMIT,
        ...(input?.beforeUpdatedAt !== undefined
          ? { beforeUpdatedAt: input.beforeUpdatedAt }
          : {}),
      })
      .pipe(Effect.mapError(mapDatabaseError("load-thread")));

    const decoded: Array<CachedThreadTailEntry> = [];
    // Yield between small decode chunks so hydrating up to 50 cached thread snapshots never
    // locks the Hermes JS thread when opening a long/active thread.
    const SQLITE_TAIL_DECODE_CHUNK_SIZE = 4;
    for (let index = 0; index < rows.length; index += 1) {
      if (index > 0 && index % SQLITE_TAIL_DECODE_CHUNK_SIZE === 0) {
        yield* Effect.promise(
          () =>
            new Promise<void>((resolve) => {
              setTimeout(resolve, 0);
            }),
        );
      }
      const row = rows[index];
      if (row === undefined || resumeCacheBlocked(row.environmentId)) continue;
      const parsed = yield* decodeStoredThreadSnapshot(row.payload).pipe(
        Effect.map(Option.some),
        Effect.catch(() =>
          database
            .removeCache(row.environmentId, "thread", row.cacheKey)
            .pipe(Effect.catch(() => Effect.void), Effect.as(Option.none())),
        ),
      );
      if (Option.isSome(parsed) && parsed.value.environmentId === row.environmentId) {
        decoded.push({
          environmentId: row.environmentId,
          threadId: parsed.value.threadId,
          updatedAt: row.updatedAt,
          snapshot: parsed.value.snapshot,
        });
      }
    }
    return decoded as ReadonlyArray<CachedThreadTailEntry>;
  },
);

export interface CachedThreadTailPage {
  readonly entries: ReadonlyArray<CachedThreadTailEntry>;
  readonly nextBeforeUpdatedAt: number | null;
  readonly hasMore: boolean;
}

/**
 * Hydrates a bounded page (default LIMIT 50) of the newest cached thread snapshots from
 * L2 SQLite via the indexed tail query (`loadTailThreadPage`).
 */
export const hydrateCachedThreadTailPage = Effect.fn(
  "MobileEnvironmentCache.hydrateCachedThreadTailPage",
)(function* (input?: {
  readonly environmentId?: EnvironmentId;
  readonly limit?: number;
  readonly beforeUpdatedAt?: number;
}) {
  const databaseOption = yield* Effect.serviceOption(MobileDatabase.MobileDatabase);
  if (Option.isNone(databaseOption)) {
    return {
      entries: [],
      nextBeforeUpdatedAt: null,
      hasMore: false,
    } satisfies CachedThreadTailPage;
  }
  const database = databaseOption.value;
  const requestedLimit = Math.max(
    1,
    Math.min(
      MobileDatabase.SQLITE_TAIL_PAGE_LIMIT,
      Math.floor(input?.limit ?? MobileDatabase.SQLITE_TAIL_PAGE_LIMIT),
    ),
  );
  const entries = yield* loadTailThreadPage(database, {
    ...(input?.environmentId !== undefined ? { environmentId: input.environmentId } : {}),
    limit: requestedLimit,
    ...(input?.beforeUpdatedAt !== undefined ? { beforeUpdatedAt: input.beforeUpdatedAt } : {}),
  });
  const last = entries.at(-1);
  return {
    entries,
    nextBeforeUpdatedAt: last?.updatedAt ?? null,
    hasMore: entries.length >= requestedLimit,
  } satisfies CachedThreadTailPage;
});

/**
 * Prunes the SQLite cache to <= 200 MiB and <= 500 threads while protecting pinned bots,
 * open needs_you items, and queued outbox entries.
 */
export const pruneEnvironmentCache = Effect.fn("MobileEnvironmentCache.pruneEnvironmentCache")(
  function* (
    database: MobileDatabase.MobileDatabase["Service"],
    input?: PruneEnvironmentCacheInput,
  ) {
    if (database.pruneLruCache === undefined) {
      return {
        evictedThreads: 0,
        evictedOtherRows: 0,
        remainingThreads: 0,
        remainingBytes: 0,
      } satisfies MobileDatabase.PruneLruCacheResult;
    }
    const protectedThreadKeys = new Set<string>();
    for (const key of input?.pinnedBotThreadKeys ?? []) protectedThreadKeys.add(key);
    for (const key of input?.needsYouThreadKeys ?? []) protectedThreadKeys.add(key);
    for (const key of input?.queuedOutboxThreadKeys ?? []) protectedThreadKeys.add(key);
    return yield* database
      .pruneLruCache({
        maxBytes: input?.maxBytes ?? MobileDatabase.SQLITE_LRU_MAX_BYTES,
        maxThreads: input?.maxThreads ?? MobileDatabase.SQLITE_LRU_MAX_THREADS,
        protectedThreadKeys,
      })
      .pipe(Effect.mapError(mapDatabaseError("clear-environment")));
  },
);

/**
 * Collects live queued outbox thread keys and pinned/waiting hot-shell keys in
 * `${environmentId}:${threadId}` format so SQLite LRU pruning never evicts them.
 */
export function collectDefaultProtectedThreadKeys(): ProtectedThreadKeysProvider {
  const queuedOutboxThreadKeys = new Set<string>();
  const pinnedBotThreadKeys = new Set<string>();
  const needsYouThreadKeys = new Set<string>();

  try {
    const queuedByThread = appAtomRegistry.get(threadOutboxManager.queuedMessagesByThreadKeyAtom);
    for (const [threadKey, queue] of Object.entries(queuedByThread)) {
      if (queue.length === 0) continue;
      if (threadKey.length > 0) {
        queuedOutboxThreadKeys.add(threadKey);
      }
      for (const message of queue) {
        queuedOutboxThreadKeys.add(scopedThreadKey(message.environmentId, message.threadId));
      }
    }
  } catch {
    // Non-fatal: skip outbox keys if the registry was already disposed.
  }

  try {
    const hotShell = readHotShellSnapshotSync();
    if (hotShell !== null) {
      for (const bot of hotShell.pinnedBots) {
        if (bot.pinned) {
          pinnedBotThreadKeys.add(`${bot.environmentId}:${bot.botId}`);
        }
      }
      for (const card of hotShell.cards) {
        const key = `${card.environmentId}:${card.threadId}`;
        if (card.status === "pinned") {
          pinnedBotThreadKeys.add(key);
        } else if (card.status === "waiting") {
          needsYouThreadKeys.add(key);
        }
      }
    }
  } catch {
    // Non-fatal: skip hot-shell keys if L1 storage is unavailable.
  }

  return {
    queuedOutboxThreadKeys,
    pinnedBotThreadKeys,
    needsYouThreadKeys,
  };
}

export const layer = Layer.effect(
  Persistence.EnvironmentCacheStore,
  make({ getProtectedThreadKeys: collectDefaultProtectedThreadKeys }),
);
