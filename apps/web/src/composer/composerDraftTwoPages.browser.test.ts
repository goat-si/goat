// P14-6 with two real pages. Each page is a same-origin iframe that loads its own copy of the draft persistence module
// (its own state, Date and listeners). The pages share the origin's real localStorage (the test page's own is an
// in-memory one, src/test/isolateBrowserStorage.ts) and IndexedDB, and each learns of the other's index writes only
// from real storage events or by reading storage before it writes.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { COMPOSER_DRAFT_SPILL_MIN_BYTES } from "./composerDraftPersistence.ts";
import type { ComposerDraftEntry } from "./composerDraftStore.ts";

type PersistenceModule = typeof import("./composerDraftPersistence.ts");
type StoredRecord = { text?: string; spill?: { id: string } };
/** An iframe's window with its own globals (Date, IDBObjectStore, ...). */
type FrameWindow = Window & typeof globalThis;

interface PageWindow {
  readonly module: PersistenceModule;
  readonly window: FrameWindow;
}

const MODULE_URL = new URL("./composerDraftPersistence.ts", import.meta.url).href;
let run = 0;
let storageKey = "";
let database = "";
const frames: HTMLIFrameElement[] = [];

beforeEach(() => {
  run += 1;
  storageKey = "p14-6-two-pages-" + Date.now() + "-" + run;
  database = storageKey + "-blobs";
});

afterEach(async () => {
  vi.restoreAllMocks();
  frames[0]?.contentWindow?.localStorage.removeItem(storageKey);
  for (const frame of frames.splice(0)) frame.remove();
  await new Promise<void>((resolve) => {
    const request = indexedDB.deleteDatabase(database);
    request.onsuccess = () => resolve();
    request.onerror = () => resolve();
  });
});

/** A page: the persistence module loaded in a same-origin iframe of its own. */
async function openWindow(): Promise<PageWindow> {
  const frame = document.createElement("iframe");
  frame.hidden = true;
  document.body.append(frame);
  frames.push(frame);
  const pageWindow = frame.contentWindow as FrameWindow | null;
  if (pageWindow === null) throw new Error("the iframe has no window");
  const loaded = new Promise<PersistenceModule>((resolve, reject) => {
    Object.assign(pageWindow, { p14Loaded: resolve, p14Failed: reject });
  });
  // Vitest routes the module's import() through its runner, a global of the test page only: there it just imports.
  Object.assign(pageWindow, { __vitest_browser_runner__: { wrapDynamicImport: (load: () => Promise<unknown>) => load() } });
  const script = pageWindow.document.createElement("script");
  script.type = "module";
  script.textContent = "import(" + JSON.stringify(MODULE_URL) + ").then(window.p14Loaded, window.p14Failed);";
  pageWindow.document.head.append(script);
  return { module: await loaded, window: pageWindow };
}

interface DraftPage {
  readonly text: (key: string) => string | undefined;
  readonly type: (key: string, text: string) => void;
}

/** A page's drafts: what the composer store keeps (composerDraftStore.ts), reduced to text. */
function openPage({ module, window: pageWindow }: PageWindow): DraftPage {
  let drafts: Record<string, ComposerDraftEntry> = {};
  const persistence = module.createDraftPersistence({
    storageKey,
    blobDatabase: database,
    debounceMs: 0,
    storage: () => pageWindow.localStorage,
    snapshot: () => drafts,
    sanitize: (raw) => {
      const { text, updatedAt } = (raw ?? {}) as { text?: unknown; updatedAt?: unknown };
      if (typeof text !== "string" || text.length === 0) return null;
      return { text, largePastes: [], updatedAt: typeof updatedAt === "number" ? updatedAt : 0 };
    },
    hydrate: (key, entry) => {
      drafts = { ...drafts, [key]: entry };
    },
    adopt: (stored, keep) => {
      const merged: Record<string, ComposerDraftEntry> = Object.fromEntries(stored);
      for (const key of keep) {
        const own = drafts[key];
        if (own !== undefined) merged[key] = own;
      }
      drafts = merged;
    },
  });
  drafts = persistence.load();
  return {
    text: (key) => drafts[key]?.text,
    type(key, text) {
      drafts = { ...drafts, [key]: { text, largePastes: [], updatedAt: pageWindow.Date.now() } };
      persistence.supersede(key, true);
      persistence.schedule(true);
    },
  };
}

/** This index's record for a draft in the origin's localStorage. */
function stored(key: string): StoredRecord | undefined {
  const raw = frames[0]?.contentWindow?.localStorage.getItem(storageKey) ?? null;
  return raw === null ? undefined : (JSON.parse(raw) as { byKey: Record<string, StoredRecord> }).byKey[key];
}

/** The blob ids in the database, read in a readwrite transaction: after every delete a page already started. */
async function blobIds(): Promise<string[]> {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(database, 1);
    request.onupgradeneeded = () => request.result.createObjectStore("drafts");
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  try {
    return await new Promise<string[]>((resolve, reject) => {
      const request = db.transaction("drafts", "readwrite").objectStore("drafts").getAllKeys();
      request.onsuccess = () => resolve(request.result.map(String));
      request.onerror = () => reject(request.error);
    });
  } finally {
    db.close();
  }
}

const big = (label: string) => (label + " ").repeat(Math.ceil((COMPOSER_DRAFT_SPILL_MIN_BYTES * 2) / (label.length + 1)));

it("a page takes the draft another page edited and names that page's blob, which the other page keeps meanwhile", async () => {
  const draft = "thread-1";
  const pageB = openPage(await openWindow());
  pageB.type(draft, big("written in B"));
  await expect.poll(() => stored(draft)?.spill?.id, { timeout: 5_000 }).toBeDefined();
  const blobB = stored(draft)?.spill?.id ?? "";

  // Page A opens three minutes later by its clocks and reads the draft back from B's blob.
  const windowA = await openWindow();
  const realNow = windowA.window.Date.now.bind(windowA.window.Date);
  vi.spyOn(windowA.window.Date, "now").mockImplementation(() => realNow() + 180_000);
  const realMonotonic = windowA.window.performance.now.bind(windowA.window.performance);
  vi.spyOn(windowA.window.performance, "now").mockImplementation(() => realMonotonic() + 180_000);
  const pageA = openPage(windowA);
  await expect.poll(() => pageA.text(draft), { timeout: 5_000 }).toBe(big("written in B"));
  // A edits it: a blob of its own, and its sweep finds B's blob unnamed.
  pageA.type(draft, big("edited in A"));
  await expect.poll(() => stored(draft)?.spill?.id ?? blobB, { timeout: 5_000 }).not.toBe(blobB);
  const blobA = stored(draft)?.spill?.id ?? "";
  // B may name its blob in a write A has not seen yet: A keeps it for now.
  expect(await blobIds()).toContain(blobB);

  // B, told by the storage event, takes A's version (it did not change the draft since its last write) and its next
  // write names A's blob, never its own old one.
  await expect.poll(() => pageB.text(draft), { timeout: 5_000 }).toBe(big("edited in A"));
  pageB.type(draft + "-other", "small");
  await expect.poll(() => stored(draft + "-other")?.text, { timeout: 5_000 }).toBe("small");
  expect(stored(draft)?.spill?.id).toBe(blobA);
  expect(await blobIds()).toContain(blobA);
  const reloaded = openPage(await openWindow());
  await expect.poll(() => reloaded.text(draft), { timeout: 5_000 }).toBe(big("edited in A"));
});

it("when both pages change a draft, the last write wins and names a blob that exists", async () => {
  const draft = "thread-3";
  const pageA = openPage(await openWindow());
  const pageB = openPage(await openWindow());
  pageA.type(draft, big("typed in A"));
  await expect.poll(() => stored(draft)?.spill?.id, { timeout: 5_000 }).toBeDefined();
  const blobA = stored(draft)?.spill?.id ?? "";
  await expect.poll(() => pageB.text(draft), { timeout: 5_000 }).toBe(big("typed in A"));

  pageB.type(draft, big("typed in B"));
  await expect.poll(() => stored(draft)?.spill?.id ?? blobA, { timeout: 5_000 }).not.toBe(blobA);
  const blobB = stored(draft)?.spill?.id ?? "";
  expect(await blobIds()).toEqual(expect.arrayContaining([blobA, blobB]));
  await expect.poll(() => pageA.text(draft), { timeout: 5_000 }).toBe(big("typed in B"));
  const reloaded = openPage(await openWindow());
  await expect.poll(() => reloaded.text(draft), { timeout: 5_000 }).toBe(big("typed in B"));
});

it("a page whose read-back failed follows the index another page rewrote, never the blob that page replaced", async () => {
  const draft = "thread-2";
  const pageA = openPage(await openWindow());
  pageA.type(draft, big("first in A"));
  await expect.poll(() => stored(draft)?.spill?.id, { timeout: 5_000 }).toBeDefined();
  const first = stored(draft)?.spill?.id ?? "";

  // Page B opens and its read of the draft is aborted: the reference stays pending there (named, not read).
  const windowB = await openWindow();
  const get = windowB.window.IDBObjectStore.prototype.get;
  let aborted = false;
  vi.spyOn(windowB.window.IDBObjectStore.prototype, "get").mockImplementation(function (this: IDBObjectStore, query: IDBValidKey | IDBKeyRange) {
    const request = get.call(this, query);
    if (!aborted) {
      aborted = true;
      this.transaction.abort();
    }
    return request;
  });
  const pageB = openPage(windowB);
  await expect.poll(() => aborted, { timeout: 5_000 }).toBe(true);

  // A replaces the draft: a new blob, and the first one is named by no index.
  pageA.type(draft, big("second in A"));
  await expect.poll(() => stored(draft)?.spill?.id ?? first, { timeout: 5_000 }).not.toBe(first);
  const second = stored(draft)?.spill?.id ?? "";

  // B writes the index for another draft: it names A's new blob, which exists.
  pageB.type(draft + "-other", "small");
  await expect.poll(() => stored(draft + "-other")?.text, { timeout: 5_000 }).toBe("small");
  expect(stored(draft)?.spill?.id).toBe(second);
  expect(await blobIds()).toContain(second);
  const reloaded = openPage(await openWindow());
  await expect.poll(() => reloaded.text(draft), { timeout: 5_000 }).toBe(big("second in A"));
});
