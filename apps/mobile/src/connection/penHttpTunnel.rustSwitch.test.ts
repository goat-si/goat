import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { createMemoryKvBackend, type HotShellKvStore } from "../persistence/hot-shell-store";

// The httpMedia service group on GoatPenRs.HttpMedia, its only backend since mobile Pen L3-A
// (devlog 2026-12-18-mobile-pen-l3a-rust-only-runtime.md; the switch wiring is L2-B-wire).

const mocks = vi.hoisted(() => ({
  goLoads: 0,
  relayLoads: 0,
  lan: [] as string[],
  getItemAsync: vi.fn(async (_key: string): Promise<string | null> => "A".repeat(43)),
  requireOptional: vi.fn((_name: string): unknown => null),
  files: new Map<string, Uint8Array>(),
}));

// Loading the Go module is counted and fails: nothing on these paths may import it.
vi.mock("@goat/mobile-pen-native", () => {
  mocks.goLoads += 1;
  throw new Error("the Go Pen module was loaded");
});

vi.mock("./penRelays", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./penRelays")>()),
  loadPenRelays: async () => {
    mocks.relayLoads += 1;
    return ["wss://relay.example"];
  },
}));

// L2-E: LAN discovery's candidates from the Go-free shell for a Rust request.
vi.mock("./penShell", () => ({ goFreeLanCandidates: async (_nodeId: string) => mocks.lan }));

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

/** A cold JS runtime: fresh modules, the switch launched once. httpMedia needs no stored preference (Rust is required). */
async function launch(options: { version?: number; kv?: HotShellKvStore } = {}): Promise<World> {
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
  mocks.relayLoads = 0;
  mocks.lan = [];
  mocks.files.clear();
  mocks.getItemAsync.mockReset().mockResolvedValue("A".repeat(43));
});

afterEach(() => {
  vi.restoreAllMocks();
  // No path in this file loads the Go module.
  expect(mocks.goLoads).toBe(0);
});

describe("httpMedia without a stored preference", () => {
  it("serves every request on Rust from a cold start", async () => {
    const w = await launch();
    const result = await w.tunnel.fetchPenToSink({ target: target(), path: "/a.png", sinkPath: "file:///s" });
    expect(result.contentType).toBe("rust");
    expect((await w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "x" })).body).toBe("rust");
    expect(w.sw.penServicesCounters().httpMedia).toMatchObject({ eligible: 2, actual: 2, fallback: 0 });
  });

  it("fails closed on a binary without the group (version() 0, an OTA update onto an older binary)", async () => {
    const w = await launch({ version: 0 });
    await expect(
      w.tunnel.fetchPenToSink({ target: target(), path: "/a.png", sinkPath: "file:///s" }),
    ).rejects.toMatchObject({ code: "ERR_PEN_RS_UNAVAILABLE", reason: "native-missing" });
    await expect(w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "x" })).rejects.toMatchObject({
      code: "ERR_PEN_RS_UNAVAILABLE",
    });
    expect(w.rust.calls).toEqual([]);
    expect(w.sw.penServicesCounters().httpMedia).toMatchObject({ eligible: 2, actual: 0, fallback: 2 });
    expect(w.sw.penServicesCounters().httpMedia.fallbackBy["native-missing"]).toBe(2);
  });
});

describe("httpMedia on Rust", () => {
  it("runs fetch, uploads, a media route and a cancel from a cold start without loading Go", async () => {
    const w = await launch();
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

  it("drops a fetch result of a retired activation and fetches again on a new Rust activation in the background", async () => {
    const w = await launch();
    const hold = deferred<string>();
    w.rust.pending.fetchToSink.push(() => hold.promise);
    const running = w.tunnel.fetchPenToSink({ target: target(), path: "/a.png", sinkPath: "file:///s" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("fetchToSink"));
    background(w);
    hold.resolve(JSON.stringify({ status: 200, headers: {}, contentType: "rust-stale", bytesWritten: 9 }));
    const result = await running;
    expect(result.contentType).toBe("rust");
    expect(w.rust.names().filter((n) => n === "fetchToSink")).toHaveLength(2);
    expect(w.sw.penServicesCounters().httpMedia).toMatchObject({ stale: 1, success: 1 });
  });

  it("resumes a stale partial download from its staging file with the exact bytes, Range and ETag", async () => {
    const w = await launch();
    const full = new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    const etag = '"v1"';
    const hold = deferred<string>();
    w.rust.pending.fetchToSink.push(async (o) => {
      // Rust wrote 4 bytes and the ETag sidecar, then the app left the foreground.
      mocks.files.set(o.sinkPath as string, full.slice(0, 4));
      mocks.files.set((o.sinkPath as string) + ".etag", new TextEncoder().encode(etag));
      return hold.promise;
    });
    w.rust.pending.fetchToSink.push(async (o) => {
      expect(o.headers).toEqual({ Range: "bytes=4-", "If-Range": etag });
      expect(o.appendOn206).toBe(true);
      const sinkPath = o.sinkPath as string;
      const merged = new Uint8Array(10);
      merged.set(mocks.files.get(sinkPath)!, 0);
      merged.set(full.slice(4), 4);
      mocks.files.set(sinkPath, merged);
      return JSON.stringify({
        status: 206,
        headers: { etag, "content-range": "bytes 4-9/10" },
        contentType: "video/mp4",
        bytesWritten: 6,
      });
    });
    const running = w.tunnel.fetchPenAssetToCache({ target: target(), relativeUrl: "/api/assets/t/clip.mp4" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("fetchToSink"));
    background(w);
    hold.resolve(JSON.stringify({ status: 200, headers: { etag }, contentType: "video/mp4", bytesWritten: 10 }));
    const uri = await running;
    expect(mocks.files.get(uri)).toEqual(full);
    expect(w.rust.names().filter((n) => n === "fetchToSink")).toHaveLength(2);
  });

  it("never sends a stale upload again", async () => {
    const w = await launch();
    const hold = deferred<string>();
    w.rust.pending.upload.push(() => hold.promise);
    const running = w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "once" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("upload"));
    background(w);
    hold.resolve(JSON.stringify({ status: 201, headers: {}, contentType: "text/plain", body: "late" }));
    await expect(running).rejects.toBeInstanceOf(w.tunnel.PenServiceStaleError);
    expect(w.rust.names().filter((n) => n === "upload")).toHaveLength(1);
  });

  it("restarts once on a new ticket when the activation moves before anything was sent", async () => {
    const w = await launch();
    mocks.getItemAsync.mockImplementationOnce(async () => {
      background(w);
      return "A".repeat(43);
    });
    const result = await w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "x" });
    expect(result.body).toBe("rust");
    expect(w.rust.names().filter((n) => n === "upload")).toHaveLength(1);
    expect(mocks.getItemAsync).toHaveBeenCalledTimes(2);
  });

  it("never retries an owner retirement that lands before dispatch", async () => {
    const w = await launch();
    mocks.getItemAsync.mockImplementationOnce(async () => {
      void w.tunnel.retirePenOwnerMedia(ACCOUNT_REF);
      return "A".repeat(43);
    });
    await expect(
      w.tunnel.fetchPenToSink({ target: target(), path: "/a.png", sinkPath: "file:///s" }),
    ).rejects.toBeInstanceOf(w.tunnel.PenOwnerRetiredError);
    expect(w.rust.names()).not.toContain("fetchToSink");
  });

  it("registers a stale media route again and reuses cached URLs only on their own activation", async () => {
    const w = await launch();
    const hold = deferred<string>();
    w.rust.pending.registerMediaProxyRoute.push(() => hold.promise);
    const running = w.tunnel.resolvePenMediaStreamUrl({ target: target(), relativeUrl: "/api/assets/v.mp4" });
    await vi.waitFor(() => expect(w.rust.names()).toContain("registerMediaProxyRoute"));
    background(w);
    hold.resolve(JSON.stringify({ url: "http://127.0.0.1:41000/m/rust-token/stale/v.mp4" }));
    // The stale route is dropped and the route is registered again on the background activation.
    const url = await running;
    expect(url).toBe("http://127.0.0.1:41000/m/rust-token/rust-route/clip.mp4");
    expect(w.rust.names().filter((n) => n === "registerMediaProxyRoute")).toHaveLength(2);
    expect(w.tunnel.peekPenMediaStreamUrl(target(), "/api/assets/v.mp4")).toBe(url);
    // The next retirement ends that activation: its URL is never handed out again.
    background(w);
    expect(w.tunnel.peekPenMediaStreamUrl(target(), "/api/assets/v.mp4")).toBeNull();
    foreground(w);
    expect(await w.tunnel.resolvePenMediaStreamUrl({ target: target(), relativeUrl: "/api/assets/v.mp4" })).toBe(url);
    expect(w.rust.names().filter((n) => n === "registerMediaProxyRoute")).toHaveLength(3);
    expect(w.rust.names()).not.toContain("unregisterMediaProxyRoute");
  });

  it("opens a new Rust activation after a Rust fault (a required group never latches)", async () => {
    const w = await launch();
    w.rust.pending.fetchToSink.push(async () => {
      throw Object.assign(new Error("panic caught"), { code: "ERR_PEN_HTTP_INTERNAL" });
    });
    await expect(w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" })).rejects.toThrow(
      "panic caught",
    );
    const next = await w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" });
    expect(next.contentType).toBe("rust");
    expect(w.sw.penServicesCounters().httpMedia).toMatchObject({ fatal: 1, success: 1, fallback: 0 });
    expect(w.sw.penServicesCounters().httpMedia.fallbackBy.latched).toBe(0);
  });

  it("serves a request in the background on Rust with the Rust relay list", async () => {
    const w = await launch();
    background(w);
    const result = await w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" });
    expect(result.contentType).toBe("rust");
    expect(w.rust.names()).toContain("compiledRelays");
    expect(mocks.relayLoads).toBe(0);
  });

  it("refuses a request whose activation retired for a reload while begin handed it out, and calls no Rust", async () => {
    const w = await launch();
    let retired = false;
    w.sw.subscribePenServicesCounters(() => {
      if (retired) return;
      retired = true;
      // A subscriber that retires every activation while begin notifies (an app update about to reload).
      w.sw.retirePenServicesForReload();
    });
    await expect(w.tunnel.uploadPenBody({ target: target(), path: "/u", bodyText: "x" })).rejects.toMatchObject({
      code: "ERR_PEN_RS_UNAVAILABLE",
      reason: "reloading",
    });
    expect(retired).toBe(true);
    expect(w.rust.calls).toEqual([]);
  });

  it("reports an owner retirement, not the resume eviction, for a fetch both stopped", async () => {
    const w = await launch();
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
  it("sends LAN discovery's candidates first, then the target's, each address once", async () => {
    mocks.lan = ["10.0.0.5:4000", "10.0.0.6:4000"];
    const withDirect = { ...target(), direct: ["10.0.0.6:4000", "100.64.0.1:4000"] } as Goat2PenConnectionTarget;
    const w = await launch();
    await w.tunnel.fetchPenToSink({ target: withDirect, path: "/a", sinkPath: "file:///s" });
    const sent = w.rust.calls.find((c) => c.name === "fetchToSink")?.arg as { direct?: string[] };
    expect(sent.direct).toEqual(["10.0.0.5:4000", "10.0.0.6:4000", "100.64.0.1:4000"]);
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

describe("cleanup of the Rust HTTP service", () => {
  it("retires only a Rust service that runs, with its own generation", async () => {
    const w = await launch();
    // No service in this process: nothing native holds this reference's work, and none is started for the cleanup.
    expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("unsupported");
    expect(w.rust.native.commitOwnerRetirement).not.toHaveBeenCalled();
    expect(w.rust.native.started()).toBe(false);

    // A Rust service from before a JS reload still holds work: it is retired, with its own generation.
    w.rust.markStarted();
    expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("committed");
    expect(w.rust.native.commitOwnerRetirement).toHaveBeenCalledWith(ACCOUNT_REF);
    expect(w.rust.native.sweepOwner).toHaveBeenCalledWith(ACCOUNT_REF, 7);

    // A retirement Rust did not commit fails, and nothing is swept for it.
    w.rust.native.commitOwnerRetirement.mockReturnValueOnce(0);
    await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
    expect(w.rust.native.sweepOwner).toHaveBeenCalledTimes(1);
  });

  it("evicts the Rust service once it runs and otherwise retires the Rust relay tunnels alone", async () => {
    const w = await launch();
    await w.tunnel.evictNativePenTunnelSessions();
    // L2-E: with no Rust HTTP service the Rust sockets' relay tunnels are retired directly, and no service starts.
    expect(w.paths.retire).toBe(1);
    expect(w.rust.names()).not.toContain("evict");
    expect(w.rust.native.started()).toBe(false);
    await w.tunnel.fetchPenToSink({ target: target(), path: "/a", sinkPath: "file:///s" });
    await w.tunnel.evictNativePenTunnelSessions();
    expect(w.rust.names()).toContain("evict");
    // The running service's eviction retires every Rust tunnel itself: no second, direct retirement.
    expect(w.paths.retire).toBe(1);
  });

  it("fails the retirement closed when the Rust module cannot be loaded", async () => {
    const w = await launch();
    const backend = await import("./penHttpMediaBackend");
    backend.setPenHttpMediaNativeForTests(undefined);
    mocks.requireOptional.mockImplementationOnce(() => {
      throw new Error("module registry unavailable");
    });
    await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
    // A later load that works finds the module (without HttpMedia here) and the retirement completes.
    mocks.requireOptional.mockReturnValueOnce({});
    expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("unsupported");
  });

  it("treats Rust HTTP as absent only when the binary certainly has none", async () => {
    const w = await launch();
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
      // No GoatPenRs among the registered names: this binary has no Rust HTTP and nothing holds the work.
      slot.expo = { modules: {} };
      expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("unsupported");
      // A module from before the service groups (no HttpMedia) is absent.
      mocks.requireOptional.mockReturnValue({});
      expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("unsupported");
      // A group without a version, or with an invalid one, is unknown, even when it says its service runs.
      mocks.requireOptional.mockReturnValue({ HttpMedia: { started: () => true } });
      await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
      mocks.requireOptional.mockReturnValue({ HttpMedia: { version: () => "1", started: () => true } });
      await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
      // A version 1 group that lacks the cleanup calls is unknown, an explicit version 0 is absent.
      mocks.requireOptional.mockReturnValue({ HttpMedia: { version: () => 1, started: () => true } });
      await expect(w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).rejects.toThrow("could not be stopped");
      mocks.requireOptional.mockReturnValue({ HttpMedia: { version: () => 0 } });
      expect(await w.tunnel.retirePenOwnerMedia(ACCOUNT_REF)).toBe("unsupported");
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
