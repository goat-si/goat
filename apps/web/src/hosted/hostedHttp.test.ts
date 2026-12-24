import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Regression tests for the hosted blob cache (hostedBlobCache.ts, reached through hostedHttp.ts): path and cacheKey
// dedupe, MIME and size refusal, the 4-slot fetch queue with abortable subscribers and priority, clear during a fetch,
// pins and the keyed byte budget.
//
// The slot counter, the wait queue and the pins are module state that clearHostedAssetBlobs() does not reset, so every
// test imports a fresh copy of the module; afterEach still unregisters the source and clears the cache.

type HostedHttpModule = typeof import("./hostedHttp.ts") & typeof import("./hostedBlobCache.ts");

const MIB = 1024 * 1024;
/** Under the 64 MiB per-asset cap; 7 of them (420 MiB) exceed the 384 MiB keyed byte budget. */
const LARGE_ENTRY_BYTES = 60 * MIB;

let hosted: HostedHttpModule;
let objectUrlSeq = 0;
let createdUrls: string[] = [];
let revokedUrls: string[] = [];
/** Settles every fetch a test left hanging, so no promise outlives its test. */
const hangingFetches: Array<() => void> = [];

async function flushTasks(rounds = 4): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    // discipline-allow: test-fixed-sleep 0 ms: flushes queued macrotasks, no child process or deadline
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
}

function pngResponse(): Response {
  return new Response(new Uint8Array([137, 80, 78, 71]), { status: 200, headers: { "content-type": "image/png" } });
}

/**
 * A response whose arrayBuffer() reports a large byteLength without allocating it. runHostedBlobFetch only reads
 * ok, headers and arrayBuffer(); Blob accepts the stand-in (it becomes a tiny string part) and createObjectURL is mocked.
 */
function largeFakeResponse(bytes = LARGE_ENTRY_BYTES, contentType = "video/mp4"): Response {
  return {
    ok: true,
    status: 200,
    headers: new Headers({ "content-type": contentType }),
    arrayBuffer: async () => ({ byteLength: bytes }) as ArrayBuffer,
  } as unknown as Response;
}

interface FakeHost {
  readonly assetFetch: ReturnType<typeof vi.fn>;
  readonly primaryFetch: ReturnType<typeof vi.fn>;
  /** Request paths (origin stripped) in the order the asset transport received them. */
  readonly calls: string[];
  /** The next request for this path stays pending until release(path). */
  hold(path: string): void;
  release(path: string): void;
  respond(path: string, make: () => Response): void;
  count(path: string): number;
}

function createFakeHost(): FakeHost {
  const calls: string[] = [];
  const holdPaths = new Set<string>();
  const heldSettlers = new Map<string, () => void>();
  const responders = new Map<string, () => Response>();
  const assetFetch = vi.fn((input: RequestInfo | URL) => {
    const url = String(input);
    const path = url.startsWith(hosted.HOSTED_HTTP_ORIGIN) ? url.slice(hosted.HOSTED_HTTP_ORIGIN.length) : url;
    calls.push(path);
    const make = responders.get(path) ?? pngResponse;
    if (holdPaths.has(path)) {
      holdPaths.delete(path);
      return new Promise<Response>((resolve) => {
        const settle = () => resolve(make());
        heldSettlers.set(path, settle);
        hangingFetches.push(settle);
      });
    }
    return Promise.resolve(make());
  });
  // The small-message transport must never carry a blob load when an asset transport is registered.
  const primaryFetch = vi.fn(() => Promise.reject(new Error("primary transport used for an asset blob")));
  return {
    assetFetch,
    primaryFetch,
    calls,
    hold: (path) => {
      holdPaths.add(path);
    },
    release: (path) => {
      const settle = heldSettlers.get(path);
      heldSettlers.delete(path);
      settle?.();
    },
    respond: (path, make) => {
      responders.set(path, make);
    },
    count: (path) => calls.filter((call) => call === path).length,
  };
}

function installHost(host: FakeHost): void {
  hosted.setHostedHttpSource(
    () => host.primaryFetch as unknown as typeof fetch,
    () => host.assetFetch as unknown as typeof fetch,
  );
}

/** Takes all 4 fetch slots with requests that stay pending until released. */
function fillSlots(host: FakeHost): string[] {
  const blockers = [0, 1, 2, 3].map((i) => "/api/assets/blocker-" + i + ".png");
  for (const path of blockers) {
    host.hold(path);
    void hosted.loadHostedAssetBlob(path);
  }
  expect(host.calls).toEqual(blockers);
  return blockers;
}

beforeEach(async () => {
  vi.resetModules();
  // The cache module registers its clear with this fresh copy of hostedHttp.ts when it loads.
  hosted = { ...(await import("./hostedHttp.ts")), ...(await import("./hostedBlobCache.ts")) };
  objectUrlSeq = 0;
  createdUrls = [];
  revokedUrls = [];
  vi.spyOn(URL, "createObjectURL").mockImplementation(() => {
    objectUrlSeq += 1;
    const url = "blob:hosted-test/" + objectUrlSeq;
    createdUrls.push(url);
    return url;
  });
  vi.spyOn(URL, "revokeObjectURL").mockImplementation((url: string) => {
    revokedUrls.push(url);
  });
});

afterEach(async () => {
  hosted.setHostedHttpSource(null);
  hosted.clearHostedAssetBlobs();
  for (const settle of hangingFetches.splice(0)) settle();
  await flushTasks();
  vi.restoreAllMocks();
});

describe("hosted blob cache: loading", () => {
  it("fetches a path once and serves the second call from the cache", async () => {
    const host = createFakeHost();
    installHost(host);
    const path = "/api/assets/thread-1/a-1.png";

    const first = await hosted.fetchHostedAssetBlobUrl(path);
    expect(first).toBe("blob:hosted-test/1");
    expect(host.count(path)).toBe(1);
    expect(host.assetFetch).toHaveBeenCalledWith(
      hosted.HOSTED_HTTP_ORIGIN + path,
      expect.objectContaining({ method: "GET", credentials: "omit" }),
    );

    expect(hosted.peekHostedAssetBlob(path)).toBe(first);
    const second = await hosted.fetchHostedAssetBlobUrl(path);
    expect(second).toBe(first);
    expect(host.count(path)).toBe(1);
    expect(createdUrls).toHaveLength(1);
    expect(host.primaryFetch).not.toHaveBeenCalled();
  });

  it("returns nothing and fetches nothing for a path whose session cleared while the cache module loaded", async () => {
    const host = createFakeHost();
    installHost(host);
    const path = "/api/assets/thread-1/old-host.png";
    const pending = hosted.fetchHostedAssetBlobUrl(path);
    // A host change or sign-out before the request reached the cache.
    hosted.clearHostedAssetBlobs();
    expect(await pending).toBeNull();
    expect(host.count(path)).toBe(0);
  });

  it("refuses an active MIME type (text/html) without minting a blob URL", async () => {
    const host = createFakeHost();
    installHost(host);
    const path = "/api/assets/thread-1/page.html";
    host.respond(
      path,
      () => new Response("<script>alert(1)</script>", { status: 200, headers: { "content-type": "text/html; charset=utf-8" } }),
    );

    await expect(hosted.loadHostedAssetBlob(path)).resolves.toEqual({ status: "failed", reason: "type" });
    await expect(hosted.fetchHostedAssetBlobUrl(path)).resolves.toBeNull();
    expect(URL.createObjectURL).not.toHaveBeenCalled();
    expect(hosted.peekHostedAssetBlob(path)).toBeNull();
  });

  it("refuses a declared content-length over the cap without reading the body", async () => {
    const host = createFakeHost();
    installHost(host);
    const path = "/api/media-gen/file/huge-token";
    let pulls = 0;
    let response: Response | null = null;
    host.respond(path, () => {
      // highWaterMark 0: the stream pulls only when something reads it. It ends after one chunk, so a regression that
      // reads the body fails this test instead of hanging it.
      const body = new ReadableStream<Uint8Array>(
        {
          pull(controller) {
            pulls += 1;
            controller.enqueue(new Uint8Array(1024));
            controller.close();
          },
        },
        { highWaterMark: 0 },
      );
      response = new Response(body, {
        status: 200,
        headers: { "content-type": "video/mp4", "content-length": String(hosted.HOSTED_ASSET_MAX_BYTES + 1) },
      });
      return response;
    });

    await expect(hosted.loadHostedAssetBlob(path)).resolves.toEqual({ status: "failed", reason: "too_large" });
    expect(pulls).toBe(0);
    expect((response as Response | null)?.bodyUsed).toBe(false);
    expect(URL.createObjectURL).not.toHaveBeenCalled();
  });

  it("reports offline with no source and with a source whose transport is closed", async () => {
    const path = "/api/assets/thread-1/a-1.png";
    hosted.setHostedHttpSource(null);
    await expect(hosted.loadHostedAssetBlob(path)).resolves.toEqual({ status: "offline" });
    await expect(hosted.fetchHostedAssetBlobUrl(path)).resolves.toBeNull();

    hosted.setHostedHttpSource(
      () => null,
      () => null,
    );
    await expect(hosted.loadHostedAssetBlob(path)).resolves.toEqual({ status: "offline" });
    await expect(hosted.fetchHostedAssetBlobUrl(path)).resolves.toBeNull();
    expect(URL.createObjectURL).not.toHaveBeenCalled();
  });

  it("dedupes two capability paths that share a cacheKey into one request", async () => {
    const host = createFakeHost();
    installHost(host);
    const cacheKey = "item-1:original:sha256-abc";
    const pathA = "/api/media-gen/file/token-a";
    const pathB = "/api/media-gen/file/token-b";
    host.hold(pathA);

    const first = hosted.loadHostedAssetBlob(pathA, { cacheKey });
    const second = hosted.loadHostedAssetBlob(pathB, { cacheKey });
    host.release(pathA);
    const [a, b] = await Promise.all([first, second]);

    expect(a).toEqual({ status: "ok", url: "blob:hosted-test/1", bytes: 4 });
    expect(b).toEqual(a);
    expect(host.calls).toEqual([pathA]);

    // A third token minted later for the same file is a cache hit.
    await expect(hosted.loadHostedAssetBlob("/api/media-gen/file/token-c", { cacheKey })).resolves.toEqual(a);
    expect(host.calls).toEqual([pathA]);
    expect(hosted.peekHostedAssetBlob(cacheKey)).toBe("blob:hosted-test/1");
  });
});

describe("hosted blob cache: queue, abort and clear", () => {
  it("keeps a queued fetch alive for the remaining subscriber when another aborts", async () => {
    const host = createFakeHost();
    installHost(host);
    const [blocker] = fillSlots(host);
    const path = "/api/assets/thread-1/queued.png";
    const leaving = new AbortController();
    const staying = new AbortController();

    const leavingResult = hosted.loadHostedAssetBlob(path, { signal: leaving.signal });
    const stayingResult = hosted.loadHostedAssetBlob(path, { signal: staying.signal });
    expect(host.count(path)).toBe(0);

    leaving.abort();
    await expect(leavingResult).resolves.toEqual({ status: "cancelled" });

    host.release(blocker as string);
    await expect(stayingResult).resolves.toEqual({ status: "ok", url: expect.any(String), bytes: 4 });
    expect(host.count(path)).toBe(1);
  });

  it("skips a queued fetch when every subscriber aborts before it gets a slot", async () => {
    const host = createFakeHost();
    installHost(host);
    const blockers = fillSlots(host);
    const path = "/api/assets/thread-1/abandoned.png";
    const first = new AbortController();
    const second = new AbortController();

    const firstResult = hosted.loadHostedAssetBlob(path, { signal: first.signal });
    const secondResult = hosted.loadHostedAssetBlob(path, { signal: second.signal });
    first.abort();
    second.abort();
    await expect(firstResult).resolves.toEqual({ status: "cancelled" });
    await expect(secondResult).resolves.toEqual({ status: "cancelled" });

    for (const blocker of blockers) host.release(blocker);
    await flushTasks();
    expect(host.count(path)).toBe(0);
    expect(host.calls).toEqual(blockers);
  });

  it("StrictMode attach, abort, reattach on a free slot makes one request", async () => {
    const host = createFakeHost();
    installHost(host);
    const path = "/api/assets/thread-1/strict-free.png";
    host.hold(path);
    const mount1 = new AbortController();
    const mount2 = new AbortController();

    const firstResult = hosted.loadHostedAssetBlob(path, { signal: mount1.signal });
    expect(host.count(path)).toBe(1);
    mount1.abort();
    const secondResult = hosted.loadHostedAssetBlob(path, { signal: mount2.signal });
    host.release(path);

    await expect(firstResult).resolves.toEqual({ status: "cancelled" });
    await expect(secondResult).resolves.toEqual({ status: "ok", url: "blob:hosted-test/1", bytes: 4 });
    expect(host.count(path)).toBe(1);
  });

  it("StrictMode attach, abort, reattach while queued makes one request", async () => {
    const host = createFakeHost();
    installHost(host);
    const [blocker] = fillSlots(host);
    const path = "/api/assets/thread-1/strict-queued.png";
    const mount1 = new AbortController();
    const mount2 = new AbortController();

    const firstResult = hosted.loadHostedAssetBlob(path, { signal: mount1.signal });
    mount1.abort();
    await expect(firstResult).resolves.toEqual({ status: "cancelled" });
    const secondResult = hosted.loadHostedAssetBlob(path, { signal: mount2.signal });
    expect(host.count(path)).toBe(0);

    host.release(blocker as string);
    // The released blocker mints blob URL 1, so the queued load gets URL 2.
    await expect(secondResult).resolves.toEqual({ status: "ok", url: "blob:hosted-test/2", bytes: 4 });
    expect(host.count(path)).toBe(1);
  });

  it("cancels a fetch in flight across a clear, and the next call fetches again", async () => {
    const host = createFakeHost();
    installHost(host);
    const path = "/api/assets/thread-1/across-clear.png";
    host.hold(path);

    const stale = hosted.loadHostedAssetBlob(path);
    expect(host.count(path)).toBe(1);
    hosted.clearHostedAssetBlobs();
    host.release(path);

    await expect(stale).resolves.toEqual({ status: "cancelled" });
    expect(hosted.peekHostedAssetBlob(path)).toBeNull();
    expect(URL.createObjectURL).not.toHaveBeenCalled();

    await expect(hosted.loadHostedAssetBlob(path)).resolves.toEqual({
      status: "ok",
      url: "blob:hosted-test/1",
      bytes: 4,
    });
    expect(host.count(path)).toBe(2);
  });

  it("grants a high-priority waiter a slot before an earlier normal waiter", async () => {
    const host = createFakeHost();
    installHost(host);
    const blockers = fillSlots(host);
    const normalPath = "/api/media-gen/file/thumb-token";
    const highPath = "/api/media-gen/file/opened-token";
    // Both stay pending once started, so a granted slot is not handed on within the same flush.
    host.hold(normalPath);
    host.hold(highPath);

    const normalResult = hosted.loadHostedAssetBlob(normalPath, { cacheKey: "thumb" });
    const highResult = hosted.loadHostedAssetBlob(highPath, { cacheKey: "opened", priority: "high" });

    host.release(blockers[0] as string);
    await flushTasks();
    expect(host.calls.slice(blockers.length)).toEqual([highPath]);

    host.release(blockers[1] as string);
    await flushTasks();
    expect(host.calls.slice(blockers.length)).toEqual([highPath, normalPath]);
    host.release(highPath);
    host.release(normalPath);
    await expect(highResult).resolves.toMatchObject({ status: "ok" });
    await expect(normalResult).resolves.toMatchObject({ status: "ok" });
  });

  it("promotes an already queued fetch when a high-priority caller joins it", async () => {
    const host = createFakeHost();
    installHost(host);
    const blockers = fillSlots(host);
    const earlier = "/api/assets/thread-1/earlier.png";
    const joined = "/api/assets/thread-1/joined.png";
    host.hold(earlier);
    host.hold(joined);

    void hosted.loadHostedAssetBlob(earlier);
    void hosted.loadHostedAssetBlob(joined);
    void hosted.loadHostedAssetBlob(joined, { priority: "high" });

    host.release(blockers[0] as string);
    await flushTasks();
    expect(host.calls.slice(blockers.length)).toEqual([joined]);

    host.release(blockers[1] as string);
    await flushTasks();
    expect(host.calls.slice(blockers.length)).toEqual([joined, earlier]);
  });
});

describe("hosted blob cache: pins and the keyed byte budget", () => {
  async function loadLargeKeyed(host: FakeHost, index: number): Promise<string> {
    const path = "/api/media-gen/file/large-token-" + index;
    host.respond(path, () => largeFakeResponse());
    const result = await hosted.loadHostedAssetBlob(path, { cacheKey: "item-" + index });
    expect(result).toMatchObject({ status: "ok", bytes: LARGE_ENTRY_BYTES });
    return (result as { url: string }).url;
  }

  it("keeps a pinned keyed entry through byte-budget eviction and lets it go once released", async () => {
    const host = createFakeHost();
    installHost(host);
    const releasePin = hosted.retainHostedAssetBlob("item-0");

    const urls: string[] = [];
    for (let i = 0; i < 7; i += 1) urls.push(await loadLargeKeyed(host, i));

    // 7 x 60 MiB = 420 MiB > 384 MiB: the oldest unpinned keyed entry (item-1) goes, the pinned item-0 stays.
    expect(revokedUrls).toEqual([urls[1]]);

    releasePin();
    urls.push(await loadLargeKeyed(host, 7));
    // 6 x 60 + 60 = 420 MiB again: item-0 is now the oldest unpinned keyed entry.
    expect(revokedUrls).toEqual([urls[1], urls[0]]);

    expect(hosted.peekHostedAssetBlob("item-0")).toBeNull();
    expect(hosted.peekHostedAssetBlob("item-1")).toBeNull();
    for (let i = 2; i <= 7; i += 1) expect(hosted.peekHostedAssetBlob("item-" + i)).toBe(urls[i]);
  });

  it("names each evicted key to eviction listeners after revoking it, never a pinned key, and never on a clear", async () => {
    const host = createFakeHost();
    installHost(host);
    const evicted: Array<{ key: string; cached: string | null; revoked: number }> = [];
    const stop = hosted.onEvictHostedAssetBlob((key) => {
      evicted.push({ key, cached: hosted.peekHostedAssetBlob(key), revoked: revokedUrls.length });
    });
    const releasePin = hosted.retainHostedAssetBlob("item-0");
    for (let i = 0; i < 8; i += 1) await loadLargeKeyed(host, i);

    // 8 x 60 MiB = 480 MiB: two evictions; the pinned item-0 is skipped, so item-1 and item-2 go.
    expect(evicted).toEqual([
      { key: "item-1", cached: null, revoked: 1 },
      { key: "item-2", cached: null, revoked: 2 },
    ]);

    hosted.clearHostedAssetBlobs();
    expect(evicted).toHaveLength(2);
    stop();
    releasePin();
  });

  it("never evicts or revokes a path-keyed entry under keyed byte pressure", async () => {
    const host = createFakeHost();
    installHost(host);
    const pathKeyed = "/api/assets/thread-1/large-video.mp4";
    host.respond(pathKeyed, () => largeFakeResponse());
    const pathUrl = await hosted.fetchHostedAssetBlobUrl(pathKeyed);
    expect(pathUrl).toBe("blob:hosted-test/1");

    const keyedUrls: string[] = [];
    for (let i = 0; i < 8; i += 1) keyedUrls.push(await loadLargeKeyed(host, i));

    expect(revokedUrls).not.toContain(pathUrl);
    // Only keyed entries paid for the pressure: 8 x 60 = 480 MiB needs two evictions, the oldest keyed ones.
    expect(revokedUrls).toEqual([keyedUrls[0], keyedUrls[1]]);
    expect(hosted.peekHostedAssetBlob(pathKeyed)).toBe(pathUrl);
    expect(host.count(pathKeyed)).toBe(1);
  });
});
