import { resumeCacheBlocked, resumeEpoch } from "./resumeCacheRetirement";
import {
  DISPOSABLE_CACHE_KV_KEYS,
  DISPOSABLE_CACHE_KV_PREFIXES,
  clearActiveRustShellEnvironment,
  invalidateActiveRustShellOnGlobalClear,
} from "./rust-shell-persistence";
import {
  beginRustShellGlobalClearBarrier,
  endRustShellGlobalClearBarrier,
  getActiveRustShellStore,
} from "../persistence/rustShellStore";
import {
  RustShellDeferredError,
  isRustShellStoreNative,
  type RustShellStoreNative,
} from "../persistence/rustShellStoreTypes";
import { loadExpo } from "../native/lazyNativeModules";
import type { HotShellKvStore } from "../persistence/hot-shell-store";
import {
  parseThreadBaselineIndex,
  serializeThreadBaselineIndex,
  touchThreadBaselineIndex,
  type ThreadBaselineIndexEntry,
  type ThreadBaselineRetentionLimits,
} from "./thread-baseline-retention";

/**
 * Linked builds store thread baselines ({cursor, state}) in the Rust conversation cache
 * through GoatConversationCache (modules/goat-pen-rs). NativeSuspension closes the cache
 * whenever the app leaves the foreground. This adapter retries the latest refused baseline for each thread because
 * the thread subscription records a cursor as persisted as soon as it hands it over (threadMethod.ts).
 *
 * A native cache miss starts cold. Never read a stale KV baseline after selecting the native cache.
 * A removal or clear the cache could not confirm yet hides the thread's baseline until it can.
 */

/** GoatConversationCacheModule (iOS and Android); present only in builds that link the Rust library. */
export interface ConversationCacheNative {
  readonly start: () => Promise<unknown>;
  readonly loadBaseline: (scope: string) => Promise<{ readonly seq: number; readonly payload: string } | null>;
  readonly saveBaseline: (
    scope: string,
    seq: number,
    payload: string,
    essential: boolean,
  ) => Promise<ConversationCacheSave>;
  readonly removeScopes: (scopes: ReadonlyArray<string>) => Promise<void>;
  readonly listScopes: () => Promise<ReadonlyArray<string>>;
  /** Started this launch: removes every scope. Not started: deletes the files an earlier launch left, opening nothing. */
  readonly clear: () => Promise<void>;
}

export type ConversationCacheSave =
  | { readonly status: "saved" }
  | { readonly status: "deferred"; readonly reason: string };

const NATIVE_MODULE = "GoatConversationCache";
/** The cache's LRU index in the hot-shell KV (the KV path keeps its own under goat2:thread-baseline-index). */
export const CONVERSATION_CACHE_INDEX_KEY = "goat2:conversation-cache-index";

export async function resolveConversationCacheNative(): Promise<ConversationCacheNative | null> {
  const { requireOptionalNativeModule } = await loadExpo();
  return requireOptionalNativeModule<ConversationCacheNative>(NATIVE_MODULE);
}

/** One scope per thread: JSON keeps any environment or thread id apart. */
export function conversationCacheScope(environmentId: string, threadId: string): string {
  return JSON.stringify([environmentId, threadId]);
}

// Keep roster snapshots outside the thread codec and its LRU. Both clear paths
// must still recognize them, even before a thread has opened this launch.
export function rosterCacheScope(id: string, scope: string) {
  return JSON.stringify(["bot-roster", 1, id, scope]);
}

export function parseRosterCacheScope(key: string): readonly [string, string] | null {
  if (!key.startsWith('["bot-roster",1,')) return null;
  try {
    const row: unknown = JSON.parse(key);
    if (Array.isArray(row) && row.length === 4 && typeof row[2] === "string" &&
        typeof row[3] === "string" && /^[a-f0-9]{64}(?:\.[a-f0-9]{64})?$/.test(row[3]) &&
        rosterCacheScope(row[2], row[3]) === key) return [row[2], row[3]];
  } catch {
    // An unknown or malformed scope cannot establish ownership.
  }
  return null;
}

const scopeEnvironment = (key: string) => (parseRosterCacheScope(key) ?? parseScope(key))?.[0];

function parseScope(scope: string): readonly [string, string] | null {
  try {
    const parsed: unknown = JSON.parse(scope);
    return Array.isArray(parsed) &&
      parsed.length === 2 &&
      typeof parsed[0] === "string" &&
      typeof parsed[1] === "string"
      ? [parsed[0], parsed[1]]
      : null;
  } catch {
    return null;
  }
}

export interface ThreadBaselineCodec<B> {
  /** The stored text and its UTF-8 size, or null when the baseline is over the per-thread cap. */
  readonly encode: (baseline: B) => { readonly text: string; readonly bytes: number } | null;
  readonly decode: (text: string, threadId: string) => B | null;
}

export interface ConversationCacheThreadPersistenceOptions<B> {
  readonly native: ConversationCacheNative;
  readonly codec: ThreadBaselineCodec<B>;
  /** Holds the LRU index. */
  readonly kv: HotShellKvStore;
  /** AppState.currentState: writes are optional while "active", essential otherwise (the background flush). */
  readonly appState: () => string;
  readonly isBot: (threadId: string) => boolean;
  /** Size counted for an index entry written without one. */
  readonly unknownBytes: number;
  readonly limits?: ThreadBaselineRetentionLimits;
  readonly onError?: (operation: string, cause: unknown) => void;
}

export interface ConversationCacheThreadPersistence<B> {
  /** The cursor is stored inside the baseline. */
  readonly loadCursor: (environmentId: string, threadId: string) => null;
  readonly saveCursor: (environmentId: string, threadId: string, cursor: unknown) => void;
  readonly loadBaseline: (environmentId: string, threadId: string) => Promise<B | null>;
  readonly saveBaseline: (environmentId: string, threadId: string, baseline: B | null) => Promise<void>;
  /** Writes every save and removal a refusal held back, and retries a failed clear: on the return to "active" and on the background flush. */
  readonly flushPending: () => Promise<void>;
  readonly pendingCount: () => number;
  readonly clearAll: () => Promise<void>;
  readonly clearEnvironment: (environmentId: string) => Promise<void>;
}

/** The newest change of a scope that is not known to be stored: a baseline to write, or a removal. */
type PendingChange =
  | {
      readonly kind: "save";
      readonly environmentId: string;
      readonly threadId: string;
      readonly seq: number;
      readonly text: string;
      readonly bytes: number;
    }
  | { readonly kind: "remove"; readonly environmentId: string | null };

/**
 * Clears all disposable caches inside the unified Rust store (conversation scopes, `shell_cards`,
 * and disposable cache KV prefixes) while preserving durable user metadata (`goat.catalog.metadata.v2`),
 * crash-latches (`goat.mobile.pen_transport.v1`, `goat.mobile.pen_services.v1`), `resume-retired:*`,
 * and the legacy migration sentinel (`goat2:legacy-hot-shell-migrated:v1`).
 */
async function clearUnifiedRustCachesPreservingDurableKv(
  native: ConversationCacheNative & RustShellStoreNative,
): Promise<void> {
  // Hold the module-level global-clear barrier across card deletion AND prefix/manifest deletion so
  // even a Rust store lazily activated mid-clear cannot insert a remote card between the two steps.
  await beginRustShellGlobalClearBarrier();
  try {
    await native.start();
    const stored = await native.listScopes();
    if (stored.length > 0) await native.removeScopes(stored);
    const cardsOutcome = await native.clearAllShellCards(true);
    if (cardsOutcome.status !== "saved") {
      throw new RustShellDeferredError(cardsOutcome.reason);
    }
    for (const prefix of DISPOSABLE_CACHE_KV_PREFIXES) {
      const outcome = await native.clearKvPrefix(prefix, true);
      if (outcome.status !== "saved") {
        throw new RustShellDeferredError(outcome.reason);
      }
    }
    for (const key of DISPOSABLE_CACHE_KV_KEYS) {
      const outcome = await native.deleteKv(key, true);
      if (outcome.status !== "saved") {
        throw new RustShellDeferredError(outcome.reason);
      }
    }
    await native.trimMemory().catch(() => undefined);
  } finally {
    endRustShellGlobalClearBarrier();
    getActiveRustShellStore()?.bumpRevision();
  }
}

export function createConversationCacheThreadPersistence<B extends { readonly cursor: { readonly seq: number } }>(
  options: ConversationCacheThreadPersistenceOptions<B>,
): ConversationCacheThreadPersistence<B> {
  const { native, codec, kv } = options;
  const pending = new Map<string, PendingChange>();
  // A clear that failed: until a retry succeeds, loads it covered answer "no baseline", so nothing it should have
  // removed comes back.
  let clearAllFailed = false;
  const writes = new Map<Promise<ConversationCacheSave>, string>();
  const failedEnvironmentClears = new Set<string>();
  let clearGeneration = 0;
  const environmentGenerations = new Map<string, number>();
  const report = (operation: string, cause: unknown) => {
    try {
      options.onError?.(operation, cause);
    } catch {
      // Reporting must never fail a thread stream.
    }
  };
  // Joins the native lifecycle now, so the first return or background is seen even before the first thread opens.
  void native.start().catch((cause: unknown) => report("start", cause));

  const readIndex = (): Array<ThreadBaselineIndexEntry> => {
    try {
      return parseThreadBaselineIndex(kv.getStringSync(CONVERSATION_CACHE_INDEX_KEY), options.unknownBytes);
    } catch {
      return [];
    }
  };
  const writeIndex = (entries: ReadonlyArray<ThreadBaselineIndexEntry>) => {
    try {
      if (entries.length === 0) kv.deleteKeySync(CONVERSATION_CACHE_INDEX_KEY);
      else kv.setStringSync(CONVERSATION_CACHE_INDEX_KEY, serializeThreadBaselineIndex(entries));
    } catch (cause) {
      report("index", cause);
    }
  };
  const dropFromIndex = (scope: string) => {
    const current = readIndex();
    const next = current.filter((entry) => entry.key !== scope);
    if (next.length !== current.length) writeIndex(next);
  };

  /** Writes one scope's pending change. A refused one stays pending (only a newer change replaces it). */
  const submit = async (scope: string, retryNow: boolean): Promise<void> => {
    const entry = pending.get(scope);
    if (entry === undefined) return;
    if (entry.kind === "remove") {
      try {
        await native.removeScopes([scope]);
      } catch (cause) {
        // Refused (the app is leaving or back from the background) or failed: kept, and a load sees no baseline.
        report("remove", cause);
        return;
      }
      if (pending.get(scope) === entry) pending.delete(scope);
      return;
    }
    let result: ConversationCacheSave;
    try {
      const write = native.saveBaseline(scope, entry.seq, entry.text, options.appState() !== "active");
      writes.set(write, entry.environmentId);
      try {
        result = await write;
      } finally {
        writes.delete(write);
      }
    } catch (cause) {
      // Not a lifecycle refusal (storage, input): the next save of this thread tries again with fresh state.
      report("save", cause);
      if (pending.get(scope) === entry) pending.delete(scope);
      return;
    }
    // A newer save or a removal of this thread came after this one: its outcome decides.
    if (pending.get(scope) !== entry) return;
    if (result.status === "saved") {
      pending.delete(scope);
      touch(scope, entry.threadId, entry.bytes);
      return;
    }
    // Refused by a lifecycle change. Already back in the foreground (a return moved the generation under this
    // write): once more now. Otherwise it waits for the next return or background flush.
    if (retryNow && result.reason !== "paused" && options.appState() === "active") {
      await submit(scope, false);
    }
  };
  /** Removes scopes: each becomes a pending removal until the cache confirms it. */
  const remove = (scopes: ReadonlyArray<string>): Promise<void> =>
    Promise.all(
      scopes.map((scope) => {
        pending.set(scope, { kind: "remove", environmentId: parseScope(scope)?.[0] ?? null });
        return submit(scope, false);
      }),
    ).then(() => undefined);
  // Opening a thread counts as use; a save records its size. Evicted threads leave the cache.
  const touch = (scope: string, threadId: string, bytes?: number) => {
    const current = readIndex();
    const known = current.find((entry) => entry.key === scope);
    if (bytes === undefined && (known === undefined || current[current.length - 1]?.key === scope)) return;
    const { index, evicted } = touchThreadBaselineIndex(
      current,
      { key: scope, bytes: bytes ?? known!.bytes, bot: options.isBot(threadId) },
      options.limits,
    );
    writeIndex(index);
    if (evicted.length > 0) void remove(evicted);
  };

  // The native half of a clear. A retry (flushPending) runs only this half, so changes made since the failed attempt
  // stay pending; baselines the cache stored since then go with the retried clear and the host sends them again.
  const runClearAll = async () => {
    clearAllFailed = true;
    await Promise.allSettled([...writes.keys()]);
    if (isRustShellStoreNative(native)) {
      await clearUnifiedRustCachesPreservingDurableKv(native);
    } else {
      await native.clear();
    }
    clearAllFailed = false;
    failedEnvironmentClears.clear();
  };
  const runClearEnvironment = async (environmentId: string) => {
    failedEnvironmentClears.add(environmentId);
    await Promise.allSettled([...writes].flatMap(([write, id]) => id === environmentId ? [write] : []));
    const stored = await native.listScopes();
    await native.removeScopes(stored.filter((scope) => scopeEnvironment(scope) === environmentId));
    if (getActiveRustShellStore() !== null || isRustShellStoreNative(native)) {
      await clearActiveRustShellEnvironment(
        environmentId,
        async () => (isRustShellStoreNative(native) ? native : null),
      );
    }
    failedEnvironmentClears.delete(environmentId);
  };
  const clearAll = async () => {
    clearGeneration++;
    pending.clear();
    const drainShell = invalidateActiveRustShellOnGlobalClear();
    writeIndex([]);
    await drainShell;
    await runClearAll();
  };
  const clearEnvironment = async (environmentId: string) => {
    environmentGenerations.set(environmentId, (environmentGenerations.get(environmentId) ?? 0) + 1);
    for (const [scope, entry] of pending) {
      if (entry.environmentId === environmentId) pending.delete(scope);
    }
    writeIndex(readIndex().filter((entry) => parseScope(entry.key)?.[0] !== environmentId));
    await runClearEnvironment(environmentId);
  };

  return {
    loadCursor: () => null,
    saveCursor: () => undefined,
    loadBaseline: async (environmentId, threadId) => {
      if (resumeCacheBlocked(environmentId)) return null;
      const all = clearGeneration;
      const owner = resumeEpoch(environmentId);
      const generation = environmentGenerations.get(environmentId);
      const scope = conversationCacheScope(environmentId, threadId);
      const held = pending.get(scope);
      if (held?.kind === "remove") return null;
      if (held?.kind === "save") {
        const decoded = codec.decode(held.text, threadId);
        if (decoded !== null) return decoded;
      }
      if (clearAllFailed || failedEnvironmentClears.has(environmentId)) return null;
      let loaded: { readonly seq: number; readonly payload: string } | null = null;
      try {
        loaded = await native.loadBaseline(scope);
      } catch (cause) {
        // A miss: the thread subscribes without a baseline and the host sends it whole.
        report("load", cause);
        return null;
      }
      if (loaded === null || owner !== resumeEpoch(environmentId) || resumeCacheBlocked(environmentId) || clearGeneration !== all || generation !== environmentGenerations.get(environmentId)) return null;
      const decoded = codec.decode(loaded.payload, threadId);
      if (decoded !== null && decoded.cursor.seq === loaded.seq) {
        touch(scope, threadId);
        return decoded;
      }
      // Unreadable (an older encoding): drop it rather than read it again.
      dropFromIndex(scope);
      void remove([scope]);
      return null;
    },
    saveBaseline: (environmentId, threadId, baseline) => {
      if (baseline !== null && resumeCacheBlocked(environmentId)) return Promise.resolve();
      const scope = conversationCacheScope(environmentId, threadId);
      const encoded = baseline === null ? null : codec.encode(baseline);
      if (baseline === null || encoded === null) {
        // No cursor, or over the per-thread cap: the next open subscribes without a baseline, as on the KV path.
        dropFromIndex(scope);
        return remove([scope]);
      }
      pending.set(scope, {
        kind: "save",
        environmentId,
        threadId,
        seq: baseline.cursor.seq,
        text: encoded.text,
        bytes: encoded.bytes,
      });
      return submit(scope, true);
    },
    flushPending: async () => {
      const retries: Array<Promise<void>> = [];
      if (clearAllFailed) retries.push(runClearAll().catch((cause: unknown) => report("clear", cause)));
      for (const environmentId of failedEnvironmentClears) {
        retries.push(runClearEnvironment(environmentId).catch((cause: unknown) => report("clear", cause)));
      }
      await Promise.all(retries);
      await Promise.all([...pending.keys()].map((scope) => submit(scope, true)));
    },
    pendingCount: () => pending.size,
    clearAll,
    clearEnvironment,
  };
}

/** Choose once per launch, retaining KV if the native cache is unavailable or fails to initialize. */
export async function selectThreadPersistence<P>(input: {
  readonly resolveNative: () => Promise<ConversationCacheNative | null>;
  readonly kv: P;
  readonly create: (native: ConversationCacheNative) => P;
  readonly onError?: (cause: unknown) => void;
}): Promise<P> {
  try {
    const native = await input.resolveNative();
    // A partial bridge can still clear old files, but cannot own thread persistence.
    if (
      typeof native?.start !== "function" ||
      typeof native.loadBaseline !== "function" ||
      typeof native.saveBaseline !== "function" ||
      typeof native.removeScopes !== "function" ||
      typeof native.listScopes !== "function" ||
      typeof native.clear !== "function"
    ) {
      return input.kv;
    }
    return input.create(native);
  } catch (cause) {
    input.onError?.(cause);
    return input.kv;
  }
}

let launchCache: Pick<ConversationCacheThreadPersistence<never>, "clearAll" | "clearEnvironment"> | null = null;

/** The cache this launch persists thread baselines in. */
export function setLaunchConversationCache(
  cache: Pick<ConversationCacheThreadPersistence<never>, "clearAll" | "clearEnvironment"> | null,
): void {
  launchCache = cache;
}

/** Before the first thread opens, only Clear All can remove a whole file. Scoped clears enumerate matching threads. */
export async function clearConversationCache(
  scope: { readonly type: "all" } | { readonly type: "environment"; readonly environmentId: string },
  resolveNative: () => Promise<ConversationCacheNative | null> = resolveConversationCacheNative,
): Promise<void> {
  if (scope.type === "all") {
    await invalidateActiveRustShellOnGlobalClear();
  }
  if (launchCache !== null) {
    await (scope.type === "all" ? launchCache.clearAll() : launchCache.clearEnvironment(scope.environmentId));
    return;
  }
  const native = await resolveNative();
  if (native === null) {
    if (scope.type === "environment" && getActiveRustShellStore() !== null) {
      await clearActiveRustShellEnvironment(scope.environmentId, async () => null);
    }
    return;
  }
  if (scope.type === "all") {
    if (isRustShellStoreNative(native)) {
      await clearUnifiedRustCachesPreservingDurableKv(native);
      return;
    }
    return native.clear();
  }
  await native.start();
  const owned = (await native.listScopes()).filter((key) => scopeEnvironment(key) === scope.environmentId);
  if (owned.length > 0) await native.removeScopes(owned);
  if (getActiveRustShellStore() !== null || isRustShellStoreNative(native)) {
    await clearActiveRustShellEnvironment(
      scope.environmentId,
      async () => (isRustShellStoreNative(native) ? native : null),
    );
  }
}
