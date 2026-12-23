// Decoded timeline items outlive the timeline that decoded them. V1ThreadTimeline used to own its DecodeCache per
// component instance, so every remount (a bot switch, a chat tab, back to a thread) decoded all its loaded lines
// again with v1's schema, up to 1,500 lines in one urgent render. The cache now lives here: one per thread, held for
// the most recently viewed threads of a host client, so returning to one of them reuses its decoded rows.
//
// What keeps a shared cache correct: projectGoat2Lines reuses an entry only while the item's encoded form and source
// thread are unchanged (sameWireData), and drops every key its last projection did not keep (a reset, a trimmed page,
// a cleared thread). A thread that leaves the LRU loses its whole cache; a mounted timeline that still holds it keeps
// working on its own copy until it unmounts. Memory stays flat: at most MAX_CACHED_TIMELINES caches per client, each
// no larger than the items its thread's last projection showed. A hidden window or a machine low on memory drops them all.
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import { createDecodeCache, type DecodeCache } from "./projectThread.ts";

/** Recently viewed threads whose decoded items are kept, per host client: as many as keep their lines (CLOSED_THREADS_KEPT). */
export const MAX_CACHED_TIMELINES = 5;

// Per host client (its session): a closed client and its caches go together. Timelines rendered without a client
// (tests, previews) share one scope.
const NO_CLIENT = {};
let registries = new WeakMap<object, Map<string, DecodeCache>>();

// The caches go by reference: a mounted timeline keeps the one it holds, with its items.
registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  registries = new WeakMap();
});

/**
 * The decode cache of a thread, created on first use and marked most recently used. The least recently used thread
 * beyond MAX_CACHED_TIMELINES is evicted.
 */
export function timelineDecodeCache(client: object | null, threadId: string): DecodeCache {
  const scope = client ?? NO_CLIENT;
  let byThread = registries.get(scope);
  if (byThread === undefined) {
    byThread = new Map();
    registries.set(scope, byThread);
  }
  const hit = byThread.get(threadId);
  if (hit !== undefined) {
    // A Map keeps insertion order: delete and set moves the thread to the newest end.
    byThread.delete(threadId);
    byThread.set(threadId, hit);
    return hit;
  }
  const cache = createDecodeCache();
  byThread.set(threadId, cache);
  for (const oldest of byThread.keys()) {
    if (byThread.size <= MAX_CACHED_TIMELINES) break;
    byThread.delete(oldest);
  }
  return cache;
}
