// @vitest-environment jsdom
// The Media Studio file cache against the hosted blob cache's budget: a file whose blob URL the hosted cache evicted
// (and revoked) must never be handed out again. Reopening it loads a new blob; a wanted file reloads on its own.
//
// hostedHttp.ts keeps its fetch slots, queue and pins in module state, so every test imports fresh copies of both modules.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type HostedHttpModule = typeof import("../hosted/hostedHttp.ts") & typeof import("../hosted/hostedBlobCache.ts");
type CacheModule = typeof import("./useMediaFileSrcCache.ts");

const MIB = 1024 * 1024;
/** Under the 64 MiB per-asset cap; 7 more of them push the 384 MiB keyed budget past its limit. */
const LARGE_ENTRY_BYTES = 60 * MIB;

let hosted: HostedHttpModule;
let cache: CacheModule;
let objectUrlSeq = 0;
let revokedUrls: string[] = [];
let requests: string[] = [];

/** A response whose arrayBuffer() reports a large byteLength without allocating it (see hostedHttp.test.ts). */
function largeFakeResponse(): Response {
  return {
    ok: true,
    status: 200,
    headers: new Headers({ "content-type": "video/mp4" }),
    arrayBuffer: async () => ({ byteLength: LARGE_ENTRY_BYTES }) as ArrayBuffer,
  } as unknown as Response;
}

async function fillPastBudget(): Promise<void> {
  for (let i = 0; i < 7; i += 1) {
    const result = await hosted.loadHostedAssetBlob("/api/media-gen/file/other-" + i, { cacheKey: "media:other-" + i + ":full:sha" });
    expect(result.status).toBe("ok");
  }
}

async function readySrc(key: string, not?: string): Promise<string> {
  await vi.waitFor(() => {
    const state = cache.getMediaFileState(key);
    expect(state.kind).toBe("ready");
    if (not !== undefined) expect(state.kind === "ready" ? state.src : null).not.toBe(not);
  });
  const state = cache.getMediaFileState(key);
  return state.kind === "ready" ? state.src : "";
}

beforeEach(async () => {
  vi.resetModules();
  hosted = { ...(await import("../hosted/hostedHttp.ts")), ...(await import("../hosted/hostedBlobCache.ts")) };
  cache = await import("./useMediaFileSrcCache.ts");
  objectUrlSeq = 0;
  revokedUrls = [];
  requests = [];
  vi.spyOn(URL, "createObjectURL").mockImplementation(() => {
    objectUrlSeq += 1;
    return "blob:cache-test/" + objectUrlSeq;
  });
  vi.spyOn(URL, "revokeObjectURL").mockImplementation((url: string) => {
    revokedUrls.push(url);
  });
  const assetFetch = (input: RequestInfo | URL) => {
    requests.push(String(input));
    return Promise.resolve(largeFakeResponse());
  };
  hosted.setHostedHttpSource(() => assetFetch as unknown as typeof fetch, () => assetFetch as unknown as typeof fetch);
});

afterEach(() => {
  hosted.setHostedHttpSource(null);
  vi.restoreAllMocks();
});

describe("Media Studio file cache after a hosted budget eviction", () => {
  const key = "media:ml_a:full:sha-a";
  const fileRequests = () => requests.filter((url) => url.includes("/full-ml_a")).length;

  it("loads a new blob when a file evicted since its last request is requested again", async () => {
    const withdraw = cache.requestMediaFile(key, () => "/api/media-gen/file/full-ml_a");
    const first = await readySrc(key);
    withdraw();

    await fillPastBudget();
    expect(revokedUrls).toContain(first);

    const withdrawAgain = cache.requestMediaFile(key, () => "/api/media-gen/file/full-ml_a-r2");
    const second = await readySrc(key, first);
    expect(second).not.toBe(first);
    expect(revokedUrls).not.toContain(second);
    expect(hosted.peekHostedAssetBlob(key)).toBe(second);
    expect(fileRequests()).toBe(2);
    withdrawAgain();
  });

  it("tells a subscriber at once, so a view never keeps a revoked URL", async () => {
    const seen: string[] = [];
    const unsubscribe = cache.subscribeMediaFile(key, () => seen.push(cache.getMediaFileState(key).kind));
    const withdraw = cache.requestMediaFile(key, () => "/api/media-gen/file/full-ml_a");
    await readySrc(key);
    withdraw();

    await fillPastBudget();
    expect(cache.getMediaFileState(key).kind).toBe("idle");
    expect(seen.at(-1)).toBe("idle");
    expect(fileRequests()).toBe(1);
    unsubscribe();
  });

  it("reloads a file that is still wanted (not pinned) when its blob is evicted", async () => {
    const withdraw = cache.requestMediaFile(key, () => "/api/media-gen/file/full-ml_a");
    const first = await readySrc(key);

    await fillPastBudget();
    expect(revokedUrls).toContain(first);
    const second = await readySrc(key, first);
    expect(revokedUrls).not.toContain(second);
    expect(fileRequests()).toBe(2);
    withdraw();
  });
});
