// P14-6: composer drafts reach storage without synchronous I/O on the typing path.
//
// - Typing marks the drafts dirty and keeps one quiet-window timer (re-armed from the last edit, never cleared and set
//   per keystroke). Once the person paused for the debounce, the write runs in an idle callback (requestIdleCallback
//   with a bounded timeout; without it, in the timer itself). Discrete changes (a paste chip, a send, a clear) skip the
//   quiet window and ask for the next idle period. pagehide, beforeunload and visibilitychange(hidden) still write
//   synchronously, so closing or reloading the tab keeps the last keystroke.
// - A draft whose JSON is larger than COMPOSER_DRAFT_SPILL_MIN_BYTES (UTF-8) is written to IndexedDB
//   (composerDraftBlobs.ts, loaded with import()) as a new blob per write, and localStorage keeps a reference naming
//   that blob: {"spill":{"id","bytes"},"updatedAt"}. A blob is never overwritten, so deleting an old one can never
//   take a newer one with it.
// - A reference is written only by an idle write, for a blob that committed. A synchronous lifecycle write keeps every
//   draft it has inline (what the store did before P14-6); a later idle write moves the big ones back. A draft whose
//   newest version has no committed blob keeps the newest version storage can name. Without IndexedDB, or after it
//   refused a write, every draft stays inline.
// - Loading reads the inline drafts synchronously and the spilled ones afterwards, checked against the index again (a
//   blob another tab replaced meanwhile is not put back), and never over text typed meanwhile.
// - Another tab's index write (its storage event, or an index in storage other than the one this page last wrote or
//   read, checked before every write) makes this page stop naming every blob it holds, its own included: that tab may
//   have read one back and will delete it once it stops naming it. References not read back yet follow the new index.
// - A blob is deleted only after this page has seen it unnamed (by itself and by the index in storage) for a grace
//   period counted from the first time it saw it so: OWN_BLOB_SWEEP_GRACE_MS for a blob it wrote,
//   FOREIGN_BLOB_SWEEP_GRACE_MS for another page's. An index write naming it again in between keeps it. Sweeps run
//   after idle writes, after loading and in the page's idle reclaim passes (lib/idleMemoryReclaim.ts): no timer.
// - Each entry's JSON is computed once per entry object (entries are immutable), so a write re-serializes only the
//   drafts that changed.
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import type { DraftBlobStore } from "./composerDraftBlobs.ts";
import type { ComposerDraftEntry } from "./composerDraftStore.ts";
import { utf8ByteLength } from "./largePaste.ts";

/** Drafts whose JSON is larger than this (UTF-8 bytes) live in IndexedDB; localStorage keeps a reference. */
export const COMPOSER_DRAFT_SPILL_MIN_BYTES = 16_384;
/** The longest a write after typing waits for an idle period. */
const IDLE_TIMEOUT_MS = 1_000;
/** The longest a write after a discrete change (paste chip, send, clear) waits for an idle period. */
const URGENT_IDLE_TIMEOUT_MS = 250;
/** A blob this page wrote and has seen unnamed this long is deleted (a page that read it back saw the newer index). */
const OWN_BLOB_SWEEP_GRACE_MS = 10_000;
/** A blob another page wrote and this page has seen unnamed this long is deleted (that page learnt of it by then). */
const FOREIGN_BLOB_SWEEP_GRACE_MS = 120_000;

type Drafts = Readonly<Record<string, ComposerDraftEntry>>;

export interface DraftPersistenceOptions {
  readonly storageKey: string;
  /** The IndexedDB database holding this index's spilled drafts (a sweep only looks at the blobs it lists). */
  readonly blobDatabase: string;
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
  readonly id: string;
  readonly bytes: number;
  readonly updatedAt: number;
}

/** What storage holds for one key: the fragment written, and the blob it names. */
interface Written {
  readonly fragment: string;
  readonly updatedAt: number;
  readonly ref: SpillRef | null;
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

const refWritten = (ref: SpillRef): Written => ({
  fragment: '{"spill":{"id":' + JSON.stringify(ref.id) + ',"bytes":' + ref.bytes + '},"updatedAt":' + ref.updatedAt + "}",
  updatedAt: ref.updatedAt,
  ref,
});

const inlineWritten = (entry: ComposerDraftEntry): Written => ({ fragment: metaOf(entry).json, updatedAt: entry.updatedAt, ref: null });

function spillRefOf(raw: unknown): SpillRef | null {
  if (typeof raw !== "object" || raw === null) return null;
  const { spill, updatedAt } = raw as { spill?: unknown; updatedAt?: unknown };
  if (typeof spill !== "object" || spill === null) return null;
  const { id, bytes } = spill as { id?: unknown; bytes?: unknown };
  if (typeof id !== "string" || id.length === 0 || typeof bytes !== "number" || !Number.isFinite(bytes)) return null;
  return { id, bytes, updatedAt: typeof updatedAt === "number" && Number.isFinite(updatedAt) ? updatedAt : 0 };
}

/** The records of a stored index by key (none when storage holds no index); null when it cannot be read. */
function parseIndex(raw: string | null | undefined): Map<string, unknown> | null {
  if (raw === undefined) return null;
  const records = new Map<string, unknown>();
  if (raw === null || raw === "") return records;
  try {
    const byKey = (JSON.parse(raw) as { byKey?: unknown }).byKey;
    if (typeof byKey === "object" && byKey !== null && !Array.isArray(byKey)) {
      for (const [key, value] of Object.entries(byKey)) records.set(key, value);
    }
  } catch {
    return null;
  }
  return records;
}

export function createDraftPersistence(options: DraftPersistenceOptions): DraftPersistence {
  const page = Math.random().toString(36).slice(2, 10);
  let blobSeq = 0;
  let dirty = false;
  /** Storage holds every draft complete (a lifecycle write, no change since): only moving big ones to blobs waits. */
  let storedComplete = false;
  let lastChangeAt = 0;
  let quietTimer: ReturnType<typeof setTimeout> | null = null;
  let idleHandle: number | null = null;
  let lifecycleBound = false;
  let pageEventsBound = false;
  let blobsUsable = typeof indexedDB !== "undefined";
  let blobs: Promise<DraftBlobStore | null> | null = null;
  /** Spilled references in storage whose draft was not read back yet. */
  const pending = new Map<string, SpillRef>();
  /** Per key, the newest entry a committed blob holds exactly, and that blob. */
  const committed = new Map<string, { readonly entry: ComposerDraftEntry; readonly ref: SpillRef }>();
  /** Committed blobs idle writes no longer name: another tab wrote the index after this page took them. */
  const untrusted = new Set<string>();
  /** Blobs this page wrote. */
  const mine = new Set<string>();
  /** Blobs this page knows of (wrote, read back or listed): the only ones its sweep looks at. */
  const known = new Set<string>();
  /** Blobs whose write has not committed yet. */
  const inflight = new Set<string>();
  /** When this page first saw a known blob unnamed, by itself and by the index in storage. */
  const unnamedSince = new Map<string, number>();
  /** What storage holds per key since the last successful write. */
  let written = new Map<string, Written>();
  /** The index this page last wrote or read: null when storage held none, undefined when unknown. */
  let lastPayload: string | null | undefined;
  /** Idle writes waiting on IndexedDB: their drafts are not in localStorage yet, so a lifecycle flush must still write. */
  let idleWritesInFlight = 0;
  /** Bumped by reset(): an idle write or read-back started before it finishes without touching the new state. */
  let generation = 0;
  let hydrating = false;
  let hydrateAgain = false;

  const blobStore = (): Promise<DraftBlobStore | null> => {
    blobs ??= import("./composerDraftBlobs.ts").then((module) => module.openDraftBlobStore(options.blobDatabase), () => null);
    return blobs;
  };

  const cancelScheduled = (): void => {
    if (quietTimer !== null) clearTimeout(quietTimer);
    quietTimer = null;
    if (idleHandle !== null && typeof cancelIdleCallback === "function") cancelIdleCallback(idleHandle);
    idleHandle = null;
  };

  /** The committed blob of a key that an idle write may name (no other tab wrote the index since this page took it). */
  const trustedCommitted = (key: string) => {
    const kept = committed.get(key);
    return kept !== undefined && !untrusted.has(kept.ref.id) ? kept : undefined;
  };

  /** The index in storage as stored; undefined when storage cannot be read. */
  function readStoredRaw(): string | null | undefined {
    try {
      const storage = options.storage();
      return storage === null ? undefined : storage.getItem(options.storageKey);
    } catch {
      return undefined;
    }
  }

  const readStoredIndex = (): Map<string, unknown> | null => parseIndex(readStoredRaw());

  /** Another tab wrote this index: stop naming the blobs held so far, and point unread references where it points. */
  function adopt(raw: string | null | undefined): void {
    lastPayload = raw;
    for (const kept of committed.values()) untrusted.add(kept.ref.id);
    written = new Map();
    const index = parseIndex(raw);
    if (index === null) return;
    let reread = false;
    for (const [key, ref] of [...pending]) {
      const current = index.get(key);
      const currentRef = spillRefOf(current);
      if (current === undefined) {
        // That tab dropped the draft (sent or cleared).
        pending.delete(key);
      } else if (currentRef === null) {
        // That tab wrote it inline: that is the draft now.
        pending.delete(key);
        applyRead(key, JSON.stringify(current), null);
      } else if (currentRef.id !== ref.id) {
        pending.set(key, currentRef);
        reread = true;
      }
    }
    if (reread) requestHydrate();
  }

  /** Before a write: an index in storage other than the one this page last wrote or read came from another tab. */
  function reconcile(): void {
    const raw = readStoredRaw();
    if (raw !== lastPayload) adopt(raw);
  }

  function writeIndex(mode: "idle" | "sync"): boolean {
    const storage = options.storage();
    if (!storage) return false;
    reconcile();
    const drafts = options.snapshot();
    const next = new Map<string, Written>();
    // A big draft whose newest version no reference names yet: another idle write puts it.
    let spillLater = false;
    for (const [key, entry] of Object.entries(drafts)) {
      const big = metaOf(entry).bytes > COMPOSER_DRAFT_SPILL_MIN_BYTES;
      const kept = trustedCommitted(key);
      const previous = written.get(key);
      if (!big || mode === "sync" || !blobsUsable) {
        next.set(key, inlineWritten(entry));
        spillLater ||= big && blobsUsable;
      } else if (kept?.entry === entry) {
        next.set(key, refWritten(kept.ref));
      } else {
        spillLater = true;
        // The newest version storage can name: what it holds when that is at least as new as the committed blob, else
        // the blob; unknown (the first write, or another tab rewrote the index): the draft itself, inline.
        if (previous !== undefined && (kept === undefined || previous.updatedAt >= kept.ref.updatedAt)) next.set(key, previous);
        else if (kept !== undefined && previous !== undefined) next.set(key, refWritten(kept.ref));
        else next.set(key, inlineWritten(entry));
      }
    }
    for (const [key, ref] of pending) if (!next.has(key)) next.set(key, refWritten(ref));
    // A draft that is gone (sent, cleared, pruned) no longer keeps its blob.
    for (const key of committed.keys()) if (!next.has(key)) committed.delete(key);
    let ok = true;
    try {
      if (next.size === 0) {
        storage.removeItem(options.storageKey);
        lastPayload = null;
      } else {
        const payload = payloadOf(next);
        storage.setItem(options.storageKey, payload);
        lastPayload = payload;
      }
      written = next;
    } catch {
      ok = writeQuotaFallback(storage, next, drafts);
    }
    if (ok && spillLater) {
      schedule(false);
      // A lifecycle write left every draft complete in storage: a second lifecycle event (pagehide after
      // visibilitychange) need not write the big ones again.
      storedComplete = mode === "sync";
    }
    return ok;
  }

  function payloadOf(fragments: ReadonlyMap<string, Written>): string {
    const parts: string[] = [];
    let named = known.size > 0;
    for (const [key, value] of fragments) {
      parts.push(JSON.stringify(key) + ":" + value.fragment);
      named ||= value.ref !== null;
    }
    return '{"version":1,' + (named ? '"blobs":1,' : "") + '"byKey":{' + parts.join(",") + "}}";
  }

  /**
   * QuotaExceededError: references (a few bytes each) for every draft a committed blob holds, even an older version or
   * one another page wrote (complete, pastes included, rather than lost; naming it keeps other pages from deleting
   * it), and the newest draft's text without pastes if no blob holds it.
   */
  function writeQuotaFallback(storage: Storage, attempted: ReadonlyMap<string, Written>, drafts: Drafts): boolean {
    const fallback = new Map<string, Written>();
    for (const [key, value] of attempted) if (value.ref !== null) fallback.set(key, value);
    for (const key of Object.keys(drafts)) {
      const kept = committed.get(key);
      if (!fallback.has(key) && kept !== undefined) fallback.set(key, refWritten(kept.ref));
    }
    const newest = Object.entries(drafts).sort((a, b) => b[1].updatedAt - a[1].updatedAt)[0];
    if (newest && !fallback.has(newest[0]) && newest[1].text.length > 0) {
      const entry = { text: newest[1].text, largePastes: [], updatedAt: newest[1].updatedAt };
      fallback.set(newest[0], { fragment: JSON.stringify(entry), updatedAt: entry.updatedAt, ref: null });
    }
    try {
      const payload = payloadOf(fallback);
      storage.setItem(options.storageKey, payload);
      lastPayload = payload;
      written = fallback;
      return true;
    } catch {
      return false;
    }
  }

  async function sweep(): Promise<void> {
    const started = generation;
    const named = new Set<string>(inflight);
    for (const value of written.values()) if (value.ref !== null) named.add(value.ref.id);
    for (const ref of pending.values()) named.add(ref.id);
    for (const kept of committed.values()) named.add(kept.ref.id);
    const unnamed = [...known].filter((id) => !named.has(id));
    for (const id of named) unnamedSince.delete(id);
    if (unnamed.length === 0) return;
    // Another tab may name one of these now: storage's index counts too (and nothing goes when it cannot be read).
    const index = readStoredIndex();
    if (index === null) return;
    for (const value of index.values()) {
      const ref = spillRefOf(value);
      if (ref === null) continue;
      named.add(ref.id);
      unnamedSince.delete(ref.id);
    }
    const now = Date.now();
    const stale: string[] = [];
    for (const id of unnamed) {
      if (named.has(id)) continue;
      const since = unnamedSince.get(id);
      if (since === undefined) unnamedSince.set(id, now);
      else if (now - since >= (mine.has(id) ? OWN_BLOB_SWEEP_GRACE_MS : FOREIGN_BLOB_SWEEP_GRACE_MS)) stale.push(id);
    }
    if (stale.length === 0) return;
    for (const id of stale) {
      known.delete(id);
      mine.delete(id);
      unnamedSince.delete(id);
    }
    const store = await blobStore();
    if (store !== null && started === generation) await store.delete(stale);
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
    reconcile();
    const toPut: Array<{ readonly key: string; readonly entry: ComposerDraftEntry; readonly ref: SpillRef }> = [];
    if (blobsUsable) {
      for (const [key, entry] of Object.entries(options.snapshot())) {
        const meta = metaOf(entry);
        if (meta.bytes <= COMPOSER_DRAFT_SPILL_MIN_BYTES || trustedCommitted(key)?.entry === entry) continue;
        blobSeq += 1;
        const id = key + "\u0000" + Date.now().toString(36) + "." + page + "." + blobSeq;
        toPut.push({ key, entry, ref: { id, bytes: meta.bytes, updatedAt: entry.updatedAt } });
      }
    }
    if (toPut.length > 0) {
      const store = await blobStore();
      if (started !== generation) return;
      if (store === null) {
        blobsUsable = false;
      } else {
        for (const { ref } of toPut) {
          inflight.add(ref.id);
          mine.add(ref.id);
          known.add(ref.id);
        }
        const ok = await store.put(toPut.map(({ entry, ref }) => [ref.id, metaOf(entry).json] as const));
        if (started !== generation) return;
        // An index another tab wrote meanwhile distrusts what this page held before; the blobs put now were never
        // named, so no tab can have read them back.
        reconcile();
        for (const { key, entry, ref } of toPut) {
          inflight.delete(ref.id);
          const kept = committed.get(key);
          if (ok && (kept === undefined || kept.ref.updatedAt <= ref.updatedAt)) committed.set(key, { entry, ref });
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

  const bindPageEvents = (): void => {
    if (pageEventsBound || typeof window === "undefined" || typeof window.addEventListener !== "function") return;
    pageEventsBound = true;
    window.addEventListener("storage", (event) => {
      if (event.key === options.storageKey || event.key === null) adopt(readStoredRaw());
    });
    // A blob past its grace also goes in an idle reclaim pass, so the last draft sent still loses its blob.
    registerIdleReclaimer(() => {
      if (known.size > 0) void sweep();
    });
  };

  function flush(): boolean {
    cancelScheduled();
    if ((!dirty || storedComplete) && idleWritesInFlight === 0) return true;
    dirty = false;
    return writeIndex("sync");
  }

  function schedule(urgent: boolean): void {
    bindLifecycle();
    dirty = true;
    storedComplete = false;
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

  /** Puts a read-back draft into the store unless the person typed into it; true when it was put back. */
  function applyRead(key: string, json: string | undefined, ref: SpillRef | null): boolean {
    let entry: ComposerDraftEntry | null = null;
    try {
      entry = json === undefined ? null : options.sanitize(JSON.parse(json));
    } catch {
      entry = null;
    }
    if (entry === null || !options.hydrate(key, entry)) return false;
    if (ref !== null) committed.set(key, { entry, ref });
    return true;
  }

  /** Reads the pending references back; one already running reads again once it is done. */
  function requestHydrate(): void {
    if (hydrating) {
      hydrateAgain = true;
      return;
    }
    hydrating = true;
    const started = generation;
    void hydrateSpilled(started).finally(() => {
      if (started !== generation) return;
      hydrating = false;
      if (!hydrateAgain) return;
      hydrateAgain = false;
      requestHydrate();
    });
  }

  async function hydrateSpilled(started: number): Promise<void> {
    const store = await blobStore();
    if (started !== generation) return;
    if (store === null) {
      // Unreadable here: the references stay in storage for a page that can read them.
      blobsUsable = false;
      return;
    }
    let changed = false;
    // A reference another tab replaced while a read was out is read again in another round; each round follows a
    // write by another tab.
    while (pending.size > 0) {
      const asked = [...pending];
      const found = await store.get(asked.map(([, ref]) => ref.id));
      if (started !== generation) return;
      // A read that did not complete says nothing: the references stay pending and named, for this page's next write
      // and for a later page.
      if (found === null) return;
      // Unreadable index: judge by the references this page loaded.
      const now = readStoredIndex();
      for (const [key, ref] of asked) {
        if (pending.get(key) !== ref) continue;
        known.add(ref.id);
        const current = now === null ? undefined : now.get(key);
        const currentRef = now === null ? ref : spillRefOf(current);
        if (currentRef !== null && currentRef.id !== ref.id) {
          // Another tab named a newer blob meanwhile: read that one instead.
          pending.set(key, currentRef);
          continue;
        }
        pending.delete(key);
        if (now !== null && current === undefined) {
          // Another tab dropped this draft meanwhile.
          changed = true;
        } else if (currentRef === null) {
          // Another tab wrote it inline meanwhile: that is the draft now.
          applyRead(key, JSON.stringify(current), null);
          changed = true;
        } else if (!applyRead(key, found.get(ref.id), ref)) {
          // A completed read without this blob (the reference names nothing), or the person typed over it.
          changed = true;
        }
      }
    }
    const ids = await store.keys();
    if (started !== generation) return;
    for (const id of ids) known.add(id);
    if (changed) schedule(true);
    else await sweep();
  }

  return {
    load() {
      bindPageEvents();
      const storage = options.storage();
      if (!storage) return {};
      let parsed: unknown;
      try {
        const raw = storage.getItem(options.storageKey);
        lastPayload = raw;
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
          loaded.set(key, refWritten(ref));
          continue;
        }
        const entry = options.sanitize(value);
        if (entry === null) continue;
        drafts[key] = entry;
        loaded.set(key, { fragment: JSON.stringify(value), updatedAt: entry.updatedAt, ref: null });
      }
      written = loaded;
      if (pending.size > 0 || (parsed as { blobs?: unknown }).blobs === 1) requestHydrate();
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
      dirty = false;
      storedComplete = false;
      hydrating = false;
      hydrateAgain = false;
      pending.clear();
      committed.clear();
      mine.clear();
      known.clear();
      inflight.clear();
      unnamedSince.clear();
      written = new Map();
      lastPayload = undefined;
      blobsUsable = typeof indexedDB !== "undefined";
      blobs = null;
      untrusted.clear();
    },
  };
}
