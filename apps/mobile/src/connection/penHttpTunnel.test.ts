import { readFilePreviewResponse } from "@goat2/client/workspace-file-read";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  openSocket: vi.fn(),
  closeSocket: vi.fn(),
  sendSpeech: vi.fn(),
  getItemAsync: vi.fn(),
  allowedRelays: vi.fn(),
  fetchToSink: vi.fn(),
  upload: vi.fn(),
  cancelOpen: vi.fn(),
  evictPenTunnelSessions: vi.fn(async () => 0),
  registerMediaProxyRoute: vi.fn(),
  unregisterMediaProxyRoute: vi.fn(),
  penOwnerGeneration: vi.fn((_owner: string) => 1),
  commitPenOwnerRetirement: vi.fn((_owner: string) => 2),
  sweepPenOwner: vi.fn((_owner: string, _belowGen: number): unknown => 0),
  retireRustPenTunnels: vi.fn(async () => undefined),
  rustStarted: false,
  files: new Map<string, Uint8Array>(),
  modifiedAt: new Map<string, number>(),
  deletedFiles: [] as string[],
  presentations: new Map<string, { readonly connection: { readonly phase: string } }>(),
  preparedByEnv: new Map<string, Option.Option<{ readonly target: unknown; readonly httpBaseUrl: string }>>(),
}));

vi.mock("expo-secure-store", () => ({
  getItemAsync: mocks.getItemAsync,
}));
vi.mock("expo-crypto", async () => {
  const { createHash } = await import("node:crypto");
  return {
    CryptoDigestAlgorithm: { SHA256: "SHA-256" },
    digestStringAsync: async (_algorithm: string, text: string) =>
      createHash("sha256").update(text).digest("hex"),
  };
});

vi.mock("./penRelays", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./penRelays")>()),
  loadPenRelays: mocks.allowedRelays,
}));
vi.mock("./penShell", () => ({ goFreeLanCandidates: async (_nodeId: string) => [] }));
// The Rust socket adapter speech dials with (GoatPenRs), its calls recorded on the shared spies.
vi.mock("./penTransportBridge", () => ({
  resolveRustPenAdapter: async () => ({
    compiledRelays: () => ["wss://relay.example"],
    openSocket: mocks.openSocket,
    closeSocket: mocks.closeSocket,
    sendSpeech: mocks.sendSpeech,
    sendText: vi.fn(async () => undefined),
    cancelOpen: mocks.cancelOpen,
    onSocketMessage: () => () => undefined,
    onSocketClose: () => () => undefined,
  }),
}));
// The process-wide Rust tunnel retirement a cleanup runs when no Rust HTTP service started (penRustPaths.ts).
vi.mock("./penRustPaths", () => ({ retireRustPenTunnels: mocks.retireRustPenTunnels }));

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
    get modificationTime(): number | null {
      return mocks.files.has(this.uri) ? (mocks.modifiedAt.get(this.uri) ?? null) : null;
    }
    async bytes(): Promise<Uint8Array> {
      return mocks.files.get(this.uri) ?? new Uint8Array();
    }
    async text(): Promise<string> {
      return Buffer.from(await this.bytes()).toString("utf8");
    }
    write(content: Uint8Array | string): void {
      const bytes = typeof content === "string" ? new TextEncoder().encode(content) : new Uint8Array(content);
      mocks.files.set(this.uri, bytes);
    }
    async move(destination: File | Directory): Promise<void> {
      const targetUri =
        destination instanceof Directory
          ? `${destination.uri}/${this.name}`
          : destination.uri;
      const data = mocks.files.get(this.uri);
      if (data === undefined) throw new Error("Source file does not exist");
      mocks.files.delete(this.uri);
      mocks.files.set(targetUri, data);
    }
    delete(): void {
      mocks.deletedFiles.push(this.uri);
      mocks.files.delete(this.uri);
      mocks.modifiedAt.delete(this.uri);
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

vi.mock("./environment-owned-data-cleanup", () => ({ layerEnvironmentOwnedDataCleanup: {} }));
vi.mock("../lib/runtime", () => ({ runtime: {} }));

import { fetchMobileAccountStatus } from "../features/settings/goat2AccountClient";
import { penServicesLaunch, resetPenServicesSwitchForTests } from "../lib/penServicesSwitch";
import { createMemoryKvBackend } from "../persistence/hot-shell-store";
import { runMemoryTrimHooks } from "../lib/memoryWarningHooks";
import { setPenHttpMediaNativeForTests, type PenHttpMediaNative } from "./penHttpMediaBackend";
import {
  evictMediaMemoryAndStaleDiskCache,
  openPenSpeech,
  extractPenRequestPath,
  fetchPenAssetToCache,
  fetchPenToSink,
  isPenHttpTunnelEnabled,
  isPenHttpUrl,
  isPenSpeechPath,
  isPenTarget,
  isRetirablePenOwner,
  MAX_PEN_HTTP_CONCURRENCY,
  MAX_PEN_HTTP_VIDEO_CONCURRENCY,
  peekPenMediaStreamUrl,
  penAwareFetch,
  PenHttpStreamEvictedError,
  PenOwnerRetiredError,
  penOwnerEpoch,
  peekPenAssetCache,
  retirePenOwnerMedia,
  promotePenAssetFetch,
  evictNativePenTunnelSessions,
  resetPenHttpAfterResume,
  resetPenMediaCacheForTests,
  resolvePenMediaStreamUrl,
  setPenHttpTunnelEnabled,
  setPenMediaCacheLimitsForTests,
  PEN_MEDIA_CACHE_MAX_AGE_MS,
  PEN_MEDIA_RECENT_USE_MS,
  trimPenMediaDiskCache,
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

/**
 * A fake GoatPenRs.HttpMedia. Requests arrive as JSON in the options shape the tunnel builds and are handed to the
 * shared spies, whose results go back as JSON; owner calls are synchronous as in Rust (svc/owner_gen.rs).
 */
function fakeHttpMedia(): PenHttpMediaNative {
  const run = (spy: (options: never) => unknown) => async (json: string) => {
    mocks.rustStarted = true;
    return JSON.stringify(await spy(JSON.parse(json) as never));
  };
  return {
    version: () => 1,
    started: () => mocks.rustStarted,
    compiledRelays: () => ["wss://relay.example"],
    ownerGeneration: (owner) => {
      mocks.rustStarted = true;
      return mocks.penOwnerGeneration(owner);
    },
    fetchToSink: run(mocks.fetchToSink),
    upload: run(mocks.upload),
    registerMediaProxyRoute: async (json) => {
      mocks.rustStarted = true;
      return JSON.stringify({ url: await mocks.registerMediaProxyRoute(JSON.parse(json)) });
    },
    unregisterMediaProxyRoute: (url) => void mocks.unregisterMediaProxyRoute(url),
    cancel: (requestId) => {
      void mocks.cancelOpen(requestId);
      return true;
    },
    evict: () => {
      void mocks.evictPenTunnelSessions();
      return 0;
    },
    commitOwnerRetirement: (owner) => mocks.commitPenOwnerRetirement(owner),
    sweepOwner: (owner, belowGen) => {
      mocks.sweepPenOwner(owner, belowGen);
      return 0;
    },
  };
}

beforeEach(() => {
  setPenHttpTunnelEnabled(null);
  // GoatPenRs.HttpMedia, the only backend (L3-A); penHttpTunnel.rustSwitch.test.ts covers its switch lifecycle.
  mocks.rustStarted = false;
  setPenHttpMediaNativeForTests(fakeHttpMedia());
  resetPenServicesSwitchForTests();
  penServicesLaunch({
    kv: createMemoryKvBackend(),
    isDurable: () => true,
    isForeground: () => true,
    subscribeAppState: () => ({ remove: () => undefined }),
    native: () => ({ HttpMedia: { version: () => 1 } }),
    reportError: (error) => {
      throw error;
    },
  });
  resetPenMediaCacheForTests();
  mocks.getItemAsync.mockReset().mockResolvedValue("A".repeat(43));
  mocks.allowedRelays.mockReset().mockResolvedValue(["wss://relay.example"]);
  mocks.openSocket.mockReset();
  mocks.closeSocket.mockReset().mockResolvedValue(undefined);
  mocks.sendSpeech.mockReset().mockResolvedValue(undefined);
  mocks.fetchToSink.mockReset();
  mocks.upload.mockReset();
  mocks.cancelOpen.mockReset().mockResolvedValue(undefined);
  mocks.registerMediaProxyRoute.mockReset();
  mocks.unregisterMediaProxyRoute.mockReset().mockResolvedValue(undefined);
  mocks.penOwnerGeneration.mockReset().mockReturnValue(1);
  mocks.commitPenOwnerRetirement.mockReset().mockReturnValue(2);
  mocks.sweepPenOwner.mockReset().mockReturnValue(0);
  mocks.retireRustPenTunnels.mockClear();
  mocks.files.clear();
  mocks.modifiedAt.clear();
  mocks.deletedFiles.length = 0;
  mocks.presentations.clear();
  mocks.preparedByEnv.clear();
  mocks.presentations.set(envId, { connection: { phase: "connected" } });
  mocks.preparedByEnv.set(
    envId,
    Option.some({ target: penTarget, httpBaseUrl: "http://pen.invalid" }),
  );
});

describe("tunneled GET response bodies", () => {
  // The mobile fetch polyfill reads a buffer as one character per byte, even for JSON.
  class MobileResponse extends Response {
    constructor(body?: BodyInit | null, init?: ResponseInit) {
      super(body, init);
      // React Native whatwg-fetch only exposes buffered body methods.
      Object.defineProperty(this, "body", { value: undefined });
      if (ArrayBuffer.isView(body) || body instanceof ArrayBuffer) {
        this.text = async () => {
          const bytes = new Uint8Array(await this.arrayBuffer());
          return Array.from(bytes, (byte) => String.fromCharCode(byte)).join("");
        };
      }
    }

    override async json(): Promise<unknown> {
      return JSON.parse(await this.text());
    }
  }

  beforeEach(() => {
    vi.stubGlobal("Response", MobileResponse);
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  function sink(bytes: Uint8Array, contentType: string, headers: Record<string, string> = {}, status = 200) {
    mocks.fetchToSink.mockImplementationOnce(async ({ sinkPath }: { sinkPath: string }) => {
      mocks.files.set(sinkPath, bytes);
      return { status, headers, contentType, bytesWritten: bytes.length };
    });
  }

  it.each(["김병준", "홍길동", "山田太郎", "李小龙", "별🌏"])("preserves account name %s", async (displayName) => {
    const payload = { authenticated: true, account: { accountId: "account-1", displayName } };
    sink(new TextEncoder().encode(JSON.stringify(payload)), "application/json");
    const status = await fetchMobileAccountStatus(penTarget);
    expect(status.account?.displayName).toBe(displayName);
    expect(mocks.fetchToSink).toHaveBeenCalledWith(expect.objectContaining({ path: "/api/account/status" }));
    expect(mocks.files.size).toBe(0);
  });

  const url = "http://pen.invalid/api/example";
  const message = "김병준 홍길동 日本語 中文 🌏";
  it.each([
    [200, "text/plain", message],
    [200, "text/markdown", "# " + message],
    [206, "text/csv", "name,value\n1," + message],
    [206, "text/html", "<p>" + message + "</p>"],
    [200, "text/plain", ""],
  ] as const)("previews streamless Pen GET %i %s", async (status, type, text) => {
    sink(new TextEncoder().encode(text), type, {}, status);
    const init = status === 206 ? { headers: { Range: "bytes=0-1048576" } } : undefined;
    const response = await penAwareFetch(url, init, vi.fn(), { target: penTarget });
    expect(mocks.files.size).toBe(0);
    await expect(readFilePreviewResponse(response, new AbortController().signal)).resolves.toEqual({
      text,
      truncated: false,
    });
  });

  it("preserves binary GET bytes through blob()", async () => {
    const bytes = Uint8Array.of(0, 0xff, 0x80);
    sink(bytes, "application/octet-stream");
    const response = await penAwareFetch(url, undefined, vi.fn(), { target: penTarget });
    expect(new Uint8Array(await (await response.blob()).arrayBuffer())).toEqual(bytes);
  });

  it.each(["text/plain", "application/xml", "application/example+xml", "application/javascript"])(
    "reads %s from the headers as UTF-8",
    async (type) => {
      sink(new TextEncoder().encode(message), "", { "Content-Type": type + "; charset=utf-8" });
      const response = await penAwareFetch(url, undefined, vi.fn(), { target: penTarget });
      expect(await response.text()).toBe(message);
    },
  );

  it("decodes structured JSON without a global decoder", async () => {
    sink(new TextEncoder().encode(JSON.stringify({ message })), "Application/Problem+JSON; charset=UTF-8");
    vi.stubGlobal("TextDecoder", undefined);
    const response = await penAwareFetch(url, undefined, vi.fn(), { target: penTarget });
    expect(await response.json()).toEqual({ message });
  });

  it("uses an explicit JSON request when the response omits its type", async () => {
    sink(new TextEncoder().encode(JSON.stringify({ message })), "");
    const response = await penAwareFetch(url, { headers: { Accept: "application/json" } }, vi.fn(), {
      target: penTarget,
    });
    expect(await response.json()).toEqual({ message });
  });

  it("decodes JSON error messages and preserves the status", async () => {
    sink(new TextEncoder().encode(JSON.stringify({ message })), "application/json", {}, 403);
    await expect(fetchMobileAccountStatus(penTarget)).rejects.toThrow(message);
  });

  it.each([
    [206, { "Content-Range": "bytes 0-1/3" }, [0xea, 0xb9]],
    [200, { "Content-Encoding": "gzip" }, [0x1f, 0x8b, 0x08]],
  ] as const)("preserves partial or encoded text bytes (%i)", async (status, headers, values) => {
    const bytes = new Uint8Array(values);
    sink(bytes, "text/plain", headers, status);
    const response = await penAwareFetch(url, undefined, vi.fn(), { target: penTarget });
    expect(response.status).toBe(status);
    expect(new Uint8Array(await response.arrayBuffer())).toEqual(bytes);
  });

  it.each([
    ["image/png", [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]],
    ["application/zip", [0x50, 0x4b, 3, 4, 0, 0xff, 0x80]],
    ["application/pdf", [0x25, 0x50, 0x44, 0x46, 0xff]],
    ["", [0, 0xfe, 0xff]],
  ] as const)("keeps %s bytes intact", async (type, values) => {
    const bytes = new Uint8Array(values);
    sink(bytes, type);
    const init = type ? { headers: { Accept: "application/json" } } : undefined;
    const response = await penAwareFetch(url, init, vi.fn(), { target: penTarget });
    expect(new Uint8Array(await response.arrayBuffer())).toEqual(bytes);
  });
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

  it("B1: reserves a fast slot so large in-flight videos never block images or previews", async () => {
    expect(MAX_PEN_HTTP_VIDEO_CONCURRENCY).toBe(1);
    const startedPaths: string[] = [];
    const videoResolvers = new Map<string, () => void>();

    mocks.fetchToSink.mockImplementation(async (opts: { path: string; sinkPath: string }) => {
      startedPaths.push(opts.path);
      if (opts.path.endsWith(".mp4")) {
        await new Promise<void>((resolve) => {
          videoResolvers.set(opts.path, () => {
            mocks.files.set(opts.sinkPath, new Uint8Array(10));
            resolve();
          });
        });
        return { status: 200, headers: {}, contentType: "video/mp4", bytesWritten: 10 };
      }
      mocks.files.set(opts.sinkPath, new Uint8Array([0x89, 0x50, 0x4e, 0x47]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    // Queue two large videos first; video lane cap (1) must hold v2 back so slot 2 stays open for images.
    const v1 = fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/tok-v1/big1.mp4" });
    const v2 = fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/tok-v2/big2.mp4" });
    try {
      await vi.waitFor(() => expect(startedPaths).toEqual(["/api/assets/tok-v1/big1.mp4"]));

      // Image arrives while both videos are still unresolved -> must complete IMMEDIATELY!
      const imageUri = await fetchPenAssetToCache({
        target: penTarget,
        relativeUrl: "/api/assets/tok-img/preview.png",
      });
      expect(imageUri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/[0-9a-f]+\.png$/);
      expect(videoResolvers.has("/api/assets/tok-v2/big2.mp4")).toBe(false);

      // Finish videos cleanly.
      videoResolvers.get("/api/assets/tok-v1/big1.mp4")?.();
      await v1;
      await vi.waitFor(() => expect(videoResolvers.has("/api/assets/tok-v2/big2.mp4")).toBe(true));
      videoResolvers.get("/api/assets/tok-v2/big2.mp4")?.();
      await v2;
    } finally {
      for (const resolve of videoResolvers.values()) resolve();
      await Promise.allSettled([v1, v2]);
    }
  });

  it("B2: prioritizes visible (high-priority) media and supports dynamic promotion over offscreen media", async () => {
    const startedPaths: string[] = [];
    const resolvers: Array<() => void> = [];

    mocks.fetchToSink.mockImplementation(async (opts: { path: string; sinkPath: string }) => {
      startedPaths.push(opts.path);
      await new Promise<void>((resolve) => {
        resolvers.push(() => {
          mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
          resolve();
        });
      });
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    // Occupy both HTTP tunnel slots.
    const active1 = fetchPenToSink({ target: penTarget, path: "/api/assets/a1/1.png", sinkPath: "file:///cache/1.png" });
    const active2 = fetchPenToSink({ target: penTarget, path: "/api/assets/a2/2.png", sinkPath: "file:///cache/2.png" });
    let offscreen1!: Promise<string>;
    let offscreen2!: Promise<string>;
    let visible!: Promise<string>;
    try {
      await vi.waitFor(() => expect(startedPaths).toEqual(["/api/assets/a1/1.png", "/api/assets/a2/2.png"]));

      // Queue two offscreen images, then a visible image, then promote offscreen2 as if scrolled into view.
      offscreen1 = fetchPenAssetToCache({
        target: penTarget,
        relativeUrl: "/api/assets/off1/offscreen1.png",
        priority: "low",
      });
      offscreen2 = fetchPenAssetToCache({
        target: penTarget,
        relativeUrl: "/api/assets/off2/offscreen2.png",
        priority: "low",
      });
      visible = fetchPenAssetToCache({
        target: penTarget,
        relativeUrl: "/api/assets/vis/visible.png",
        priority: "high",
      });
      // Wait for queued waiters to register before promoting offscreen2.
      await new Promise((resolve) => setTimeout(resolve, 10));
      promotePenAssetFetch(penTarget, "/api/assets/off2/offscreen2.png", "high");

      // Release slot 1 -> offscreen2 (promoted to high, earlier seq) or visible (high) starts before offscreen1 (low).
      resolvers.shift()?.();
      await vi.waitFor(() => expect(startedPaths).toHaveLength(3));
      expect(startedPaths[2]).toBe("/api/assets/off2/offscreen2.png");

      // Release slot 2 -> visible (high) starts next, still ahead of offscreen1 (low).
      resolvers.shift()?.();
      await vi.waitFor(() => expect(startedPaths).toHaveLength(4));
      expect(startedPaths[3]).toBe("/api/assets/vis/visible.png");

      // Release remaining -> offscreen1 starts last.
      resolvers.shift()?.();
      await vi.waitFor(() => expect(startedPaths).toHaveLength(5));
      expect(startedPaths[4]).toBe("/api/assets/off1/offscreen1.png");
    } finally {
      while (resolvers.length > 0) {
        resolvers.shift()?.();
        await Promise.resolve();
      }
      await Promise.allSettled([active1, active2, offscreen1, offscreen2, visible]);
    }
  });

  it("C1: keeps image and video caches separate so large videos never evict cached images", async () => {
    setPenMediaCacheLimitsForTests({
      maxEntries: 2,
      maxBytes: 10,
      video: { maxEntries: 2, maxBytes: 20 },
    });

    mocks.fetchToSink.mockImplementation(async (opts: { path: string; sinkPath: string }) => {
      const isVideo = opts.path.endsWith(".mp4");
      const size = isVideo ? 10 : 4;
      mocks.files.set(opts.sinkPath, new Uint8Array(size));
      return {
        status: 200,
        headers: {},
        contentType: isVideo ? "video/mp4" : "image/png",
        bytesWritten: size,
      };
    });

    const imgA = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/t1/a.png" });
    const imgB = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/t2/b.png" });
    const vid1 = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/t3/v1.mp4" });
    const vid2 = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/t4/v2.mp4" });
    const vid3 = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/t5/v3.mp4" });

    // Video cache evicted vid1 to stay within video limits, while BOTH images remain cached and untouched.
    expect(mocks.files.has(vid1)).toBe(false);
    expect(mocks.files.has(vid2)).toBe(true);
    expect(mocks.files.has(vid3)).toBe(true);
    expect(mocks.files.has(imgA)).toBe(true);
    expect(mocks.files.has(imgB)).toBe(true);

    // Re-fetching images hits disk cache with 0 network calls.
    const callsBefore = mocks.fetchToSink.mock.calls.length;
    expect(await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/t1/a.png" })).toBe(imgA);
    expect(await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/t2/b.png" })).toBe(imgB);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(callsBefore);
  });

  it("D3: resumes an interrupted partial download via HTTP Range 206 + strong ETag If-Range instead of restarting from byte 0", async () => {
    const fullBytes = new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    const strongETag = '"vid-v1-strong"';
    let attempt = 0;

    mocks.fetchToSink.mockImplementation(
      async (opts: { sinkPath: string; headers?: Record<string, string>; appendOn206?: boolean }) => {
        attempt += 1;
        if (attempt === 1) {
          // Simulate the native fetch writing partial 4 bytes + strong ETag sidecar before relay drop.
          mocks.files.set(opts.sinkPath, fullBytes.slice(0, 4));
          mocks.files.set(`${opts.sinkPath}.etag`, new TextEncoder().encode(strongETag));
          throw new Error("penbridge: http fetch body: unexpected EOF");
        }
        expect(opts.headers?.Range).toBe("bytes=4-");
        expect(opts.headers?.["If-Range"]).toBe(strongETag);
        if (opts.appendOn206) {
          const prev = mocks.files.get(opts.sinkPath) ?? new Uint8Array();
          const merged = new Uint8Array(prev.byteLength + 6);
          merged.set(prev, 0);
          merged.set(fullBytes.slice(4), prev.byteLength);
          mocks.files.set(opts.sinkPath, merged);
        } else {
          mocks.files.set(opts.sinkPath, fullBytes.slice(4));
        }
        return {
          status: 206,
          headers: {
            etag: strongETag,
            "content-range": "bytes 4-9/10",
            "content-length": "6",
            "accept-ranges": "bytes",
          },
          contentType: "video/mp4",
          bytesWritten: 6,
        };
      },
    );

    const uri = await fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-resume/clip.mp4",
    });
    expect(attempt).toBe(2);
    expect(uri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/videos\/[0-9a-f]+\.mp4$/);
    expect(mocks.files.get(uri)).toEqual(fullBytes);
  });

  it("D4: recovers cleanly from HTTP 416 Range Not Satisfiable by resetting partial file and retrying from byte 0", async () => {
    const fullBytes = new Uint8Array([10, 20, 30, 40]);
    const strongETag = '"shrunk-v1"';
    let attempt = 0;
    mocks.fetchToSink.mockImplementation(
      async (opts: { sinkPath: string; headers?: Record<string, string> }) => {
        attempt += 1;
        if (attempt === 1) {
          mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4, 5, 6]));
          mocks.files.set(`${opts.sinkPath}.etag`, new TextEncoder().encode(strongETag));
          throw new Error("penbridge: http fetch idle timeout");
        }
        if (attempt === 2) {
          expect(opts.headers?.Range).toBe("bytes=6-");
          expect(opts.headers?.["If-Range"]).toBe(strongETag);
          return {
            status: 416,
            headers: { "content-range": "bytes */4" },
            contentType: "text/plain",
            bytesWritten: 0,
          };
        }
        expect(opts.headers?.Range).toBeUndefined();
        expect(opts.headers?.["If-Range"]).toBeUndefined();
        mocks.files.set(opts.sinkPath, fullBytes);
        return {
          status: 200,
          headers: { "content-length": "4", etag: '"shrunk-v2"' },
          contentType: "video/mp4",
          bytesWritten: 4,
        };
      },
    );

    const uri = await fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-416/shrunk.mp4",
    });
    expect(attempt).toBe(3);
    expect(mocks.files.get(uri)).toEqual(fullBytes);
  });

  it("D5 (P1 validator safety): never splices bytes without a strong ETag or when the file mutates mid-download", async () => {
    const v1Bytes = new Uint8Array([1, 1, 1, 1, 1, 1, 1, 1]);
    const v2Bytes = new Uint8Array([2, 2, 2, 2, 2, 2, 2, 2]);
    let attempt = 0;

    // 1. File mutates mid-download: server ignores Range due to If-Range mismatch and returns 200 OK full v2.
    mocks.fetchToSink.mockImplementation(
      async (opts: { sinkPath: string; headers?: Record<string, string> }) => {
        attempt += 1;
        if (attempt === 1) {
          mocks.files.set(opts.sinkPath, v1Bytes.slice(0, 4));
          mocks.files.set(`${opts.sinkPath}.etag`, new TextEncoder().encode('"v1"'));
          throw new Error("penbridge: http fetch body: unexpected EOF");
        }
        expect(opts.headers?.Range).toBe("bytes=4-");
        expect(opts.headers?.["If-Range"]).toBe('"v1"');
        mocks.files.set(opts.sinkPath, v2Bytes);
        return {
          status: 200,
          headers: { etag: '"v2"', "content-length": "8" },
          contentType: "video/mp4",
          bytesWritten: 8,
        };
      },
    );
    const mutatedUri = await fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-mutated/clip.mp4",
    });
    expect(attempt).toBe(2);
    expect(mocks.files.get(mutatedUri)).toEqual(v2Bytes);

    // 2. Partial file without a strong ETag validator is discarded (never sends bare Range).
    let noEtagAttempts = 0;
    mocks.fetchToSink.mockImplementation(
      async (opts: { sinkPath: string; headers?: Record<string, string> }) => {
        noEtagAttempts += 1;
        if (noEtagAttempts === 1) {
          mocks.files.set(opts.sinkPath, v1Bytes.slice(0, 4));
          // Weak ETag sidecar (or absent) must NOT authorize resume.
          mocks.files.set(`${opts.sinkPath}.etag`, new TextEncoder().encode('W/"weak"'));
          throw new Error("penbridge: http fetch body: unexpected EOF");
        }
        expect(opts.headers?.Range).toBeUndefined();
        expect(opts.headers?.["If-Range"]).toBeUndefined();
        mocks.files.set(opts.sinkPath, v2Bytes);
        return { status: 200, headers: { "content-length": "8" }, contentType: "video/mp4", bytesWritten: 8 };
      },
    );
    await expect(
      fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/tok-no-etag/clip.mp4" }),
    ).rejects.toThrow("unexpected EOF");
    const retryUri = await fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-no-etag/clip.mp4",
    });
    expect(noEtagAttempts).toBe(2);
    expect(mocks.files.get(retryUri)).toEqual(v2Bytes);
  });

  it("A1: resolves Pen videos to a loopback HTTP Range proxy URL immediately without full upfront download", async () => {
    mocks.registerMediaProxyRoute.mockResolvedValueOnce(
      "http://127.0.0.1:49152/m/secret-token/route-1/clip.mp4",
    );

    const streamUrl = await resolvePenMediaStreamUrl({
      target: penTarget,
      relativeUrl: "/api/assets/tok-stream-1/clip.mp4",
    });
    expect(streamUrl).toBe("http://127.0.0.1:49152/m/secret-token/route-1/clip.mp4");
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
    expect(peekPenMediaStreamUrl(penTarget, "/api/assets/tok-stream-1/clip.mp4")).toBe(streamUrl);

    // Repeat call for the exact same token path reuses the registered proxy URL.
    expect(
      await resolvePenMediaStreamUrl({
        target: penTarget,
        relativeUrl: "/api/assets/tok-stream-1/clip.mp4",
      }),
    ).toBe(streamUrl);
    expect(mocks.registerMediaProxyRoute).toHaveBeenCalledTimes(1);

    // A re-minted token registers a fresh proxy route instead of reusing the expired token route.
    mocks.registerMediaProxyRoute.mockResolvedValueOnce(
      "http://127.0.0.1:49152/m/secret-token/route-2/clip.mp4",
    );
    const refreshedUrl = await resolvePenMediaStreamUrl({
      target: penTarget,
      relativeUrl: "/api/assets/tok-stream-2/clip.mp4",
    });
    expect(refreshedUrl).toBe("http://127.0.0.1:49152/m/secret-token/route-2/clip.mp4");
    expect(mocks.registerMediaProxyRoute).toHaveBeenCalledTimes(2);
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
  });

  it("restarts from byte 0 when a resumed 206 leaves a staging file of the wrong size", async () => {
    // A sink that holds only the 206 tail (appendOn206 not applied): fetchPenAssetToCache detects the size mismatch
    // (6 !== 10), discards the partial file and restarts cleanly from byte 0.
    const fullBytes = new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    const strongETag = '"old-bin-v1"';
    let attempt = 0;
    mocks.fetchToSink.mockImplementation(
      async (opts: { sinkPath: string; headers?: Record<string, string> }) => {
        attempt += 1;
        if (attempt === 1) {
          mocks.files.set(opts.sinkPath, fullBytes.slice(0, 4));
          mocks.files.set(`${opts.sinkPath}.etag`, new TextEncoder().encode(strongETag));
          throw new Error("penbridge: http fetch body: unexpected EOF");
        }
        if (attempt === 2) {
          expect(opts.headers?.Range).toBe("bytes=4-");
          expect(opts.headers?.["If-Range"]).toBe(strongETag);
          // Old native binary overwrites sinkPath with ONLY the 6 tail bytes (ignores appendOn206).
          mocks.files.set(opts.sinkPath, fullBytes.slice(4));
          return {
            status: 206,
            headers: { etag: strongETag, "content-range": "bytes 4-9/10", "content-length": "6" },
            contentType: "video/mp4",
            bytesWritten: 6,
          };
        }
        expect(opts.headers?.Range).toBeUndefined();
        mocks.files.set(opts.sinkPath, fullBytes);
        return {
          status: 200,
          headers: { etag: strongETag, "content-length": "10" },
          contentType: "video/mp4",
          bytesWritten: 10,
        };
      },
    );

    const recoveredUri = await fetchPenAssetToCache({
      target: penTarget,
      relativeUrl: "/api/assets/tok-old-append/clip.mp4",
    });
    expect(attempt).toBe(3);
    expect(mocks.files.get(recoveredUri)).toEqual(fullBytes);
  });
});

describe("Pen HTTP after resume", () => {
  // The native fetch rejects once the resume path cancels its request, as Rust does.
  const stalledUntilCancelled = () => {
    let requestId = "";
    mocks.fetchToSink.mockImplementationOnce((opts: { requestId: string }) => {
      requestId = opts.requestId;
      return new Promise((_resolve, reject) => {
        mocks.cancelOpen.mockImplementationOnce(async (id: string) => {
          if (id === requestId) reject(new Error("penbridge: open cancelled"));
        });
      });
    });
    return () => requestId;
  };

  it("cancels a download that spanned the background and retries it once without an error", async () => {
    const firstId = stalledUntilCancelled();
    mocks.fetchToSink.mockResolvedValueOnce({ status: 200, headers: {}, contentType: "application/pdf", bytesWritten: 7 });
    const pending = fetchPenToSink({ target: penTarget, path: "/api/assets/tok/doc.pdf", sinkPath: "file:///cache/doc.pdf" });
    await vi.waitFor(() => expect(mocks.fetchToSink).toHaveBeenCalledOnce());
    // A stream that started after the cutoff is not touched.
    expect(resetPenHttpAfterResume({ startedBeforeMs: 0 })).toBe(0);
    expect(resetPenHttpAfterResume({ startedBeforeMs: Date.now() + 1 })).toBe(1);
    await expect(pending).resolves.toMatchObject({ status: 200, bytesWritten: 7 });
    expect(mocks.cancelOpen).toHaveBeenCalledWith(firstId());
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(2);
    const retry = mocks.fetchToSink.mock.calls[1]?.[0] as { requestId: string; path: string };
    expect(retry.path).toBe("/api/assets/tok/doc.pdf");
    expect(retry.requestId).not.toBe(firstId());
  });

  it("retries only once: a second cancellation reaches the caller as a retryable error", async () => {
    stalledUntilCancelled();
    const pending = fetchPenToSink({ target: penTarget, path: "/api/assets/tok/doc.pdf", sinkPath: "file:///cache/doc.pdf" });
    await vi.waitFor(() => expect(mocks.fetchToSink).toHaveBeenCalledOnce());
    stalledUntilCancelled();
    resetPenHttpAfterResume({ startedBeforeMs: Date.now() + 1 });
    await vi.waitFor(() => expect(mocks.fetchToSink).toHaveBeenCalledTimes(2));
    resetPenHttpAfterResume({ startedBeforeMs: Date.now() + 1 });
    await expect(pending).rejects.toBeInstanceOf(PenHttpStreamEvictedError);
  });

  it("an image whose staged download was cancelled on resume still resolves, with no error shown", async () => {
    stalledUntilCancelled();
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([0x89, 0x50, 0x4e, 0x47]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });
    const pending = fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/tok-resume/shot.png" });
    await vi.waitFor(() => expect(mocks.fetchToSink).toHaveBeenCalledOnce());
    resetPenHttpAfterResume({ startedBeforeMs: Date.now() + 1 });
    await expect(pending).resolves.toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/[0-9a-f]+\.png$/);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(2);
  });


  it("drops the Rust HTTP service's pooled tunnel sessions so the next request dials fresh", async () => {
    mocks.rustStarted = true;
    mocks.evictPenTunnelSessions.mockClear();
    expect(resetPenHttpAfterResume({ startedBeforeMs: Date.now() })).toBe(0);
    await vi.waitFor(() => expect(mocks.evictPenTunnelSessions).toHaveBeenCalledOnce());
    expect(mocks.retireRustPenTunnels).not.toHaveBeenCalled();
  });

  it("retires only the Rust relay tunnels and starts no HTTP service when none runs", async () => {
    mocks.evictPenTunnelSessions.mockClear();
    // No request is in flight: a zero cutoff resets the same state without reading the clock.
    expect(resetPenHttpAfterResume({ startedBeforeMs: 0 })).toBe(0);
    await evictNativePenTunnelSessions();
    expect(mocks.evictPenTunnelSessions).not.toHaveBeenCalled();
    expect(mocks.retireRustPenTunnels).toHaveBeenCalled();
    expect(mocks.rustStarted).toBe(false);
  });

  it("forgets loopback media-proxy URLs so the next play registers a fresh route", async () => {
    mocks.registerMediaProxyRoute
      .mockResolvedValueOnce("http://127.0.0.1:49152/m/secret-token/route-1/clip.mp4")
      .mockResolvedValueOnce("http://127.0.0.1:49153/m/secret-token/route-2/clip.mp4");
    const input = { target: penTarget, relativeUrl: "/api/assets/tok-resume/clip.mp4" };
    expect(await resolvePenMediaStreamUrl(input)).toContain("route-1");
    expect(await resolvePenMediaStreamUrl(input)).toContain("route-1");
    resetPenHttpAfterResume({ startedBeforeMs: Date.now() });
    expect(peekPenMediaStreamUrl(penTarget, input.relativeUrl)).toBeNull();
    expect(await resolvePenMediaStreamUrl(input)).toContain("route-2");
    expect(mocks.registerMediaProxyRoute).toHaveBeenCalledTimes(2);
  });
});

it("keeps paired speech on its own socket and refuses other routes", async () => {
  const signal = new AbortController().signal;
  await expect(openPenSpeech(penTarget, "/ws", signal)).rejects.toThrow("Invalid speech path");
  expect(mocks.openSocket).not.toHaveBeenCalled();
  mocks.openSocket.mockResolvedValue("voice");
  const socket = await openPenSpeech(penTarget, "/ws/speech/live/live-1", signal);
  expect(mocks.openSocket).toHaveBeenCalledWith(expect.objectContaining({
    path: "/ws/speech/live/live-1", nodeId: penTarget.nodeId, service: "goat2",
  }));
  await socket.send("AQACAA==");
  expect(mocks.sendSpeech).toHaveBeenCalledWith("voice", "AQACAA==");
  await socket.close();
  expect(mocks.closeSocket).toHaveBeenCalledWith("voice", 1000, "");
});

it("opens the Live v2 socket route of the paired computer", async () => {
  const signal = new AbortController().signal;
  mocks.openSocket.mockResolvedValue("live-v2");
  const path = "/ws/speech/live/v2/live-0123456789abcdef0123456789abcdef";
  const socket = await openPenSpeech(penTarget, path, signal);
  expect(mocks.openSocket).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ path, nodeId: penTarget.nodeId, service: "goat2" }),
  );
  await socket.close();
  expect(mocks.closeSocket).toHaveBeenCalledWith("live-v2", 1000, "");
});

it("accepts the three speech socket routes and nothing else", async () => {
  const id = "a".repeat(128);
  for (const path of [
    "/ws/speech/session-1",
    "/ws/speech/live/live-1",
    "/ws/speech/live/v2/live-1",
    "/ws/speech/live/v2/" + id,
    "/ws/speech/A_b.c-9",
  ])
    expect(isPenSpeechPath(path), path).toBe(true);
  const refused = [
    "/ws/speech/live/v2/",
    "/ws/speech/live/v2/a/b",
    "/ws/speech/live/v2/..",
    "/ws/speech/live/v2/.",
    "/ws/speech/live/..",
    "/ws/speech/..",
    "/ws/speech/.",
    "/ws/speech/live/v2/a?x=1",
    "/ws/speech/live/v2/a#b",
    "/ws/speech/live/v2/%2e%2e",
    "/ws/speech/live/v2/a%2Fb",
    "/ws/speech/live/v3/a",
    "/ws/speech/live/v2/v2/a",
    "/ws/speech/../ws",
    "/ws/speech/live/v2/a b",
    "/ws/speech/live/v2/a\nb",
    "/ws/speech/live/v2/a\\b",
    "/ws/speech/live/v2/" + id + "a",
    "/ws/speech/live/v2/live-1/",
    "//ws/speech/live/v2/a",
    "/ws/speechx/a",
    "/ws",
    "/ws/",
    "/api/speech/live/v2/sessions",
    "ws/speech/live/v2/a",
    "https://pen.invalid/ws/speech/live/v2/a",
    "",
  ];
  const signal = new AbortController().signal;
  for (const path of refused) {
    expect(isPenSpeechPath(path), path).toBe(false);
    await expect(openPenSpeech(penTarget, path, signal)).rejects.toThrow("Invalid speech path");
  }
  expect(mocks.openSocket).not.toHaveBeenCalled();
});

it("carries the Live v2 discovery and start requests over the tunnel unchanged", async () => {
  mocks.fetchToSink.mockImplementation(async (options: { sinkPath: string }) => {
    mocks.files.set(options.sinkPath, new TextEncoder().encode("{}"));
    return {
      status: 200,
      headers: { "content-type": "application/json" },
      contentType: "application/json",
      bytesWritten: 2,
    };
  });
  const reply = await penAwareFetch(
    "http://pen.invalid/api/speech/live/v2/capabilities",
    undefined,
    async () => {
      throw new Error("Paired connection required");
    },
    { target: penTarget, timeoutMs: 10_000 },
  );
  expect(reply.status).toBe(200);
  expect(mocks.fetchToSink).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ method: "GET", path: "/api/speech/live/v2/capabilities" }),
  );
  mocks.upload.mockResolvedValue({ status: 201, headers: {}, contentType: "", body: "{}" });
  await uploadPenBody({
    target: penTarget,
    path: "/api/speech/live/v2/sessions",
    bodyText: "{}",
    headers: { "Content-Type": "application/json" },
  });
  expect(mocks.upload).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ method: "POST", path: "/api/speech/live/v2/sessions" }),
  );
  for (const bad of ["//evil.example/api/speech/live/v2/sessions", "/api/speech\r\nHost: x"])
    expect(() => extractPenRequestPath(bad)).toThrow("Invalid request path.");
});

it("cancels a paired dial and closes a socket that opens after hangup", async () => {
  const controller = new AbortController();
  const started = Promise.withResolvers<void>();
  const dial = Promise.withResolvers<string>();
  mocks.openSocket.mockImplementation(() => { started.resolve(); return dial.promise; });
  const opening = openPenSpeech(penTarget, "/ws/speech/session-1", controller.signal);
  await started.promise;
  controller.abort();
  dial.resolve("late");
  await expect(opening).rejects.toThrow("Voice ended");
  expect(mocks.cancelOpen).toHaveBeenCalledOnce();
  expect(mocks.closeSocket).toHaveBeenCalledWith("late", 1000, "");
});

// Retirement of a signed-out account key's media (devlog 2026-12-15-mobile-retired-media-routes.md).
const ACCOUNT_REF = "goat.mobile.cloud.noiseKey.v1";
const accountTarget = { ...penTarget, phoneKeyRef: ACCOUNT_REF } as unknown as Goat2PenConnectionTarget;

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function waitUntil(what: string, cond: () => boolean): Promise<void> {
  for (let i = 0; i < 200; i++) {
    if (cond()) return;
    // discipline-allow: test-fixed-sleep A zero-delay macrotask lets in-memory promises settle; it waits for no clock or child.
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  throw new Error("timed out waiting for " + what);
}

describe("retiring a signed-out account key's media", () => {
  it("never gives a restored self pairing an unscoped file from before the upgrade", async () => {
    // 7e055265714 used the same hash of nodeId:path for both account and self pairings.
    const legacy = "file:///cache/goat-pen-media-cache/f93460c6434d594b.png";
    mocks.files.set(legacy, new Uint8Array([1]));
    const input = { target: penTarget, relativeUrl: "/api/assets/upgrade.png" };
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([2]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 1 };
    });
    const current = await fetchPenAssetToCache(input);
    expect(current).not.toBe(legacy);
    expect(mocks.files.get(current)).toEqual(new Uint8Array([2]));
    resetPenMediaCacheForTests();
    expect(await fetchPenAssetToCache(input)).toBe(current);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);
  });

  it("binds disk hits after restart to the account key and the machine key", async () => {
    const input = { target: accountTarget, relativeUrl: "/api/assets/shared-path.png" };
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([7, 8]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 2 };
    });
    const first = await fetchPenAssetToCache(input);
    resetPenMediaCacheForTests();
    expect(await fetchPenAssetToCache(input)).toBe(first);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);
    await retirePenOwnerMedia(ACCOUNT_REF);
    resetPenMediaCacheForTests();
    mocks.getItemAsync.mockResolvedValue("C".repeat(43));
    const second = await fetchPenAssetToCache(input);
    expect(second).not.toBe(first);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(2);
    resetPenMediaCacheForTests();
    const replaced = { ...accountTarget, noisePub: "D".repeat(43) };
    expect(await fetchPenAssetToCache({ ...input, target: replaced })).not.toBe(second);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);
    resetPenMediaCacheForTests();
    mocks.getItemAsync.mockResolvedValue(null);
    await expect(fetchPenAssetToCache(input)).rejects.toThrow(/key is unavailable/);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);
  });

  it("does not return a warm file if retirement races the filesystem lookup", async () => {
    const input = { target: accountTarget, relativeUrl: "/api/assets/retiring.png" };
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([1]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 1 };
    });
    await fetchPenAssetToCache(input);
    const hit = fetchPenAssetToCache(input);
    const retire = retirePenOwnerMedia(ACCOUNT_REF);
    await expect(hit).rejects.toBeInstanceOf(PenOwnerRetiredError);
    await retire;
  });

  it("treats the account key reference as retirable and a self-paired key as not", () => {
    expect(isRetirablePenOwner(ACCOUNT_REF)).toBe(true);
    expect(isRetirablePenOwner(penTarget.phoneKeyRef)).toBe(false);
  });

  it("tags account-key requests with the generation read before the key; self-paired requests carry no tag", async () => {
    const order: string[] = [];
    mocks.penOwnerGeneration.mockImplementation(() => {
      order.push("generation");
      return 3;
    });
    mocks.getItemAsync.mockImplementation(async () => {
      order.push("key");
      return "A".repeat(43);
    });
    mocks.fetchToSink.mockResolvedValue({ status: 200, headers: {}, contentType: "text/plain", bytesWritten: 1 });
    mocks.upload.mockResolvedValue({ status: 200, headers: {}, contentType: "text/plain", body: "ok" });

    await fetchPenToSink({ target: accountTarget, path: "/api/a", sinkPath: "file:///cache/a" });
    expect(order).toEqual(["generation", "key"]);
    expect(mocks.fetchToSink.mock.calls[0]?.[0]).toMatchObject({ owner: ACCOUNT_REF, ownerGen: 3 });
    await uploadPenBody({ target: accountTarget, path: "/api/b", bodyText: "x" });
    expect(mocks.upload.mock.calls[0]?.[0]).toMatchObject({ owner: ACCOUNT_REF, ownerGen: 3 });

    order.length = 0;
    await fetchPenToSink({ target: penTarget, path: "/api/c", sinkPath: "file:///cache/c" });
    expect(order).toEqual(["key"]);
    const selfCall = mocks.fetchToSink.mock.calls[1]?.[0] as Record<string, unknown>;
    expect("owner" in selfCall || "ownerGen" in selfCall).toBe(false);
  });

  it("refuses a request whose key read straddled the retirement before any native call", async () => {
    const key = deferred<string>();
    mocks.getItemAsync.mockReturnValueOnce(key.promise);
    const request = fetchPenToSink({ target: accountTarget, path: "/api/a", sinkPath: "file:///cache/a" });
    await waitUntil("the key read", () => mocks.getItemAsync.mock.calls.length === 1);
    await retirePenOwnerMedia(ACCOUNT_REF);
    key.resolve("A".repeat(43));
    await expect(request).rejects.toBeInstanceOf(PenOwnerRetiredError);
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
  });

  it("rejects a stale success before it is cached and a stale failure before it falls back", async () => {
    const fetched = deferred<{ status: number; headers: Record<string, string>; contentType: string; bytesWritten: number }>();
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      const result = await fetched.promise;
      mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3]));
      return result;
    });
    const image = fetchPenAssetToCache({ target: accountTarget, relativeUrl: "/api/assets/t/img.png" });
    await waitUntil("the account download", () => mocks.fetchToSink.mock.calls.length === 1);
    await retirePenOwnerMedia(ACCOUNT_REF);
    fetched.resolve({ status: 200, headers: {}, contentType: "image/png", bytesWritten: 3 });
    await expect(image).rejects.toBeInstanceOf(PenOwnerRetiredError);
    expect(peekPenAssetCache(accountTarget, "/api/assets/t/img.png")).toBeNull();
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);

    const registered = deferred<string>();
    mocks.registerMediaProxyRoute.mockReturnValueOnce(registered.promise);
    const video = resolvePenMediaStreamUrl({ target: accountTarget, relativeUrl: "/api/assets/t/clip.mp4" });
    await waitUntil("the account registration", () => mocks.registerMediaProxyRoute.mock.calls.length === 1);
    expect(mocks.registerMediaProxyRoute.mock.calls[0]?.[0]).toMatchObject({ owner: ACCOUNT_REF });
    await retirePenOwnerMedia(ACCOUNT_REF);
    registered.reject(new Error("penbridge: this phone key was signed out"));
    await expect(video).rejects.toBeInstanceOf(PenOwnerRetiredError);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);
  });

  it("cancels only the account's requests, commits the retirement and sweeps without waiting for it", async () => {
    const pending = deferred<never>();
    mocks.fetchToSink.mockReturnValue(pending.promise);
    const account = fetchPenToSink({ target: accountTarget, path: "/api/a", sinkPath: "file:///cache/a" });
    const self = fetchPenToSink({ target: penTarget, path: "/api/s", sinkPath: "file:///cache/s" });
    await waitUntil("both requests", () => mocks.fetchToSink.mock.calls.length === 2);
    const accountId = (mocks.fetchToSink.mock.calls.find((c) => (c[0] as { owner?: string }).owner === ACCOUNT_REF)?.[0] as { requestId: string }).requestId;
    const before = penOwnerEpoch(ACCOUNT_REF);

    await expect(retirePenOwnerMedia(ACCOUNT_REF)).resolves.toBe("committed");
    expect(penOwnerEpoch(ACCOUNT_REF)).toBe(before + 1);
    expect(penOwnerEpoch(penTarget.phoneKeyRef)).toBe(0);
    expect(mocks.cancelOpen.mock.calls).toEqual([[accountId]]);
    expect(mocks.commitPenOwnerRetirement).toHaveBeenCalledWith(ACCOUNT_REF);
    expect(mocks.sweepPenOwner).toHaveBeenCalledWith(ACCOUNT_REF, 2);
    expect(mocks.commitPenOwnerRetirement.mock.invocationCallOrder[0]).toBeLessThan(
      mocks.sweepPenOwner.mock.invocationCallOrder[0] ?? 0,
    );
    pending.reject(new Error("cancelled"));
    await expect(account).rejects.toBeInstanceOf(PenOwnerRetiredError);
    await expect(self).rejects.toThrow("cancelled");
  });

  it("keys media URLs by phone key reference and epoch, so a retired account URL is never handed out again", async () => {
    mocks.registerMediaProxyRoute
      .mockResolvedValueOnce("http://127.0.0.1:49152/m/t/account-1/clip.mp4")
      .mockResolvedValueOnce("http://127.0.0.1:49152/m/t/self-1/clip.mp4")
      .mockResolvedValueOnce("http://127.0.0.1:49152/m/t/account-2/clip.mp4");
    const path = "/api/assets/t/clip.mp4";
    const accountUrl = await resolvePenMediaStreamUrl({ target: accountTarget, relativeUrl: path });
    expect(peekPenMediaStreamUrl(accountTarget, path)).toBe(accountUrl);
    expect(peekPenMediaStreamUrl(penTarget, path)).toBeNull();
    const selfUrl = await resolvePenMediaStreamUrl({ target: penTarget, relativeUrl: path });
    expect(selfUrl).not.toBe(accountUrl);

    mocks.penOwnerGeneration.mockReturnValue(2);
    await retirePenOwnerMedia(ACCOUNT_REF);
    expect(peekPenMediaStreamUrl(accountTarget, path)).toBeNull();
    expect(peekPenMediaStreamUrl(penTarget, path)).toBe(selfUrl);
    const next = await resolvePenMediaStreamUrl({ target: accountTarget, relativeUrl: path });
    expect(next).toBe("http://127.0.0.1:49152/m/t/account-2/clip.mp4");
    expect(mocks.registerMediaProxyRoute.mock.calls[2]?.[0]).toMatchObject({ owner: ACCOUNT_REF, ownerGen: 2 });
    expect(mocks.unregisterMediaProxyRoute).not.toHaveBeenCalled();
  });

  it("starts a new download for the new epoch instead of joining the retired one", async () => {
    const first = deferred<never>();
    mocks.fetchToSink.mockReturnValueOnce(first.promise);
    const old = fetchPenAssetToCache({ target: accountTarget, relativeUrl: "/api/assets/t/v.mp4" });
    await waitUntil("the old download", () => mocks.fetchToSink.mock.calls.length === 1);
    await retirePenOwnerMedia(ACCOUNT_REF);
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([9]));
      return { status: 200, headers: {}, contentType: "video/mp4", bytesWritten: 1 };
    });
    const fresh = fetchPenAssetToCache({ target: accountTarget, relativeUrl: "/api/assets/t/v.mp4" });
    // Native fails the cancelled request; it held the one video slot until then.
    first.reject(new Error("cancelled"));
    await expect(old).rejects.toBeInstanceOf(PenOwnerRetiredError);
    await expect(fresh).resolves.toMatch(/^file:\/\//);
    const [oldSink, newSink] = mocks.fetchToSink.mock.calls.map((c) => (c[0] as { sinkPath: string }).sinkPath);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(2);
    expect(newSink).not.toBe(oldSink);
  });
});

describe("retirement round 2", () => {
  it("cancels or refuses a request whose key read finished just before the retirement", async () => {
    const key = deferred<string>();
    mocks.getItemAsync.mockReturnValueOnce(key.promise);
    const pending = deferred<never>();
    mocks.fetchToSink.mockReturnValue(pending.promise);
    const request = fetchPenToSink({ target: accountTarget, path: "/api/a", sinkPath: "file:///cache/a" });
    await waitUntil("the key read", () => mocks.getItemAsync.mock.calls.length === 1);
    key.resolve("A".repeat(43));
    await Promise.resolve();
    await retirePenOwnerMedia(ACCOUNT_REF);
    // Either never submitted, or submitted and cancelled by the retirement.
    expect(mocks.fetchToSink.mock.calls.length).toBe(mocks.cancelOpen.mock.calls.length);
    pending.promise.catch(() => undefined);
    pending.reject(new Error("cancelled"));
    await expect(request).rejects.toBeInstanceOf(PenOwnerRetiredError);
  });

  it("never deletes a self-paired file when a retired download of the same path fails", async () => {
    const account = deferred<never>();
    mocks.fetchToSink.mockImplementationOnce(() => account.promise);
    const retired = fetchPenAssetToCache({ target: accountTarget, relativeUrl: "/api/assets/t/same.png" });
    await waitUntil("the account download", () => mocks.fetchToSink.mock.calls.length === 1);
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([7, 7]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 2 };
    });
    const selfUri = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/t/same.png" });
    expect(mocks.files.has(selfUri)).toBe(true);
    await retirePenOwnerMedia(ACCOUNT_REF);
    account.reject(new Error("cancelled"));
    await expect(retired).rejects.toBeInstanceOf(PenOwnerRetiredError);
    expect(mocks.files.has(selfUri)).toBe(true);
    expect(peekPenAssetCache(penTarget, "/api/assets/t/same.png")).toBe(selfUri);
  });

  it("fences orphaned fetches, route retries, and concurrency slots on resetPenMediaCacheForTests", async () => {
    // 1. Saturate all concurrency slots with two hung fetches and suspend a third at key read.
    const hung1 = deferred<never>();
    const hung2 = deferred<never>();
    mocks.fetchToSink.mockImplementationOnce(() => hung1.promise).mockImplementationOnce(() => hung2.promise);
    const stuck1 = fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/hung-1.png" });
    const stuck2 = fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/hung-2.png" });
    stuck1.catch(() => undefined);
    stuck2.catch(() => undefined);
    await waitUntil("both concurrency slots occupied", () => mocks.fetchToSink.mock.calls.length === 2);

    const orphanKeyReadStarted = deferred<void>();
    const delayedKey = deferred<string>();
    mocks.getItemAsync.mockImplementationOnce(() => {
      orphanKeyReadStarted.resolve();
      return delayedKey.promise;
    });
    const orphaned = fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/orphan.png" });
    orphaned.catch(() => undefined);
    await orphanKeyReadStarted.promise;

    // Also leave a route registration in flight across both cache + services switch resets.
    const pendingRoute = deferred<string>();
    mocks.registerMediaProxyRoute.mockImplementationOnce(() => pendingRoute.promise);
    const orphanedRoute = resolvePenMediaStreamUrl({
      target: penTarget,
      relativeUrl: "/api/assets/orphan-video.mp4",
    });
    orphanedRoute.catch(() => undefined);
    await waitUntil("orphaned route registration in flight", () => mocks.registerMediaProxyRoute.mock.calls.length === 1);

    // 2. Reset test cache + services switch state (simulating next test's afterEach/beforeEach).
    resetPenMediaCacheForTests();
    resetPenServicesSwitchForTests();
    penServicesLaunch({
      kv: createMemoryKvBackend(),
      isDurable: () => true,
      isForeground: () => true,
      subscribeAppState: () => ({ remove: () => undefined }),
      native: () => ({ HttpMedia: { version: () => 1 } }),
      reportError: (error) => {
        throw error;
      },
    });
    mocks.getItemAsync.mockReset().mockResolvedValue("A".repeat(43));
    mocks.registerMediaProxyRoute.mockReset().mockResolvedValueOnce(
      "http://127.0.0.1:51234/m/cap/fresh-route/video.mp4",
    );
    mocks.fetchToSink.mockReset().mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    // 3. Resume pre-reset tasks; neither may call the next test's mocks or retry into them.
    delayedKey.resolve("A".repeat(43));
    await expect(orphaned).rejects.toThrow(/aborted/i);
    pendingRoute.resolve("http://127.0.0.1:51234/m/cap/stale-route/video.mp4");
    await expect(orphanedRoute).rejects.toThrow(/aborted/i);
    expect(mocks.getItemAsync).not.toHaveBeenCalled();
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
    expect(mocks.registerMediaProxyRoute).not.toHaveBeenCalled();

    // 4. Fresh fetch must succeed immediately despite the two pre-reset hung slots.
    const freshUri = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/fresh.png" });
    expect(freshUri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/.+\.png$/);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);

    // Settling pre-reset hung fetches afterward must not corrupt the active slot count or cache.
    hung1.reject(new Error("abandoned"));
    hung2.reject(new Error("abandoned"));
    await expect(stuck1).rejects.toThrow();
    await expect(stuck2).rejects.toThrow();
  });
});

describe("Pen media disk cache across launches", () => {
  const ROOT = "file:///cache/goat-pen-media-cache";
  const DAY_MS = 24 * 60 * 60 * 1000;
  const NOW = 1_800_000_000_000;
  const putFile = (uri: string, bytes: number, modifiedAt: number) => {
    mocks.files.set(uri, new Uint8Array(bytes));
    mocks.modifiedAt.set(uri, modifiedAt);
  };
  const imageSink = (bytes: number) => async (opts: { sinkPath: string }) => {
    mocks.files.set(opts.sinkPath, new Uint8Array(bytes));
    mocks.modifiedAt.set(opts.sinkPath, NOW);
    return { status: 200, headers: {}, contentType: "image/png", bytesWritten: bytes };
  };

  it("hydrates an earlier launch's files and deletes the oldest until the byte caps hold", async () => {
    setPenMediaCacheLimitsForTests({ image: { maxBytes: 10 }, video: { maxBytes: 6 } });
    putFile(`${ROOT}/aaa.png`, 4, NOW - 3 * DAY_MS);
    putFile(`${ROOT}/bbb.png`, 4, NOW - 2 * DAY_MS);
    putFile(`${ROOT}/ccc.png`, 4, NOW - DAY_MS);
    putFile(`${ROOT}/videos/old.mp4`, 5, NOW - 2 * DAY_MS);
    putFile(`${ROOT}/videos/new.mp4`, 5, NOW - DAY_MS);

    const trim = await trimPenMediaDiskCache({ now: NOW });

    expect(trim.deletedFiles).toBe(2);
    expect(mocks.files.has(`${ROOT}/aaa.png`)).toBe(false);
    expect(mocks.files.has(`${ROOT}/bbb.png`)).toBe(true);
    expect(mocks.files.has(`${ROOT}/ccc.png`)).toBe(true);
    expect(mocks.files.has(`${ROOT}/videos/old.mp4`)).toBe(false);
    expect(mocks.files.has(`${ROOT}/videos/new.mp4`)).toBe(true);
    expect(trim.trackedBytes).toBe(13);
  });

  it("deletes media older than seven days, empty files and orphaned staging and response files", async () => {
    putFile(`${ROOT}/expired.png`, 4, NOW - PEN_MEDIA_CACHE_MAX_AGE_MS - 1);
    putFile(`${ROOT}/fresh.png`, 4, NOW - DAY_MS);
    putFile(`${ROOT}/empty.png`, 0, NOW);
    putFile(`${ROOT}/old.png.resume-1234.part`, 3, NOW);
    putFile(`${ROOT}/old.png.resume-1234.part.etag`, 3, NOW);
    putFile(`${ROOT}/old.png.part-pen-http-oldproc-1`, 3, NOW);
    putFile("file:///cache/pen-http-resp-pen-http-oldproc-7", 9, NOW);
    putFile("file:///cache/unrelated.bin", 9, NOW - 30 * DAY_MS);

    const trim = await trimPenMediaDiskCache({ now: NOW });

    expect(trim.deletedFiles).toBe(6);
    expect([...mocks.files.keys()].sort()).toEqual([`${ROOT}/fresh.png`, "file:///cache/unrelated.bin"]);
    expect(trim.trackedBytes).toBe(4);
  });

  it("caps the files of earlier launches once a new launch trims, which LRU tracking alone never did", async () => {
    mocks.fetchToSink.mockImplementation(imageSink(4));
    const earlier = [];
    for (const name of ["a", "b", "c", "d"]) {
      earlier.push(await fetchPenAssetToCache({ target: penTarget, relativeUrl: `/api/assets/${name}.png` }));
    }
    earlier.forEach((uri, index) => mocks.modifiedAt.set(uri, NOW - (10 - index) * 1000));

    // A new process: the in-memory LRU starts empty while every file stays on disk.
    resetPenMediaCacheForTests();
    setPenMediaCacheLimitsForTests({ image: { maxEntries: 2, maxBytes: 64 } });
    await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/e.png" });
    // Without hydration the new launch tracks only e.png, so a, b, c and d are never evicted.
    expect(earlier.every((uri) => mocks.files.has(uri))).toBe(true);

    await trimPenMediaDiskCache({ now: NOW });

    const survivors = [...mocks.files.keys()].filter((uri) => uri.startsWith(`${ROOT}/`));
    expect(survivors).toHaveLength(2);
    // The oldest earlier files go first; the one this launch fetched stays.
    expect(mocks.files.has(earlier[0]!)).toBe(false);
    expect(mocks.files.has(earlier[1]!)).toBe(false);
    expect(mocks.files.has(earlier[2]!)).toBe(false);
    expect(mocks.files.has(earlier[3]!)).toBe(true);
  });

  it("counts a hydrated file once when a request later claims it", async () => {
    mocks.fetchToSink.mockImplementation(imageSink(4));
    const uri = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/once.png" });
    resetPenMediaCacheForTests();

    expect((await trimPenMediaDiskCache({ now: NOW })).trackedBytes).toBe(4);
    mocks.fetchToSink.mockClear();
    expect(await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/once.png" })).toBe(uri);
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
    expect((await trimPenMediaDiskCache({ now: NOW })).trackedBytes).toBe(4);
    // A file this launch used is kept past the age cap; the launch's own use counts as fresh.
    mocks.modifiedAt.set(uri, NOW - PEN_MEDIA_CACHE_MAX_AGE_MS - 1);
    expect((await trimPenMediaDiskCache({ now: NOW })).deletedFiles).toBe(0);
    expect(peekPenAssetCache(penTarget, "/api/assets/once.png")).toBe(uri);
  });

  it("never deletes a file a running download is writing", async () => {
    setPenMediaCacheLimitsForTests({ image: { maxEntries: 1, maxBytes: 4 } });
    putFile(`${ROOT}/older.png`, 4, NOW - DAY_MS);
    let release!: () => void;
    let sinkPath = "";
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      sinkPath = opts.sinkPath;
      mocks.files.set(opts.sinkPath, new Uint8Array(4));
      await new Promise<void>((resolve) => {
        release = resolve;
      });
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });
    const pending = fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/slow.png" });
    await vi.waitFor(() => expect(sinkPath).not.toBe(""));

    await trimPenMediaDiskCache({ now: NOW });
    expect(mocks.files.has(sinkPath)).toBe(true);

    release();
    const uri = await pending;
    expect(mocks.files.has(uri)).toBe(true);
    expect(mocks.files.has(`${ROOT}/older.png`)).toBe(false);
  });

  it("trims through the shared trim hooks on memory warnings and backgrounding", async () => {
    putFile(`${ROOT}/expired.png`, 4, Date.now() - PEN_MEDIA_CACHE_MAX_AGE_MS - DAY_MS);

    const result = await runMemoryTrimHooks("background");

    expect(result.ran).toContain("pen-media-cache");
    expect(result.failed).toEqual([]);
    expect(mocks.files.has(`${ROOT}/expired.png`)).toBe(false);
    expect(await evictMediaMemoryAndStaleDiskCache()).toEqual({ deletedFiles: 0, trackedBytes: 0 });
  });
});

describe("Pen media disk trim keeps what a view may still use", () => {
  const ROOT = "file:///cache/goat-pen-media-cache";
  const NOW = Date.now();

  it("keeps the newest file even when it alone is over the cap, like a long video being played", async () => {
    setPenMediaCacheLimitsForTests({ video: { maxBytes: 6 } });
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array(10));
      return { status: 200, headers: {}, contentType: "video/mp4", bytesWritten: 10 };
    });
    const uri = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/long.mp4" });

    await trimPenMediaDiskCache({ now: NOW });
    await runMemoryTrimHooks("background");

    expect(mocks.files.has(uri)).toBe(true);
    expect(peekPenAssetCache(penTarget, "/api/assets/long.mp4")).toBe(uri);
  });

  it("keeps files used in the last minutes over the cap and deletes them once they are older", async () => {
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array(4));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });
    const older = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/one.png" });
    const newest = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/two.png" });
    setPenMediaCacheLimitsForTests({ image: { maxBytes: 4 } });

    // Both were returned just now, so the trim leaves both over the 4-byte cap.
    expect((await trimPenMediaDiskCache({ now: NOW })).trackedBytes).toBe(8);
    expect(mocks.files.has(older)).toBe(true);

    vi.useFakeTimers({ now: Date.now() + PEN_MEDIA_RECENT_USE_MS + 1, toFake: ["Date"] });
    try {
      expect((await trimPenMediaDiskCache({ now: NOW })).deletedFiles).toBe(1);
    } finally {
      vi.useRealTimers();
    }
    expect(mocks.files.has(older)).toBe(false);
    expect(mocks.files.has(newest)).toBe(true);
  });

  it("corrects a tracked size from the disk and forgets files whose folder is gone", async () => {
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array(5));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 5 };
    });
    const uri = await fetchPenAssetToCache({ target: penTarget, relativeUrl: "/api/assets/grown.png" });
    mocks.files.set(uri, new Uint8Array(120));
    expect((await trimPenMediaDiskCache({ now: NOW })).trackedBytes).toBe(120);

    for (const key of [...mocks.files.keys()]) if (key.startsWith(`${ROOT}/`)) mocks.files.delete(key);
    expect((await trimPenMediaDiskCache({ now: NOW })).trackedBytes).toBe(0);
    expect(peekPenAssetCache(penTarget, "/api/assets/grown.png")).toBeNull();
  });

  it("does not keep an over-cap file of an earlier launch that this launch never used", async () => {
    setPenMediaCacheLimitsForTests({ video: { maxBytes: 6 } });
    mocks.files.set("file:///cache/goat-pen-media-cache/videos/old-long.mp4", new Uint8Array(10));

    expect(await trimPenMediaDiskCache()).toEqual({ deletedFiles: 1, trackedBytes: 0 });
  });
});

describe("penAwareFetch large-body spill (> 64 KiB) and cleanup", () => {
  it("spills binary bodies over 64 KiB to a temp file without base64 JSON and deletes the spill file on success, error, and abort", async () => {
    const largeBinary = new Uint8Array(70 * 1024);
    for (let i = 0; i < largeBinary.length; i += 1) largeBinary[i] = i & 0xff;

    let observedSourcePath: string | undefined;
    let observedSpillBytes: Uint8Array | undefined;
    mocks.upload.mockImplementationOnce(async (opts: { sourcePath?: string; bodyBase64?: string }) => {
      expect(opts.bodyBase64).toBeUndefined();
      expect(opts.sourcePath).toMatch(/^file:\/\/\/cache\/pen-http-req-/);
      observedSourcePath = opts.sourcePath;
      observedSpillBytes = opts.sourcePath ? mocks.files.get(opts.sourcePath) : undefined;
      return { status: 201, headers: {}, contentType: "text/plain", body: "ok" };
    });

    const okResponse = await penAwareFetch(
      "http://pen.invalid/api/upload/bin",
      { method: "POST", body: largeBinary },
      vi.fn(),
      { target: penTarget },
    );
    expect(okResponse.status).toBe(201);
    expect(observedSpillBytes?.byteLength).toBe(largeBinary.byteLength);
    expect(observedSpillBytes?.[1234]).toBe(largeBinary[1234]);
    expect(observedSourcePath && mocks.files.has(observedSourcePath)).toBe(false);

    // Spill file is also cleaned up on upload failure.
    let failedSpillPath: string | undefined;
    mocks.upload.mockImplementationOnce(async (opts: { sourcePath?: string }) => {
      failedSpillPath = opts.sourcePath;
      expect(failedSpillPath && mocks.files.has(failedSpillPath)).toBe(true);
      throw new Error("pen stream reset");
    });
    await expect(
      penAwareFetch(
        "http://pen.invalid/api/upload/fail",
        { method: "POST", body: largeBinary },
        vi.fn(),
        { target: penTarget },
      ),
    ).rejects.toThrow("pen stream reset");
    expect(failedSpillPath && mocks.files.has(failedSpillPath)).toBe(false);

    // Spill file is also cleaned up on AbortSignal abort during upload.
    const controller = new AbortController();
    let abortedSpillPath: string | undefined;
    mocks.upload.mockImplementationOnce(async (opts: { sourcePath?: string }) => {
      abortedSpillPath = opts.sourcePath;
      expect(abortedSpillPath && mocks.files.has(abortedSpillPath)).toBe(true);
      controller.abort();
      throw Object.assign(new Error("canceled"), { name: "AbortError" });
    });
    await expect(
      penAwareFetch(
        "http://pen.invalid/api/upload/abort",
        { method: "POST", body: largeBinary, signal: controller.signal },
        vi.fn(),
        { target: penTarget },
      ),
    ).rejects.toThrow();
    expect(abortedSpillPath && mocks.files.has(abortedSpillPath)).toBe(false);
  });

  it("spills text bodies over 64 KiB to a temp file and sweeps orphaned pen-http-req-* files on trim", async () => {
    const largeText = "x".repeat(70 * 1024);
    let spillPath: string | undefined;
    mocks.upload.mockImplementationOnce(async (opts: { sourcePath?: string; bodyText?: string }) => {
      expect(opts.bodyText).toBeUndefined();
      expect(opts.sourcePath).toMatch(/^file:\/\/\/cache\/pen-http-req-/);
      spillPath = opts.sourcePath;
      return { status: 200, headers: {}, contentType: "application/json", body: "{}" };
    });

    const resp = await penAwareFetch(
      "http://pen.invalid/api/upload/text",
      { method: "POST", body: largeText },
      vi.fn(),
      { target: penTarget },
    );
    expect(resp.status).toBe(200);
    expect(spillPath && mocks.files.has(spillPath)).toBe(false);

    mocks.files.set("file:///cache/pen-http-req-previous-launch-1", new Uint8Array(32));
    expect((await trimPenMediaDiskCache()).deletedFiles).toBe(1);
    expect(mocks.files.has("file:///cache/pen-http-req-previous-launch-1")).toBe(false);
  });

  it("uses native uploadBytes (Vec<u8> FFI) for <= 64 KiB binary bodies and routes throttled progress events", async () => {
    const listeners = new Set<(event: { requestId: string; bytesSent: number; totalBytes: number }) => void>();
    const remove = vi.fn((listener: (event: { requestId: string; bytesSent: number; totalBytes: number }) => void) => {
      listeners.delete(listener);
    });
    const uploadBytes = vi.fn(async (json: string, body: Uint8Array, requestId: string) => {
      const parsed = JSON.parse(json) as { bodyBase64?: string; sourcePath?: string; requestId: string };
      expect(parsed.bodyBase64).toBeUndefined();
      expect(parsed.sourcePath).toBeUndefined();
      expect(requestId).toBe(parsed.requestId);
      expect(body.byteLength).toBe(1024);
      for (const listener of listeners) {
        listener({ requestId, bytesSent: 512, totalBytes: 1024 });
        listener({ requestId: "other-request", bytesSent: 1, totalBytes: 10 });
        listener({ requestId, bytesSent: 1024, totalBytes: 1024 });
      }
      return JSON.stringify({ status: 201, headers: {}, contentType: "text/plain", body: "bin-ok" });
    });
    const uploadWithProgress = vi.fn(async (json: string, requestId: string) => {
      const parsed = JSON.parse(json) as { sourcePath?: string; requestId: string };
      expect(parsed.sourcePath).toBe("file:///documents/clip.mp4");
      for (const listener of listeners) {
        listener({ requestId, bytesSent: 2048, totalBytes: 4096 });
        listener({ requestId, bytesSent: 4096, totalBytes: 4096 });
      }
      return JSON.stringify({ status: 204, headers: {}, contentType: "", body: "" });
    });

    setPenHttpMediaNativeForTests({
      ...fakeHttpMedia(),
      uploadBytes,
      uploadWithProgress,
      onUploadProgress: (listener) => {
        listeners.add(listener);
        return { remove: () => remove(listener) };
      },
    });

    const binProgress: Array<{ bytesSent: number; totalBytes: number }> = [];
    const binRes = await uploadPenBody({
      target: penTarget,
      path: "/api/upload/small-bin",
      bodyBytes: new Uint8Array(1024),
      onProgress: (event) => binProgress.push(event),
    });
    expect(binRes.body).toBe("bin-ok");
    expect(uploadBytes).toHaveBeenCalledTimes(1);
    expect(binProgress).toEqual([
      { bytesSent: 512, totalBytes: 1024 },
      { bytesSent: 1024, totalBytes: 1024 },
    ]);
    expect(listeners.size).toBe(0);

    const fileProgress: Array<{ bytesSent: number; totalBytes: number }> = [];
    const fileRes = await uploadPenFile({
      target: penTarget,
      path: "/api/upload/file",
      sourcePath: "file:///documents/clip.mp4",
      onProgress: (event) => fileProgress.push(event),
    });
    expect(fileRes.status).toBe(204);
    expect(uploadWithProgress).toHaveBeenCalledTimes(1);
    expect(fileProgress).toEqual([
      { bytesSent: 2048, totalBytes: 4096 },
      { bytesSent: 4096, totalBytes: 4096 },
    ]);
    expect(listeners.size).toBe(0);
    expect(remove).toHaveBeenCalledTimes(2);
  });
});

describe("Pen body uploads keep the request the caller started", () => {
  it("refuses a spilled body whose owner retired while it was written, and deletes the spill file", async () => {
    const large = new Uint8Array(64 * 1024 + 1);
    const request = uploadPenBody({ target: accountTarget, path: "/api/upload/retired", bodyBytes: large });
    // The retirement lands while the body is still being spilled to disk.
    const retire = retirePenOwnerMedia(ACCOUNT_REF);
    await expect(request).rejects.toBeInstanceOf(PenOwnerRetiredError);
    await retire;
    expect(mocks.upload).not.toHaveBeenCalled();
    expect([...mocks.files.keys()].some((uri) => uri.includes("pen-http-req-"))).toBe(false);
  });

  it("refuses an inline body whose owner retired before dispatch, like a spilled one", async () => {
    const request = uploadPenBody({
      target: accountTarget,
      path: "/api/upload/retired-inline",
      bodyBytes: new Uint8Array(64 * 1024),
    });
    const retire = retirePenOwnerMedia(ACCOUNT_REF);
    await expect(request).rejects.toBeInstanceOf(PenOwnerRetiredError);
    await retire;
    expect(mocks.upload).not.toHaveBeenCalled();
  });

  it("sends the bytes the caller passed even if it reuses the buffer after starting the request", async () => {
    let spilled: Uint8Array | undefined;
    mocks.upload.mockImplementationOnce(async (opts: { sourcePath?: string }) => {
      spilled = opts.sourcePath ? mocks.files.get(opts.sourcePath)?.slice() : undefined;
      return { status: 201, headers: {}, contentType: "text/plain", body: "ok" };
    });
    const buffer = new Uint8Array(70 * 1024).fill(7);
    const request = uploadPenBody({ target: penTarget, path: "/api/upload/reused", bodyBytes: buffer });
    buffer.fill(9);
    expect((await request).status).toBe(201);
    expect(spilled?.byteLength).toBe(buffer.byteLength);
    expect(spilled?.every((byte) => byte === 7)).toBe(true);

    let inlineBase64: string | undefined;
    mocks.upload.mockImplementationOnce(async (opts: { bodyBase64?: string }) => {
      inlineBase64 = opts.bodyBase64;
      return { status: 201, headers: {}, contentType: "text/plain", body: "ok" };
    });
    const small = new Uint8Array(3).fill(7);
    const inline = uploadPenBody({ target: penTarget, path: "/api/upload/reused-inline", bodyBytes: small });
    small.fill(9);
    await inline;
    expect(inlineBase64).toBe("BwcH");
  });

  it("spills a text body whose escaped JSON form passes 64 KiB although its raw size does not", async () => {
    // 48 KiB of control characters: each becomes a six byte \u escape in the request JSON.
    const controlText = "\u0001".repeat(48 * 1024);
    let observed: { sourcePath?: string; bodyText?: string } | undefined;
    mocks.upload.mockImplementationOnce(async (opts: { sourcePath?: string; bodyText?: string }) => {
      observed = opts;
      return { status: 200, headers: {}, contentType: "text/plain", body: "ok" };
    });
    await uploadPenBody({ target: penTarget, path: "/api/upload/escaped", bodyText: controlText });
    expect(observed?.bodyText).toBeUndefined();
    expect(observed?.sourcePath).toMatch(/^file:\/\/\/cache\/pen-http-req-/);

    // Plain text of the same raw size still goes inline.
    mocks.upload.mockImplementationOnce(async (opts: { sourcePath?: string; bodyText?: string }) => {
      observed = opts;
      return { status: 200, headers: {}, contentType: "text/plain", body: "ok" };
    });
    await uploadPenBody({ target: penTarget, path: "/api/upload/plain", bodyText: "x".repeat(48 * 1024) });
    expect(observed?.sourcePath).toBeUndefined();
    expect(observed?.bodyText?.length).toBe(48 * 1024);
  });
});
