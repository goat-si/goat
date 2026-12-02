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
  }
  class File {
    readonly uri: string;
    constructor(parent: Directory | string, name?: string) {
      const base = typeof parent === "string" ? parent : parent.uri;
      this.uri = name ? `${base}/${name}` : base;
    }
    get exists(): boolean {
      return mocks.files.has(this.uri);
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
  penAwareFetch,
  setPenHttpTunnelEnabled,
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
  setPenHttpTunnelEnabled(true);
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
  it("stays gated off by default until host HTTP tunnel routes are enabled", async () => {
    setPenHttpTunnelEnabled(null);
    expect(isPenHttpTunnelEnabled()).toBe(false);
    await expect(
      fetchPenToSink({
        target: penTarget,
        path: "/api/assets/tok/a.png",
        sinkPath: "file:///cache/a.png",
      }),
    ).rejects.toThrow("Pen HTTP tunnel is not enabled for this host yet.");
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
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
    ).rejects.toThrow("The Pen environment is not connected.");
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
});
