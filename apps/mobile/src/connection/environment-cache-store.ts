import {
  ORCHESTRATION_CACHE_SCHEMA_VERSION,
  type CacheWriteSliceOptions,
  appendRawJsonMembers,
  makeCacheWriteSlicer,
  makeCachedRowArrayEncoder,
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

import { registerAppBackgroundFlushHook } from "./cursor-persistence";
import { ownedCacheWrite, resumeCacheBlocked, resumeEpoch } from "./resumeCacheRetirement";
import { scopedThreadKey } from "../lib/scopedEntities";
import { readHotShellSnapshotSync, trimHotShellStorage } from "../persistence/hot-shell-store";
import * as MobileDatabase from "../persistence/mobile-database";
import {
  attachProjectFaviconDatabase,
  projectFaviconDatabaseCache,
} from "../lib/projectFaviconDatabaseCache";
import { appAtomRegistry } from "../state/atom-registry";
import { threadOutboxManager } from "../state/thread-outbox";
import { decodeStoredShellSnapshot, decodeStoredShellSnapshotValue } from "./shell-cache-decoding";
import {
  assembleShellRows,
  bindShellRowSources,
  planShellRowsWrite,
  type ShellRowsState,
} from "./shell-cache-rows";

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
const encodeServerConfigSkeleton = Schema.encodeEffect(StoredServerConfig);
// A server config (1.8 MB on a 20-machine phone) is mostly its provider list, re-sent whole on
// every update: providers are encoded one by one and reused while the same objects come back.
const encodeServerProviders = makeCachedRowArrayEncoder(ServerConfig.fields.providers);
const serverConfigPayloads = new WeakMap<
  object,
  { readonly environmentId: EnvironmentId; readonly payload: string }
>();

const encodeStoredServerConfig = Effect.fnUntraced(function* (
  environmentId: EnvironmentId,
  config: ServerConfig,
) {
  const cached = serverConfigPayloads.get(config);
  if (cached?.environmentId === environmentId) return cached.payload;
  const slicer = makeCacheWriteSlicer();
  yield* slicer.start;
  const encoded = (yield* encodeServerConfigSkeleton({
    schemaVersion: SERVER_CONFIG_CACHE_SCHEMA_VERSION,
    environmentId,
    config: { ...config, providers: [] },
  })) as unknown as Record<string, unknown> & { readonly config: Record<string, unknown> };
  const { config: encodedConfig, ...outer } = encoded;
  const { providers: _providers, ...configRest } = encodedConfig;
  const providers = yield* encodeServerProviders(config.providers, slicer, () => Effect.void);
  const payload = appendRawJsonMembers(JSON.stringify(outer), [
    ["config", appendRawJsonMembers(JSON.stringify(configRest), [["providers", providers]])],
  ]);
  serverConfigPayloads.set(config, { environmentId, payload });
  return payload;
});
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
/** The writes a background flush starts land within this window; the first one trims again. */
export const BACKGROUND_TRIM_FOLLOW_UP_MS = 10_000;
/** Inactive and background arrive together on iOS: one trim covers both. */
export const BACKGROUND_TRIM_MIN_INTERVAL_MS = 5_000;

export interface CacheStorageMaintenance {
  /**
   * Trims goat-hot-shell.db to its budget, then goat-client.db (bounded incremental vacuum, WAL
   * truncated, page cache released). Concurrent calls share one run; failures are logged.
   */
  readonly trim: (options?: MobileDatabase.TrimStorageOptions) => Promise<void>;
  /** On the way to the background: trim now and once more after the flushed writes land. */
  readonly onBackground: () => void;
  /** A cache write landed (it may be the one a background flush started). */
  readonly noteWrite: () => void;
}

export function makeCacheStorageMaintenance(
  database: MobileDatabase.MobileDatabase["Service"],
  dependencies: {
    readonly trimHotShell?: () => unknown;
    readonly now?: () => number;
  } = {},
): CacheStorageMaintenance {
  const now = dependencies.now ?? Date.now;
  const trimHotShell = dependencies.trimHotShell ?? (() => trimHotShellStorage());
  let running: Promise<void> | null = null;
  let followUpUntil = Number.NEGATIVE_INFINITY;
  let lastBackgroundTrimAt = Number.NEGATIVE_INFINITY;
  const trim: CacheStorageMaintenance["trim"] = (options) => {
    if (running !== null) return running;
    const run = async () => {
      try {
        trimHotShell();
      } catch (cause) {
        console.warn("[environment-cache] hot-shell trim failed", cause);
      }
      if (database.trimStorage === undefined) return;
      await Effect.runPromise(
        database.trimStorage(options).pipe(
          Effect.catch((cause) =>
            Effect.logWarning("Mobile SQLite trim failed; the next trim retries.", {
              cause: String(cause),
            }),
          ),
          Effect.asVoid,
        ),
      );
    };
    running = run().finally(() => {
      running = null;
    });
    return running;
  };
  return {
    trim,
    onBackground: () => {
      const at = now();
      followUpUntil = at + BACKGROUND_TRIM_FOLLOW_UP_MS;
      if (at - lastBackgroundTrimAt < BACKGROUND_TRIM_MIN_INTERVAL_MS) return;
      lastBackgroundTrimAt = at;
      void trim();
    },
    noteWrite: () => {
      if (now() > followUpUntil) return;
      followUpUntil = Number.NEGATIVE_INFINITY;
      void trim();
    },
  };
}

let activeMaintenance: CacheStorageMaintenance | null = null;

/**
 * Trims both mobile cache databases now (for a memory warning, or anything else that wants the
 * WAL folded and pages returned at once). Resolves after the run; nothing to do before the cache
 * store is installed.
 */
export function trimMobileCacheStorage(options?: MobileDatabase.TrimStorageOptions): Promise<void> {
  return activeMaintenance?.trim(options) ?? Promise.resolve();
}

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
  /** Storage maintenance shared with the background hook (one is made when absent). */
  readonly maintenance?: CacheStorageMaintenance;
  /** Time slicing of thread cache encoding (defaults: 2 ms slices, host timers, list scrolling). */
  readonly threadEncoding?: Omit<CacheWriteSliceOptions, "isSuperseded">;
}

export const make = Effect.fn("MobileEnvironmentCacheStore.make")(function* (
  options?: MakeEnvironmentCacheStoreOptions,
) {
  const database = yield* MobileDatabase.MobileDatabase;
  attachProjectFaviconDatabase(database);
  const encodeStoredShellSnapshot = makeStoredShellSnapshotEncoder();
  const maintenance = options?.maintenance ?? makeCacheStorageMaintenance(database);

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
  // Environments whose shell is past SHELL_CACHE_MAX_ROWS_PER_ENVIRONMENT and already cleared.
  const shellOverCap = new Set<EnvironmentId>();
  // Latest write wins: a thread save that a newer save of the same thread overtook stops encoding.
  const threadWriteGenerations = new Map<string, number>();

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
    // The loaded rows now stand for the decoded objects the shell keeps by reference.
    shellRowsByEnv.set(environmentId, bindShellRowSources(assembled.state, decoded.value.snapshot));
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
        Effect.flatMap((planned): Effect.Effect<
          {
            readonly result: MobileDatabase.ShellCacheRowsWriteResult | "retired" | "over-cap";
            readonly next: ShellRowsState;
          },
          Persistence.ConnectionPersistenceError
        > => {
          if (epoch !== resumeEpoch(environmentId)) {
            return Effect.succeed({ result: "retired", next: planned.next });
          }
          // An oversized shell is cleared once, then skipped until it fits again.
          if (planned.overCap === true && shellOverCap.has(environmentId)) {
            return Effect.succeed({ result: "over-cap", next: planned.next });
          }
          return saveRows(planned.write).pipe(
            Effect.tap(() =>
              Effect.sync(() => {
                if (planned.overCap === true) shellOverCap.add(environmentId);
                else shellOverCap.delete(environmentId);
              }),
            ),
            Effect.tapError(() => Effect.sync(() => shellRowsByEnv.delete(environmentId))),
            Effect.mapError(mapDatabaseError("save-shell")),
            Effect.map((result) => ({ result, next: planned.next })),
          );
        }),
      );
    let saved = yield* write(shellRowsByEnv.get(environmentId));
    // The rows were cleared behind this store (Settings clears through MobileDatabase): rewrite all.
    if (saved.result === "stale") saved = yield* write(undefined);
    if (epoch === resumeEpoch(environmentId)) {
      // No rows are stored for an oversized shell: the next save that fits replaces everything.
      if (saved.next.size === 0) shellRowsByEnv.delete(environmentId);
      else shellRowsByEnv.set(environmentId, saved.next);
    }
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
      maintenance.noteWrite();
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
        // Evicted rows become free pages and WAL frames: hand them back now. Not awaited, so the
        // write that triggered the prune does not wait for a checkpoint (or the one-time VACUUM).
        Effect.tap(() => Effect.sync(() => void maintenance.trim({ convertAutoVacuum: true }))),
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
      const scopedKey = `${environmentId}:${threadId}`;
      const generation = (threadWriteGenerations.get(scopedKey) ?? 0) + 1;
      threadWriteGenerations.set(scopedKey, generation);
      const superseded = () => threadWriteGenerations.get(scopedKey) !== generation;
      const payload = yield* encodeStoredThreadSnapshot(
        { environmentId, threadId, snapshot },
        { ...options?.threadEncoding, isSuperseded: superseded },
      ).pipe(
        Effect.map(Option.some),
        Effect.catchTag("CacheWriteSuperseded", () => Effect.succeedNone),
        // Too large to be worth caching on a phone: drop the stale copy rather than keep it.
        Effect.catchTag("ThreadCacheTooLarge", (tooLarge) =>
          Effect.logWarning("Not caching an oversized thread.", {
            environmentId,
            threadId,
            bytes: tooLarge.bytes,
          }).pipe(
            Effect.andThen(
              database.removeCache(environmentId, "thread", threadId).pipe(Effect.ignore),
            ),
            Effect.as(Option.none<string>()),
          ),
        ),
        Effect.mapError((cause) => persistenceError("save-thread", cause)),
        Effect.ensuring(
          Effect.sync(() => {
            if (!superseded()) threadWriteGenerations.delete(scopedKey);
          }),
        ),
      );
      if (Option.isNone(payload) || epoch !== resumeEpoch(environmentId)) return;
      yield* database
        .saveCache(
          environmentId,
          "thread",
          threadId,
          COMPACT_THREAD_CACHE_SCHEMA_VERSION,
          payload.value,
        )
        .pipe(Effect.mapError(mapDatabaseError("save-thread")));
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
        const payload = yield* encodeStoredServerConfig(environmentId, config).pipe(
          Effect.mapError((cause) => persistenceError("save-server-config", cause)),
        );
        yield* database
          .saveCache(
            environmentId,
            "server-config",
            "config",
            SERVER_CONFIG_CACHE_SCHEMA_VERSION,
            payload,
          )
          .pipe(Effect.mapError(mapDatabaseError("save-server-config")));
        maintenance.noteWrite();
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
 * Prunes the SQLite cache to <= 48 MiB and <= 100 threads (and drops stale per-row shell caches)
 * while protecting pinned bots, open needs_you items, and queued outbox entries.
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

/**
 * Registers the storage trim with the app's background flush (AppState leaving "active"): iOS
 * suspends and may end the app without running the database finalizer, so the WAL is folded and
 * truncated on the way out instead. Unregistered with the scope.
 */
export const installCacheStorageMaintenance = (maintenance: CacheStorageMaintenance) =>
  Effect.acquireRelease(
    Effect.sync(() => {
      activeMaintenance = maintenance;
      return registerAppBackgroundFlushHook(maintenance.onBackground);
    }),
    (unregister) =>
      Effect.sync(() => {
        unregister();
        if (activeMaintenance === maintenance) activeMaintenance = null;
      }),
  );

export const layer = Layer.effect(
  Persistence.EnvironmentCacheStore,
  Effect.gen(function* () {
    const database = yield* MobileDatabase.MobileDatabase;
    const maintenance = makeCacheStorageMaintenance(database);
    yield* installCacheStorageMaintenance(maintenance);
    return yield* make({ getProtectedThreadKeys: collectDefaultProtectedThreadKeys, maintenance });
  }),
);
