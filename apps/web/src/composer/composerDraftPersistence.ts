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
// - P15: windows on this storage (a desktop thread popout and the main window, two tabs) share one map of drafts. A
//   page owns only the drafts it changed since storage last held its version of them. Another window's index write
//   (its storage event, or an index in storage other than the one this page last wrote or read, checked before every
//   write) hands this page every other draft as that window left it (options.adopt): taken inline, its blob read back,
//   or dropped once sent. A write carries those records forward as they are and writes only the drafts this page owns.
//   It also stops naming the blobs this page held for them (the other window may delete one once it stops naming it).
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
  /** A spilled draft read back, for a key this page did not change since storage last held its version. */
  readonly hydrate: (key: string, entry: ComposerDraftEntry) => void;
  /**
   * Another window wrote the index: the drafts are now `stored` (what it holds, read back so far), except the keys in
   * `keep`, which stay as this page has them (its own changes not written yet, and drafts whose new blob is loading).
   */
  readonly adopt: (stored: ReadonlyMap<string, ComposerDraftEntry>, keep: ReadonlySet<string>) => void;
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
  /**
   * A change to this key in this page (`changed`), or a discrete clear that found nothing to change: a spilled draft
   * not read back yet is replaced, and a key that changed or had one is this page's own until a write holds it. A clear
   * that changed nothing claims nothing (P15: it must not delete a draft another window typed). True when there was one.
   */
  supersede(key: string, changed: boolean): boolean;
  /** This key's spilled draft is being read back: what the store holds for it says nothing yet. */
  loading(key: string): boolean;
  /** Storage names a spilled draft for this key that could not be read back. A later page may still read it. */
  unread(key: string): boolean;
  /** Runs `run` once this key's draft is read back or cannot be (at once when nothing is loading); returns a cancel. */
  whenLoaded(key: string, run: () => void): () => void;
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
/** Page-local order of draft versions (first seen), to order blobs without the wall clock. */
const entryOrder = new WeakMap<ComposerDraftEntry, number>();
let entryOrderSeq = 0;

function orderOf(entry: ComposerDraftEntry): number {
  let order = entryOrder.get(entry);
  if (order === undefined) {
    entryOrderSeq += 1;
    order = entryOrderSeq;
    entryOrder.set(entry, order);
  }
  return order;
}

/** A clock that never steps back, for grace periods. */
const monotonicNow = (): number => (typeof performance !== "undefined" ? performance.now() : Date.now());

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
  /** What waits for a draft to be read back, in order. */
  let loadWaiters: Array<{ readonly key: string; readonly run: () => void }> = [];
  /** Drafts this page changed since storage last held its version of them (P15: its own, never taken from others). */
  const unsaved = new Set<string>();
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
    blobs ??= import("./composerDraftBlobs.ts")
      .then((module) => module.openDraftBlobStore(options.blobDatabase), () => null)
      .then((store) => {
        // A failed open (blocked, refused) is tried again by the next caller.
        if (store === null) blobs = null;
        return store;
      });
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

  const dropCommitted = (key: string): void => {
    const kept = committed.get(key);
    if (kept === undefined) return;
    committed.delete(key);
    untrusted.delete(kept.ref.id);
  };

  const setCommitted = (key: string, entry: ComposerDraftEntry, ref: SpillRef): void => {
    dropCommitted(key);
    committed.set(key, { entry, ref });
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

  /**
   * Another window wrote this index: take every draft this page does not own as that window left it, point unread
   * references where it points, and stop naming the blobs held so far.
   */
  function adopt(raw: string | null | undefined): void {
    lastPayload = raw;
    for (const kept of committed.values()) untrusted.add(kept.ref.id);
    written = new Map();
    const index = parseIndex(raw);
    if (index === null) return;
    const local = options.snapshot();
    const stored = new Map<string, ComposerDraftEntry>();
    let reread = false;
    for (const [key, value] of index) {
      if (!key || unsaved.has(key)) continue;
      const ref = spillRefOf(value);
      if (ref !== null) {
        written.set(key, refWritten(ref));
        const kept = committed.get(key);
        if (kept?.ref.id === ref.id) {
          pending.delete(key);
          stored.set(key, kept.entry);
        } else if (pending.get(key)?.id !== ref.id) {
          pending.set(key, ref);
          reread = true;
        }
        continue;
      }
      pending.delete(key);
      const json = JSON.stringify(value);
      const same = local[key];
      const entry = same !== undefined && metaOf(same).json === json ? same : options.sanitize(value);
      if (entry === null) continue;
      stored.set(key, entry);
      written.set(key, { fragment: json, updatedAt: entry.updatedAt, ref: null });
    }
    // A draft the other window dropped (sent or cleared) is not read back.
    for (const key of [...pending.keys()]) if (!index.has(key)) pending.delete(key);
    options.adopt(stored, new Set([...unsaved, ...pending.keys()]));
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
    /** Drafts this page owns whose current version this write holds. */
    const savedNow = new Set<string>();
    // A big draft whose newest version no reference names yet: another idle write puts it.
    let spillLater = false;
    for (const [key, entry] of Object.entries(drafts)) {
      const big = metaOf(entry).bytes > COMPOSER_DRAFT_SPILL_MIN_BYTES;
      const kept = trustedCommitted(key);
      const previous = written.get(key);
      if (!unsaved.has(key) && previous !== undefined) {
        // Storage holds this version already (another window's, or this page's written before): carried as it is,
        // or, inline and big, under the blob that now holds it.
        const respilled = mode === "idle" && blobsUsable && previous.ref === null && kept?.entry === entry;
        next.set(key, respilled && kept !== undefined ? refWritten(kept.ref) : previous);
        spillLater ||= big && blobsUsable && previous.ref === null && !respilled;
        continue;
      }
      if (!big || mode === "sync" || !blobsUsable) {
        next.set(key, inlineWritten(entry));
        savedNow.add(key);
        spillLater ||= big && blobsUsable;
      } else if (kept?.entry === entry) {
        next.set(key, refWritten(kept.ref));
        savedNow.add(key);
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
    // A draft this page deleted (sent, cleared) is saved once the index no longer has it.
    for (const key of unsaved) if (drafts[key] === undefined && !next.has(key)) savedNow.add(key);
    // A draft that is gone (sent, cleared, pruned) no longer keeps its blob.
    for (const key of [...committed.keys()]) if (!next.has(key)) dropCommitted(key);
    let ok = true;
    let full = false;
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
      full = true;
    } catch {
      ok = writeQuotaFallback(storage, next, drafts);
    }
    if (full) for (const key of savedNow) unsaved.delete(key);
    // A blob that neither the index names any more nor holds the current version is no longer this page's to name
    // (another window may delete it once its grace passed): only its sweep keeps track of it.
    if (full) {
      for (const [key, kept] of [...committed]) {
        if (next.get(key)?.ref?.id !== kept.ref.id && kept.entry !== drafts[key]) dropCommitted(key);
      }
    }
    if (ok && spillLater) schedule(false);
    // Not everything this page owns was written: the next change or lifecycle event tries again (no retry loop here).
    if (!full) dirty = true;
    // A lifecycle write left every draft complete in storage: a second lifecycle event with no change since (pagehide
    // after visibilitychange) need not write the big ones again.
    storedComplete = full && mode === "sync";
    return mode === "sync" ? full : ok;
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
   * QuotaExceededError: the references of the attempted index (a few bytes each), and for each other draft the blob
   * this page wrote or read for it, if no other window wrote the index since: its current version, or an older
   * complete one when the current one is big (a small one never brings back text the person replaced). Then, for the
   * newest draft, the largest that fits of: the draft whole, its last complete blob (big drafts only), its text without
   * pastes, nothing. Drafts this page owns that were not written whole stay its own.
   */
  function writeQuotaFallback(storage: Storage, attempted: ReadonlyMap<string, Written>, drafts: Drafts): boolean {
    const before = written;
    const newest = Object.entries(drafts).sort((a, b) => b[1].updatedAt - a[1].updatedAt)[0];
    const isBig = (entry: ComposerDraftEntry) => metaOf(entry).bytes > COMPOSER_DRAFT_SPILL_MIN_BYTES;
    // An older version never stands in for a draft addressed to another bot since: its text would go to the wrong one.
    const canStandIn = (kept: ComposerDraftEntry | null | undefined, entry: ComposerDraftEntry) =>
      kept === entry || (isBig(entry) && kept?.botTarget?.botId === entry.botTarget?.botId);
    const refs = new Map<string, Written>();
    for (const [key, value] of attempted) if (value.ref !== null) refs.set(key, value);
    for (const [key, entry] of Object.entries(drafts)) {
      const kept = trustedCommitted(key);
      if (refs.has(key) || key === newest?.[0] || kept === undefined || !canStandIn(kept.entry, entry)) continue;
      refs.set(key, refWritten(kept.ref));
    }
    const tries: Array<ReadonlyMap<string, Written>> = [];
    if (newest !== undefined && !refs.has(newest[0])) {
      const [key, entry] = newest;
      tries.push(new Map(refs).set(key, inlineWritten(entry)));
      const kept = trustedCommitted(key);
      if (kept !== undefined && canStandIn(kept.entry, entry)) tries.push(new Map(refs).set(key, refWritten(kept.ref)));
      if (entry.largePastes.length > 0 && entry.text.length > 0) {
        const stripped = JSON.stringify({ text: entry.text, largePastes: [], ...(entry.botTarget ? { botTarget: entry.botTarget } : {}), ...(entry.quotedMessage ? { quotedMessage: entry.quotedMessage } : {}), updatedAt: entry.updatedAt });
        tries.push(new Map(refs).set(key, { fragment: stripped, updatedAt: entry.updatedAt, ref: null }));
      }
    }
    tries.push(refs);
    for (const fallback of tries) {
      const payload = payloadOf(fallback);
      try {
        storage.setItem(options.storageKey, payload);
      } catch {
        // Still over the quota: the next, smaller index.
        continue;
      }
      lastPayload = payload;
      written = new Map(fallback);
      // Only drafts written whole are saved. The rest, and drafts whose whole stored version this index left out, are
      // this page's own until a full write stores them again (another window's write cannot drop them meanwhile).
      for (const key of new Set([...unsaved, ...Object.keys(drafts)])) {
        const entry = drafts[key];
        const value = fallback.get(key);
        if (entry === undefined) {
          if (value === undefined) unsaved.delete(key);
          continue;
        }
        const whole = value !== undefined && (holds(key, value, entry) || (!unsaved.has(key) && value === before.get(key)));
        if (whole) unsaved.delete(key);
        else unsaved.add(key);
      }
      return true;
    }
    return false;
  }

  /** Whether a written record holds this version of the draft whole. */
  function holds(key: string, value: Written, entry: ComposerDraftEntry): boolean {
    if (value.ref === null) return value.fragment === metaOf(entry).json;
    const kept = committed.get(key);
    return kept !== undefined && kept.entry === entry && kept.ref.id === value.ref.id;
  }

  /** The blobs this page names or may name: writes in flight, what storage holds per it, unread and trusted blobs. */
  function namedHere(): Set<string> {
    const named = new Set<string>(inflight);
    for (const value of written.values()) if (value.ref !== null) named.add(value.ref.id);
    for (const ref of pending.values()) named.add(ref.id);
    for (const kept of committed.values()) if (!untrusted.has(kept.ref.id)) named.add(kept.ref.id);
    return named;
  }

  /** The blobs the index in storage names now; null when it cannot be read. */
  function namedInStorage(): Set<string> | null {
    const index = readStoredIndex();
    if (index === null) return null;
    const named = new Set<string>();
    for (const value of index.values()) {
      const ref = spillRefOf(value);
      if (ref !== null) named.add(ref.id);
    }
    return named;
  }

  async function sweep(): Promise<void> {
    const started = generation;
    const named = namedHere();
    for (const id of named) unnamedSince.delete(id);
    const unnamed = [...known].filter((id) => !named.has(id));
    if (unnamed.length === 0) return;
    // Another window may name one of these now: storage's index counts too (nothing goes when it cannot be read).
    const stored = namedInStorage();
    if (stored === null) return;
    const now = monotonicNow();
    const stale: string[] = [];
    for (const id of unnamed) {
      if (stored.has(id)) {
        unnamedSince.delete(id);
        continue;
      }
      const since = unnamedSince.get(id);
      if (since === undefined) unnamedSince.set(id, now);
      else if (now - since >= (mine.has(id) ? OWN_BLOB_SWEEP_GRACE_MS : FOREIGN_BLOB_SWEEP_GRACE_MS)) stale.push(id);
    }
    if (stale.length === 0) return;
    const store = await blobStore();
    if (store === null || started !== generation) return;
    // Named again while the store opened (a write here or in another window): kept.
    const storedNow = namedInStorage();
    if (storedNow === null) return;
    const namedNow = namedHere();
    const gone = stale.filter((id) => !storedNow.has(id) && !namedNow.has(id));
    if (gone.length === 0) return;
    for (const id of gone) {
      known.delete(id);
      mine.delete(id);
      unnamedSince.delete(id);
      untrusted.delete(id);
    }
    for (const [key, kept] of [...committed]) if (gone.includes(kept.ref.id)) committed.delete(key);
    await store.delete(gone);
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
    const toPut: Array<{ readonly key: string; readonly entry: ComposerDraftEntry; readonly ref: SpillRef; readonly order: number }> = [];
    if (blobsUsable) {
      for (const [key, entry] of Object.entries(options.snapshot())) {
        const meta = metaOf(entry);
        if (meta.bytes <= COMPOSER_DRAFT_SPILL_MIN_BYTES || trustedCommitted(key)?.entry === entry) continue;
        // A draft this page does not own whose stored record names a blob already stays as it is.
        const record = written.get(key);
        if (!unsaved.has(key) && record !== undefined && record.ref !== null) continue;
        blobSeq += 1;
        const id = key + "\u0000" + Date.now().toString(36) + "." + page + "." + blobSeq;
        toPut.push({ key, entry, ref: { id, bytes: meta.bytes, updatedAt: entry.updatedAt }, order: orderOf(entry) });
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
        for (const { key, entry, ref, order } of toPut) {
          inflight.delete(ref.id);
          const kept = committed.get(key);
          // Ordered by when this page first saw each version, not by the wall clock (which may step back).
          if (ok && (kept === undefined || orderOf(kept.entry) <= order)) setCommitted(key, entry, ref);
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
      if (event.key !== options.storageKey && event.key !== null) return;
      if (event.storageArea !== null && event.storageArea !== options.storage()) return;
      adopt(readStoredRaw());
    });
    // A blob past its grace also goes in an idle reclaim pass, so the last draft sent still loses its blob.
    registerIdleReclaimer(() => {
      if (known.size > 0) void sweep();
    });
  };

  function flush(): boolean {
    // Nothing changed since a lifecycle write left every draft in storage: a later idle write still moves big ones.
    if (storedComplete) return true;
    cancelScheduled();
    if (!dirty && idleWritesInFlight === 0) return true;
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

  /** Puts a read-back draft into the store unless this page changed it since; true when it was put back. */
  function applyRead(key: string, json: string | undefined, ref: SpillRef | null): boolean {
    let entry: ComposerDraftEntry | null = null;
    try {
      entry = json === undefined ? null : options.sanitize(JSON.parse(json));
    } catch {
      entry = null;
    }
    if (entry === null || unsaved.has(key)) return false;
    options.hydrate(key, entry);
    orderOf(entry);
    if (ref !== null) setCommitted(key, entry, ref);
    return true;
  }

  /** Until its waiters ran, so nobody reads the draft between its arrival and what waits to join it. */
  function loading(key: string): boolean {
    return hydrating && (pending.has(key) || loadWaiters.some((waiter) => waiter.key === key));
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
      if (hydrateAgain) {
        hydrateAgain = false;
        requestHydrate();
        return;
      }
      const waiters = loadWaiters;
      loadWaiters = [];
      for (const waiter of waiters) waiter.run();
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
      const local = options.snapshot();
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
          // A completed read without this blob (the reference names nothing), or this page changed the draft meanwhile:
          // a copy this page holds is the draft now, and its next write stores it instead of the dead reference.
          if (local[key] !== undefined) unsaved.add(key);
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
    supersede(key, changed) {
      const had = pending.delete(key);
      if (changed || had) unsaved.add(key);
      return had;
    },
    loading,
    unread: (key) => pending.has(key) && !loading(key),
    whenLoaded(key, run) {
      if (!loading(key)) {
        run();
        return () => {};
      }
      const waiter = { key, run };
      loadWaiters.push(waiter);
      return () => { loadWaiters = loadWaiters.filter((other) => other !== waiter); };
    },
    reset() {
      cancelScheduled();
      generation += 1;
      idleWritesInFlight = 0;
      dirty = false;
      storedComplete = false;
      hydrating = false;
      hydrateAgain = false;
      loadWaiters = [];
      pending.clear();
      unsaved.clear();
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
