// P14-6: composer drafts reach storage without synchronous I/O on the typing path.
//
// - Typing marks the drafts dirty and keeps one quiet-window timer (re-armed from the last edit, never cleared and set
//   per keystroke). Once the person paused for the debounce, the write runs in an idle callback (requestIdleCallback
//   with a bounded timeout; without it, in the timer itself). Discrete changes (a paste chip, a send, a clear) skip the
//   quiet window and ask for the next idle period. pagehide, beforeunload and visibilitychange(hidden) still write
//   synchronously, so closing or reloading the tab keeps the last keystroke.
// - A draft whose JSON is larger than COMPOSER_DRAFT_SPILL_MIN_BYTES (UTF-8) is written to IndexedDB
//   (composerDraftBlobs.ts, loaded with import()) and localStorage keeps a small reference: {"spill":{"bytes"},"updatedAt"}.
//   The reference is written only by an idle write, after the blob committed. A synchronous lifecycle write keeps every
//   draft it has inline (what the store did before P14-6), so a reload never depends on a blob that write cannot check;
//   a later idle write moves the big ones back to IndexedDB. Without IndexedDB, or after it refused a write, every draft
//   stays inline.
// - Loading reads the inline drafts synchronously and the spilled ones afterwards; a spilled draft is put back only if
//   the person has not typed into that draft meanwhile. Blobs no written reference names any more are deleted.
// - Each entry's JSON is computed once per entry object (entries are immutable), so a write re-serializes only the
//   drafts that changed.
// - Another tab writing the index (a storage event) may have deleted blobs this tab wrote: this tab then forgets which
//   blobs it trusts, so its next idle write puts its big drafts again and a lifecycle write keeps them inline.
import type { DraftBlobStore } from "./composerDraftBlobs.ts";
import type { ComposerDraftEntry } from "./composerDraftStore.ts";
import { utf8ByteLength } from "./largePaste.ts";

/** Drafts whose JSON is larger than this (UTF-8 bytes) live in IndexedDB; localStorage keeps a reference. */
export const COMPOSER_DRAFT_SPILL_MIN_BYTES = 16_384;
/** The longest a write after typing waits for an idle period. */
const IDLE_TIMEOUT_MS = 1_000;
/** The longest a write after a discrete change (paste chip, send, clear) waits for an idle period. */
const URGENT_IDLE_TIMEOUT_MS = 250;

type Drafts = Readonly<Record<string, ComposerDraftEntry>>;

export interface DraftPersistenceOptions {
  readonly storageKey: string;
  readonly debounceMs: number;
  readonly storage: () => Storage | null;
  /** The drafts to write now, pruned to the store's bounds. */
  readonly snapshot: () => Drafts;
  readonly sanitize: (raw: unknown) => ComposerDraftEntry | null;
  /** A spilled draft read back; false when the store already holds the person's newer text for that key. */
  readonly hydrate: (key: string, entry: ComposerDraftEntry) => boolean;
}

export interface DraftPersistence {
  /** The inline drafts in storage; spilled ones arrive later through hydrate. */
  load(): Record<string, ComposerDraftEntry>;
  /** The drafts changed: write them in the next idle period (urgent) or after the quiet window. */
  schedule(urgent: boolean): void;
  /** A discrete change that changed nothing: a pending write no longer waits for the quiet window. */
  expedite(): void;
  /** Writes a pending change now (lifecycle events, tests). */
  flush(): boolean;
  /** A change to this key: a spilled draft not read back yet is replaced. True when there was one. */
  supersede(key: string): boolean;
  /** Forgets every pending write and what storage holds (tests: a new page). */
  reset(): void;
}

interface EntryMeta {
  readonly json: string;
  readonly bytes: number;
}

interface SpillRef {
  readonly bytes: number;
  readonly updatedAt: number;
}

const entryMeta = new WeakMap<ComposerDraftEntry, EntryMeta>();

function metaOf(entry: ComposerDraftEntry): EntryMeta {
  let meta = entryMeta.get(entry);
  if (meta === undefined) {
    const json = JSON.stringify(entry);
    meta = { json, bytes: utf8ByteLength(json) };
    entryMeta.set(entry, meta);
  }
  return meta;
}

const spillJson = (ref: SpillRef): string => '{"spill":{"bytes":' + ref.bytes + '},"updatedAt":' + ref.updatedAt + "}";

function spillRefOf(raw: unknown): SpillRef | null {
  if (typeof raw !== "object" || raw === null) return null;
  const { spill, updatedAt } = raw as { spill?: unknown; updatedAt?: unknown };
  if (typeof spill !== "object" || spill === null) return null;
  const bytes = (spill as { bytes?: unknown }).bytes;
  if (typeof bytes !== "number" || !Number.isFinite(bytes)) return null;
  return { bytes, updatedAt: typeof updatedAt === "number" && Number.isFinite(updatedAt) ? updatedAt : 0 };
}

interface Written {
  readonly fragment: string;
  readonly updatedAt: number;
  readonly spilled: boolean;
}

export function createDraftPersistence(options: DraftPersistenceOptions): DraftPersistence {
  let dirty = false;
  let lastChangeAt = 0;
  let quietTimer: ReturnType<typeof setTimeout> | null = null;
  let idleHandle: number | null = null;
  let lifecycleBound = false;
  let storageEventsBound = false;
  let blobsUsable = typeof indexedDB !== "undefined";
  let blobs: Promise<DraftBlobStore | null> | null = null;
  /** Spilled references in storage whose draft was not read back yet. */
  const pending = new Map<string, SpillRef>();
  /** The entry each key's blob holds, as far as a committed write or a read says. */
  const committed = new Map<string, ComposerDraftEntry>();
  /** Keys that may have a blob (written, read back or listed). */
  const blobKeys = new Set<string>();
  /** Blob writes still in flight per key: the sweep leaves those keys alone. */
  const inflight = new Map<string, number>();
  /** What storage holds per key since the last successful write. */
  let written = new Map<string, Written>();
  /** The last write kept a draft over the spill line inline (a lifecycle write, or IndexedDB refused). */
  let wroteBigInline = false;
  /** Idle writes waiting on IndexedDB: their drafts are not in localStorage yet, so a lifecycle flush must still write. */
  let idleWritesInFlight = 0;
  /** Bumped by reset(): an idle write started before it finishes without touching the new state. */
  let generation = 0;

  const blobStore = (): Promise<DraftBlobStore | null> => {
    blobs ??= import("./composerDraftBlobs.ts").then((module) => module.openDraftBlobStore(), () => null);
    return blobs;
  };

  const cancelScheduled = (): void => {
    if (quietTimer !== null) clearTimeout(quietTimer);
    quietTimer = null;
    if (idleHandle !== null && typeof cancelIdleCallback === "function") cancelIdleCallback(idleHandle);
    idleHandle = null;
  };

  function writeIndex(mode: "idle" | "sync"): boolean {
    const storage = options.storage();
    if (!storage) return false;
    const next = new Map<string, Written>();
    let bigInline = false;
    let unspilled = false;
    for (const [key, entry] of Object.entries(options.snapshot())) {
      const meta = metaOf(entry);
      const kept = committed.get(key);
      const previous = written.get(key);
      if (meta.bytes <= COMPOSER_DRAFT_SPILL_MIN_BYTES || mode === "sync" || !blobsUsable) {
        bigInline ||= meta.bytes > COMPOSER_DRAFT_SPILL_MIN_BYTES;
        next.set(key, { fragment: meta.json, updatedAt: entry.updatedAt, spilled: false });
      } else if (kept === entry) {
        next.set(key, { fragment: spillJson({ bytes: meta.bytes, updatedAt: entry.updatedAt }), updatedAt: entry.updatedAt, spilled: true });
      } else {
        // This version's blob has not committed: the next idle write puts it. Meanwhile storage keeps the newest
        // version it can name: what it holds when that is at least as new as the blob, else the blob's version; when
        // it is unknown (first write, or another tab rewrote the index), the draft itself, inline.
        unspilled = true;
        if (previous !== undefined && (kept === undefined || previous.updatedAt >= kept.updatedAt)) {
          next.set(key, previous);
        } else if (kept !== undefined && previous !== undefined) {
          next.set(key, { fragment: spillJson({ bytes: metaOf(kept).bytes, updatedAt: kept.updatedAt }), updatedAt: kept.updatedAt, spilled: true });
        } else {
          bigInline = true;
          next.set(key, { fragment: meta.json, updatedAt: entry.updatedAt, spilled: false });
        }
      }
    }
    for (const [key, ref] of pending) {
      if (!next.has(key)) next.set(key, { fragment: spillJson(ref), updatedAt: ref.updatedAt, spilled: true });
    }
    try {
      if (next.size === 0) storage.removeItem(options.storageKey);
      else storage.setItem(options.storageKey, payloadOf(next));
      written = next;
      wroteBigInline = bigInline;
      // A draft whose newest version is not in IndexedDB yet gets another idle write, even when a lifecycle flush
      // already cleared the dirty flag.
      if (unspilled) schedule(false);
      return true;
    } catch {
      return writeQuotaFallback(storage, next);
    }
  }

  function payloadOf(fragments: ReadonlyMap<string, Written>): string {
    const parts: string[] = [];
    let spilled = blobKeys.size > 0;
    for (const [key, value] of fragments) {
      parts.push(JSON.stringify(key) + ":" + value.fragment);
      spilled ||= value.spilled;
    }
    return '{"version":1,' + (spilled ? '"blobs":1,' : "") + '"byKey":{' + parts.join(",") + "}}";
  }

  /**
   * QuotaExceededError: references to the blobs that hold exactly a current draft and the unread ones (a few bytes
   * each), plus the newest draft's text without pastes.
   */
  function writeQuotaFallback(storage: Storage, attempted: ReadonlyMap<string, Written>): boolean {
    const fallback = new Map<string, Written>();
    const drafts = Object.entries(options.snapshot());
    for (const [key, value] of attempted) if (value.spilled) fallback.set(key, value);
    for (const [key, entry] of drafts) {
      if (!fallback.has(key) && blobsUsable && committed.get(key) === entry) {
        fallback.set(key, { fragment: spillJson({ bytes: metaOf(entry).bytes, updatedAt: entry.updatedAt }), updatedAt: entry.updatedAt, spilled: true });
      }
    }
    const newest = drafts.sort((a, b) => b[1].updatedAt - a[1].updatedAt)[0];
    if (newest && !fallback.has(newest[0]) && newest[1].text.length > 0) {
      const entry = { text: newest[1].text, largePastes: [], updatedAt: newest[1].updatedAt };
      fallback.set(newest[0], { fragment: JSON.stringify(entry), updatedAt: entry.updatedAt, spilled: false });
    }
    try {
      storage.setItem(options.storageKey, payloadOf(fallback));
      written = fallback;
      return true;
    } catch {
      return false;
    }
  }

  async function sweep(): Promise<void> {
    let stale = [...blobKeys].filter((key) => !written.get(key)?.spilled && !pending.has(key) && !inflight.has(key));
    if (stale.length === 0) return;
    // Another tab may have written an index that names one of these since: keep what storage names now.
    const named = spilledKeysInStorage();
    stale = stale.filter((key) => !named.has(key));
    if (stale.length === 0) return;
    for (const key of stale) {
      blobKeys.delete(key);
      committed.delete(key);
    }
    const store = await blobStore();
    if (store !== null) await store.delete(stale);
  }

  function spilledKeysInStorage(): Set<string> {
    const named = new Set<string>();
    try {
      const raw = options.storage()?.getItem(options.storageKey);
      const byKey = raw ? (JSON.parse(raw) as { byKey?: unknown }).byKey : null;
      if (typeof byKey === "object" && byKey !== null) {
        for (const [key, value] of Object.entries(byKey)) if (spillRefOf(value) !== null) named.add(key);
      }
    } catch {
      // An unreadable index names nothing.
    }
    return named;
  }

  async function writeIdle(): Promise<void> {
    const started = generation;
    idleWritesInFlight += 1;
    try {
      await writeIdleNow(started);
    } finally {
      if (started === generation) idleWritesInFlight -= 1;
    }
  }

  async function writeIdleNow(started: number): Promise<void> {
    const toPut: Array<readonly [string, ComposerDraftEntry]> = [];
    if (blobsUsable) {
      for (const [key, entry] of Object.entries(options.snapshot())) {
        if (metaOf(entry).bytes > COMPOSER_DRAFT_SPILL_MIN_BYTES && committed.get(key) !== entry) toPut.push([key, entry]);
      }
    }
    if (toPut.length > 0) {
      const store = await blobStore();
      if (started !== generation) return;
      if (store === null) {
        blobsUsable = false;
      } else {
        for (const [key] of toPut) inflight.set(key, (inflight.get(key) ?? 0) + 1);
        const ok = await store.put(toPut.map(([key, entry]) => [key, metaOf(entry).json] as const));
        if (started !== generation) return;
        for (const [key, entry] of toPut) {
          const left = (inflight.get(key) ?? 1) - 1;
          if (left === 0) inflight.delete(key);
          else inflight.set(key, left);
          if (ok) {
            committed.set(key, entry);
            blobKeys.add(key);
          }
        }
        // A refused write (quota, a closed database) keeps every draft inline for the rest of this page.
        if (!ok) blobsUsable = false;
      }
    }
    writeIndex("idle");
    await sweep();
  }

  const runIdle = (): void => {
    idleHandle = null;
    if (!dirty) return;
    dirty = false;
    void writeIdle();
  };

  /** The write in the next idle period, or `withoutIdle` where the browser has no requestIdleCallback (Safari). */
  const requestIdle = (timeout: number, withoutIdle: () => void): void => {
    if (idleHandle !== null) return;
    if (typeof requestIdleCallback === "function") idleHandle = requestIdleCallback(runIdle, { timeout });
    else withoutIdle();
  };

  const onUrgentTimer = (): void => {
    quietTimer = null;
    runIdle();
  };

  const onQuiet = (): void => {
    quietTimer = null;
    if (!dirty) return;
    const quietFor = Date.now() - lastChangeAt;
    if (quietFor < options.debounceMs) {
      quietTimer = setTimeout(onQuiet, options.debounceMs - quietFor);
      return;
    }
    // Already in a timer task after the quiet window: without requestIdleCallback the write runs here.
    requestIdle(IDLE_TIMEOUT_MS, runIdle);
  };

  const bindLifecycle = (): void => {
    if (lifecycleBound || typeof window === "undefined" || typeof window.addEventListener !== "function") return;
    lifecycleBound = true;
    const flushNow = () => {
      flush();
    };
    window.addEventListener("beforeunload", flushNow);
    window.addEventListener("pagehide", flushNow);
    if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "hidden") flushNow();
      });
    }
  };

  const bindStorageEvents = (): void => {
    if (storageEventsBound || typeof window === "undefined" || typeof window.addEventListener !== "function") return;
    storageEventsBound = true;
    window.addEventListener("storage", (event) => {
      if (event.key !== options.storageKey && event.key !== null) return;
      committed.clear();
      written = new Map();
    });
  };

  function flush(): boolean {
    cancelScheduled();
    if (!dirty && idleWritesInFlight === 0) return true;
    dirty = false;
    const ok = writeIndex("sync");
    // A big draft this synchronous write kept inline moves back to IndexedDB in a later idle write.
    if (ok && blobsUsable && wroteBigInline) schedule(false);
    return ok;
  }

  function schedule(urgent: boolean): void {
    bindLifecycle();
    dirty = true;
    lastChangeAt = Date.now();
    if (urgent) {
      if (quietTimer !== null) clearTimeout(quietTimer);
      quietTimer = null;
      requestIdle(URGENT_IDLE_TIMEOUT_MS, () => {
        quietTimer = setTimeout(onUrgentTimer, 0);
      });
      return;
    }
    if (quietTimer !== null || idleHandle !== null) return;
    quietTimer = setTimeout(onQuiet, options.debounceMs);
  }

  async function hydrateSpilled(): Promise<void> {
    const store = await blobStore();
    if (store === null) {
      // Unreadable here: the references stay in storage for a page that can read them.
      blobsUsable = false;
      return;
    }
    const keys = [...pending.keys()];
    const found = keys.length > 0 ? await store.get(keys) : new Map<string, string>();
    let changed = false;
    for (const key of keys) {
      if (!pending.delete(key)) continue;
      const json = found.get(key);
      let entry: ComposerDraftEntry | null = null;
      try {
        entry = json === undefined ? null : options.sanitize(JSON.parse(json));
      } catch {
        entry = null;
      }
      if (entry !== null && options.hydrate(key, entry)) {
        committed.set(key, entry);
        blobKeys.add(key);
      } else {
        changed = true;
      }
    }
    for (const key of await store.keys()) blobKeys.add(key);
    if (changed) schedule(true);
    else await sweep();
  }

  return {
    load() {
      bindStorageEvents();
      const storage = options.storage();
      if (!storage) return {};
      let parsed: unknown;
      try {
        const raw = storage.getItem(options.storageKey);
        if (!raw) return {};
        parsed = JSON.parse(raw);
      } catch {
        return {};
      }
      if (typeof parsed !== "object" || parsed === null) return {};
      const map = (parsed as { byKey?: unknown }).byKey;
      if (typeof map !== "object" || map === null || Array.isArray(map)) return {};
      const drafts: Record<string, ComposerDraftEntry> = {};
      const loaded = new Map<string, Written>();
      for (const [key, value] of Object.entries(map as Record<string, unknown>)) {
        if (!key) continue;
        const ref = spillRefOf(value);
        if (ref !== null) {
          pending.set(key, ref);
          loaded.set(key, { fragment: spillJson(ref), updatedAt: ref.updatedAt, spilled: true });
          continue;
        }
        const entry = options.sanitize(value);
        if (entry === null) continue;
        drafts[key] = entry;
        loaded.set(key, { fragment: JSON.stringify(value), updatedAt: entry.updatedAt, spilled: false });
      }
      written = loaded;
      if (pending.size > 0 || (parsed as { blobs?: unknown }).blobs === 1) void hydrateSpilled();
      return drafts;
    },
    schedule,
    expedite() {
      if (dirty) schedule(true);
    },
    flush,
    supersede: (key) => pending.delete(key),
    reset() {
      cancelScheduled();
      generation += 1;
      idleWritesInFlight = 0;
      wroteBigInline = false;
      dirty = false;
      pending.clear();
      committed.clear();
      blobKeys.clear();
      inflight.clear();
      written = new Map();
      blobsUsable = typeof indexedDB !== "undefined";
      blobs = null;
    },
  };
}
