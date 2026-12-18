// Full thread detail snapshots kept in memory to open threads fast: a bounded page read from SQLite per machine, and
// the persisted wire cursors read with them. Split from threads.ts, which re-exports these names.
import type {
  EnvironmentId,
  OrchestrationV2ThreadDetailSnapshot,
  ThreadId,
} from "@goat2/contracts";
import { createRuntimeCommand } from "@goat2/client-runtime/state/runtime";
import { Atom, type AtomRegistry } from "effect/reactivity";

import { defaultCoalescedCursorKvStore } from "../connection/cursor-persistence";
import {
  hydrateCachedThreadTailPage,
  type CachedThreadTailEntry,
  type CachedThreadTailPage,
} from "../connection/environment-cache-store";
import { connectionAtomRuntime } from "../connection/runtime";
import { scopedThreadKey } from "../lib/scopedEntities";
import type { HotShellKvStore } from "../persistence/hot-shell-store";
import { appAtomRegistry } from "./atom-registry";

/**
 * Loads a bounded L2 SQLite tail page (default LIMIT 50) of cached thread detail snapshots
 * for fast lazy cache hydration.
 */
export const loadCachedThreadTailPage = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:threads:load-cached-tail-page",
  execute: hydrateCachedThreadTailPage,
});

const GOAT2_THREAD_CURSOR_KEY_PREFIX = "goat2:thread-cursor:";
/**
 * Full thread detail snapshots kept in memory for opening threads fast. Each holds a whole conversation; 200 of them
 * held hundreds of MB on a phone paired to many machines.
 */
export const MAX_CACHED_THREAD_TAIL_ENTRIES = 16;

export interface PersistedThreadWireCursor {
  readonly epoch: string;
  readonly seq: number;
}

export interface CachedThreadBootstrapState {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly persistedCursor: PersistedThreadWireCursor | null;
  readonly cachedSnapshot: OrchestrationV2ThreadDetailSnapshot | null;
  readonly cachedUpdatedAt: number | null;
  readonly tailHydrated: boolean;
}

export const cachedThreadTailEntriesAtom = Atom.make<ReadonlyMap<string, CachedThreadTailEntry>>(
  new Map(),
).pipe(Atom.keepAlive, Atom.withLabel("mobile-cached-thread-tail-entries"));

const hydratedTailEnvironments = new Set<EnvironmentId>();
const inFlightTailHydrations = new Map<EnvironmentId, Promise<CachedThreadTailPage | null>>();

export function readPersistedThreadWireCursorSync(
  environmentId: EnvironmentId,
  threadId: ThreadId,
  kv: HotShellKvStore = defaultCoalescedCursorKvStore,
): PersistedThreadWireCursor | null {
  try {
    const raw = kv.getStringSync(`${GOAT2_THREAD_CURSOR_KEY_PREFIX}${environmentId}:${threadId}`);
    if (raw === null || raw.trim() === "") return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const record = parsed as Record<string, unknown>;
    if (
      typeof record.epoch !== "string" ||
      typeof record.seq !== "number" ||
      !Number.isFinite(record.seq)
    ) {
      return null;
    }
    return { epoch: record.epoch, seq: record.seq };
  } catch {
    return null;
  }
}

/**
 * Hydrates a single bounded L2 SQLite tail page for `environmentId`, deduplicated per
 * environment so opening multiple threads never spams SQLite.
 */
export function hydrateEnvironmentThreadTailCache(
  environmentId: EnvironmentId,
  options?: {
    readonly registry?: AtomRegistry.AtomRegistry;
    readonly limit?: number;
    readonly force?: boolean;
  },
): Promise<CachedThreadTailPage | null> {
  if (!options?.force && hydratedTailEnvironments.has(environmentId)) {
    return Promise.resolve(null);
  }
  const existing = !options?.force ? inFlightTailHydrations.get(environmentId) : undefined;
  if (existing !== undefined) {
    return existing;
  }

  const registry = options?.registry ?? appAtomRegistry;
  const limit = Math.min(options?.limit ?? MAX_CACHED_THREAD_TAIL_ENTRIES, MAX_CACHED_THREAD_TAIL_ENTRIES);
  const run = Promise.resolve()
    .then(() =>
      loadCachedThreadTailPage.run(registry, { environmentId, limit }),
    )
    .then((result) => {
      if (inFlightTailHydrations.get(environmentId) !== run || result._tag !== "Success") {
        return null;
      }
      hydratedTailEnvironments.add(environmentId);
      const page = result.value;
      if (page.entries.length > 0) {
        const next = new Map(registry.get(cachedThreadTailEntriesAtom));
        // The page is newest first; the map keeps the newest last, so the oldest go first when it is full.
        for (const entry of [...page.entries].reverse()) {
          const key = scopedThreadKey(entry.environmentId, entry.threadId);
          next.delete(key);
          next.set(key, entry);
        }
        while (next.size > MAX_CACHED_THREAD_TAIL_ENTRIES) {
          const oldest = next.keys().next().value;
          if (oldest === undefined) break;
          // A machine that lost kept snapshots reads its page again when one of its threads opens next.
          const evicted = next.get(oldest)?.environmentId;
          if (evicted !== undefined && evicted !== environmentId) hydratedTailEnvironments.delete(evicted);
          next.delete(oldest);
        }
        registry.set(cachedThreadTailEntriesAtom, next);
      }
      return page;
    })
    .catch(() => null)
    .finally(() => {
      if (inFlightTailHydrations.get(environmentId) === run) {
        inFlightTailHydrations.delete(environmentId);
      }
    });

  inFlightTailHydrations.set(environmentId, run);
  return run;
}

/**
 * Reads any synchronously persisted thread cursor and L2 tail-cached snapshot for a thread.
 */
export function getCachedThreadBootstrapState(
  environmentId: EnvironmentId,
  threadId: ThreadId,
  options?: {
    readonly registry?: Pick<AtomRegistry.AtomRegistry, "get">;
    readonly kv?: HotShellKvStore;
  },
): CachedThreadBootstrapState {
  const registry = options?.registry ?? appAtomRegistry;
  const kv = options?.kv ?? defaultCoalescedCursorKvStore;
  const tailEntry = registry
    .get(cachedThreadTailEntriesAtom)
    .get(scopedThreadKey(environmentId, threadId));
  return {
    environmentId,
    threadId,
    persistedCursor: readPersistedThreadWireCursorSync(environmentId, threadId, kv),
    cachedSnapshot: tailEntry?.snapshot ?? null,
    cachedUpdatedAt: tailEntry?.updatedAt ?? null,
    tailHydrated: hydratedTailEnvironments.has(environmentId),
  };
}

/** Forgets one machine's kept thread detail snapshots and its read page. */
export function clearCachedThreadTails(environmentId: EnvironmentId, registry: AtomRegistry.AtomRegistry): void {
  hydratedTailEnvironments.delete(environmentId);
  inFlightTailHydrations.delete(environmentId);
  registry.update(cachedThreadTailEntriesAtom, (entries) =>
    new Map([...entries].filter(([, entry]) => entry.environmentId !== environmentId)),
  );
}

/**
 * Drops the kept thread detail snapshots of every thread no screen shows now (its detail state has no listener),
 * for a memory warning. A machine that lost some reads its page again when one of its threads opens next.
 */
export function evictCachedThreadTails(
  registry: AtomRegistry.AtomRegistry,
  isActive: (entry: CachedThreadTailEntry) => boolean,
): number {
  const entries = registry.get(cachedThreadTailEntriesAtom);
  const kept = new Map<string, CachedThreadTailEntry>();
  for (const [key, entry] of entries) {
    if (isActive(entry)) kept.set(key, entry);
    else hydratedTailEnvironments.delete(entry.environmentId);
  }
  if (kept.size !== entries.size) registry.set(cachedThreadTailEntriesAtom, kept);
  return entries.size - kept.size;
}

export function resetCachedThreadTailHydrationForTests(
  registry: Pick<AtomRegistry.AtomRegistry, "set"> = appAtomRegistry,
): void {
  hydratedTailEnvironments.clear();
  inFlightTailHydrations.clear();
  registry.set(cachedThreadTailEntriesAtom, new Map());
}
