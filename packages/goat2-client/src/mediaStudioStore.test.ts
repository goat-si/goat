import { describe, expect, it } from "vitest";
import type { MediaGenerationResult, MediaLibraryItem, MediaLibraryPage } from "@goat2/contracts-rs";
import { createMediaStudioStore, type MediaStudioApi, type MediaStudioGenerateRequest } from "./mediaStudioStore.ts";

function item(id: string, createdAtMs: number, extra: Partial<MediaLibraryItem> = {}): MediaLibraryItem {
  return {
    id, kind: "image", operation: "generate_image", origin: "studio", provider: "openai", model: "m", prompt: "p",
    mimeType: "image/png", sizeBytes: 1, sha256: "x", createdAtMs, saved: false, inputPath: "/x", fileName: "f.png",
    ...extra,
  };
}

interface Deferred<T> { promise: Promise<T>; resolve: (v: T) => void; reject: (e: unknown) => void }
function deferred<T>(): Deferred<T> {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}
const flush = async () => {
  for (let i = 0; i < 12; i += 1) await Promise.resolve();
};

interface TestSignal { aborted: boolean }
const createAbort = () => {
  const signal: TestSignal = { aborted: false };
  return { signal, abort: () => { signal.aborted = true; } };
};

function fakeApi() {
  const lists: Array<{ query: string; d: Deferred<MediaLibraryPage> }> = [];
  const gens: Array<{ request: MediaStudioGenerateRequest; signal: TestSignal; d: Deferred<MediaGenerationResult> }> = [];
  const updates: Array<{ id: string; d: Deferred<MediaLibraryItem> }> = [];
  const removes: Array<{ id: string; d: Deferred<void> }> = [];
  const api: MediaStudioApi<TestSignal> = {
    list: (query) => { const d = deferred<MediaLibraryPage>(); lists.push({ query, d }); return d.promise; },
    generate: (request, signal) => { const d = deferred<MediaGenerationResult>(); gens.push({ request, signal, d }); return d.promise; },
    update: (id) => { const d = deferred<MediaLibraryItem>(); updates.push({ id, d }); return d.promise; },
    remove: (id) => { const d = deferred<void>(); removes.push({ id, d }); return d.promise; },
  };
  return { api, lists, gens, updates, removes };
}

const imageRequest: MediaStudioGenerateRequest = { operation: "generate_image", args: { prompt: "a fox", aspectRatio: "16:9" } };

describe("media studio store", () => {
  it("loads a filter and pages with the cursor", async () => {
    const f = fakeApi();
    const store = createMediaStudioStore(f.api, { createAbort, pageSize: 2 });
    store.setFilter("images");
    expect(f.lists[0]?.query).toBe("?kind=image&limit=2");
    expect(store.getState().status).toBe("loading");
    f.lists[0]?.d.resolve({ items: [item("b", 2), item("a", 1)], nextCursor: "1.a", total: 3 });
    await flush();
    expect(store.getState().items.map((i) => i.id)).toEqual(["b", "a"]);
    void store.loadMore();
    expect(f.lists[1]?.query).toBe("?kind=image&cursor=1.a&limit=2");
    f.lists[1]?.d.resolve({ items: [item("z", 0), item("a", 1, { saved: true })], total: 3 });
    await flush();
    expect(store.getState().items.map((i) => i.id)).toEqual(["b", "a", "z"]);
    expect(store.getState().items[1]?.saved).toBe(true);
    expect(store.getState().nextCursor).toBeNull();
  });

  it("caps oversized pages and escapes cursors", async () => {
    const f = fakeApi();
    const store = createMediaStudioStore(f.api, { createAbort, pageSize: 500 });
    store.setFilter("saved");
    expect(f.lists[0]?.query).toBe("?saved=true&limit=100");
    f.lists[0]?.d.resolve({ items: [item("a", 1, { saved: true })], nextCursor: "17.ml_a b", total: 2 });
    await flush();
    store.refreshIfStale(6_000);
    expect(f.lists).toHaveLength(1);
    void store.loadMore();
    expect(f.lists[1]?.query).toBe("?saved=true&cursor=17.ml_a%20b&limit=100");
  });

  it("ignores an older filter's answer", async () => {
    const f = fakeApi();
    const store = createMediaStudioStore(f.api, { createAbort });
    store.setFilter("images");
    store.setFilter("videos");
    f.lists[0]?.d.resolve({ items: [item("img", 1)], total: 1 });
    f.lists[1]?.d.resolve({ items: [item("vid", 2, { kind: "video" })], total: 1 });
    await flush();
    expect(store.getState().items.map((i) => i.id)).toEqual(["vid"]);
  });

  it("fans out count requests with distinct ids, shows pending, refreshes on success", async () => {
    const f = fakeApi();
    let n = 0;
    const store = createMediaStudioStore(f.api, { createAbort, newRequestId: () => `r${++n}`, now: () => 1000 });
    const ids = store.generate(imageRequest, 3);
    expect(ids).toEqual(["r1", "r2", "r3"]);
    expect(f.gens.map((g) => g.request.args.clientRequestId)).toEqual(["r1", "r2", "r3"]);
    expect(store.getState().pending).toHaveLength(3);
    expect(store.getState().pending[0]).toMatchObject({ aspectRatio: "16:9", prompt: "a fox", status: "running", startedAtMs: 1000 });
    f.gens[0]?.d.resolve({ libraryItemId: "ml_1" } as MediaGenerationResult);
    await flush();
    expect(store.getState().pending).toHaveLength(2);
    expect(store.getState().lastCreatedId).toBe("ml_1");
    expect(f.lists).toHaveLength(1);
    expect(store.generate({ operation: "generate_video", args: { prompt: "v" } }, 4)).toHaveLength(1);
  });

  it("cancel aborts and drops the tile; failures stay until retried or dismissed", async () => {
    const f = fakeApi();
    let n = 0;
    const store = createMediaStudioStore(f.api, { createAbort, newRequestId: () => `r${++n}` });
    const [a] = store.generate(imageRequest);
    const [b] = store.generate(imageRequest);
    store.cancel(a!);
    expect(f.gens[0]?.signal.aborted).toBe(true);
    f.gens[1]?.d.reject({ message: "quota exceeded" });
    await flush();
    expect(store.getState().pending).toEqual([expect.objectContaining({ id: b, status: "failed", error: "quota exceeded", errorKind: null })]);
    const again = store.retry(b!);
    expect(again).toBe(b);
    expect(f.gens[2]?.request.args.clientRequestId).toBe(b);
    expect(store.getState().pending.map((p) => p.status)).toEqual(["running"]);
    store.dismiss(b!);
    expect(store.getState().pending).toEqual([]);
  });

  it("saves and deletes optimistically and reverts on failure", async () => {
    const f = fakeApi();
    const store = createMediaStudioStore(f.api, { createAbort });
    store.setFilter("saved");
    f.lists[0]?.d.resolve({ items: [item("a", 2, { saved: true }), item("b", 1, { saved: true })], total: 2 });
    await flush();
    void store.setSaved("a", false);
    expect(store.getState().items.map((i) => i.id)).toEqual(["b"]);
    f.updates[0]?.d.reject(new Error("offline"));
    await flush();
    expect(store.getState().items.map((i) => i.id)).toEqual(["a", "b"]);
    void store.remove("b");
    expect(store.getState().items.map((i) => i.id)).toEqual(["a"]);
    expect(store.getState().total).toBe(1);
    f.removes[0]?.d.resolve();
    await flush();
    expect(store.getState().items.map((i) => i.id)).toEqual(["a"]);
  });

  it("refetches when capability URLs are about to expire", async () => {
    const f = fakeApi();
    const store = createMediaStudioStore(f.api, { createAbort });
    store.setFilter("all");
    f.lists[0]?.d.resolve({ items: [item("a", 1, { urlsExpireAtMs: 10 * 60_000 })], total: 1 });
    await flush();
    store.refreshIfStale(0);
    expect(f.lists).toHaveLength(1);
    store.refreshIfStale(6 * 60_000);
    expect(f.lists).toHaveLength(2);
    expect(f.lists[1]?.query).toBe("?limit=60");
  });
});
