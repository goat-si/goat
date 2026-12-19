import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { isPenOverCapError } from "./mobile-socket-governor";
import { penFailureOf } from "./penPaths";
import { schemaBinaryNative, clientWsZstdNative } from "./transportNegotiation";
import {
  buildRustPenOpenError,
  createRustPenAdapter,
  resolveRustPenAdapter,
  resetRustPenAdapterCacheForTests,
  activeRustPenAdapter,
  type RustPenNativeModule,
} from "./penTransportBridge";
import { claimPenActiveScope, resetPenActiveScopeForTests } from "./penActiveScope";

const bindings = vi.hoisted(() => ({ expo: vi.fn(), pen: vi.fn() }));
vi.mock("../native/lazyNativeModules", () => ({
  loadExpo: bindings.expo,
  loadPenNative: bindings.pen,
}));

function createFakeNative() {
  const listeners = new Map<string, Set<(event: unknown) => void>>();
  const emit = (name: string, payload: unknown) => {
    for (const cb of [...(listeners.get(name) ?? [])]) cb(payload);
  };
  const native: RustPenNativeModule = {
    penTransportAvailable: vi.fn(() => true),
    penOpenSocket: vi.fn(() => true),
    penCancelOpen: vi.fn(() => true),
    penSendText: vi.fn(() => true),
    penOfferSchemaBinary: vi.fn(() => true),
    penSendSchemaBinary: vi.fn(() => true),
    penCloseSocket: vi.fn(() => true),
    penSocketPath: vi.fn(() => "relay"),
    penForgetDirectAddrs: vi.fn(),
    penClearDirectAddrs: vi.fn(),
    penForgetRelayWinners: vi.fn(),
    penForgetNodeRelayWinner: vi.fn(),
    addListener: vi.fn((eventName, cb) => {
      let set = listeners.get(eventName);
      if (!set) listeners.set(eventName, (set = new Set()));
      set.add(cb);
      return {
        remove() {
          set?.delete(cb);
        },
      };
    }),
  };
  return { native, emit };
}

describe("penTransportBridge", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("offers client_ws.zstd/1 on a Rust socket only when the native build has the Rust Z1 decoder", async () => {
    const without = createRustPenAdapter(createFakeNative().native);
    expect(clientWsZstdNative(without)).toBeUndefined();
    const { native } = createFakeNative();
    const offer = vi.fn((_socketId: string, _reqId: string, _sb: boolean) => true);
    const adapter = createRustPenAdapter({ ...native, penOfferClientWsZstd: offer });
    const zstd = clientWsZstdNative(adapter);
    expect(zstd).toBeDefined();
    await zstd?.offerClientWsZstd("s1", "r1", ["codec/schema-binary-v1", "flow/credit-window-v1", "client_ws.zstd/1"]);
    await zstd?.offerClientWsZstd("s2", "r2", ["client_ws.zstd/1", "dict:09b78446ef28d6cc"]);
    expect(offer.mock.calls).toEqual([
      ["s1", "r1", true],
      ["s2", "r2", false],
    ]);
  });

  it("keeps the selected adapter when a competing lookup fails late", async () => {
    const { native } = createFakeNative();
    const expo = { requireOptionalNativeModule: () => native };
    const delayed = Promise.withResolvers<never>();
    bindings.expo.mockReturnValueOnce(delayed.promise).mockResolvedValue(expo);
    bindings.pen.mockResolvedValue({ isMachineSocketCapEnforced: () => false });
    try {
      const late = resolveRustPenAdapter();
      const first = await resolveRustPenAdapter();
      expect(first).not.toBeNull();
      delayed.reject(new Error("optional binding unavailable"));
      expect(await late).toBe(first);
      expect(activeRustPenAdapter()).toBe(first);
      expect(await resolveRustPenAdapter()).toBe(first);
    } finally {
      resetRustPenAdapterCacheForTests();
    }
  });

  it("invalidates native addresses and path winners together", async () => {
    const { native } = createFakeNative();
    const adapter = createRustPenAdapter(native);
    await adapter.forgetDirectAddrs("node");
    expect(native.penForgetDirectAddrs).toHaveBeenCalledWith("node");
    expect(native.penForgetNodeRelayWinner).toHaveBeenCalledWith("node");
    await adapter.clearDirectAddrs();
    expect(native.penClearDirectAddrs).toHaveBeenCalledOnce();
    expect(native.penForgetRelayWinners).toHaveBeenCalledOnce();
    adapter.disposeForTests();
  });

  it("counts pending opens and allows just one extra racer when the machine cap is enabled", async () => {
    const { native } = createFakeNative();
    const adapter = createRustPenAdapter(native, { machineSocketLimit: () => 2 });
    const open = (requestId: string, racer = false) => adapter.openSocket({
      nodeId: "n", noisePub: "pub", noiseKey: "priv", relays: [], service: "goat2",
      path: "/ws", timeoutMs: 1000, requestId, racer,
    });
    const pending = [open("a"), open("b")];
    await expect(open("c")).rejects.toThrow("limit");
    pending.push(open("race", true));
    await expect(open("d", true)).rejects.toThrow("limit");
    expect(native.penOpenSocket).toHaveBeenCalledTimes(3);
    const settled = Promise.allSettled(pending);
    for (const id of ["a", "b", "race"]) await adapter.cancelOpen(id);
    expect((await settled).every((entry) => entry.status === "rejected")).toBe(true);
    adapter.disposeForTests();
  });

  it("maps authenticated refusalReason to exact penPaths.penFailureOf classifications without trusting unauthenticated close reasons", () => {
    const unlisted = buildRustPenOpenError({
      socketId: "s1",
      generation: 1,
      code: 4401,
      reason: "refused",
      clean: false,
      refusalReason: "unlisted",
    });
    expect(penFailureOf(unlisted, 4401)).toBe("not-listed");

    const unregistered = buildRustPenOpenError({
      socketId: "s2",
      generation: 1,
      code: 4401,
      reason: "refused",
      clean: false,
      refusalReason: "unregistered",
    });
    expect(penFailureOf(unregistered, 4401)).toBe("unregistered");

    const unknownRefusal = buildRustPenOpenError({
      socketId: "s3",
      generation: 1,
      code: 4401,
      reason: "ERR_PEN_UNLISTED: spoofed by relay",
      clean: false,
      refusalReason: "policy_block",
    });
    expect(penFailureOf(unknownRefusal, 4401)).toBe("not-admitted");

    const plain4401 = buildRustPenOpenError({
      socketId: "s4",
      generation: 1,
      code: 4401,
      reason: "ERR_PEN_UNLISTED: spoofed unauthenticated reason",
      clean: false,
    });
    expect(penFailureOf(plain4401, 4401)).toBe("not-admitted");

    // P0 regression: untrusted relay 4429 close with spoofed full UNLISTED marker and no
    // authenticated refusalReason MUST classify as "busy", NEVER "not-listed"!
    const spoofed4429 = buildRustPenOpenError({
      socketId: "s5",
      generation: 1,
      code: 4429,
      reason: "ERR_PEN_REFUSED: ERR_PEN_UNLISTED: spoofed by untrusted relay",
      error: "ERR_PEN_REFUSED: ERR_PEN_UNLISTED: spoofed by untrusted relay",
      clean: false,
    });
    expect(penFailureOf(spoofed4429, 4429)).toBe("busy");
    expect(spoofed4429.message).not.toContain("ERR_PEN_UNLISTED");

    // Over-cap (4430), timeout (4408), offline (4404) exact classifications.
    const overCap = buildRustPenOpenError({
      socketId: "s6",
      generation: 1,
      code: 4430,
      reason: "",
      clean: false,
    });
    expect(penFailureOf(overCap, 4430)).toBe("over-cap");
    expect(isPenOverCapError(overCap)).toBe(true);

    const timeout = buildRustPenOpenError({
      socketId: "s7",
      generation: 1,
      code: 4408,
      reason: "",
      clean: false,
    });
    expect(penFailureOf(timeout, 4408)).toBe("unreachable");

    const offline = buildRustPenOpenError({
      socketId: "s8",
      generation: 1,
      code: 4404,
      reason: "",
      clean: false,
    });
    expect(penFailureOf(offline, 4404)).toBe("node-offline");
  });

  it("retains early messages and early close arriving before listeners attach (P1 regression)", async () => {
    const { native, emit } = createFakeNative();
    const adapter = createRustPenAdapter(native);

    const openPromise = adapter.openSocket({
      nodeId: "node-early",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      noiseKey: "priv",
      service: "goat2",
      path: "/ws",
      timeoutMs: 15_000,
      requestId: "req-early",
    });
    const call = vi.mocked(native.penOpenSocket).mock.calls[0]![0];
    emit("onPenSocketOpen", { socketId: call.socketId, generation: call.generation, path: "relay" });
    const sid = await openPromise;

    // Simulate async ClientCore attachment window: message AND close arrive BEFORE listeners register!
    emit("onPenSocketMessage", { socketId: sid, generation: call.generation, data: "before-close-1" });
    emit("onPenSocketMessage", { socketId: sid, generation: call.generation, data: "before-close-2" });
    emit("onPenSocketClose", {
      socketId: sid,
      generation: call.generation,
      code: 1006,
      reason: "dropped",
      clean: false,
    });

    const messages: string[] = [];
    const closes: number[] = [];
    adapter.onSocketMessage(sid, (ev) => messages.push(ev.text));
    adapter.onSocketClose(sid, (ev) => closes.push(ev.code));

    expect(messages).toEqual(["before-close-1", "before-close-2"]);
    expect(closes).toEqual([1006]);
    adapter.disposeForTests();
  });

  it("resolves openSocket ONLY on onPenSocketOpen, flushes early messages FIFO, and fences stale generations", async () => {
    const { native, emit } = createFakeNative();
    const adapter = createRustPenAdapter(native);

    const openPromise = adapter.openSocket({
      nodeId: "node-1",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      noiseKey: "priv",
      service: "goat2",
      path: "/ws",
      timeoutMs: 15_000,
      requestId: "req-1",
    });

    const call = vi.mocked(native.penOpenSocket).mock.calls[0]![0];
    expect(call.nodeId).toBe("node-1");
    expect(call.localNoiseKey).toBe("priv");

    // Stale generation open event must be ignored!
    emit("onPenSocketOpen", { socketId: call.socketId, generation: call.generation + 99, path: "direct" });
    // Matching generation opens the socket.
    emit("onPenSocketOpen", { socketId: call.socketId, generation: call.generation, path: "direct" });

    const socketId = await openPromise;
    expect(socketId).toBe(call.socketId);
    expect(await adapter.socketPath(socketId)).toBe("direct");

    // Early message buffered before onSocketMessage attaches.
    emit("onPenSocketMessage", { socketId, generation: call.generation, data: "early-1" });
    emit("onPenSocketMessage", { socketId, generation: call.generation + 1, data: "stale-ignored" });
    emit("onPenSocketMessage", { socketId, generation: call.generation, data: "early-2" });

    const received: string[] = [];
    adapter.onSocketMessage(socketId, (ev) => received.push(ev.text));
    expect(received).toEqual(["early-1", "early-2"]);

    // SchemaBinary native bridge present; Stage 1 zstd hook NOT advertised yet.
    expect(schemaBinaryNative(adapter)).toBeDefined();
    expect(clientWsZstdNative(adapter)).toBeUndefined();
    await adapter.offerSchemaBinary(socketId, "sb-1");
    await adapter.sendSchemaBinary(socketId, '{"type":"ping"}');
    expect(native.penOfferSchemaBinary).toHaveBeenCalledWith(socketId, "sb-1");
    expect(native.penSendSchemaBinary).toHaveBeenCalledWith(socketId, '{"type":"ping"}');

    adapter.disposeForTests();
  });

  it("settles openSocket and closeSocket independently when native drops onPenSocketClose (without any later cancel)", async () => {
    vi.useFakeTimers();
    const { native, emit } = createFakeNative();
    const adapter = createRustPenAdapter(native, {
      openWatchdogGraceMs: 100,
      closeSettlementGraceMs: 200,
    });

    // 1. Lost pre-open onPenSocketClose -> open watchdog settles & cancels natively with NO later cancel call!
    const open1 = adapter.openSocket({
      nodeId: "node-1",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      noiseKey: "priv",
      service: "goat2",
      path: "/ws",
      requestId: "req-lost-open",
      timeoutMs: 500,
    });
    const rejection = expect(open1).rejects.toThrow("ERR_PEN_OPEN");
    await vi.advanceTimersByTimeAsync(650);
    await rejection;
    expect(native.penCancelOpen).toHaveBeenCalledTimes(1);

    // 2. Lost post-open onPenSocketClose -> closeSocket fallback settles close listener once!
    const open2 = adapter.openSocket({
      nodeId: "node-1",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      noiseKey: "priv",
      service: "goat2",
      path: "/ws",
      timeoutMs: 15_000,
      requestId: "req-lost-close",
    });
    const call2 = vi.mocked(native.penOpenSocket).mock.calls[1]![0];
    emit("onPenSocketOpen", { socketId: call2.socketId, generation: call2.generation, path: "relay" });
    const sid2 = await open2;

    const closes: number[] = [];
    adapter.onSocketClose(sid2, (ev) => closes.push(ev.code));
    await adapter.closeSocket(sid2, 1000, "bye");
    await vi.advanceTimersByTimeAsync(250);
    expect(closes).toEqual([1000]);

    // Late duplicate native close is ignored.
    emit("onPenSocketClose", {
      socketId: sid2,
      generation: call2.generation,
      code: 1006,
      reason: "late",
      clean: false,
    });
    expect(closes).toEqual([1000]);

    adapter.disposeForTests();
  });

  it("delivers batched onPenSocketMessages in exact FIFO order, respects generation fencing, and enforces early buffer cap mid-batch", async () => {
    const { native, emit } = createFakeNative();
    const adapter = createRustPenAdapter(native);

    const openP = adapter.openSocket({
      nodeId: "node-batch",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      noiseKey: "priv",
      service: "goat2",
      path: "/ws",
      requestId: "req-batch-1",
      timeoutMs: 10_000,
    });
    const call = vi.mocked(native.penOpenSocket).mock.calls[0]![0];
    emit("onPenSocketOpen", { socketId: call.socketId, generation: call.generation, path: "relay" });
    const sid = await openP;

    // Early batch buffered before onSocketMessage attaches, plus stale generation batch ignored.
    emit("onPenSocketMessages", {
      socketId: sid,
      generation: call.generation + 99,
      frames: ["stale-1", "stale-2"],
    });
    emit("onPenSocketMessages", {
      socketId: sid,
      generation: call.generation,
      frames: ["early-0", "early-1"],
    });

    const received: string[] = [];
    adapter.onSocketMessage(sid, ({ text }) => received.push(text));
    expect(received).toEqual(["early-0", "early-1"]);

    // 1,000 streaming frames across 16 batched events (62.5x fewer native->JS crossings) preserve exact order.
    let batchEvents = 0;
    const total = 1_000;
    const batchSize = 64;
    for (let start = 0; start < total; start += batchSize) {
      const frames: string[] = [];
      for (let i = start; i < Math.min(total, start + batchSize); i += 1) {
        frames.push(`f-${i}`);
      }
      batchEvents += 1;
      emit("onPenSocketMessages", { socketId: sid, generation: call.generation, frames });
    }
    expect(batchEvents).toBe(16);
    expect(received).toHaveLength(2 + total);
    expect(received[2]).toBe("f-0");
    expect(received[received.length - 1]).toBe("f-999");

    // Mid-batch early buffer overflow closes once and drops trailing frames in the same batch.
    const open2P = adapter.openSocket({
      nodeId: "node-overflow",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      noiseKey: "priv",
      service: "goat2",
      path: "/ws",
      requestId: "req-batch-overflow",
      timeoutMs: 10_000,
    });
    const call2 = vi.mocked(native.penOpenSocket).mock.calls[1]![0];
    emit("onPenSocketOpen", { socketId: call2.socketId, generation: call2.generation, path: "relay" });
    const sid2 = await open2P;
    const huge = "x".repeat(3 * 1024 * 1024); // ~6 MiB utf8BytesApprox each
    emit("onPenSocketMessages", {
      socketId: sid2,
      generation: call2.generation,
      frames: [huge, huge, "should-not-buffer"],
    });
    expect(native.penCloseSocket).toHaveBeenCalledWith(sid2, 1008, "early buffer overflow");
    const overflowCloses: number[] = [];
    adapter.onSocketClose(sid2, (ev) => overflowCloses.push(ev.code));
    expect(overflowCloses).toEqual([1008]);

    adapter.disposeForTests();
  });
  it("sends the focused environment's open sockets and thread to the native batcher, and follows opens and closes", async () => {
    const { native, emit } = createFakeNative();
    const setScope = vi.fn((_ids: readonly string[], _thread: string | null) => true);
    const clearScope = vi.fn(() => true);
    const adapter = createRustPenAdapter({ ...native, penSetActiveScope: setScope, penClearActiveScope: clearScope });
    const open = async (requestId: string, nodeId: string, environmentId?: string) => {
      const pending = adapter.openSocket({
        nodeId,
        noisePub: "pub",
        relays: ["wss://relay.example"],
        noiseKey: "priv",
        service: "goat2",
        path: "/ws",
        timeoutMs: 15_000,
        requestId,
        ...(environmentId !== undefined ? { environmentId } : {}),
      });
      const call = vi.mocked(native.penOpenSocket).mock.calls.at(-1)![0];
      emit("onPenSocketOpen", { socketId: call.socketId, generation: call.generation, path: "relay" });
      return { socketId: await pending, generation: call.generation };
    };
    const a = await open("ra", "node-a", "env-a");
    // Nothing focused yet: native is never told about a scope it does not have.
    expect(setScope).not.toHaveBeenCalled();
    expect(clearScope).not.toHaveBeenCalled();

    adapter.setActiveScope({ environmentId: "env-a", threadId: "t1" });
    expect(setScope).toHaveBeenLastCalledWith([a.socketId], "t1");
    // The same scope again is not re-sent.
    adapter.setActiveScope({ environmentId: "env-a", threadId: "t1" });
    expect(setScope).toHaveBeenCalledTimes(1);

    // Another machine's socket stays out; a second socket of the environment (by node id fallback) joins.
    await open("rb", "node-b", "env-b");
    expect(setScope).toHaveBeenCalledTimes(1);
    adapter.setActiveScope({ environmentId: "node-c", threadId: "t2" });
    expect(setScope).toHaveBeenLastCalledWith([], "t2");
    const c = await open("rc", "node-c");
    expect(setScope).toHaveBeenLastCalledWith([c.socketId], "t2");
    emit("onPenSocketClose", { socketId: c.socketId, generation: c.generation, code: 1006, reason: "", clean: false });
    expect(setScope).toHaveBeenLastCalledWith([], "t2");

    adapter.setActiveScope(null);
    adapter.setActiveScope(null);
    expect(clearScope).toHaveBeenCalledTimes(1);
    adapter.disposeForTests();
  });

  it("keeps working on a native build without the scope export or when it throws", async () => {
    const { native } = createFakeNative();
    const without = createRustPenAdapter(native);
    expect(() => without.setActiveScope({ environmentId: "e", threadId: "t" })).not.toThrow();
    without.disposeForTests();
    const failing = vi.fn(() => {
      throw new Error("native failure");
    });
    const adapter = createRustPenAdapter({ ...native, penSetActiveScope: failing, penClearActiveScope: () => true });
    expect(() => adapter.setActiveScope({ environmentId: "e", threadId: "t" })).not.toThrow();
    // A failed send is retried on the next change instead of being remembered as applied.
    adapter.setActiveScope({ environmentId: "e", threadId: "t" });
    expect(failing).toHaveBeenCalledTimes(2);
    adapter.disposeForTests();
  });

  it("the resolved adapter follows the focused-thread registry", async () => {
    const { native } = createFakeNative();
    const setScope = vi.fn((_ids: readonly string[], _thread: string | null) => true);
    const clearScope = vi.fn(() => true);
    const expo = { requireOptionalNativeModule: () => ({ ...native, penSetActiveScope: setScope, penClearActiveScope: clearScope }) };
    bindings.expo.mockResolvedValue(expo);
    bindings.pen.mockResolvedValue({ isMachineSocketCapEnforced: () => false });
    const releaseEarly = claimPenActiveScope({ environmentId: "env", threadId: "early" });
    try {
      expect(await resolveRustPenAdapter()).not.toBeNull();
      expect(setScope).toHaveBeenLastCalledWith([], "early");
      const release = claimPenActiveScope({ environmentId: "env", threadId: "t9" });
      expect(setScope).toHaveBeenLastCalledWith([], "t9");
      release();
      expect(setScope).toHaveBeenLastCalledWith([], "early");
      releaseEarly();
      expect(clearScope).toHaveBeenCalledTimes(1);
    } finally {
      releaseEarly();
      resetRustPenAdapterCacheForTests();
      resetPenActiveScopeForTests();
    }
    claimPenActiveScope({ environmentId: "env", threadId: "after-reset" });
    expect(setScope).not.toHaveBeenCalledWith([], "after-reset");
    resetPenActiveScopeForTests();
  });
});
