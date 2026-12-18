import * as Effect from "effect/Effect";

import { registerAppBackgroundFlushHook } from "./cursor-persistence";
import { trimHotShellStorage } from "../persistence/hot-shell-store";
import type * as MobileDatabase from "../persistence/mobile-database";

// When the two mobile cache databases give pages back and fold their WAL: after a prune, on the
// way to the background, and on request.

/** The writes a background flush starts land within this window; the first one trims again. */
export const BACKGROUND_TRIM_FOLLOW_UP_MS = 10_000;
/** Inactive and background arrive together on iOS: one trim covers both. */
export const BACKGROUND_TRIM_MIN_INTERVAL_MS = 5_000;
/**
 * The hot-shell trim runs synchronously on the JS thread. After a prune it runs at most this often
 * (its WAL is bounded by auto-checkpoints and journal_size_limit in between); on the way to the
 * background and through trimMobileCacheStorage it always runs.
 */
export const HOT_SHELL_TRIM_AFTER_PRUNE_MIN_INTERVAL_MS = 10 * 60_000;

export interface CacheStorageMaintenance {
  /**
   * Trims goat-hot-shell.db to its budget, then goat-client.db (bounded incremental vacuum, WAL
   * truncated, page cache released). Concurrent calls share one run; failures are logged.
   */
  readonly trim: (options?: MobileDatabase.TrimStorageOptions) => Promise<void>;
  /**
   * After a prune: goat-client.db (with the one-time auto-vacuum conversion), the hot shell when
   * due. Each of these resolves once a pass that covers it has finished.
   */
  readonly afterPrune: () => Promise<void>;
  /** On the way to the background: trim after the flush, and once more after its writes land. */
  readonly onBackground: () => Promise<void>;
  /** A cache write landed (it may be the one a background flush started). */
  readonly noteWrite: () => Promise<void>;
}

function readAppActive(): boolean {
  if (typeof require !== "function") return true;
  try {
    // Loaded lazily so Node tests and non-native hosts treat the app as active (no rebuild).
    const reactNative = require("react-native") as {
      readonly AppState?: { readonly currentState?: string | null };
    };
    return reactNative.AppState?.currentState !== "background";
  } catch {
    return true;
  }
}

interface TrimPass {
  /** goat-client.db: also the one-time VACUUM that converts an older file. */
  readonly convertClient: boolean;
  readonly hotShell: boolean;
  /** goat-hot-shell.db: also the one-time VACUUM (small, but on the JS thread). */
  readonly convertHotShell: boolean;
}

export function makeCacheStorageMaintenance(
  database: MobileDatabase.MobileDatabase["Service"],
  dependencies: {
    readonly trimHotShell?: (options: { readonly convertAutoVacuum: boolean }) => unknown;
    readonly now?: () => number;
    /** Runs the background trim after the rest of the background flush (default: a host timer). */
    readonly defer?: (task: () => void) => void;
    /**
     * Whether the app is in the foreground when a pass runs (default: React Native's AppState; true
     * when it cannot be read). The hot-shell rebuild blocks the JS thread, so it never runs then.
     */
    readonly isAppActive?: () => boolean;
  } = {},
): CacheStorageMaintenance {
  const now = dependencies.now ?? Date.now;
  const trimHotShell =
    dependencies.trimHotShell ?? ((options) => trimHotShellStorage(options));
  const defer = dependencies.defer ?? ((task: () => void) => void setTimeout(task, 0));
  const isAppActive = dependencies.isAppActive ?? readAppActive;
  let running: Promise<void> | null = null;
  // A pass asked for while one runs; it runs once after it, so writes that landed meanwhile
  // (the flush a background hook started) are trimmed too.
  let queued: TrimPass | null = null;
  let followUpUntil = Number.NEGATIVE_INFINITY;
  let lastBackgroundTrimAt = Number.NEGATIVE_INFINITY;
  let lastHotShellTrimAt = Number.NEGATIVE_INFINITY;

  const execute = async (pass: TrimPass) => {
    if (pass.hotShell) {
      lastHotShellTrimAt = now();
      try {
        // Decided when the pass runs: the background hook also fires for an active-app flush, and a
        // deferred pass can run after the app came back.
        trimHotShell({ convertAutoVacuum: pass.convertHotShell && !isAppActive() });
      } catch (cause) {
        console.warn("[environment-cache] hot-shell trim failed", cause);
      }
    }
    if (database.trimStorage === undefined) return;
    await Effect.runPromise(
      database.trimStorage({ convertAutoVacuum: pass.convertClient }).pipe(
        Effect.catch((cause) =>
          Effect.logWarning("Mobile SQLite trim failed; the next trim retries.", {
            cause: String(cause),
          }),
        ),
        Effect.asVoid,
      ),
    );
  };
  const start = (pass: TrimPass): Promise<void> => {
    const current = execute(pass).finally(() => {
      const next = queued;
      queued = null;
      running = next === null ? null : start(next);
    });
    running = current;
    return current;
  };
  /** Resolves once a pass that covers this request has finished. */
  const run = (pass: TrimPass): Promise<void> => {
    if (running === null) return start(pass);
    queued = {
      convertClient: pass.convertClient || queued?.convertClient === true,
      hotShell: pass.hotShell || queued?.hotShell === true,
      convertHotShell: pass.convertHotShell || queued?.convertHotShell === true,
    };
    return running.then(() => running ?? undefined);
  };
  return {
    trim: (options) => {
      const convert = options?.convertAutoVacuum === true;
      return run({ convertClient: convert, hotShell: true, convertHotShell: convert });
    },
    afterPrune: () =>
      run({
        convertClient: true,
        hotShell: now() - lastHotShellTrimAt >= HOT_SHELL_TRIM_AFTER_PRUNE_MIN_INTERVAL_MS,
        convertHotShell: false,
      }),
    onBackground: () => {
      const at = now();
      followUpUntil = at + BACKGROUND_TRIM_FOLLOW_UP_MS;
      if (at - lastBackgroundTrimAt < BACKGROUND_TRIM_MIN_INTERVAL_MS) return Promise.resolve();
      lastBackgroundTrimAt = at;
      // After the cursor flush that follows the hooks; the small hot-shell file converts here.
      return new Promise<void>((resolve) => {
        defer(() => {
          void run({ convertClient: false, hotShell: true, convertHotShell: true }).then(resolve);
        });
      });
    },
    noteWrite: () => {
      if (now() > followUpUntil) return Promise.resolve();
      followUpUntil = Number.NEGATIVE_INFINITY;
      return run({ convertClient: false, hotShell: true, convertHotShell: false });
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

/**
 * Registers the storage trim with the app's background flush (AppState leaving "active"): iOS
 * suspends and may end the app without running the database finalizer, so the WAL is folded and
 * truncated on the way out instead. Unregistered with the scope.
 */
export const installCacheStorageMaintenance = (maintenance: CacheStorageMaintenance) =>
  Effect.acquireRelease(
    Effect.sync(() => {
      activeMaintenance = maintenance;
      return registerAppBackgroundFlushHook(() => void maintenance.onBackground());
    }),
    (unregister) =>
      Effect.sync(() => {
        unregister();
        if (activeMaintenance === maintenance) activeMaintenance = null;
      }),
  );
