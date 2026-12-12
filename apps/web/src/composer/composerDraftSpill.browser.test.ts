// P14-6 pillar 1 in Chromium (real IndexedDB and requestIdleCallback): a draft over 16 KiB moves to IndexedDB and
// localStorage keeps a compact reference; a reload reads it back without overwriting newer typing; clearing it
// deletes its blob; a synchronous lifecycle write keeps an uncommitted big draft inline; without IndexedDB every draft
// stays inline.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  __resetComposerDraftStoreForTests,
  clearComposerDraft,
  COMPOSER_DRAFTS_STORAGE_KEY,
  getComposerDraft,
  setComposerDraftChips,
  setComposerDraftContextRecords,
  setComposerDraftText,
} from "./composerDraftStore.ts";
import { COMPOSER_DRAFT_SPILL_MIN_BYTES } from "./composerDraftPersistence.ts";

const DB = "goat2-composer-drafts";
let run = 0;
let key = "";

function stored(): { raw: string; byKey: Record<string, { text?: string; spill?: { bytes: number } }> } {
  const raw = window.localStorage.getItem(COMPOSER_DRAFTS_STORAGE_KEY) ?? '{"byKey":{}}';
  return { raw, byKey: (JSON.parse(raw) as { byKey: Record<string, { text?: string; spill?: { bytes: number } }> }).byKey };
}

async function blobKeys(): Promise<string[]> {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(DB);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  try {
    if (!db.objectStoreNames.contains("drafts")) return [];
    return await new Promise<string[]>((resolve) => {
      const request = db.transaction("drafts").objectStore("drafts").getAllKeys();
      request.onsuccess = () => resolve(request.result.map(String));
    });
  } finally {
    db.close();
  }
}

async function deleteBlob(name: string): Promise<void> {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(DB);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  try {
    await new Promise<void>((resolve) => {
      const tx = db.transaction("drafts", "readwrite");
      tx.objectStore("drafts").delete(name);
      tx.oncomplete = () => resolve();
    });
  } finally {
    db.close();
  }
}

/** Body text whose draft JSON is over the spill line. */
const bigText = (label: string) => (label + " ").repeat(Math.ceil((COMPOSER_DRAFT_SPILL_MIN_BYTES * 2.5) / (label.length + 1)));

beforeEach(() => {
  run += 1;
  key = "p14-6-spill-" + Date.now() + "-" + run;
  __resetComposerDraftStoreForTests({ clearStorage: true });
});

afterEach(() => {
  clearComposerDraft(key);
  __resetComposerDraftStoreForTests({ clearStorage: true });
  vi.unstubAllGlobals();
});

it("spills a 40 KiB draft to IndexedDB, keeps a compact localStorage reference and reads it back after a reload", async () => {
  const big = bigText("한국어 draft body");
  setComposerDraftText(key, big);
  setComposerDraftText(key + "-small", "a short one");
  await expect.poll(() => stored().byKey[key]?.spill?.bytes ?? 0, { timeout: 5_000 }).toBeGreaterThan(COMPOSER_DRAFT_SPILL_MIN_BYTES);
  const { raw, byKey } = stored();
  expect(byKey[key]?.text).toBeUndefined();
  expect(byKey[key + "-small"]?.text).toBe("a short one");
  expect(raw.length).toBeLessThan(1_024);
  expect(await blobKeys()).toContain(key);

  // A new page: the small draft is there at once, the spilled one arrives from IndexedDB.
  __resetComposerDraftStoreForTests();
  expect(getComposerDraft(key + "-small").text).toBe("a short one");
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  clearComposerDraft(key + "-small");
});

it("keeps text typed while the spilled draft is still being read back, and drops the stale blob", async () => {
  setComposerDraftText(key, bigText("older body"));
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  __resetComposerDraftStoreForTests();
  // Typed before IndexedDB answered.
  setComposerDraftText(key, "newer typing wins");
  await expect.poll(() => stored().byKey[key]?.text, { timeout: 5_000 }).toBe("newer typing wins");
  expect(getComposerDraft(key).text).toBe("newer typing wins");
  await expect.poll(async () => (await blobKeys()).includes(key), { timeout: 5_000 }).toBe(false);
});

it("deletes the blob when a spilled draft is cleared", async () => {
  setComposerDraftText(key, bigText("sent soon"));
  await expect.poll(async () => (await blobKeys()).includes(key), { timeout: 5_000 }).toBe(true);
  clearComposerDraft(key);
  await expect.poll(async () => (await blobKeys()).includes(key), { timeout: 5_000 }).toBe(false);
  expect(stored().byKey[key]).toBeUndefined();
});

it("keeps loading a spilled draft when the editor reports unchanged chips and records before it arrives", async () => {
  const big = bigText("mounted before it loaded");
  setComposerDraftText(key, big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  __resetComposerDraftStoreForTests();
  // The composer mounts on the empty draft and reports what it holds: no chips, no records.
  setComposerDraftChips(key, { pullRequestChips: [], skillChips: [] });
  setComposerDraftContextRecords(key, []);
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  expect(stored().byKey[key]?.spill).toBeDefined();
  expect(await blobKeys()).toContain(key);
});

it("deletes the blob when a spilled draft is cleared (cleared before it was read back)", async () => {
  setComposerDraftText(key, bigText("cleared early"));
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  __resetComposerDraftStoreForTests();
  clearComposerDraft(key);
  await expect.poll(async () => (await blobKeys()).includes(key), { timeout: 5_000 }).toBe(false);
  expect(getComposerDraft(key).text).toBe("");
  expect(stored().byKey[key]).toBeUndefined();
});

it("writes an uncommitted big draft inline on pagehide, then moves it to IndexedDB once the page goes on", async () => {
  const big = bigText("closing the tab");
  setComposerDraftText(key, big);
  window.dispatchEvent(new Event("pagehide"));
  expect(stored().byKey[key]?.text).toBe(big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  // Even with its blob committed, a lifecycle write keeps the draft inline: it never depends on a blob it cannot check.
  setComposerDraftText(key + "-tail", "small change");
  window.dispatchEvent(new Event("pagehide"));
  expect(stored().byKey[key]?.text).toBe(big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  clearComposerDraft(key + "-tail");
});

it("trusts none of its blobs after another tab rewrote the index, so it never writes a reference to a deleted blob", async () => {
  const big = bigText("two tabs");
  setComposerDraftText(key, big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  // Another tab wrote the index and swept this tab's blob.
  await deleteBlob(key);
  window.dispatchEvent(new StorageEvent("storage", { key: COMPOSER_DRAFTS_STORAGE_KEY }));
  // A change to another draft writes the index again; the big draft is unchanged.
  setComposerDraftText(key + "-other", "other draft");
  await expect.poll(() => stored().byKey[key + "-other"]?.text, { timeout: 5_000 }).toBe("other draft");
  await expect.poll(async () => (await blobKeys()).includes(key), { timeout: 5_000 }).toBe(true);
  expect(stored().byKey[key]?.spill).toBeDefined();
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  clearComposerDraft(key + "-other");
});

it("never lets a blob that committed late replace newer text another tab's index write left unnamed", async () => {
  const older = bigText("version B");
  const newer = bigText("version C");
  const put = IDBObjectStore.prototype.put;
  let raced = false;
  let olderAt = 0;
  let newerAt = 0;
  vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(function (this: IDBObjectStore, ...args: Parameters<IDBObjectStore["put"]>) {
    const request = put.apply(this, args);
    if (!raced) {
      raced = true;
      // While version B is on its way: the person types C, the tab is hidden (a synchronous write of C), and another
      // tab rewrites the index.
      setComposerDraftText(key, newer);
      newerAt = getComposerDraft(key).updatedAt;
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
      document.dispatchEvent(new Event("visibilitychange"));
      Reflect.deleteProperty(document, "visibilityState");
      window.dispatchEvent(new StorageEvent("storage", { key: COMPOSER_DRAFTS_STORAGE_KEY }));
    }
    return request;
  });
  // Every index write from here on, as this key's record.
  const records: Array<{ text?: string; spill?: { bytes: number }; updatedAt?: number }> = [];
  const setItem = window.localStorage.setItem.bind(window.localStorage);
  vi.spyOn(window.localStorage, "setItem").mockImplementation((name: string, value: string) => {
    if (name === COMPOSER_DRAFTS_STORAGE_KEY) records.push((JSON.parse(value) as { byKey: Record<string, (typeof records)[number]> }).byKey[key] ?? {});
    setItem(name, value);
  });
  setComposerDraftText(key, older);
  olderAt = getComposerDraft(key).updatedAt;
  await expect.poll(() => raced, { timeout: 5_000 }).toBe(true);
  await expect.poll(() => records.at(-1)?.spill !== undefined && records.at(-1)?.updatedAt === newerAt, { timeout: 5_000 }).toBe(true);
  vi.restoreAllMocks();
  expect(newerAt).toBeGreaterThan(olderAt);
  // Once C was written, no later index write named the older blob (a crash in between would have reloaded B).
  const firstNewer = records.findIndex((record) => record.text === newer);
  expect(firstNewer).toBeGreaterThanOrEqual(0);
  expect(records.slice(firstNewer).filter((record) => record.updatedAt === olderAt)).toEqual([]);
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(newer);
});

it("keeps every draft inline in localStorage when IndexedDB is unavailable", async () => {
  vi.stubGlobal("indexedDB", undefined);
  __resetComposerDraftStoreForTests({ clearStorage: true });
  const big = bigText("no idb");
  setComposerDraftText(key, big);
  await expect.poll(() => stored().byKey[key]?.text, { timeout: 5_000 }).toBe(big);
  __resetComposerDraftStoreForTests();
  expect(getComposerDraft(key).text).toBe(big);
});

it("still writes synchronously on pagehide while an idle write waits on IndexedDB", async () => {
  const big = bigText("closing while the blob is written");
  const put = IDBObjectStore.prototype.put;
  let closed = false;
  let storedAtClose: string | undefined;
  vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(function (this: IDBObjectStore, ...args: Parameters<IDBObjectStore["put"]>) {
    const request = put.apply(this, args);
    if (!closed) {
      closed = true;
      // The tab closes while the blob is on its way: nothing of this draft is in localStorage yet.
      window.dispatchEvent(new Event("pagehide"));
      storedAtClose = stored().byKey[key]?.text;
    }
    return request;
  });
  setComposerDraftText(key, big);
  await expect.poll(() => closed, { timeout: 5_000 }).toBe(true);
  expect(storedAtClose).toBe(big);
  // Once the blob committed, the idle write replaces the inline copy with a reference.
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  vi.restoreAllMocks();
});

it("falls back to inline when IndexedDB refuses to open", async () => {
  vi.spyOn(IDBFactory.prototype, "open").mockImplementation(() => {
    throw new DOMException("blocked", "SecurityError");
  });
  __resetComposerDraftStoreForTests({ clearStorage: true });
  const big = bigText("refused open");
  setComposerDraftText(key, big);
  await expect.poll(() => stored().byKey[key]?.text, { timeout: 5_000 }).toBe(big);
  vi.restoreAllMocks();
});
