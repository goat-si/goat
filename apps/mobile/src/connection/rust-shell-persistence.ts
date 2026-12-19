/**
 * Production launch selector wiring the unified Rust shell store (`GoatConversationCache` ->
 * `goat2-client-cache`) into `Goat2ShellCursorPersistence`, `AppState` resume/background flush
 * hooks, `resumeCacheRetirement` epochs, and the active `ActiveRustShellStore` singleton.
 *
 * Mirrors `conversation-cache.ts` (`selectThreadPersistence`): chosen once per launch; falls back
 * cleanly to the JS shell persistence when native Rust shell methods are not linked.
 */

import type { Goat2ShellCursorPersistence } from "@goat2/client-runtime/connection";
import { clearCoalescedDisposableCursors } from "./cursor-persistence";
import { resumeCacheBlocked, resumeEpoch } from "./resumeCacheRetirement";
import {
  beginRustHotShellMigrationOverlay,
  cancelRustHotShellMigrationOverlay,
  invalidateHotShellSnapshotCache,
  isRustHotShellBackendActive,
  setRustHotShellBootstrapPending,
  type SyncSqliteDatabaseLike,
} from "../persistence/hot-shell-store";
import {
  migrateLegacyHotShellToRust,
  type LegacyHotShellMigrationResult,
} from "../persistence/legacyHotShellMigration";
import {
  DISPOSABLE_CACHE_KV_KEYS,
  DISPOSABLE_CACHE_KV_PREFIXES,
  RustShellDeferredError,
  createActiveRustShellStore,
  createRustShellCardSync,
  getActiveRustShellStore,
  resolveRustShellStoreNative,
  setActiveRustShellStore,
  type ActiveRustShellStore,
  type RustShellStoreNative,
  type RustShellTrimReport,
} from "../persistence/rustShellStore";

export { DISPOSABLE_CACHE_KV_KEYS, DISPOSABLE_CACHE_KV_PREFIXES };
import {
  createShellColdIndexMemo,
  deleteShellColdIndex,
  readShellColdIndexOrRustDelta,
  rustShellBaselineManifestKey,
  writeShellColdIndexOrRustDelta,
  type ShellColdIndexKv,
} from "../persistence/shell-cold-index";

export type PersistedRustShellBaseline = NonNullable<
  Parameters<NonNullable<Goat2ShellCursorPersistence["saveBaseline"]>>[1]
>;

export interface SelectRustShellPersistenceOptions<C> {
  readonly resolveNative?: () => Promise<RustShellStoreNative | null>;
  readonly fallback: Goat2ShellCursorPersistence;
  readonly kv: ShellColdIndexKv;
  readonly validateCursor: (raw: unknown) => C | null;
  readonly appState: () => string;
  /** Optional custom legacy DB opener for one-time `goat-hot-shell.db` import tests. */
  readonly openLegacyDb?: () => SyncSqliteDatabaseLike | null;
  /** Skip auto-installing `store.kvAdapter.kv` as global `defaultHotShellKvStore` (default true). */
  readonly migrateLegacyKv?: boolean;
  readonly onSelected?: (store: ActiveRustShellStore) => void;
  readonly onLegacyMigrated?: (result: LegacyHotShellMigrationResult) => void;
  readonly onError?: (operation: string, cause: unknown) => void;
}

const preActivationPendingClears = new Set<string>();
const inFlightEnvironmentClears = new Map<string, number>();
let globalClearGeneration = 0;
let pendingLegacyMigrationRetry: (() => Promise<LegacyHotShellMigrationResult | null>) | null = null;
let inFlightLegacyMigration: Promise<LegacyHotShellMigrationResult | null> | null = null;

function beginInFlightClear(environmentId: string): void {
  inFlightEnvironmentClears.set(
    environmentId,
    (inFlightEnvironmentClears.get(environmentId) ?? 0) + 1,
  );
}

function endInFlightClear(environmentId: string): void {
  const remaining = (inFlightEnvironmentClears.get(environmentId) ?? 1) - 1;
  if (remaining <= 0) inFlightEnvironmentClears.delete(environmentId);
  else inFlightEnvironmentClears.set(environmentId, remaining);
}

function isEnvironmentClearPending(environmentId: string, store?: ActiveRustShellStore | null): boolean {
  return (
    preActivationPendingClears.has(environmentId) ||
    inFlightEnvironmentClears.has(environmentId) ||
    (store?.cardSync.hasPendingClear(environmentId) ?? false)
  );
}

/**
 * Selects the unified Rust shell persistence once per launch when `GoatConversationCache` exposes
 * the full `RustShellStoreNative` surface, keeping `fallback` when unlinked or on error.
 */
export async function selectRustShellPersistence<C extends PersistedRustShellBaseline["cursor"]>(
  options: SelectRustShellPersistenceOptions<C>,
): Promise<Goat2ShellCursorPersistence> {
  // Capture concurrent draft/KV writes from the very start of async bootstrap (BEFORE `resolveNative`
  // and `native.start()`) so no flush during delayed startup is ever lost before migration runs.
  const willMigrate = options.migrateLegacyKv !== false && !isRustHotShellBackendActive();
  const bootstrapOverlay = willMigrate ? beginRustHotShellMigrationOverlay() : null;
  if (willMigrate) setRustHotShellBootstrapPending(true);
  const resolveNative = options.resolveNative ?? resolveRustShellStoreNative;
  let native: RustShellStoreNative | null = null;
  try {
    native = await resolveNative();
  } catch (cause) {
    setRustHotShellBootstrapPending(false);
    if (bootstrapOverlay !== null) cancelRustHotShellMigrationOverlay(bootstrapOverlay, { force: true });
    options.onError?.("resolve", cause);
    return options.fallback;
  }
  if (native === null) {
    setRustHotShellBootstrapPending(false);
    if (bootstrapOverlay !== null) cancelRustHotShellMigrationOverlay(bootstrapOverlay, { force: true });
    return options.fallback;
  }

  const existingActive = getActiveRustShellStore();
  const store =
    existingActive !== null && existingActive.native === native
      ? existingActive
      : createActiveRustShellStore(native, {
          isEssential: () => options.appState() !== "active",
          onError: (op, cause) => options.onError?.(op, cause),
        });
  if (existingActive !== store) {
    setActiveRustShellStore(store);
    options.onSelected?.(store);
  }
  await native.start().catch((cause: unknown) => options.onError?.("start", cause));

  if (options.migrateLegacyKv !== false && !isRustHotShellBackendActive()) {
    setRustHotShellBootstrapPending(true);
    const runMigration = async (): Promise<LegacyHotShellMigrationResult | null> => {
      if (isRustHotShellBackendActive()) {
        setRustHotShellBootstrapPending(false);
        return null;
      }
      const result = await migrateLegacyHotShellToRust({
        native: store.native,
        kvAdapter: store.kvAdapter,
        cardSync: store.cardSync,
        ...(options.openLegacyDb !== undefined ? { openLegacyDb: options.openLegacyDb } : {}),
      });
      options.onLegacyMigrated?.(result);
      if (result.status === "deferred") {
        pendingLegacyMigrationRetry = runMigration;
        setRustHotShellBootstrapPending(true);
      } else {
        if (pendingLegacyMigrationRetry === runMigration) {
          pendingLegacyMigrationRetry = null;
        }
        setRustHotShellBootstrapPending(false);
      }
      return result;
    };
    const migrationPromise = runMigration().catch((cause: unknown) => {
      pendingLegacyMigrationRetry = runMigration;
      setRustHotShellBootstrapPending(true);
      options.onError?.("legacyMigration", cause);
      return null;
    });
    inFlightLegacyMigration = migrationPromise;
    try {
      await migrationPromise;
    } finally {
      if (inFlightLegacyMigration === migrationPromise) {
        inFlightLegacyMigration = null;
      }
    }
  }

  const memo = createShellColdIndexMemo();
  const isBlocked = (environmentId: string) =>
    resumeCacheBlocked(environmentId) || isEnvironmentClearPending(environmentId, store);
  const isManifestReadBlocked = (environmentId: string) =>
    isBlocked(environmentId) || (store.cardSync.hasPendingManifestClear?.(environmentId) ?? false);

  // Hand off any pre-activation deferred clears onto the newly active store so `cardSync.flushPending()`
  // automatically retries and clears the block once deletion commits.
  for (const envId of [...preActivationPendingClears]) {
    beginInFlightClear(envId);
    void store.cardSync
      .clearMachine(envId, { kvDeletes: [rustShellBaselineManifestKey(envId)], essential: true })
      .then(() => {
        // Either saved or recorded as a pending clear inside `store.cardSync`; hand off ownership.
        preActivationPendingClears.delete(envId);
      })
      .catch((cause: unknown) => {
        if (store.cardSync.hasPendingClear(envId)) {
          preActivationPendingClears.delete(envId);
        }
        options.onError?.("retryPendingClear", cause);
      })
      .finally(() => {
        endInFlightClear(envId);
      });
  }

  return {
    loadCursor: async (environmentId) => {
      if (isManifestReadBlocked(environmentId)) {
        return null;
      }
      const owner = resumeEpoch(environmentId);
      const clearGen = globalClearGeneration;
      try {
        const entry = await store.native.getKv(rustShellBaselineManifestKey(environmentId), null);
        if (
          entry === null ||
          owner !== resumeEpoch(environmentId) ||
          isManifestReadBlocked(environmentId) ||
          clearGen !== globalClearGeneration
        ) {
          return null;
        }
        const parsed: unknown = JSON.parse(entry.value);
        if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
        return options.validateCursor((parsed as { readonly cursor?: unknown }).cursor);
      } catch (cause) {
        options.onError?.("loadCursor", cause);
        return null;
      }
    },
    saveCursor: async (environmentId, cursor) => {
      // Non-null cursors are published atomically inside `saveBaseline` once all card chunks
      // commit, so a cursor is never written without its matching lossless baseline.
      // Partial subscriptions clear only the resumable manifest through `cardSync.clearManifestOnly`
      // so any pending deferred baseline save is superseded (never resurrected on `flushPending`),
      // while live `shell_cards` remain intact for `CardIndexes` UI queries.
      if (cursor !== null) return;
      try {
        deleteShellColdIndex(options.kv, environmentId, memo);
        const manifestKey = rustShellBaselineManifestKey(environmentId);
        if (store.cardSync.clearManifestOnly !== undefined) {
          await store.cardSync.clearManifestOnly(environmentId, [manifestKey], true);
        } else {
          await store.kvAdapter.deleteKeyAsync(manifestKey, true);
        }
      } catch (cause) {
        options.onError?.("clearCursor", cause);
      }
    },
    loadBaseline: async (environmentId) => {
      if (isManifestReadBlocked(environmentId)) {
        return null;
      }
      const owner = resumeEpoch(environmentId);
      const clearGen = globalClearGeneration;
      try {
        const loaded = await readShellColdIndexOrRustDelta(options.kv, environmentId, memo, store);
        if (
          loaded.result.status !== "ok" ||
          owner !== resumeEpoch(environmentId) ||
          isManifestReadBlocked(environmentId) ||
          clearGen !== globalClearGeneration
        ) {
          return null;
        }
        const cursor = options.validateCursor(loaded.result.baseline.cursor);
        if (cursor === null) return null;
        return {
          cursor,
          cards: loaded.result.baseline.cards as unknown as PersistedRustShellBaseline["cards"],
          ...(loaded.result.baseline.inbox !== undefined
            ? {
                inbox: loaded.result.baseline.inbox as unknown as NonNullable<
                  PersistedRustShellBaseline["inbox"]
                >,
              }
            : {}),
        };
      } catch (cause) {
        options.onError?.("loadBaseline", cause);
        return null;
      }
    },
    saveBaseline: async (environmentId, baseline) => {
      if (baseline !== null && isBlocked(environmentId)) {
        return;
      }
      const owner = resumeEpoch(environmentId);
      const clearGen = globalClearGeneration;
      try {
        if (baseline === null) {
          // Partial project subscriptions invalidate only the resumable baseline manifest via
          // `cardSync.clearManifestOnly` so deferred baseline saves never resurrect stale cursors
          // and live indexed `shell_cards` stay queryable.
          deleteShellColdIndex(options.kv, environmentId, memo);
          const manifestKey = rustShellBaselineManifestKey(environmentId);
          if (store.cardSync.clearManifestOnly !== undefined) {
            await store.cardSync.clearManifestOnly(environmentId, [manifestKey], true);
          } else {
            await store.kvAdapter.deleteKeyAsync(manifestKey, true);
          }
          return;
        }
        if (owner !== resumeEpoch(environmentId) || isBlocked(environmentId) || clearGen !== globalClearGeneration) {
          return;
        }
        const cards = Array.isArray(baseline.cards)
          ? baseline.cards
          : [...(baseline.cards as ReadonlyMap<string, unknown>).values()];
        await writeShellColdIndexOrRustDelta(
          options.kv,
          environmentId,
          {
            cursor: baseline.cursor,
            cards,
            ...(baseline.inbox !== undefined ? { inbox: baseline.inbox } : {}),
          },
          memo,
          store,
          { essential: options.appState() !== "active" },
        );
      } catch (cause) {
        options.onError?.("saveBaseline", cause);
      }
    },
  };
}

/**
 * Clears the Rust shell store for `environmentId` — even before lazy activation — and throws
 * `RustShellDeferredError` when a lifecycle deferral prevents confirmation so `retireResumeCache`
 * keeps the retired marker set until deletion actually commits.
 */
export async function clearActiveRustShellEnvironment(
  environmentId: string,
  resolveNative: () => Promise<RustShellStoreNative | null> = resolveRustShellStoreNative,
): Promise<void> {
  beginInFlightClear(environmentId);
  try {
    const active = getActiveRustShellStore();
    if (active !== null) {
      const outcome = await active.cardSync.clearMachine(environmentId, {
        kvDeletes: [rustShellBaselineManifestKey(environmentId)],
        essential: true,
      });
      preActivationPendingClears.delete(environmentId);
      if (outcome.status !== "saved") {
        // `active.cardSync.hasPendingClear(environmentId)` now owns the block until `flushPending` commits.
        throw new RustShellDeferredError(outcome.reason);
      }
      return;
    }
    preActivationPendingClears.add(environmentId);
    const native = await resolveNative();
    if (native === null) {
      preActivationPendingClears.delete(environmentId);
      return;
    }
    await native.start();
    const sync = createRustShellCardSync(native);
    const outcome = await sync.clearMachine(environmentId, {
      kvDeletes: [rustShellBaselineManifestKey(environmentId)],
      essential: true,
    });
    if (outcome.status !== "saved") {
      throw new RustShellDeferredError(outcome.reason);
    }
    preActivationPendingClears.delete(environmentId);
  } finally {
    endInFlightClear(environmentId);
  }
}

/**
 * Retries a deferred one-time legacy `goat-hot-shell.db` migration once the app returns to foreground.
 */
export async function retryPendingLegacyHotShellMigration(): Promise<LegacyHotShellMigrationResult | null> {
  if (isRustHotShellBackendActive()) {
    pendingLegacyMigrationRetry = null;
    return null;
  }
  if (inFlightLegacyMigration !== null) return inFlightLegacyMigration;
  const retry = pendingLegacyMigrationRetry;
  if (retry === null) return null;
  const promise = retry().catch(() => null);
  inFlightLegacyMigration = promise;
  try {
    return await promise;
  } finally {
    if (inFlightLegacyMigration === promise) {
      inFlightLegacyMigration = null;
    }
  }
}

/**
 * Releases JS L0 KV memory cache and trims Rust SQLite WAL/readers without leaking SQLite locks
 * or losing committed KV/card rows.
 */
export async function trimActiveRustShellMemory(): Promise<RustShellTrimReport | null> {
  const active = getActiveRustShellStore();
  if (active === null) return null;
  active.kvAdapter.evictMemoryCache();
  return active.query.trimMemory();
}

/**
 * Invalidates disposable cache state (`shell_cards` + disposable KV cache prefixes) during a global
 * cache clear so no queued cache write can resurrect rows after clear, while keeping durable user
 * metadata (`goat.catalog.metadata.v2`), crash-latches, retirement markers, and the legacy migration
 * sentinel intact.
 */
export function invalidateActiveRustShellOnGlobalClear(): Promise<void> {
  globalClearGeneration += 1;
  preActivationPendingClears.clear();
  clearCoalescedDisposableCursors();
  invalidateHotShellSnapshotCache();
  const active = getActiveRustShellStore();
  if (active === null) return Promise.resolve();
  active.cardSync.invalidateForGlobalClear();
  active.kvAdapter.invalidateCacheKeys(DISPOSABLE_CACHE_KV_PREFIXES, DISPOSABLE_CACHE_KV_KEYS);
  return Promise.allSettled([
    active.cardSync.drainInFlight(),
    active.kvAdapter.drainInFlight(),
  ]).then(() => undefined);
}

/**
 * Wraps `selectRustShellPersistence` behind a lazy single-launch `Goat2ShellCursorPersistence`
 * facade so the first native lookup is shared across concurrent callers and subsequent calls run
 * directly against the resolved backend. Captures retirement epoch & global clear generation at
 * call time so an operation submitted before a clear/retirement can never resurrect stale data
 * once lazy activation finishes.
 */
export type LazyLaunchRustShellPersistence = Goat2ShellCursorPersistence & {
  /** Ensures lazy native launch selection + one-time legacy KV migration have settled. */
  readonly ensureRustHotShellReady: () => Promise<boolean>;
};

export function createLazyLaunchRustShellPersistence<C extends PersistedRustShellBaseline["cursor"]>(
  options: SelectRustShellPersistenceOptions<C>,
): LazyLaunchRustShellPersistence {
  let resolved: Goat2ShellCursorPersistence | Promise<Goat2ShellCursorPersistence> | null = null;
  const forLaunch = () => {
    if (resolved !== null) return resolved;
    const selected = selectRustShellPersistence(options);
    resolved = selected;
    void selected.then((persistence) => {
      resolved = persistence;
    });
    return selected;
  };
  const isStaleCall = (environmentId: string, owner: number, clearGen: number): boolean =>
    owner !== resumeEpoch(environmentId) ||
    clearGen !== globalClearGeneration ||
    resumeCacheBlocked(environmentId) ||
    isEnvironmentClearPending(environmentId, getActiveRustShellStore());

  return {
    ensureRustHotShellReady: async () => {
      await forLaunch();
      if (!isRustHotShellBackendActive()) {
        await retryPendingLegacyHotShellMigration();
      }
      return isRustHotShellBackendActive();
    },
    loadCursor: (environmentId) => {
      const owner = resumeEpoch(environmentId);
      const clearGen = globalClearGeneration;
      // Always trigger lazy launch selection so pre-activation deferred clears are handed off to
      // `store.cardSync` and resume flush hooks register even on a single-environment install.
      const persistence = forLaunch();
      if (isStaleCall(environmentId, owner, clearGen)) return null;
      if (!(persistence instanceof Promise)) return persistence.loadCursor(environmentId);
      return persistence.then((p) =>
        isStaleCall(environmentId, owner, clearGen) ? null : p.loadCursor(environmentId),
      );
    },
    saveCursor: (environmentId, cursor) => {
      const owner = resumeEpoch(environmentId);
      const clearGen = globalClearGeneration;
      const persistence = forLaunch();
      if (cursor !== null && isStaleCall(environmentId, owner, clearGen)) return;
      if (!(persistence instanceof Promise)) return persistence.saveCursor(environmentId, cursor);
      return persistence.then((p) => {
        if (cursor !== null && isStaleCall(environmentId, owner, clearGen)) return;
        return p.saveCursor(environmentId, cursor);
      });
    },
    loadBaseline: (environmentId) => {
      const owner = resumeEpoch(environmentId);
      const clearGen = globalClearGeneration;
      const persistence = forLaunch();
      if (isStaleCall(environmentId, owner, clearGen)) return null;
      if (!(persistence instanceof Promise)) return persistence.loadBaseline?.(environmentId);
      return persistence.then((p) =>
        isStaleCall(environmentId, owner, clearGen) ? null : p.loadBaseline?.(environmentId),
      );
    },
    saveBaseline: (environmentId, baseline) => {
      const owner = resumeEpoch(environmentId);
      const clearGen = globalClearGeneration;
      const persistence = forLaunch();
      if (baseline !== null && isStaleCall(environmentId, owner, clearGen)) return;
      if (!(persistence instanceof Promise)) return persistence.saveBaseline?.(environmentId, baseline);
      return persistence.then((p) => {
        if (baseline !== null && isStaleCall(environmentId, owner, clearGen)) return;
        return p.saveBaseline?.(environmentId, baseline);
      });
    },
  };
}
