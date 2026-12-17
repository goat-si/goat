import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { createMemoryKvBackend, type HotShellKvStore } from "../persistence/hot-shell-store";

// L2-B-wire: the httpMedia service group routes Pen HTTP and media between Go and GoatPenRs.HttpMedia
// (devlog 2026-12-18-mobile-pen-l2b-wire.md).

const mocks = vi.hoisted(() => ({
  goLoads: 0,
  goCalls: [] as string[],
  relayLoads: 0,
  goTransportUsed: true,
  lan: [] as string[],
  getItemAsync: vi.fn(async (_key: string): Promise<string | null> => "A".repeat(43)),
  requireOptional: vi.fn((_name: string): unknown => null),
  go: {} as Record<string, ReturnType<typeof vi.fn>>,
  files: new Map<string, Uint8Array>(),
}));

function goFn(name: string, impl: (...args: never[]) => unknown) {
  const fn = vi.fn((...args: never[]) => {
    mocks.goCalls.push(name);
    return impl(...args);
  });
  mocks.go[name] = fn;
  return fn;
}

vi.mock("@goat/mobile-pen-native", () => {
  mocks.goLoads += 1;
  return {
    fetchToSink: goFn("fetchToSink", async () => ({ status: 200, headers: {}, contentType: "go", bytesWritten: 2 })),
    upload: goFn("upload", async () => ({ status: 201, headers: {}, contentType: "text/plain", body: "go" })),
    cancelOpen: goFn("cancelOpen", async () => undefined),
    evictPenTunnelSessions: goFn("evictPenTunnelSessions", async () => 0),
    isMediaProxyAvailable: goFn("isMediaProxyAvailable", () => true),
    registerMediaProxyRoute: goFn("registerMediaProxyRoute", async () => "http://127.0.0.1:40000/m/go-token/go-route/clip.mp4"),
    penOwnerApisAvailable: goFn("penOwnerApisAvailable", () => true),
    penOwnerGeneration: goFn("penOwnerGeneration", async () => 1),
    commitPenOwnerRetirement: goFn("commitPenOwnerRetirement", async () => 2),
    sweepPenOwner: goFn("sweepPenOwner", async () => 0),
  };
});

vi.mock("./penRelays", () => ({
  loadPenRelays: async () => {
    mocks.relayLoads += 1;
    return ["wss://relay.example"];
  },
  dialPenRelays: (allowed: readonly string[], relays: readonly string[]) => relays.filter((r) => allowed.includes(r)),
}));

// L1-E: Go is evicted only after a Go dial in this process (the native shell records it).
vi.mock("./penShell", () => ({
  loadPenShell: async () => ({ goTransportUsed: () => mocks.goTransportUsed }),
  // L2-E: LAN discovery's candidates from the Go-free shell for a Rust request.
  goFreeLanCandidates: async (_nodeId: string) => mocks.lan,
}));

vi.mock("expo-secure-store", () => ({ getItemAsync: mocks.getItemAsync }));
vi.mock("expo", () => ({ requireOptionalNativeModule: mocks.requireOptional }));
vi.mock("expo-crypto", async () => {
  const { createHash } = await import("node:crypto");
  return {
    CryptoDigestAlgorithm: { SHA256: "SHA-256" },
    digestStringAsync: async (_algorithm: string, text: string) => createHash("sha256").update(text).digest("hex"),
  };
});
vi.mock("expo-file-system", () => {
  class Directory {
    readonly uri: string;
    constructor(...parts: Array<string | Directory>) {
      this.uri = parts.map((p) => (typeof p === "string" ? p : p.uri)).join("/");
    }
    create(): void {}
    list(): Array<File> {
      return [];
    }
  }
  class File {
    readonly uri: string;
    constructor(parent: Directory | string, name?: string) {
      const base = typeof parent === "string" ? parent : parent.uri;
      this.uri = name ? base + "/" + name : base;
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
    async text(): Promise<string> {
      return Buffer.from(await this.bytes()).toString("utf8");
    }
    async move(destination: File): Promise<void> {
      const data = mocks.files.get(this.uri);
      if (data === undefined) throw new Error("missing");
      mocks.files.delete(this.uri);
      mocks.files.set(destination.uri, data);
    }
    delete(): void {
      mocks.files.delete(this.uri);
    }
  }
  return { Directory, File, Paths: { cache: "file:///cache" } };
});
vi.mock("../state/atom-registry", () => ({ appAtomRegistry: { get: () => undefined } }));
vi.mock("../state/session", () => ({ environmentSession: { preparedConnectionValueAtom: () => ({}) } }));
vi.mock("../state/presentation", () => ({ environmentPresentations: { presentationsAtom: {} } }));
vi.mock("./environment-owned-data-cleanup", () => ({ layerEnvironmentOwnedDataCleanup: {} }));
vi.mock("../lib/runtime", () => ({ runtime: {} }));

const ACCOUNT_REF = "goat.mobile.cloud.acct";
const target = (ref: string = ACCOUNT_REF) =>
  ({
    _tag: "Goat2PenConnectionTarget",
    environmentId: EnvironmentId.make("pen-env-1"),
    label: "Mac",
    connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
    nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    noisePub: "B".repeat(43),
    relays: ["wss://relay.example"],
    phoneKeyRef: ref,
  }) as unknown as Goat2PenConnectionTarget;

interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve(value: T): void;
  reject(error: unknown): void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** A fake GoatPenRs.HttpMedia: records every call; requests answer through queued handlers or a default. */
function fakeRust(version = 1) {
  let started = false;
  const calls: Array<{ readonly name: string; readonly arg: unknown }> = [];
  type Handler = (json: Record<string, unknown>) => Promise<string>;
  const pending: { fetchToSink: Handler[]; upload: Handler[]; registerMediaProxyRoute: Handler[] } = {
    fetchToSink: [],
    upload: [],
    registerMediaProxyRoute: [],
  };
  const request = (name: keyof typeof pending, fallback: (o: Record<string, unknown>) => unknown) => async (json: string) => {
    started = true;
    const options = JSON.parse(json) as Record<string, unknown>;
    calls.push({ name, arg: options });
    const next = pending[name].shift();
    return next ? next(options) : JSON.stringify(fallback(options));
  };
  const native = {
    version: () => version,
    started: () => started,
    compiledRelays: () => {
      calls.push({ name: "compiledRelays", arg: null });
      return ["wss://relay.example"];
    },
    ownerGeneration: (owner: string) => {
      started = true;
      calls.push({ name: "ownerGeneration", arg: owner });
      return 5;
    },
    fetchToSink: request("fetchToSink", () => ({ status: 200, headers: {}, contentType: "rust", bytesWritten: 3 })),
    upload: request("upload", () => ({ status: 201, headers: {}, contentType: "text/plain", body: "rust" })),
    registerMediaProxyRoute: request("registerMediaProxyRoute", () => ({
      url: "http://127.0.0.1:41000/m/rust-token/rust-route/clip.mp4",
    })),
    unregisterMediaProxyRoute: (url: string) => void calls.push({ name: "unregisterMediaProxyRoute", arg: url }),
    cancel: (id: string) => {
      calls.push({ name: "cancel", arg: id });
      return true;
    },
    evict: () => {
      calls.push({ name: "evict", arg: null });
      return 1;
    },
    commitOwnerRetirement: vi.fn((_owner: string) => 7),
    sweepOwner: vi.fn((_owner: string, _below: number) => 0),
  };
  return {
    native,
    calls,
    pending,
    names: () => calls.map((c) => c.name),
    markStarted: () => {
      started = true;
    },
  };
}

interface World {
  readonly kv: HotShellKvStore;
  foreground: boolean;
  appState: ((state: string) => void) | null;
  readonly rust: ReturnType<typeof fakeRust>;
  readonly tunnel: typeof import("./penHttpTunnel");
  readonly sw: typeof import("../lib/penServicesSwitch");
  /** Calls of the process-wide Rust path signals (penRustPaths.ts). */
  readonly paths: { forget: number; retire: number };
}

/** A cold JS runtime: fresh modules (the Go module loads only if something imports it), the switch launched once. */
async function launch(options: { configured: "rust" | "fallback"; version?: number; kv?: HotShellKvStore }): Promise<World> {
  vi.resetModules();
  const sw = await import("../lib/penServicesSwitch");
  sw.resetPenServicesSwitchForTests();
  const backend = await import("./penHttpMediaBackend");
  const tunnel = await import("./penHttpTunnel");
  const rust = fakeRust(options.version ?? 1);
  backend.setPenHttpMediaNativeForTests(rust.native);
  const paths = { forget: 0, retire: 0 };
  (await import("./penRustPaths")).setRustPenPathsNativeForTests({
    penForgetPaths: () => void (paths.forget += 1),
    penRetireTunnels: () => (paths.retire += 1),
  });
  const kv = options.kv ?? createMemoryKvBackend();
  if (options.configured === "rust") {
    kv.setStringSync(
      sw.PEN_SERVICES_STORAGE_KEY,
      JSON.stringify({
        v: 1,
        groups: { httpMedia: { configured: "rust", pending: false, crashes: 0, latchedAtMs: null, activation: 0 } },
      }),
    );
  }
  const world = { kv, foreground: true, appState: null, rust, tunnel, sw, paths } as World;
  sw.penServicesLaunch({
    kv,
    isDurable: () => true,
    now: () => 1_700_000_000_000,
    setTimer: () => 0 as unknown as ReturnType<typeof setTimeout>,
    clearTimer: () => undefined,
    isForeground: () => world.foreground,
    subscribeAppState: (listener) => {
      world.appState = listener;
      return { remove: () => undefined };
    },
    native: () => ({ HttpMedia: { version: () => options.version ?? 1 } }),
    reportError: (error) => {
      throw error;
    },
  });
  return world;
}

function background(w: World): void {
  w.foreground = false;
  w.appState?.("background");
}

function foreground(w: World): void {
  w.foreground = true;
  w.appState?.("active");
}

beforeEach(() => {
  mocks.goLoads = 0;
  mocks.goCalls.length = 0;
  mocks.relayLoads = 0;
  mocks.goTransportUsed = true;
  mocks.lan = [];
  mocks.files.clear();
  mocks.getItemAsync.mockReset().mockResolvedValue("A".repeat(43));
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("httpMedia on Go (the default)", () => {
  it("serves every request on Go and never touches the Rust module", async () => {
    const w = await launch({ configured: "fallback" });
    const result = await w.tunnel.fetchPenToSink({ target: target(), path: "/a.png", sinkPath: "file:///s" });
    expect(result.contentType).toBe("go");
    await w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "x" });
    expect(mocks.goCalls).toEqual(["penOwnerApisAvailable", "penOwnerGeneration", "fetchToSink", "penOwnerApisAvailable", "penOwnerGeneration", "upload"]);
    expect(w.rust.calls).toEqual([]);
  });

  it("keeps Go when the group is on Rust but the binary is older (version() 0, an OTA update)", async () => {
    const w = await launch({ configured: "rust", version: 0 });
    const result = await w.tunnel.fetchPenToSink({ target: target(), path: "/a.png", sinkPath: "file:///s" });
    expect(result.contentType).toBe("go");
    expect(w.rust.calls).toEqual([]);
    expect(w.sw.penServicesCounters().httpMedia).toMatchObject({ eligible: 1, actual: 0, fallback: 1 });
    expect(w.sw.penServicesCounters().httpMedia.fallbackBy["native-missing"]).toBe(1);
  });
});

describe("httpMedia on Rust", () => {
  it("runs fetch, uploads, a media route and a cancel from a cold start without loading Go", async () => {
    const w = await launch({ configured: "rust" });
    const fetched = await w.tunnel.fetchPenToSink({
      target: target(),
      path: "/api/assets/a.png",
      sinkPath: "file:///cache/a.png",
      headers: { Range: "bytes=4-" },
    });
    expect(fetched.contentType).toBe("rust");
    expect((await w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "hi" })).body).toBe("rust");
    expect((await w.tunnel.uploadPenFile({ target: target(), path: "/u", sourcePath: "file:///f" })).body).toBe("rust");
    const url = await w.tunnel.resolvePenMediaStreamUrl({ target: target(), relativeUrl: "/api/assets/clip.mp4" });
    expect(url).toBe("http://127.0.0.1:41000/m/rust-token/rust-route/clip.mp4");
    expect(w.tunnel.peekPenMediaStreamUrl(target(), "/api/assets/clip.mp4")).toBe(url);

    const hold = deferred<string>();
    w.rust.pending.fetchToSink.push(() => hold.promise);
    const abort = new AbortController();
    const running = w.tunnel.fetchPenToSink({ target: target(), path: "/slow", sinkPath: "file:///s", signal: abort.signal });
    await vi.waitFor(() => expect(w.rust.names().filter((n) => n === "fetchToSink")).toHaveLength(2));
    abort.abort();
    // Rust answers a cancelled request with its canceled failure.
    expect(w.rust.names()).toContain("cancel");
    hold.reject(Object.assign(new Error("canceled"), { code: "ERR_PEN_HTTP_CANCELED" }));
    await expect(running).rejects.toThrow();

    expect(mocks.goLoads).toBe(0);
    expect(mocks.goCalls).toEqual([]);
    expect(mocks.relayLoads).toBe(0);
    const first = w.rust.calls.find((c) => c.name === "fetchToSink")!.arg as Record<string, unknown>;
    expect(first).toMatchObject({
      noiseKey: "A".repeat(43),
      nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
      relays: ["wss://relay.example"],
      service: "goat2",
      owner: ACCOUNT_REF,
      ownerGen: 5,
      path: "/api/assets/a.png",
      headers: { Range: "bytes=4-" },
    });
    const cancel = w.rust.calls.find((c) => c.name === "cancel");
    expect(cancel?.arg).toBe((w.rust.calls.filter((c) => c.name === "fetchToSink")[1]!.arg as { requestId: string }).requestId);
    // The generation is read before the key.
    expect(w.rust.names().indexOf("ownerGeneration")).toBeLessThan(w.rust.names().indexOf("fetchToSink"));
    // Five requests, five Rust tickets: four results and one caller cancel, all healthy outcomes.
    expect(w.sw.penServicesCounters().httpMedia).toMatchObject({ eligible: 5, actual: 5, success: 5, failure: 0, fatal: 0 });
  });

  it("drops a fetch result of a retired activation and fetches again (on Go while in the background)", async () => {
    const w = await launch({ configured: "rust" });
    const hold = deferred<string>();
    w.rust.pending.fetchToSink.push(() => hold.promise);
    const running = w.tunnel.fetchPenToSink({ target: target(), path: "/a.png", sinkPath: "file:///s" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("fetchToSink"));
    background(w);
    hold.resolve(JSON.stringify({ status: 200, headers: {}, contentType: "rust-stale", bytesWritten: 9 }));
    const result = await running;
    expect(result.contentType).toBe("go");
    expect(mocks.go.fetchToSink).toHaveBeenCalledTimes(1);
    expect(w.sw.penServicesCounters().httpMedia).toMatchObject({ stale: 1, success: 0 });
  });

  it("resumes a stale partial download from its staging file with the exact bytes, Range and ETag", async () => {
    const w = await launch({ configured: "rust" });
    const full = new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    const etag = '"v1"';
    const hold = deferred<string>();
    w.rust.pending.fetchToSink.push(async (o) => {
      // Rust wrote 4 bytes and the ETag sidecar, then the app left the foreground.
      mocks.files.set(o.sinkPath as string, full.slice(0, 4));
      mocks.files.set((o.sinkPath as string) + ".etag", new TextEncoder().encode(etag));
      return hold.promise;
    });
    const running = w.tunnel.fetchPenAssetToCache({ target: target(), relativeUrl: "/api/assets/t/clip.mp4" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("fetchToSink"));
    background(w);
    hold.resolve(JSON.stringify({ status: 200, headers: { etag }, contentType: "video/mp4", bytesWritten: 10 }));
    mocks.go.fetchToSink!.mockImplementationOnce(async (opts: { sinkPath: string; headers?: Record<string, string>; appendOn206?: boolean }) => {
      expect(opts.headers).toEqual({ Range: "bytes=4-", "If-Range": etag });
      expect(opts.appendOn206).toBe(true);
      const merged = new Uint8Array(10);
      merged.set(mocks.files.get(opts.sinkPath)!, 0);
      merged.set(full.slice(4), 4);
      mocks.files.set(opts.sinkPath, merged);
      return { status: 206, headers: { etag, "content-range": "bytes 4-9/10" }, contentType: "video/mp4", bytesWritten: 6 };
    });
    const uri = await running;
    expect(mocks.files.get(uri)).toEqual(full);
    expect(mocks.go.fetchToSink).toHaveBeenCalledTimes(1);
  });

  it("never sends a stale upload again", async () => {
    const w = await launch({ configured: "rust" });
    const hold = deferred<string>();
    w.rust.pending.upload.push(() => hold.promise);
    const running = w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "once" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("upload"));
    background(w);
    hold.resolve(JSON.stringify({ status: 201, headers: {}, contentType: "text/plain", body: "late" }));
    await expect(running).rejects.toBeInstanceOf(w.tunnel.PenServiceStaleError);
    expect(w.rust.names().filter((n) => n === "upload")).toHaveLength(1);
    expect(mocks.go.upload ?? vi.fn()).not.toHaveBeenCalled();
  });

  it("restarts once on a new ticket when the activation moves before anything was sent", async () => {
    const w = await launch({ configured: "rust" });
    mocks.getItemAsync.mockImplementationOnce(async () => {
      background(w);
      return "A".repeat(43);
    });
    const result = await w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "x" });
    expect(result.body).toBe("go");
    expect(w.rust.names()).not.toContain("upload");
    expect(mocks.go.upload).toHaveBeenCalledTimes(1);
  });

  it("never retries an owner retirement that lands before dispatch", async () => {
    const w = await launch({ configured: "rust" });
    mocks.getItemAsync.mockImplementationOnce(async () => {
      void w.tunnel.retirePenOwnerMedia(ACCOUNT_REF);
      return "A".repeat(43);
    });
    await expect(
      w.tunnel.fetchPenToSink({ target: target(), path: "/a.png", sinkPath: "file:///s" }),
    ).rejects.toBeInstanceOf(w.tunnel.PenOwnerRetiredError);
    expect(w.rust.names()).not.toContain("fetchToSink");
    expect(mocks.go.fetchToSink ?? vi.fn()).not.toHaveBeenCalled();
  });

  it("registers a stale media route again and reuses cached URLs only on their own activation", async () => {
    const w = await launch({ configured: "rust" });
    const hold = deferred<string>();
    w.rust.pending.registerMediaProxyRoute.push(() => hold.promise);
    const running = w.tunnel.resolvePenMediaStreamUrl({ target: target(), relativeUrl: "/api/assets/v.mp4" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("registerMediaProxyRoute"));
    background(w);
    hold.resolve(JSON.stringify({ url: "http://127.0.0.1:41000/m/rust-token/stale/v.mp4" }));
    expect(await running).toBe("http://127.0.0.1:40000/m/go-token/go-route/clip.mp4");
    // A Go URL made in the background is not reused by a launch on Rust.
    expect(w.tunnel.peekPenMediaStreamUrl(target(), "/api/assets/v.mp4")).toBeNull();

    foreground(w);
    const url = await w.tunnel.resolvePenMediaStreamUrl({ target: target(), relativeUrl: "/api/assets/v.mp4" });
    expect(url).toContain("rust-route");
    expect(w.tunnel.peekPenMediaStreamUrl(target(), "/api/assets/v.mp4")).toBe(url);
    background(w);
    expect(w.tunnel.peekPenMediaStreamUrl(target(), "/api/assets/v.mp4")).toBeNull();
    expect(w.rust.names()).not.toContain("unregisterMediaProxyRoute");
  });

  it("latches the group to Go after a Rust fault", async () => {
    const w = await launch({ configured: "rust" });
    w.rust.pending.fetchToSink.push(async () => {
      throw Object.assign(new Error("panic caught"), { code: "ERR_PEN_HTTP_INTERNAL" });
    });
    await expect(w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" })).rejects.toThrow(
      "panic caught",
    );
    const next = await w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" });
    expect(next.contentType).toBe("go");
    expect(w.sw.penServicesCounters().httpMedia).toMatchObject({ fatal: 1 });
    expect(w.sw.penServicesCounters().httpMedia.fallbackBy.latched).toBe(1);
    // A latched group never calls Rust again, not even for its relay list.
    const after = w.rust.calls.length;
    await w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "x" });
    expect(w.rust.calls.length).toBe(after);
    expect(mocks.relayLoads).toBeGreaterThan(0);
  });

  it("reads the relay list from the backend its ticket names", async () => {
    const w = await launch({ configured: "rust" });
    background(w);
    const result = await w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" });
    expect(result.contentType).toBe("go");
    expect(w.rust.calls).toEqual([]);
    expect(mocks.relayLoads).toBe(1);
  });

  it("never calls Rust for a ticket whose activation retired while begin handed it out", async () => {
    const w = await launch({ configured: "rust" });
    let retired = false;
    w.sw.subscribePenServicesCounters(() => {
      if (retired) return;
      retired = true;
      // A subscriber that retires every activation while begin notifies (an app update about to reload).
      w.sw.retirePenServicesForReload();
    });
    const result = await w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "x" });
    expect(retired).toBe(true);
    expect(result.body).toBe("go");
    expect(w.rust.calls).toEqual([]);
    expect(mocks.go.upload).toHaveBeenCalledTimes(1);
  });

  it("reports an owner retirement, not the resume eviction, for a fetch both stopped", async () => {
    const w = await launch({ configured: "rust" });
    const hold = deferred<string>();
    w.rust.pending.fetchToSink.push(() => hold.promise);
    const running = w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("fetchToSink"));
    expect(w.tunnel.resetPenHttpAfterResume({ startedBeforeMs: Number.MAX_SAFE_INTEGER })).toBe(1);
    const retirement = w.tunnel.retirePenOwnerMedia(ACCOUNT_REF);
    hold.reject(Object.assign(new Error("canceled"), { code: "ERR_PEN_HTTP_CANCELED" }));
    await expect(running).rejects.toBeInstanceOf(w.tunnel.PenOwnerRetiredError);
    await retirement;
    expect(w.rust.names().filter((n) => n === "fetchToSink")).toHaveLength(1);
  });
});

describe("direct hints of a Rust request (L2-E)", () => {
  it("sends LAN discovery's candidates first, each address once, and Go only the target's", async () => {
    mocks.lan = ["10.0.0.5:4000", "10.0.0.6:4000"];
    const withDirect = { ...target(), direct: ["10.0.0.6:4000", "100.64.0.1:4000"] } as Goat2PenConnectionTarget;
    const w = await launch({ configured: "rust" });
    await w.tunnel.fetchPenToSink({ target: withDirect, path: "/a", sinkPath: "file:///s" });
    const sent = w.rust.calls.find((c) => c.name === "fetchToSink")?.arg as { direct?: string[] };
    expect(sent.direct).toEqual(["10.0.0.5:4000", "10.0.0.6:4000", "100.64.0.1:4000"]);
    expect(mocks.goLoads).toBe(0);
    const g = await launch({ configured: "fallback" });
    await g.tunnel.fetchPenToSink({ target: withDirect, path: "/a", sinkPath: "file:///s" });
    // The Go module adds LAN discovery's candidates natively.
    expect(mocks.go.fetchToSink?.mock.calls.at(-1)?.[0]).toMatchObject({ direct: ["10.0.0.6:4000", "100.64.0.1:4000"] });
  });

  it("bounds the merged hints", async () => {
    const { mergePenDirectHints, MAX_PEN_HTTP_DIRECT_HINTS } = await import("./penHttpTunnel");
    const lan = Array.from({ length: 70 }, (_, i) => `10.0.1.${i}:4000`);
    const merged = mergePenDirectHints(lan, ["10.0.1.0:4000", "100.64.0.1:4000"]);
    expect(merged).toHaveLength(MAX_PEN_HTTP_DIRECT_HINTS);
    expect(new Set(merged).size).toBe(merged.length);
    expect(merged[0]).toBe("10.0.1.0:4000");
  });
});

describe("cleanup across both backends", () => {
  it("retires both registries with their own generations, and only a Rust service that runs", async () => {
    const w = await launch({ configured: "fallback" });
    expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("committed");
    expect(w.rust.native.commitOwnerRetirement).not.toHaveBeenCalled();
    expect(mocks.go.sweepPenOwner).toHaveBeenCalledWith(ACCOUNT_REF, 2);

    // A Rust service from before a JS reload still holds work: it is retired too, with its own generation.
    w.rust.markStarted();
    expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("committed");
    expect(w.rust.native.sweepOwner).toHaveBeenCalledWith(ACCOUNT_REF, 7);
    expect(mocks.go.sweepPenOwner).toHaveBeenLastCalledWith(ACCOUNT_REF, 2);

    // One backend that did not commit fails the retirement; the other one still committed and swept.
    w.rust.native.commitOwnerRetirement.mockReturnValueOnce(0);
    await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
    expect(mocks.go.commitPenOwnerRetirement).toHaveBeenCalledTimes(3);
    expect(mocks.go.sweepPenOwner).toHaveBeenCalledTimes(3);
  });

  it("evicts Go after a Go dial and Rust only once its service runs", async () => {
    const w = await launch({ configured: "rust" });
    mocks.goTransportUsed = false;
    await w.tunnel.evictNativePenTunnelSessions();
    expect(mocks.goLoads).toBe(0);
    // L2-E: with no Rust HTTP service the Rust sockets' relay tunnels are retired directly.
    expect(w.paths.retire).toBe(1);
    mocks.goTransportUsed = true;
    await w.tunnel.evictNativePenTunnelSessions();
    expect(mocks.go.evictPenTunnelSessions).toHaveBeenCalledTimes(1);
    expect(w.rust.names()).not.toContain("evict");
    expect(w.paths.retire).toBe(2);
    await w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" });
    await w.tunnel.evictNativePenTunnelSessions();
    expect(w.rust.names()).toContain("evict");
    expect(mocks.go.evictPenTunnelSessions).toHaveBeenCalledTimes(2);
    // The running service's eviction retires every Rust tunnel itself: no second, direct retirement.
    expect(w.paths.retire).toBe(2);
  });

  it("fails the retirement closed when the Rust module cannot be loaded", async () => {
    const w = await launch({ configured: "fallback" });
    const backend = await import("./penHttpMediaBackend");
    backend.setPenHttpMediaNativeForTests(undefined);
    mocks.requireOptional.mockImplementationOnce(() => {
      throw new Error("module registry unavailable");
    });
    await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
    // Go was still retired; a later load that works finds the module (absent here) and the retirement completes.
    expect(mocks.go.sweepPenOwner).toHaveBeenCalledWith(ACCOUNT_REF, 2);
    mocks.requireOptional.mockReturnValueOnce({});
    expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("committed");
  });

  it("treats Rust HTTP as absent only when the binary certainly has none", async () => {
    const w = await launch({ configured: "fallback" });
    const backend = await import("./penHttpMediaBackend");
    backend.setPenHttpMediaNativeForTests(undefined);
    const slot = globalThis as { expo?: { modules?: Record<string, unknown> | null } };
    const saved = slot.expo;
    try {
      // Expo's optional lookup returns null on a registry error as well: no table to check means unknown.
      mocks.requireOptional.mockReturnValue(null);
      slot.expo = undefined;
      await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
      // GoatPenRs is a registered name although the lookup gave null (a module whose build failed reads as undefined).
      slot.expo = { modules: {} };
      Object.defineProperty(slot.expo.modules, "GoatPenRs", { enumerable: true, get: () => undefined });
      await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
      // No GoatPenRs among the registered names: this binary has no Rust HTTP, the retirement completes on Go.
      slot.expo = { modules: {} };
      expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("committed");
      // A module from before the service groups (no HttpMedia) is absent.
      mocks.requireOptional.mockReturnValue({});
      expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("committed");
      // A group without a version, or with an invalid one, is unknown, even when it says its service runs.
      mocks.requireOptional.mockReturnValue({ HttpMedia: { started: () => true } });
      await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
      mocks.requireOptional.mockReturnValue({ HttpMedia: { version: () => "1", started: () => true } });
      await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
      // A version 1 group that lacks the cleanup calls is unknown, an explicit version 0 is absent.
      mocks.requireOptional.mockReturnValue({ HttpMedia: { version: () => 1, started: () => true } });
      await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
      mocks.requireOptional.mockReturnValue({ HttpMedia: { version: () => 0 } });
      expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("committed");
      // A real module whose service runs is retired.
      mocks.requireOptional.mockReturnValue({ HttpMedia: w.rust.native });
      w.rust.markStarted();
      expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("committed");
      expect(w.rust.native.sweepOwner).toHaveBeenCalledWith(ACCOUNT_REF, 7);
    } finally {
      slot.expo = saved;
      mocks.requireOptional.mockReset().mockReturnValue(null);
    }
  });
});
