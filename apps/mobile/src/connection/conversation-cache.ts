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
 * The conversation cache (PRD Part 12 P12-15) as the thread persistence: with mobile.conversationCache = "on", thread
 * baselines ({cursor, state}, the same encoding the KV path stores) live in the Rust cache (goat2-client-cache through
 * the GoatConversationCache native module, modules/goat-pen-rs) instead of the hot-shell KV on the JS thread. The
 * native side closes the cache whenever the app leaves the foreground (NativeSuspension), so a write can be refused
 * for a lifecycle reason; this adapter keeps the newest refused baseline of each thread and writes it again, because
 * the thread subscription records a cursor as persisted as soon as it hands it over (threadMethod.ts).
 *
 * With "off" none of this runs: selectThreadPersistence never looks up the native module and the KV persistence
 * stays as it was. A load that fails or misses falls back to the KV baseline saved before the cache was turned on;
 * the subscription then resumes from that baseline's cursor, which the host catches up as on any cold start.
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

/** Loads expo through lazyNativeModules on first use, so nothing reaches it while the flag is off. */
export async function resolveConversationCacheNative(): Promise<ConversationCacheNative | null> {
  const { requireOptionalNativeModule } = await loadExpo();
  return requireOptionalNativeModule<ConversationCacheNative>(NATIVE_MODULE);
}

/** This build contains the native conversation cache (goat-pen-rs is linked). */
export async function conversationCacheInBuild(): Promise<boolean> {
  return (await resolveConversationCacheNative()) !== null;
}

/** One scope per thread: JSON keeps any environment or thread id apart. */
export function conversationCacheScope(environmentId: string, threadId: string): string {
  return JSON.stringify([environmentId, threadId]);
}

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

/** The KV thread persistence the cache stands in for. */
export interface FallbackThreadBaselines<B> {
  readonly loadBaseline: (environmentId: string, threadId: string) => B | null;
  readonly saveBaseline: (environmentId: string, threadId: string, baseline: B | null) => void;
}

export interface ConversationCacheThreadPersistenceOptions<B> {
  readonly native: ConversationCacheNative;
  readonly codec: ThreadBaselineCodec<B>;
  readonly fallback: FallbackThreadBaselines<B>;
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
  /** Writes every baseline a lifecycle refusal held back: on the return to "active" and on the background flush. */
  readonly flushPending: () => Promise<void>;
  readonly pendingCount: () => number;
  readonly clearAll: () => Promise<void>;
  readonly clearEnvironment: (environmentId: string) => Promise<void>;
}

interface PendingBaseline {
  readonly environmentId: string;
  readonly threadId: string;
  readonly seq: number;
  readonly text: string;
  readonly bytes: number;
}

export function createConversationCacheThreadPersistence<B extends { readonly cursor: { readonly seq: number } }>(
  options: ConversationCacheThreadPersistenceOptions<B>,
): ConversationCacheThreadPersistence<B> {
  const { native, codec, fallback, kv } = options;
  // Newest baseline per scope that is not known to be stored yet (being written, or refused for a lifecycle reason).
  const pending = new Map<string, PendingBaseline>();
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
  const forgetFallback = (scope: string) => {
    const ids = parseScope(scope);
    if (ids === null) return;
    try {
      fallback.saveBaseline(ids[0], ids[1], null);
    } catch (cause) {
      report("fallback", cause);
    }
  };
  /** Removes scopes from the cache, their pending writes and their KV copies (so a miss cannot bring one back). */
  const remove = (scopes: ReadonlyArray<string>): Promise<void> => {
    if (scopes.length === 0) return Promise.resolve();
    for (const scope of scopes) {
      pending.delete(scope);
      forgetFallback(scope);
    }
    return native.removeScopes(scopes).catch((cause: unknown) => report("remove", cause));
  };
  const dropFromIndex = (scope: string) => {
    const current = readIndex();
    const next = current.filter((entry) => entry.key !== scope);
    if (next.length !== current.length) writeIndex(next);
  };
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

  const submit = async (scope: string, retryNow: boolean): Promise<void> => {
    const entry = pending.get(scope);
    if (entry === undefined) return;
    let result: ConversationCacheSave;
    try {
      result = await native.saveBaseline(scope, entry.seq, entry.text, options.appState() !== "active");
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

  return {
    loadCursor: () => null,
    saveCursor: () => undefined,
    loadBaseline: async (environmentId, threadId) => {
      const scope = conversationCacheScope(environmentId, threadId);
      const held = pending.get(scope);
      if (held !== undefined) {
        const decoded = codec.decode(held.text, threadId);
        if (decoded !== null) return decoded;
      }
      let loaded: { readonly seq: number; readonly payload: string } | null = null;
      try {
        loaded = await native.loadBaseline(scope);
      } catch (cause) {
        report("load", cause);
      }
      if (loaded !== null) {
        const decoded = codec.decode(loaded.payload, threadId);
        if (decoded !== null && decoded.cursor.seq === loaded.seq) {
          touch(scope, threadId);
          return decoded;
        }
        // Unreadable (an older encoding): drop it rather than read it again.
        dropFromIndex(scope);
        void remove([scope]);
        return null;
      }
      try {
        return fallback.loadBaseline(environmentId, threadId);
      } catch {
        return null;
      }
    },
    saveBaseline: (environmentId, threadId, baseline) => {
      const scope = conversationCacheScope(environmentId, threadId);
      const encoded = baseline === null ? null : codec.encode(baseline);
      if (baseline === null || encoded === null) {
        // No cursor, or over the per-thread cap: the next open subscribes without a baseline, as on the KV path.
        dropFromIndex(scope);
        return remove([scope]);
      }
      pending.set(scope, {
        environmentId,
        threadId,
        seq: baseline.cursor.seq,
        text: encoded.text,
        bytes: encoded.bytes,
      });
      return submit(scope, true);
    },
    flushPending: async () => {
      await Promise.all([...pending.keys()].map((scope) => submit(scope, true)));
    },
    pendingCount: () => pending.size,
    clearAll: async () => {
      pending.clear();
      writeIndex([]);
      await native.clear();
    },
    clearEnvironment: async (environmentId) => {
      for (const [scope, entry] of pending) {
        if (entry.environmentId === environmentId) pending.delete(scope);
      }
      writeIndex(readIndex().filter((entry) => parseScope(entry.key)?.[0] !== environmentId));
      const stored = await native.listScopes();
      await native.removeScopes(stored.filter((scope) => parseScope(scope)?.[0] === environmentId));
    },
  };
}

/**
 * This launch's thread persistence: the cache only with mobile.conversationCache = "on" and the native module in the
 * build. With "off" the answer is the KV persistence, synchronously, and the native module is never looked up.
 */
export function selectThreadPersistence<P>(input: {
  readonly flag: () => "off" | "on";
  readonly resolveNative: () => Promise<ConversationCacheNative | null>;
  readonly kv: P;
  readonly create: (native: ConversationCacheNative) => P;
  readonly onError?: (cause: unknown) => void;
}): P | Promise<P> {
  if (input.flag() !== "on") return input.kv;
  return input.resolveNative().then(
    (native) => (native === null ? input.kv : input.create(native)),
    (cause: unknown) => {
      input.onError?.(cause);
      return input.kv;
    },
  );
}

let launchCache: Pick<ConversationCacheThreadPersistence<never>, "clearAll" | "clearEnvironment"> | null = null;

/** The cache this launch persists thread baselines in (runtime.ts, when mobile.conversationCache is "on"). */
export function setLaunchConversationCache(
  cache: Pick<ConversationCacheThreadPersistence<never>, "clearAll" | "clearEnvironment"> | null,
): void {
  launchCache = cache;
}

/**
 * Settings' "Clear cache": the cache in use clears the environment's scopes (or all of them). Without one this launch
 * ("off", or a build without the module), files an earlier "on" launch left are deleted whole, without opening SQLite.
 */
export async function clearConversationCache(
  scope: { readonly type: "all" } | { readonly type: "environment"; readonly environmentId: string },
  resolveNative: () => Promise<ConversationCacheNative | null> = resolveConversationCacheNative,
): Promise<void> {
  if (launchCache !== null) {
    await (scope.type === "all" ? launchCache.clearAll() : launchCache.clearEnvironment(scope.environmentId));
    return;
  }
  await (await resolveNative())?.clear();
}
