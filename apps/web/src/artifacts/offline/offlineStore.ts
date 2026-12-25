// The saved copies in IndexedDB. A put reads every entry, makes room and writes in one readwrite transaction, so two
// windows of the same browser never pass the cap together. Without IndexedDB, or when the browser refuses, every read
// answers nothing and every write is dropped: the cache is never needed for anything else to work.
import { copyBytes, evictionOrder, expired, OFFLINE_CAP_BYTES, planPut, type OfflineEntry, type OfflineMeta } from "./offlinePlan.ts";

/** hostedAuth.ts deletes this database by name when the person signs out, and keeps when under the same name. */
export const OFFLINE_DATABASE = "goat2-artifact-offline";
const ENTRIES = "entries";
const TEXTS = "texts";

let opening: Promise<IDBDatabase | null> | null = null;

function open(): Promise<IDBDatabase | null> {
  if (typeof indexedDB === "undefined") return Promise.resolve(null);
  opening ??= new Promise((resolve) => {
    const none = () => { opening = null; resolve(null); };
    let request: IDBOpenDBRequest;
    try { request = indexedDB.open(OFFLINE_DATABASE, 1); } catch { none(); return; }
    request.onupgradeneeded = () => {
      request.result.createObjectStore(ENTRIES, { keyPath: "key" });
      request.result.createObjectStore(TEXTS);
    };
    request.onsuccess = () => {
      const db = request.result;
      // A sign-out deletes the database: let go of it at once, or the delete would wait for this window.
      db.onversionchange = () => { db.close(); opening = null; };
      db.onclose = () => { opening = null; };
      resolve(db);
    };
    request.onerror = none;
    request.onblocked = none;
  });
  return opening;
}

type Outcome<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly quota: boolean };

/** Runs `work` in one transaction over both stores. `work` issues its requests from request callbacks only. */
async function transact<T>(mode: IDBTransactionMode, work: (entries: IDBObjectStore, texts: IDBObjectStore, done: (value: T) => void) => void): Promise<Outcome<T>> {
  const db = await open();
  if (!db) return { ok: false, quota: false };
  return new Promise((resolve) => {
    let tx: IDBTransaction;
    try { tx = db.transaction([ENTRIES, TEXTS], mode); } catch { opening = null; resolve({ ok: false, quota: false }); return; }
    let result: { readonly value: T } | null = null;
    const failed = () => resolve({ ok: false, quota: tx.error?.name === "QuotaExceededError" });
    tx.oncomplete = () => resolve(result ? { ok: true, value: result.value } : { ok: false, quota: false });
    tx.onabort = failed;
    tx.onerror = () => undefined;
    try { work(tx.objectStore(ENTRIES), tx.objectStore(TEXTS), (value) => { result = { value }; }); } catch { tx.abort(); }
  });
}

function allEntries(entries: IDBObjectStore, then: (all: readonly OfflineEntry[]) => void): void {
  const request = entries.getAll() as IDBRequest<OfflineEntry[]>;
  request.onsuccess = () => then(request.result);
}

const nextUse = (all: readonly OfflineEntry[]): number => all.reduce((most, entry) => Math.max(most, entry.use), 0) + 1;

/**
 * Saves a copy in place of the artifact's older one. `allowed` is asked again inside the transaction: a sign-out that
 * came while this write waited leaves nothing behind. Answers whether the copy is saved.
 */
export async function putCopy(meta: OfflineMeta, text: Uint8Array<ArrayBuffer>, nowMs: number, allowed: () => boolean, cap = OFFLINE_CAP_BYTES): Promise<boolean> {
  const bytes = copyBytes(meta, text.length);
  const attempt = () => transact<boolean>("readwrite", (entries, texts, done) => {
    allEntries(entries, (all) => {
      const held = all.find((entry) => entry.key === meta.key);
      const evicted = planPut(all, { key: meta.key, bytes }, nowMs, cap);
      if (!allowed() || evicted === null || (held && held.version > meta.version)) { done(false); return; }
      for (const key of evicted) { entries.delete(key); texts.delete(key); }
      entries.put({ ...meta, bytes, use: nextUse(all), checkedAtMs: nowMs } satisfies OfflineEntry);
      texts.put(text, meta.key);
      done(true);
    });
  });
  if (!allowed()) return false;
  let outcome = await attempt();
  // The browser gives this site less than the cap: keep the better half and try once more.
  if (!outcome.ok && outcome.quota && allowed()) {
    await dropLeastUsedHalf();
    if (allowed()) outcome = await attempt();
  }
  return outcome.ok && outcome.value;
}

async function dropLeastUsedHalf(): Promise<void> {
  await transact<null>("readwrite", (entries, texts, done) => {
    allEntries(entries, (all) => {
      const total = all.reduce((sum, entry) => sum + entry.bytes, 0);
      let freed = 0;
      for (const entry of [...all].sort(evictionOrder)) {
        if (freed * 2 >= total) break;
        freed += entry.bytes;
        entries.delete(entry.key);
        texts.delete(entry.key);
      }
      done(null);
    });
  });
}

/** One copy and its text's bytes; reading it counts as a use. */
export async function takeCopy(key: string, nowMs: number): Promise<{ readonly entry: OfflineEntry; readonly text: Uint8Array<ArrayBuffer> } | null> {
  const outcome = await transact<{ readonly entry: OfflineEntry; readonly text: Uint8Array<ArrayBuffer> } | null>("readwrite", (entries, texts, done) => {
    done(null);
    allEntries(entries, (all) => {
      const entry = all.find((one) => one.key === key);
      if (!entry) return;
      if (expired(entry, nowMs)) { entries.delete(key); texts.delete(key); return; }
      const request = texts.get(key) as IDBRequest<Uint8Array<ArrayBuffer> | undefined>;
      request.onsuccess = () => {
        // A copy without its text is no copy.
        if (!(request.result instanceof Uint8Array)) { entries.delete(key); return; }
        entries.put({ ...entry, use: nextUse(all) });
        done({ entry, text: request.result });
      };
    });
  });
  return outcome.ok ? outcome.value : null;
}

/** Every copy, last used first. Deletes the ones that expired. */
export async function listCopies(nowMs: number): Promise<readonly OfflineEntry[]> {
  const outcome = await transact<readonly OfflineEntry[]>("readwrite", (entries, texts, done) => {
    allEntries(entries, (all) => {
      for (const { key } of all.filter((entry) => expired(entry, nowMs))) { entries.delete(key); texts.delete(key); }
      done(all.filter((entry) => !expired(entry, nowMs)).sort((a, b) => -evictionOrder(a, b)));
    });
  });
  return outcome.ok ? outcome.value : [];
}

/** Drops the copy, or with `before` only a copy of an older version. */
export async function dropCopy(key: string, before?: number): Promise<void> {
  await transact<null>("readwrite", (entries, texts, done) => {
    const request = entries.get(key) as IDBRequest<OfflineEntry | undefined>;
    request.onsuccess = () => {
      done(null);
      if (request.result && before !== undefined && request.result.version >= before) return;
      entries.delete(key);
      texts.delete(key);
    };
  });
}

/** Its machine just said that this copy is still the latest version; `used` when a person is looking at it. */
export async function markChecked(key: string, nowMs: number, used = false): Promise<void> {
  await transact<null>("readwrite", (entries, _texts, done) => {
    allEntries(entries, (all) => {
      done(null);
      const entry = all.find((one) => one.key === key);
      if (entry) entries.put({ ...entry, checkedAtMs: nowMs, use: used ? nextUse(all) : entry.use });
    });
  });
}
