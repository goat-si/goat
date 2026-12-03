import type { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import { EnvironmentId } from "@goat/contracts";
import * as Option from "effect/Option";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  getItemAsync: vi.fn(),
  allowedRelays: vi.fn(),
  fetchToSink: vi.fn(),
  upload: vi.fn(),
  cancelOpen: vi.fn(),
  files: new Map<string, Uint8Array>(),
  deletedFiles: [] as string[],
  presentations: new Map<string, { readonly connection: { readonly phase: string } }>(),
  preparedByEnv: new Map<string, Option.Option<{ readonly target: unknown; readonly httpBaseUrl: string }>>(),
}));

vi.mock("expo-secure-store", () => ({
  getItemAsync: mocks.getItemAsync,
}));

vi.mock("@goat/mobile-pen-native", () => ({
  allowedRelays: mocks.allowedRelays,
  fetchToSink: mocks.fetchToSink,
  upload: mocks.upload,
  cancelOpen: mocks.cancelOpen,
}));

vi.mock("./penRelays", () => ({
  loadPenRelays: mocks.allowedRelays,
  allowedPenRelays: (allowed: readonly string[], relays: readonly string[]) =>
    relays.filter((relay) => allowed.includes(relay)),
}));

vi.mock("expo-file-system", () => {
  class Directory {
    readonly uri: string;
    constructor(...parts: Array<string | Directory>) {
      this.uri = parts.map((p) => (typeof p === "string" ? p : p.uri)).join("/");
    }
    create(): void {}
    list(): Array<File> {
      const prefix = `${this.uri}/`;
      const entries: Array<File> = [];
      for (const uri of mocks.files.keys()) {
        if (!uri.startsWith(prefix)) continue;
        const remainder = uri.slice(prefix.length);
        if (!remainder.includes("/")) {
          entries.push(new File(this, remainder));
        }
      }
      return entries;
    }
  }
  class File {
    readonly uri: string;
    constructor(parent: Directory | string, name?: string) {
      const base = typeof parent === "string" ? parent : parent.uri;
      this.uri = name ? `${base}/${name}` : base;
    }
    get name(): string {
      return this.uri.split("/").at(-1) ?? "";
    }
    get exists(): boolean {
      return mocks.files.has(this.uri);
    }
    get size(): number {
      return mocks.files.get(this.uri)?.byteLength ?? 0;
    }
    async bytes(): Promise<Uint8Array> {
      return mocks.files.get(this.uri) ?? new Uint8Array();
    }
    delete(): void {
      mocks.deletedFiles.push(this.uri);
      mocks.files.delete(this.uri);
    }
  }
  return { Directory, File, Paths: { cache: "file:///cache" } };
});

vi.mock("../state/atom-registry", () => ({
  appAtomRegistry: {
    get: (atom: { readonly kind: string; readonly environmentId?: string }) => {
      if (atom.kind === "presentations") return mocks.presentations;
      return mocks.preparedByEnv.get(atom.environmentId ?? "") ?? Option.none();
    },
  },
}));

vi.mock("../state/session", () => ({
  environmentSession: {
    preparedConnectionValueAtom: (environmentId: string) => ({
      kind: "prepared",
      environmentId,
    }),
  },
}));

vi.mock("../state/presentation", () => ({
  environmentPresentations: {
    presentationsAtom: { kind: "presentations" },
  },
}));

import {
  extractPenRequestPath,
  fetchPenAssetToCache,
  fetchPenToSink,
  isPenHttpTunnelEnabled,
  isPenHttpUrl,
  isPenTarget,
  MAX_PEN_HTTP_CONCURRENCY,
  penAwareFetch,
  resetPenMediaCacheForTests,
  setPenHttpTunnelEnabled,
  setPenMediaCacheLimitsForTests,
  uploadPenBody,
  uploadPenFile,
} from "./penHttpTunnel";

const envId = EnvironmentId.make("pen-env-1");
const penTarget = {
  _tag: "Goat2PenConnectionTarget",
  environmentId: envId,
  label: "Mac Studio",
  connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
  nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
  noisePub: "B".repeat(43),
  relays: ["wss://relay.example"],
  phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
} as unknown as Goat2PenConnectionTarget;

beforeEach(() => {
  setPenHttpTunnelEnabled(null);
  resetPenMediaCacheForTests();
  mocks.getItemAsync.mockReset().mockResolvedValue("A".repeat(43));
  mocks.allowedRelays.mockReset().mockResolvedValue(["wss://relay.example"]);
  mocks.fetchToSink.mockReset();
  mocks.upload.mockReset();
  mocks.cancelOpen.mockReset().mockResolvedValue(undefined);
  mocks.files.clear();
  mocks.deletedFiles.length = 0;
  mocks.presentations.clear();
  mocks.preparedByEnv.clear();
  mocks.presentations.set(envId, { connection: { phase: "connected" } });
  mocks.preparedByEnv.set(
    envId,
    Option.some({ target: penTarget, httpBaseUrl: "http://pen.invalid" }),
  );
});

describe("penHttpTunnel", () => {
  it("is enabled by default and supports kill-switch disable with plain user-facing copy", async () => {
    expect(isPenHttpTunnelEnabled()).toBe(true);

    setPenHttpTunnelEnabled(false);
    expect(isPenHttpTunnelEnabled()).toBe(false);
    await expect(
      fetchPenToSink({
        target: penTarget,
        path: "/api/assets/tok/a.png",
        sinkPath: "file:///cache/a.png",
      }),
    ).rejects.toThrow("Direct file and voice transfers aren't available on this computer yet.");
    expect(mocks.fetchToSink).not.toHaveBeenCalled();

    // Env kill-switch (`0`) also disables when override is unset.
    setPenHttpTunnelEnabled(null);
    const previousEnv = process.env.EXPO_PUBLIC_GOAT_MOBILE_PEN_HTTP_TUNNEL;
    process.env.EXPO_PUBLIC_GOAT_MOBILE_PEN_HTTP_TUNNEL = "0";
    try {
      expect(isPenHttpTunnelEnabled()).toBe(false);
    } finally {
      if (previousEnv === undefined) delete process.env.EXPO_PUBLIC_GOAT_MOBILE_PEN_HTTP_TUNNEL;
      else process.env.EXPO_PUBLIC_GOAT_MOBILE_PEN_HTTP_TUNNEL = previousEnv;
    }
  });

  it("identifies Pen targets, Pen HTTP URLs, and extracts validated request paths", () => {
    expect(isPenTarget(penTarget)).toBe(true);
    expect(isPenTarget(null)).toBe(false);
    expect(isPenHttpUrl("http://pen.invalid/api/assets/tok/a.png?v=1")).toBe(true);
    expect(isPenHttpUrl("https://PEN.INVALID/api/voice/transcribe")).toBe(true);
    expect(isPenHttpUrl("https://example.com/api/assets/tok")).toBe(false);
    expect(isPenHttpUrl("not-a-url")).toBe(false);

    expect(extractPenRequestPath("http://pen.invalid/api/assets/tok/a.png?v=1")).toBe(
      "/api/assets/tok/a.png?v=1",
    );
    expect(extractPenRequestPath("/api/voice/transcribe")).toBe("/api/voice/transcribe");
    expect(() => extractPenRequestPath("https://other.example/api/x")).toThrow(TypeError);
    expect(() => extractPenRequestPath("//evil/path")).toThrow(TypeError);
    expect(() => extractPenRequestPath("/ok\r\nBad: 1")).toThrow(TypeError);
  });

  it("streams fetchPenToSink and uploadPenFile through goat-pen with cancellation support", async () => {
    let resolveFetch!: (value: { status: number; headers: Record<string, string>; contentType: string; bytesWritten: number }) => void;
    mocks.fetchToSink.mockReturnValueOnce(new Promise((done) => { resolveFetch = done; }));
    const controller = new AbortController();
    const pending = fetchPenToSink({
      target: penTarget,
      path: "http://pen.invalid/api/assets/tok/doc.pdf",
      sinkPath: "file:///cache/doc.pdf",
      headers: { Accept: "application/pdf", Host: "ignored.example" },
      signal: controller.signal,
    });
    await vi.waitFor(() => expect(mocks.fetchToSink).toHaveBeenCalledOnce());
    const call = mocks.fetchToSink.mock.calls[0]?.[0] as { requestId: string; path: string; headers?: Record<string, string> };
    expect(call.path).toBe("/api/assets/tok/doc.pdf");
    expect(call.headers).toEqual({ Accept: "application/pdf" });
    controller.abort();
    expect(mocks.cancelOpen).toHaveBeenCalledWith(call.requestId);
    resolveFetch({ status: 200, headers: {}, contentType: "application/pdf", bytesWritten: 10 });
    await expect(pending).rejects.toThrow("Request aborted.");

    mocks.upload.mockResolvedValueOnce({
      status: 201,
      headers: { "content-type": "application/json" },
      contentType: "application/json",
      body: '{"ok":true}',
    });
    const uploaded = await uploadPenFile({
      target: penTarget,
      path: "http://pen.invalid/api/attachments/upload?id=1",
      sourcePath: "file:///cache/upload.bin",
      headers: { "Content-Type": "application/octet-stream" },
    });
    expect(uploaded.status).toBe(201);
    expect(mocks.upload).toHaveBeenCalledWith(
      expect.objectContaining({
        nodeId: penTarget.nodeId,
        noisePub: penTarget.noisePub,
        noiseKey: "A".repeat(43),
        relays: ["wss://relay.example"],
        service: "goat2",
        method: "POST",
        path: "/api/attachments/upload?id=1",
        sourcePath: "file:///cache/upload.bin",
        headers: { "Content-Type": "application/octet-stream" },
      }),
    );
  });

  it("caches Pen assets via fetchToSink and reuses cached files on repeat", async () => {
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([0x89, 0x50, 0x4e, 0x47]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    const first = await fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-1/shot.png",
    });
    expect(first).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/[0-9a-f]+\.png$/);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);

    const second = await fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-1/shot.png",
    });
    expect(second).toBe(first);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);
  });

  it("routes pen.invalid GET and POST requests through goat-pen without ever calling fallback fetch", async () => {
    const fallbackFetch = vi.fn(async () => new Response("direct", { status: 200 }));

    // Non-Pen URL uses fallback fetch directly.
    const direct = await penAwareFetch("https://desktop.example/api/health", undefined, fallbackFetch);
    expect(await direct.text()).toBe("direct");
    expect(fallbackFetch).toHaveBeenCalledTimes(1);
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
    expect(mocks.upload).not.toHaveBeenCalled();

    // Pen POST routes via Pen.upload and strips hop-by-hop headers like Content-Length.
    mocks.upload.mockResolvedValueOnce({
      status: 200,
      headers: { "content-type": "application/json" },
      contentType: "application/json",
      body: '{"text":"hello world"}',
    });
    const postResponse = await penAwareFetch(
      "http://pen.invalid/api/voice/environment/transcribe",
      {
        method: "POST",
        headers: { "Content-Type": "application/json", "Content-Length": "12" },
        body: '{"audio":1}',
      },
      fallbackFetch,
    );
    expect(postResponse.status).toBe(200);
    expect(await postResponse.json()).toEqual({ text: "hello world" });
    expect(mocks.upload).toHaveBeenCalledWith(
      expect.objectContaining({
        method: "POST",
        path: "/api/voice/environment/transcribe",
        bodyText: '{"audio":1}',
        headers: { "Content-Type": "application/json" },
      }),
    );

    // Pen GET routes via Pen.fetchToSink and cleans up its temporary file.
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new TextEncoder().encode("hello file"));
      return {
        status: 200,
        headers: { "content-type": "text/plain" },
        contentType: "text/plain",
        bytesWritten: 10,
      };
    });
    const getResponse = await penAwareFetch(
      "http://pen.invalid/api/assets/tok/readme.txt",
      { method: "GET", headers: { Range: "bytes=0-100" } },
      fallbackFetch,
    );
    expect(getResponse.status).toBe(200);
    expect(await getResponse.text()).toBe("hello file");
    expect(mocks.deletedFiles).toHaveLength(1);

    // Fallback fetch was NEVER called with http://pen.invalid.
    expect(fallbackFetch).toHaveBeenCalledTimes(1);
  });

  it("refuses disconnected pen.invalid requests instead of falling through to fallback fetch", async () => {
    mocks.presentations.clear();
    mocks.preparedByEnv.clear();
    const fallbackFetch = vi.fn();
    await expect(
      penAwareFetch("http://pen.invalid/api/voice/transcribe", { method: "POST" }, fallbackFetch),
    ).rejects.toThrow("This computer isn't connected.");
    expect(fallbackFetch).not.toHaveBeenCalled();

    // Direct uploadPenBody helper also routes through Pen.upload.
    mocks.upload.mockResolvedValueOnce({ status: 200, headers: {}, contentType: "", body: "ok" });
    const res = await uploadPenBody({
      target: penTarget,
      path: "/api/voice/prewarm",
      bodyText: "{}",
    });
    expect(res.body).toBe("ok");
  });

  it("strips Origin and Cookie headers on proxied tunnel requests", async () => {
    mocks.fetchToSink.mockResolvedValueOnce({
      status: 200,
      headers: {},
      contentType: "text/plain",
      bytesWritten: 0,
    });
    await fetchPenToSink({
      target: penTarget,
      path: "/api/assets/tok/a.txt",
      sinkPath: "file:///cache/a.txt",
      headers: {
        Accept: "text/plain",
        Origin: "https://evil.example",
        Cookie: "session=secret",
      },
    });
    expect(mocks.fetchToSink).toHaveBeenCalledWith(
      expect.objectContaining({
        headers: { Accept: "text/plain" },
      }),
    );

    mocks.upload.mockResolvedValueOnce({
      status: 200,
      headers: {},
      contentType: "application/json",
      body: "{}",
    });
    await uploadPenBody({
      target: penTarget,
      path: "/api/voice/transcribe",
      headers: {
        "Content-Type": "application/json",
        origin: "https://evil.example",
        cookie: "a=b",
      },
      bodyText: "{}",
    });
    expect(mocks.upload).toHaveBeenCalledWith(
      expect.objectContaining({
        headers: { "Content-Type": "application/json" },
      }),
    );
  });

  it("caps concurrent Pen HTTP tunnel operations to 2 in FIFO order and aborts queued callers without holding a slot", async () => {
    expect(MAX_PEN_HTTP_CONCURRENCY).toBe(2);
    let active = 0;
    let maxActive = 0;
    const startedPaths: string[] = [];
    const resolvers: Array<() => void> = [];

    mocks.fetchToSink.mockImplementation(async (opts: { path: string }) => {
      active += 1;
      maxActive = Math.max(maxActive, active);
      startedPaths.push(opts.path);
      await new Promise<void>((resolve) => {
        resolvers.push(resolve);
      });
      active -= 1;
      return { status: 200, headers: {}, contentType: "application/octet-stream", bytesWritten: 1 };
    });

    const p1 = fetchPenToSink({ target: penTarget, path: "/api/1", sinkPath: "file:///cache/1" });
    const p2 = fetchPenToSink({ target: penTarget, path: "/api/2", sinkPath: "file:///cache/2" });
    const abortQueued = new AbortController();
    const p3 = fetchPenToSink({
      target: penTarget,
      path: "/api/3-aborted",
      sinkPath: "file:///cache/3",
      signal: abortQueued.signal,
    });
    const p4 = fetchPenToSink({ target: penTarget, path: "/api/4", sinkPath: "file:///cache/4" });

    try {
      await vi.waitFor(() => expect(startedPaths).toEqual(["/api/1", "/api/2"]));
      expect(maxActive).toBe(2);

      // Abort p3 while it is waiting in the FIFO queue; it rejects immediately without consuming a slot.
      abortQueued.abort();
      await expect(p3).rejects.toThrow("Request aborted.");
      expect(startedPaths).toEqual(["/api/1", "/api/2"]);

      // Release slot 1 -> p4 enters immediately (p3 never started).
      resolvers.shift()?.();
      await vi.waitFor(() => expect(startedPaths).toEqual(["/api/1", "/api/2", "/api/4"]));
      expect(maxActive).toBe(2);

      // Release remaining active streams.
      resolvers.shift()?.();
      await vi.waitFor(() => expect(resolvers.length).toBeGreaterThanOrEqual(1));
      resolvers.shift()?.();
      await Promise.all([p1, p2, p4]);
      expect(active).toBe(0);
      expect(maxActive).toBe(2);
    } finally {
      while (resolvers.length > 0) resolvers.shift()?.();
      await Promise.allSettled([p1, p2, p3, p4]);
    }
  });

  it("preserves 4xx/5xx GET error bodies in penAwareFetch and never caches non-2xx files in fetchPenAssetToCache", async () => {
    const fallbackFetch = vi.fn();
    const errorJson = '{"error":"unauthorized","message":"Token expired"}';
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new TextEncoder().encode(errorJson));
      return {
        status: 401,
        headers: { "content-type": "application/json" },
        contentType: "application/json",
        bytesWritten: errorJson.length,
      };
    });

    const errResp = await penAwareFetch(
      "http://pen.invalid/api/assets/expired/doc.txt",
      { method: "GET" },
      fallbackFetch,
    );
    expect(errResp.status).toBe(401);
    expect(await errResp.text()).toBe(errorJson);
    expect(mocks.deletedFiles).toHaveLength(1);
    expect(fallbackFetch).not.toHaveBeenCalled();

    // Asset cache must delete the sink file when a 404 body was written so it is never cached as media.
    let sinkUri = "";
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      sinkUri = opts.sinkPath;
      mocks.files.set(opts.sinkPath, new TextEncoder().encode('{"error":"not found"}'));
      return {
        status: 404,
        headers: { "content-type": "application/json" },
        contentType: "application/json",
        bytesWritten: 21,
      };
    });
    await expect(
      fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/missing/img.png" }),
    ).rejects.toThrow("Couldn't load media (404).");
    expect(mocks.files.has(sinkUri)).toBe(false);
    expect(mocks.deletedFiles).toContain(sinkUri);
  });

  it("enforces bounded LRU eviction on the mobile media cache by entry count and total bytes", async () => {
    setPenMediaCacheLimitsForTests({ maxEntries: 2, maxBytes: 10 });
    const mockImage = (bytes: number) => async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array(bytes));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: bytes };
    };

    mocks.fetchToSink
      .mockImplementationOnce(mockImage(4))
      .mockImplementationOnce(mockImage(4))
      .mockImplementationOnce(mockImage(4));

    const uriA = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/a.png" });
    const uriB = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/b.png" });
    // Touch A so B becomes least-recently-used.
    expect(await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/a.png" })).toBe(
      uriA,
    );
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(2);

    // Adding C (4 bytes) exceeds maxEntries=2 and maxBytes=10 -> evicts B, keeps A and C.
    const uriC = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/c.png" });
    expect(mocks.files.has(uriA)).toBe(true);
    expect(mocks.files.has(uriB)).toBe(false);
    expect(mocks.files.has(uriC)).toBe(true);
    expect(mocks.deletedFiles).toContain(uriB);
  });

  it("keeps an in-flight download deduplicated across caller abort and remount without exposing partial files", async () => {
    let finishFetch!: () => void;
    let writtenSinkPath = "";
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      writtenSinkPath = opts.sinkPath;
      // Native sink creates the output file before bytes finish streaming.
      mocks.files.set(opts.sinkPath, new Uint8Array(0));
      await new Promise<void>((resolve) => {
        finishFetch = () => {
          mocks.files.set(opts.sinkPath, new Uint8Array([0x89, 0x50, 0x4e, 0x47]));
          resolve();
        };
      });
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    const abortFirst = new AbortController();
    const first = fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-race/photo.png",
      signal: abortFirst.signal,
    });
    await vi.waitFor(() => expect(mocks.fetchToSink).toHaveBeenCalledTimes(1));

    // Caller 1 unmounts mid-download and aborts its signal.
    abortFirst.abort();
    await expect(first).rejects.toThrow("Request aborted.");

    // Caller 2 remounts immediately while the underlying Pen fetch is still writing.
    let secondSettled = false;
    const second = fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-race/photo.png",
    }).then((uri) => {
      secondSettled = true;
      return uri;
    });

    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(secondSettled).toBe(false);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);

    finishFetch();
    const resolvedUri = await second;
    expect(resolvedUri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/[0-9a-f]+\.png$/);
    expect(mocks.files.get(resolvedUri)?.byteLength).toBe(4);
    expect(writtenSinkPath).not.toBe("");
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);
  });

  it("evicts LRU entries when registering pre-existing disk cache hits after restart", async () => {
    const mockImage = (bytes: number) => async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array(bytes));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: bytes };
    };
    mocks.fetchToSink
      .mockImplementationOnce(mockImage(4))
      .mockImplementationOnce(mockImage(4))
      .mockImplementationOnce(mockImage(4));

    const uriA = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/disk-a.png" });
    const uriB = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/disk-b.png" });
    const uriC = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/disk-c.png" });
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);

    // Simulate app restart: in-memory LRU tracking resets, but files remain on disk.
    resetPenMediaCacheForTests();
    setPenMediaCacheLimitsForTests({ maxEntries: 2, maxBytes: 10 });
    mocks.fetchToSink.mockClear();
    mocks.deletedFiles.length = 0;

    expect(await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/disk-a.png" })).toBe(uriA);
    expect(await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/disk-b.png" })).toBe(uriB);
    expect(await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/disk-c.png" })).toBe(uriC);

    // All three were served from disk without re-downloading, and C's registration evicted A.
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
    expect(mocks.files.has(uriA)).toBe(false);
    expect(mocks.files.has(uriB)).toBe(true);
    expect(mocks.files.has(uriC)).toBe(true);
    expect(mocks.deletedFiles).toContain(uriA);
  });

  it("sweeps orphaned .part-* staging files from a prior process on startup without deleting cached media", async () => {
    const orphanPartUri = "file:///cache/goat-pen-media-cache/deadbeef01234567.png.part-pen-http-oldproc-1";
    const validCachedUri = "file:///cache/goat-pen-media-cache/keepme0123456789.png";
    mocks.files.set(orphanPartUri, new Uint8Array([1, 2]));
    mocks.files.set(validCachedUri, new Uint8Array([3, 4, 5, 6]));

    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([7, 8, 9, 10]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/fresh-after-crash.png" });

    expect(mocks.files.has(orphanPartUri)).toBe(false);
    expect(mocks.deletedFiles).toContain(orphanPartUri);
    expect(mocks.files.has(validCachedUri)).toBe(true);
  });
});
