// P14-6 pillar 1 in Chromium (real IndexedDB and requestIdleCallback): a draft over 16 KiB moves to IndexedDB and
// localStorage keeps a compact reference; a reload reads it back without overwriting newer typing; clearing it
// deletes its blob once its grace passed; a synchronous lifecycle write keeps an uncommitted big draft inline; without
// IndexedDB every draft stays inline.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import {
  __resetComposerDraftStoreForTests,
  clearComposerDraft,
  COMPOSER_DRAFTS_STORAGE_KEY,
  getComposerDraft,
  setComposerDraft,
  setComposerDraftBotTarget,
  setComposerDraftChips,
  setComposerDraftContextRecords,
  setComposerDraftText,
} from "./composerDraftStore.ts";
import { COMPOSER_DRAFT_SPILL_MIN_BYTES } from "./composerDraftPersistence.ts";

const DB = "goat2-composer-drafts";
let run = 0;
let key = "";

type StoredRecord = { text?: string; spill?: { bytes: number; id: string }; updatedAt?: number };

function stored(): { raw: string; byKey: Record<string, StoredRecord> } {
  const raw = window.localStorage.getItem(COMPOSER_DRAFTS_STORAGE_KEY) ?? '{"byKey":{}}';
  return { raw, byKey: (JSON.parse(raw) as { byKey: Record<string, StoredRecord> }).byKey };
}

/** A write whose sweep runs at this page's clock (a discrete change: no quiet window to wait out on a frozen clock). */
async function writeAnotherDraft(label: string): Promise<void> {
  setComposerDraft(key + "-tick", { text: label });
  await expect.poll(() => stored().byKey[key + "-tick"]?.text, { timeout: 5_000 }).toBe(label);
}

/**
 * Blobs no index names go once this page has seen them unnamed for their grace: a write now (its sweep notes them),
 * then one three minutes on by this page's monotonic clock.
 */
async function sweepAgedBlobs(): Promise<void> {
  await writeAnotherDraft("noted " + run);
  const realNow = performance.now.bind(performance);
  const clock = vi.spyOn(performance, "now").mockImplementation(() => realNow() + 180_000);
  try {
    await writeAnotherDraft("aged " + run);
  } finally {
    clock.mockRestore();
  }
  clearComposerDraft(key + "-tick");
}

/** The blobs IndexedDB holds for a draft key (each write is its own blob, `<key>\u0000<stamp>`). */
async function blobsOf(draftKey: string): Promise<string[]> {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(DB);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  try {
    if (!db.objectStoreNames.contains("drafts")) return [];
    const ids = await new Promise<string[]>((resolve) => {
      const request = db.transaction("drafts").objectStore("drafts").getAllKeys();
      request.onsuccess = () => resolve(request.result.map(String));
    });
    return ids.filter((id) => id.startsWith(draftKey + "\u0000"));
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
  expect(await blobsOf(key)).toHaveLength(1);

  // A new page: the small draft is there at once, the spilled one arrives from IndexedDB.
  __resetComposerDraftStoreForTests();
  expect(getComposerDraft(key + "-small").text).toBe("a short one");
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  clearComposerDraft(key + "-small");
});

it("keeps text typed while the spilled draft is still being read back, and drops the stale blob once no page can name it", async () => {
  setComposerDraftText(key, bigText("older body"));
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  __resetComposerDraftStoreForTests();
  // Typed before IndexedDB answered.
  setComposerDraftText(key, "newer typing wins");
  await expect.poll(() => stored().byKey[key]?.text, { timeout: 5_000 }).toBe("newer typing wins");
  expect(getComposerDraft(key).text).toBe("newer typing wins");
  // The last page's blob is not named any more; another page could still hold it, so it goes once it is old enough.
  expect(await blobsOf(key)).toHaveLength(1);
  await sweepAgedBlobs();
  await expect.poll(async () => (await blobsOf(key)).length > 0, { timeout: 5_000 }).toBe(false);
});

it("deletes the blob of a cleared draft once its grace passed", async () => {
  setComposerDraftText(key, bigText("sent soon"));
  await expect.poll(async () => (await blobsOf(key)).length > 0, { timeout: 5_000 }).toBe(true);
  clearComposerDraft(key);
  await expect.poll(() => stored().byKey[key], { timeout: 5_000 }).toBeUndefined();
  // A page that read it back may still name it in a write this page has not seen yet: it stays for its grace.
  expect(await blobsOf(key)).toHaveLength(1);
  await sweepAgedBlobs();
  await expect.poll(async () => (await blobsOf(key)).length > 0, { timeout: 5_000 }).toBe(false);
});

it("deletes a cleared draft's blob in an idle reclaim pass once its grace passed, with no further write", async () => {
  setComposerDraftText(key, bigText("sent, then the person left"));
  await expect.poll(async () => (await blobsOf(key)).length > 0, { timeout: 5_000 }).toBe(true);
  clearComposerDraft(key);
  await expect.poll(() => stored().byKey[key], { timeout: 5_000 }).toBeUndefined();
  expect(await blobsOf(key)).toHaveLength(1);
  // Fifteen seconds on, the window loses focus: the page's reclaim pass sweeps.
  const realNow = performance.now.bind(performance);
  const clock = vi.spyOn(performance, "now").mockImplementation(() => realNow() + 15_000);
  vi.stubGlobal("requestIdleCallback", (pass: IdleRequestCallback) => {
    queueMicrotask(() => pass({ didTimeout: false, timeRemaining: () => 50 }));
    return 1;
  });
  try {
    noteIdleReclaimCandidate("window-blur");
    await expect.poll(async () => (await blobsOf(key)).length > 0, { timeout: 5_000 }).toBe(false);
  } finally {
    clock.mockRestore();
  }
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
  expect(await blobsOf(key)).toHaveLength(1);
});

it("deletes the blob when a spilled draft is cleared (cleared before it was read back)", async () => {
  setComposerDraftText(key, bigText("cleared early"));
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  __resetComposerDraftStoreForTests();
  clearComposerDraft(key);
  expect(getComposerDraft(key).text).toBe("");
  await expect.poll(() => stored().byKey[key], { timeout: 5_000 }).toBeUndefined();
  await sweepAgedBlobs();
  await expect.poll(async () => (await blobsOf(key)).length > 0, { timeout: 5_000 }).toBe(false);
  // The cleared draft never comes back on a later page.
  __resetComposerDraftStoreForTests();
  await new Promise<void>((resolve) => requestIdleCallback(() => resolve(), { timeout: 1_000 }));
  expect(getComposerDraft(key).text).toBe("");
});

it("writes an uncommitted big draft inline on pagehide, then moves it to IndexedDB once the page goes on", async () => {
  const big = bigText("closing the tab");
  setComposerDraftText(key, big);
  window.dispatchEvent(new Event("pagehide"));
  expect(stored().byKey[key]?.text).toBe(big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  // Read back and unchanged, the draft keeps the reference storage holds: a lifecycle write carries it as it is.
  setComposerDraftText(key + "-tail", "small change");
  window.dispatchEvent(new Event("pagehide"));
  expect(stored().byKey[key + "-tail"]?.text).toBe("small change");
  expect(stored().byKey[key]?.spill).toBeDefined();
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  clearComposerDraft(key + "-tail");
});

it("after another window rewrote the index, keeps the reference storage holds for a draft this window did not change", async () => {
  const big = bigText("two windows");
  setComposerDraftText(key, big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  // A new page reads the draft back from the blob the last one wrote.
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  const readBack = stored().byKey[key]?.spill?.id;
  // Another window wrote the index; then a change to another draft writes the index again.
  window.dispatchEvent(new StorageEvent("storage", { key: COMPOSER_DRAFTS_STORAGE_KEY }));
  setComposerDraftText(key + "-other", "other draft");
  await expect.poll(() => stored().byKey[key + "-other"]?.text, { timeout: 5_000 }).toBe("other draft");
  // No copy under a blob of this window's own: the record is carried as it is.
  expect(stored().byKey[key]?.spill?.id).toBe(readBack);
  expect(await blobsOf(key)).toEqual([readBack]);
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
  const records: StoredRecord[] = [];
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

it("reads the blob the index names now when another tab replaced it during the read-back", async () => {
  const older = bigText("read back this?");
  const newer = bigText("no, this one");
  setComposerDraftText(key, older);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  // Another tab put a newer version under its own blob.
  const otherId = key + "\u0000" + (Date.now() + 1).toString(36) + ".other.1";
  const newerEntry = { text: newer, largePastes: [], updatedAt: Date.now() + 1 };
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(DB);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  await new Promise<void>((resolve) => {
    const tx = db.transaction("drafts", "readwrite");
    tx.objectStore("drafts").put(JSON.stringify(newerEntry), otherId);
    tx.oncomplete = () => resolve();
  });
  db.close();
  // A new page loads the index naming the old blob; the other tab's index write lands while it reads.
  __resetComposerDraftStoreForTests();
  const index = JSON.parse(window.localStorage.getItem(COMPOSER_DRAFTS_STORAGE_KEY) ?? "{}") as { byKey: Record<string, StoredRecord> };
  index.byKey[key] = { spill: { id: otherId, bytes: JSON.stringify(newerEntry).length }, updatedAt: newerEntry.updatedAt };
  window.localStorage.setItem(COMPOSER_DRAFTS_STORAGE_KEY, JSON.stringify(index));
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(newer);
});

it("keeps a reference to the committed blob when the newest version does not fit localStorage", async () => {
  const first = bigText("complete first version");
  setComposerDraftText(key, first);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  const firstBlob = stored().byKey[key]?.spill?.id ?? "";
  // The tab closes after more typing, and localStorage is full: only a few bytes fit.
  setComposerDraftText(key, first + " and a newer tail");
  const setItem = window.localStorage.setItem.bind(window.localStorage);
  vi.spyOn(window.localStorage, "setItem").mockImplementation((name: string, value: string) => {
    if (value.length > 4_096) throw new DOMException("full", "QuotaExceededError");
    setItem(name, value);
  });
  window.dispatchEvent(new Event("pagehide"));
  vi.restoreAllMocks();
  // What the page leaves behind: a reference to the complete first version, whose blob is still there.
  expect(stored().byKey[key]?.spill?.id).toBe(firstBlob);
  expect(await blobsOf(key)).toContain(firstBlob);
});

it("keeps the references when reading the blobs back fails, so a later page still finds the drafts", async () => {
  const big = bigText("read failed once");
  setComposerDraftText(key, big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  const blob = stored().byKey[key]?.spill?.id;
  // The next page's read is aborted (a transient IndexedDB failure).
  const get = IDBObjectStore.prototype.get;
  let aborted = false;
  vi.spyOn(IDBObjectStore.prototype, "get").mockImplementation(function (this: IDBObjectStore, query: IDBValidKey | IDBKeyRange) {
    const request = get.call(this, query);
    if (!aborted) {
      aborted = true;
      this.transaction.abort();
    }
    return request;
  });
  __resetComposerDraftStoreForTests();
  await expect.poll(() => aborted, { timeout: 5_000 }).toBe(true);
  // That page edits another draft, which writes the index.
  setComposerDraft(key + "-other", { text: "other draft" });
  await expect.poll(() => stored().byKey[key + "-other"]?.text, { timeout: 5_000 }).toBe("other draft");
  vi.restoreAllMocks();
  expect(stored().byKey[key]?.spill?.id).toBe(blob);
  // A later page reads it.
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  clearComposerDraft(key + "-other");
});

it("names a read-back blob in a quota fallback after another tab rewrote the index", async () => {
  const big = bigText("read back, then the index changed");
  setComposerDraftText(key, big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  const blob = stored().byKey[key]?.spill?.id;
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
  // Another tab writes the index; then this tab closes with another draft unsaved and localStorage full.
  window.dispatchEvent(new StorageEvent("storage", { key: COMPOSER_DRAFTS_STORAGE_KEY }));
  setComposerDraftText(key + "-other", "unsaved");
  const setItem = window.localStorage.setItem.bind(window.localStorage);
  vi.spyOn(window.localStorage, "setItem").mockImplementation((name: string, value: string) => {
    if (value.length > 4_096) throw new DOMException("full", "QuotaExceededError");
    setItem(name, value);
  });
  window.dispatchEvent(new Event("pagehide"));
  vi.restoreAllMocks();
  // The complete draft stays named rather than being cut to its text.
  expect(stored().byKey[key]?.spill?.id).toBe(blob);
  clearComposerDraft(key + "-other");
});

it("writes a shorter newest draft whole when the full index does not fit, and the rest at the next lifecycle event", async () => {
  setComposerDraftText(key, bigText("pasted log"));
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  // Another big draft not in a blob yet, then the person replaces the first one with a short summary and the tab hides
  // with localStorage nearly full.
  const other = bigText("not in a blob yet");
  setComposerDraftText(key + "-other", other);
  setComposerDraftText(key, "sent the summary");
  const setItem = window.localStorage.setItem.bind(window.localStorage);
  vi.spyOn(window.localStorage, "setItem").mockImplementation((name: string, value: string) => {
    if (value.length > 4_096) throw new DOMException("full", "QuotaExceededError");
    setItem(name, value);
  });
  window.dispatchEvent(new Event("pagehide"));
  vi.restoreAllMocks();
  // The current short text is stored, not the older blob it replaced.
  expect(stored().byKey[key]?.text).toBe("sent the summary");
  expect(stored().byKey[key]?.spill).toBeUndefined();
  // The draft that did not fit is still this page's to write: the next lifecycle event writes it.
  window.dispatchEvent(new Event("pagehide"));
  expect(stored().byKey[key + "-other"]?.text).toBe(other);
  clearComposerDraft(key + "-other");
});

it("never brings back an older version addressed to another bot when localStorage is full", async () => {
  const paste = { id: "p", label: "Pasted text", text: bigText("release log"), lineCount: 1 };
  setComposerDraft(key, { text: "Roll back to 2.4.0", largePastes: [paste as never] });
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  // The person addresses it to another bot and the page closes before that version is in IndexedDB.
  setComposerDraftBotTarget(key, { botId: "ops", name: "Ops" });
  const setItem = window.localStorage.setItem.bind(window.localStorage);
  vi.spyOn(window.localStorage, "setItem").mockImplementation((name: string, value: string) => {
    if (value.length > 4_096) throw new DOMException("full", "QuotaExceededError");
    setItem(name, value);
  });
  window.dispatchEvent(new Event("pagehide"));
  vi.restoreAllMocks();
  expect(stored().byKey[key]).toMatchObject({ text: "Roll back to 2.4.0", botTarget: { botId: "ops" } });
  expect(stored().byKey[key]?.spill).toBeUndefined();
});

it("stores its own copy when the blob another window's index names is gone, instead of the dead reference", async () => {
  const big = bigText("kept in this window");
  setComposerDraftText(key, big);
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  // Another window writes a reference for this draft to a blob that is gone by the time this window reads it.
  const missing = key + "\u0000" + Date.now().toString(36) + ".gone.1";
  const index = JSON.parse(window.localStorage.getItem(COMPOSER_DRAFTS_STORAGE_KEY) ?? "{}") as { byKey: Record<string, StoredRecord> };
  index.byKey[key] = { spill: { id: missing, bytes: 40_000 }, updatedAt: Date.now() };
  window.localStorage.setItem(COMPOSER_DRAFTS_STORAGE_KEY, JSON.stringify(index));
  window.dispatchEvent(new StorageEvent("storage", { key: COMPOSER_DRAFTS_STORAGE_KEY }));
  await expect
    .poll(async () => {
      const id = stored().byKey[key]?.spill?.id;
      return id !== undefined && id !== missing && (await blobsOf(key)).includes(id);
    }, { timeout: 5_000 })
    .toBe(true);
  expect(getComposerDraft(key).text).toBe(big);
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(big);
});

it("moves a draft edited after the wall clock stepped back into its blob with one write", async () => {
  setComposerDraftText(key, bigText("before the clock moved"));
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  const first = stored().byKey[key]?.spill?.id;
  const realNow = Date.now.bind(Date);
  vi.spyOn(Date, "now").mockImplementation(() => realNow() - 60_000);
  const puts = vi.spyOn(IDBObjectStore.prototype, "put");
  const edited = bigText("after the clock moved");
  setComposerDraft(key, { text: edited });
  await expect.poll(() => (stored().byKey[key]?.spill?.id ?? first) !== first, { timeout: 5_000 }).toBe(true);
  await new Promise<void>((resolve) => requestIdleCallback(() => resolve(), { timeout: 1_000 }));
  await new Promise<void>((resolve) => requestIdleCallback(() => resolve(), { timeout: 1_000 }));
  expect(puts).toHaveBeenCalledTimes(1);
  vi.restoreAllMocks();
  __resetComposerDraftStoreForTests();
  await expect.poll(() => getComposerDraft(key).text, { timeout: 5_000 }).toBe(edited);
});

it("never names a blob its own inline write stopped naming, even in a quota fallback after IndexedDB refused a write", async () => {
  setComposerDraftText(key, bigText("first version"));
  await expect.poll(() => stored().byKey[key]?.spill !== undefined, { timeout: 5_000 }).toBe(true);
  const first = stored().byKey[key]?.spill?.id;
  // IndexedDB refuses the next write: drafts stay inline for the rest of the page, and the first blob is named by no
  // index (another window may delete it once its grace passed).
  vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(() => {
    throw new DOMException("full", "QuotaExceededError");
  });
  const second = bigText("second version");
  setComposerDraft(key, { text: second });
  await expect.poll(() => stored().byKey[key]?.text, { timeout: 5_000 }).toBe(second);
  // One more edit, then the tab hides with localStorage full.
  const third = bigText("third version");
  setComposerDraftText(key, third);
  const setItem = window.localStorage.setItem.bind(window.localStorage);
  vi.spyOn(window.localStorage, "setItem").mockImplementation((name: string, value: string) => {
    if (value.length > 4_096) throw new DOMException("full", "QuotaExceededError");
    setItem(name, value);
  });
  window.dispatchEvent(new Event("pagehide"));
  vi.restoreAllMocks();
  expect(stored().byKey[key]?.spill?.id).not.toBe(first);
  // The draft is still this page's to write: the next lifecycle event stores it whole.
  window.dispatchEvent(new Event("pagehide"));
  expect(stored().byKey[key]?.text).toBe(third);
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
