import { setTimeout as queueDelay } from "node:timers/promises";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

// Keep the real lazy loader, native wrapper, compiled-list promise, transport switch and Rust
// adapter. Only the Expo endpoints are fake. Each test represents a separate process launch.
const compiled = ["https://relay.example"];
type Dial = { relays: string[]; direct?: string[]; socketId: string; generation: number };

async function launch(backend: "go" | "rust", options: {
  cold?: boolean;
  unlinked?: boolean;
  markerFailure?: boolean;
  rollingBack?: boolean;
  measureOpen?: () => void;
  /** GoatPenRs answers pen_compiled_relays (L1-E); absent on an older Rust build. */
  rustRelays?: string[];
  /** The launch's hint claim (#6227): "rust" claimed the Rust store, "go" claimed none, undefined never ran. */
  hintOwner?: "rust" | "go";
} = {}) {
  vi.resetModules();
  const calls: string[] = [];
  const queue = Promise.withResolvers<string[]>();
  const listeners = new Map<string, (data: unknown) => void>();
  const native = {
    addListener(name: string, listener: (data: unknown) => void) {
      listeners.set(name, listener);
      return { remove() { listeners.delete(name); } };
    },
    lanCandidates: vi.fn(() => "192.168.1.2:4000"),
    peekAllowedRelays: vi.fn(() => options.cold ? null : compiled),
    allowedRelays: vi.fn(() => {
      calls.push("async");
      return queue.promise;
    }),
    openSocket: vi.fn(async (_dial: Dial) => {
      options.measureOpen?.();
      calls.push("go");
      throw new Error("fixture stopped at Go open");
    }),
  };
  const rust = {
    addListener: native.addListener,
    penTransportAvailable: () => true,
    penOpenSocket: vi.fn(({ socketId, generation }: Dial) => {
      options.measureOpen?.();
      calls.push("rust");
      listeners.get("onPenSocketClose")?.({
        socketId, generation, code: 4401, clean: false, reason: "", refusalReason: "unlisted",
      });
      return true;
    }),
    penCancelOpen: vi.fn(), penSendText: vi.fn(), penOfferSchemaBinary: vi.fn(),
    penSendSchemaBinary: vi.fn(), penCloseSocket: vi.fn(), penSocketPath: vi.fn(),
    penForgetDirectAddrs: vi.fn(), penClearDirectAddrs: vi.fn(),
    penForgetRelayWinners: vi.fn(), penForgetNodeRelayWinner: vi.fn(),
    ...(options.rustRelays ? { penCompiledRelays: vi.fn(() => options.rustRelays!) } : {}),
  };
  if (options.hintOwner !== undefined) {
    (globalThis as { __GOAT_PEN_DIRECT_HINT_OWNER__?: unknown }).__GOAT_PEN_DIRECT_HINT_OWNER__ =
      options.hintOwner === "rust" ? rust : null;
  }
  vi.doMock("expo", () => ({
    requireNativeModule: () => native,
    requireOptionalNativeModule: (name: string) => name === "GoatPenRs" && !options.unlinked ? rust : null,
  }));
  const { createMemoryKvBackend } = await import("../persistence/hot-shell-store");
  const transport = await import("./penTransportSwitch");
  const { PenSocket } = await import("./penSocket");
  const kv = createMemoryKvBackend();
  // A new installation selects Rust. Use a previous automatic rollback for
  // the Go control group, as a legacy Go preference alone now selects Rust.
  if (backend === "go" || options.rollingBack) {
    kv.setStringSync(transport.PEN_TRANSPORT_STORAGE_KEY, JSON.stringify({
      v: 1, configured: backend, pendingActivation: !!options.rollingBack,
      crashes: options.rollingBack ? 1 : 0, rolledBackAtMs: backend === "go" ? 1 : null,
    }));
  }
  const write = kv.setStringSync;
  const tracked = {
    ...kv,
    setStringSync(key: string, value: string) {
      if (JSON.parse(value).pendingActivation) {
        calls.push("marker");
        if (options.markerFailure) throw new Error("fixture storage unavailable");
      }
      write(key, value);
    },
  };
  transport.penTransportLaunch({ kv: tracked, isDurable: () => true });
  const loadNoiseKey = vi.fn(async () => { calls.push("key"); return "A".repeat(43); });
  const onNotListed = vi.fn();
  const dial = (purpose: "machine" | "pairing" = "machine") => new PenSocket({
    nodeId: "test", noisePub: "A".repeat(43), loadNoiseKey, onNotListed, purpose,
    relays: ["wss://other.example", "wss://relay.example"],
  });
  return { native, rust, calls, dial, queue, onNotListed, loadNoiseKey };
}

async function resetLaunch() {
  delete (globalThis as { __GOAT_PEN_DIRECT_HINT_OWNER__?: unknown }).__GOAT_PEN_DIRECT_HINT_OWNER__;
  (await import("./penTransportBridge")).resetRustPenAdapterCacheForTests();
  (await import("./penTransportSwitch")).resetPenTransportSwitchForTests();
  vi.doUnmock("expo");
}

afterEach(resetLaunch);

describe("first Pen dial through the compiled relay list", () => {
  for (const backend of ["rust", "go"] as const) {
    it.each([false, true])(`${backend} preserves admission order and skips the Expo queue on hit (cold=%s)`, async (cold) => {
      const { native, rust, calls, dial, queue, onNotListed } = await launch(backend, { cold });
      expect(calls).toEqual([]);
      const socket = dial();
      try {
        await vi.waitFor(() => expect(calls.length).toBeGreaterThan(1));
        if (cold) {
          expect(calls).toEqual(["key", "async"]);
          queue.resolve(compiled);
        } else {
          expect(native.allowedRelays).not.toHaveBeenCalled();
        }
        await vi.waitFor(() => expect(socket.readyState).toBe(3));
        expect(calls).toEqual(["key", ...(cold ? ["async"] : []), ...(backend === "rust" ? ["marker"] : []), backend]);
        const open = backend === "rust" ? rust.penOpenSocket : native.openSocket;
        expect(open).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ relays: compiled }));
        expect(onNotListed).toHaveBeenCalledTimes(backend === "rust" ? 1 : 0);
      } finally {
        socket.close();
        queue.resolve(compiled);
      }
    });
  }

  it.each(["unlinked", "rollingBack", "markerFailure", "pairing"] as const)("keeps %s on Go", async (reason) => {
    const { dial, calls, rust } = await launch("rust", { [reason]: true });
    const socket = dial(reason === "pairing" ? "pairing" : "machine");
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(calls).toEqual(reason === "markerFailure" ? ["key", "marker", "go"] : ["key", "go"]);
    expect(rust.penOpenSocket).not.toHaveBeenCalled();
  });

  it("keeps LAN hints live across dials while sharing the same channel list", async () => {
    const { native, rust, dial } = await launch("rust");
    const first = dial();
    await vi.waitFor(() => expect(first.readyState).toBe(3));
    native.lanCandidates.mockReturnValue("192.168.2.3:4000");
    const second = dial();
    await vi.waitFor(() => expect(second.readyState).toBe(3));
    expect(rust.penOpenSocket.mock.calls.map(([opts]) => opts.direct)).toEqual([["192.168.1.2:4000"], ["192.168.2.3:4000"]]);
    expect(native.peekAllowedRelays).toHaveBeenCalledOnce();
  });

  it("does not consume the list or activate Rust after key removal", async () => {
    const { native, calls, dial, loadNoiseKey } = await launch("rust");
    loadNoiseKey.mockRejectedValueOnce(new Error("missing key"));
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(native.peekAllowedRelays).not.toHaveBeenCalled();
    expect(calls).toEqual([]);
  });

  it("preserves the empty-build pairing error and does not activate Rust", async () => {
    const { calls, dial, queue } = await launch("rust", { cold: true });
    queue.resolve([]);
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(socket.failure).toMatchObject({ message: "this build has no Pen relay list" });
    expect(calls).toEqual(["key", "async"]);
  });

  it("never activates Rust when cancelled during the authoritative load", async () => {
    const { calls, dial, queue } = await launch("rust", { cold: true });
    const socket = dial();
    await vi.waitFor(() => expect(calls).toEqual(["key", "async"]));
    socket.close();
    queue.resolve(compiled);
    await (await import("./penRelays")).loadPenRelays();
    await vi.dynamicImportSettled();
    expect(socket.readyState).toBe(3);
    expect(calls).toEqual(["key", "async"]);
  });
});


// L1-E with #6227 N2: one relay provider per launch. The Rust machine dial asks the module it dials with; every other
// caller (pairing, HTTP, QR) asks the launch's provider, which is Rust only when the launch claimed the Rust hint store.
describe("compiled relay list provider (L1-E)", () => {
  it("a Rust launch that claimed the hint store never asks Go for the list", async () => {
    const { native, rust, dial, calls } = await launch("rust", { rustRelays: compiled, hintOwner: "rust" });
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(calls).toEqual(["key", "marker", "rust"]);
    expect(rust.penOpenSocket).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ relays: compiled }));
    expect(await (await import("./penRelays")).loadPenRelays()).toEqual(compiled);
    expect(native.peekAllowedRelays).not.toHaveBeenCalled();
    expect(native.allowedRelays).not.toHaveBeenCalled();
  });

  it("a failed hint claim keeps other callers on Go while the Rust socket reads Rust's list", async () => {
    const { native, rust, dial } = await launch("rust", { rustRelays: compiled, hintOwner: "go" });
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(rust.penOpenSocket).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ relays: compiled }));
    expect(native.peekAllowedRelays).not.toHaveBeenCalled();
    expect(await (await import("./penRelays")).loadPenRelays()).toEqual(compiled);
    expect(native.peekAllowedRelays).toHaveBeenCalledOnce();
  });


  it("a broken Rust relay export fails the Rust dial before activation and never reads Go", async () => {
    const { native, rust, dial, calls } = await launch("rust", { rustRelays: compiled, hintOwner: "rust" });
    rust.penCompiledRelays!.mockImplementation(() => { throw new Error("bad export"); });
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(socket.failure).toMatchObject({ message: "bad export" });
    expect(calls).toEqual(["key"]);
    expect(rust.penOpenSocket).not.toHaveBeenCalled();
    await expect((await import("./penRelays")).loadPenRelays()).rejects.toThrow("bad export");
    expect(native.peekAllowedRelays).not.toHaveBeenCalled();
    expect(native.allowedRelays).not.toHaveBeenCalled();
  });

  it("a malformed Rust relay answer fails the same way", async () => {
    const { native, rust, dial, calls } = await launch("rust", { rustRelays: compiled, hintOwner: "rust" });
    rust.penCompiledRelays!.mockImplementation(() => ["https://relay.example\nhttps://other.example"]);
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(socket.failure).toMatchObject({ message: "Rust Pen relay list is unusable" });
    expect(calls).toEqual(["key"]);
    expect(native.peekAllowedRelays).not.toHaveBeenCalled();
    expect(native.allowedRelays).not.toHaveBeenCalled();
  });

  it("a Go launch with Rust linked keeps Go's list for the socket and every caller", async () => {
    const { native, rust, dial } = await launch("go", { rustRelays: ["https://other.example"], hintOwner: "go" });
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(native.openSocket).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ relays: compiled }));
    expect(rust.penCompiledRelays).not.toHaveBeenCalled();
    expect(await (await import("./penRelays")).loadPenRelays()).toEqual(compiled);
  });
});

// Measure the controlled queue dependency, not radio, native loader or Release startup latency.
// Record the endpoint itself instead of timing vi.waitFor polling or mock socket settlement.
if (process.env.PEN_MEASURE === "1") {
  for (const backend of ["rust", "go"] as const) {
    it(`measures first ${backend} dispatch with an injected 8 ms async queue delay`, { timeout: 30_000 }, async () => {
      const timings = { async: [] as number[], hit: [] as number[] };
      for (let i = 0; i < 21; i++) {
        for (const cold of [i % 2 === 0, i % 2 !== 0]) {
          let opened = 0;
          const { native, rust, dial } = await launch(backend, {
            cold, measureOpen: () => { opened = performance.now(); },
          });
          native.allowedRelays.mockImplementation(() => queueDelay(8, compiled));
          const start = performance.now();
          const socket = dial();
          await new Promise<void>((resolve) => socket.addEventListener("close", () => resolve()));
          expect(backend === "rust" ? rust.penOpenSocket : native.openSocket).toHaveBeenCalledOnce();
          expect(native.allowedRelays).toHaveBeenCalledTimes(cold ? 1 : 0);
          if (i > 0) timings[cold ? "async" : "hit"].push(opened - start);
          await resetLaunch();
        }
      }
      for (const [mode, samples] of Object.entries(timings)) {
        samples.sort((a, b) => a - b);
        process.stdout.write(`Pen ${backend} ${mode} (8 ms injected) n=20 p50=${samples[9]!.toFixed(2)}ms p95=${samples[18]!.toFixed(2)}ms\n`);
      }
    });
  }
}
