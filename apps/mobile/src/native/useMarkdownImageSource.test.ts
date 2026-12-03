import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type {
  PenResponseSink,
  PenSinkResponse,
} from "@goat/client-runtime/connection/pen-transport";

interface MockDiskEntry {
  bytes: Uint8Array;
  openCount: number;
}

const mockState = vi.hoisted(() => ({
  disk: new Map<string, MockDiskEntry>(),
  operations: [] as Array<string>,
  fetchToSinkImpl: null as
    | ((
        url: string,
        init: RequestInit | undefined,
        sink: PenResponseSink,
      ) => Promise<PenSinkResponse>)
    | null,
  bearerToken: "pen-token" as string | undefined,
}));

vi.mock("../connection/pen-transport", () => ({
  getMobilePenTransport: () => ({
    getPeerBearerToken: () => mockState.bearerToken,
    fetchToSink: (url: string, init: RequestInit | undefined, sink: PenResponseSink) => {
      if (mockState.fetchToSinkImpl === null) {
        throw new Error("fetchToSinkImpl not configured");
      }
      return mockState.fetchToSinkImpl(url, init, sink);
    },
  }),
}));

vi.mock("expo-file-system", () => {
  const joinPath = (...parts: ReadonlyArray<string | { readonly uri: string }>) =>
    parts
      .map((part) => (typeof part === "string" ? part : part.uri))
      .join("/")
      .replace(/(^file:\/\/\/)|\/+/g, (match, scheme: string | undefined) => scheme ?? "/");

  class Directory {
    readonly uri: string;
    constructor(...parts: ReadonlyArray<string | { readonly uri: string }>) {
      this.uri = joinPath(...parts);
    }
    create() {
      mockState.operations.push(`mkdir:${this.uri}`);
    }
  }

  class File {
    uri: string;
    constructor(...parts: ReadonlyArray<string | { readonly uri: string }>) {
      this.uri = joinPath(...parts);
    }
    get exists(): boolean {
      return mockState.disk.has(this.uri);
    }
    get size(): number {
      return mockState.disk.get(this.uri)?.bytes.byteLength ?? 0;
    }
    create() {
      mockState.operations.push(`create:${this.uri}`);
      mockState.disk.set(this.uri, { bytes: new Uint8Array(0), openCount: 0 });
    }
    open() {
      const entry = mockState.disk.get(this.uri);
      if (entry === undefined) throw new Error(`File does not exist: ${this.uri}`);
      entry.openCount += 1;
      mockState.operations.push(`open:${this.uri}`);
      let closed = false;
      return {
        writeBytes: (chunk: Uint8Array) => {
          if (closed) throw new Error("write after close");
          const current = mockState.disk.get(this.uri);
          if (current === undefined) throw new Error("missing file");
          const next = new Uint8Array(current.bytes.byteLength + chunk.byteLength);
          next.set(current.bytes, 0);
          next.set(chunk, current.bytes.byteLength);
          current.bytes = next;
          mockState.operations.push(`write:${this.uri}:${chunk.byteLength}`);
        },
        close: () => {
          if (closed) return;
          closed = true;
          entry.openCount -= 1;
          mockState.operations.push(`close:${this.uri}`);
        },
      };
    }
    async move(destination: File, _options?: { overwrite?: boolean }) {
      const entry = mockState.disk.get(this.uri);
      if (entry === undefined) throw new Error(`Cannot move missing file: ${this.uri}`);
      if (entry.openCount > 0) throw new Error("Cannot move file while handle is still open");
      mockState.operations.push(`move:${this.uri}->${destination.uri}`);
      mockState.disk.delete(this.uri);
      mockState.disk.set(destination.uri, entry);
      this.uri = destination.uri;
    }
    delete() {
      mockState.operations.push(`delete:${this.uri}`);
      mockState.disk.delete(this.uri);
    }
  }

  return {
    Directory,
    File,
    Paths: { cache: "file:///cache" },
  };
});

// Stub hook-only module dependencies that pull in React Native runtime when loaded in Node.
vi.mock("../state/presentation", () => ({ useEnvironmentPresentation: vi.fn() }));
vi.mock("../state/query", () => ({ useEnvironmentQuery: vi.fn() }));
vi.mock("../state/assets", () => ({ assetEnvironment: { createUrl: {} } }));
vi.mock("../state/session", () => ({
  environmentSession: { sessionStateAtom: vi.fn() },
  usePreparedConnection: vi.fn(),
}));
vi.mock("../state/use-atom-query-runner", () => ({ useAtomQueryRunner: vi.fn() }));

import { fetchPenImageToCacheFile } from "./useMarkdownImageSource";

describe("fetchPenImageToCacheFile", () => {
  beforeEach(() => {
    mockState.disk.clear();
    mockState.operations.length = 0;
    mockState.fetchToSinkImpl = null;
    mockState.bearerToken = "pen-token";
  });

  it("writes to a temporary .part file, closes the handle, and atomically moves into the cache path on 200 OK", async () => {
    const url = "http://abcdefghijklmnopqrstuvwxyz.pen/api/assets/image-1.png";
    mockState.fetchToSinkImpl = async (_url, _init, sink) => {
      await sink.write(new Uint8Array([1, 2, 3]));
      await sink.write(new Uint8Array([4, 5]));
      // Target file must not exist until the download completes and is promoted.
      const filesOnDisk = Array.from(mockState.disk.keys());
      expect(filesOnDisk).toHaveLength(1);
      expect(filesOnDisk[0]).toMatch(/\.part$/);
      return { status: 200, statusText: "OK", headers: [] };
    };

    const uri = await fetchPenImageToCacheFile(url, undefined);
    expect(uri).toMatch(/^file:\/\/\/cache\/goat-pen-images\/pen-img-[0-9a-f]{16}$/);
    expect(Array.from(mockState.disk.keys())).toEqual([uri]);
    expect(Array.from(mockState.disk.get(uri)?.bytes ?? [])).toEqual([1, 2, 3, 4, 5]);
    expect(mockState.disk.get(uri)?.openCount).toBe(0);

    const closeIdx = mockState.operations.findIndex((op) => op.startsWith("close:"));
    const moveIdx = mockState.operations.findIndex((op) => op.startsWith("move:"));
    expect(closeIdx).toBeGreaterThan(-1);
    expect(moveIdx).toBeGreaterThan(closeIdx);

    // Subsequent fetch hits the cache without calling fetchToSink again.
    mockState.fetchToSinkImpl = async () => {
      throw new Error("should not re-fetch cached file");
    };
    expect(await fetchPenImageToCacheFile(url, undefined)).toBe(uri);
  });

  it("deletes the .part file and leaves no cache entry when fetchToSink aborts mid-stream", async () => {
    const url = "http://abcdefghijklmnopqrstuvwxyz.pen/api/assets/image-aborted.png";
    mockState.fetchToSinkImpl = async (_url, _init, sink) => {
      await sink.write(new Uint8Array([9, 8, 7]));
      throw new Error("stream aborted");
    };

    await expect(fetchPenImageToCacheFile(url, undefined)).rejects.toThrow("stream aborted");
    expect(Array.from(mockState.disk.keys())).toEqual([]);
    expect(mockState.operations.some((op) => op.startsWith("move:"))).toBe(false);
    expect(mockState.operations.some((op) => op.startsWith("delete:"))).toBe(true);
  });

  it("deletes the .part file and rejects when server responds with a non-200 status", async () => {
    const url = "http://abcdefghijklmnopqrstuvwxyz.pen/api/assets/image-500.png";
    mockState.fetchToSinkImpl = async (_url, _init, sink) => {
      await sink.write(new Uint8Array([1, 2]));
      return { status: 206, statusText: "Partial Content", headers: [] };
    };

    await expect(fetchPenImageToCacheFile(url, undefined)).rejects.toThrow(
      "Could not fetch Markdown image over Pen (206).",
    );
    expect(Array.from(mockState.disk.keys())).toEqual([]);
    expect(mockState.operations.some((op) => op.startsWith("move:"))).toBe(false);
    expect(mockState.operations.some((op) => op.startsWith("delete:"))).toBe(true);
  });
});
