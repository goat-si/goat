import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { penFailureOf } from "./penPaths";
import { schemaBinaryNative, clientWsZstdNative } from "./transportNegotiation";
import {
  buildRustPenOpenError,
  createRustPenAdapter,
  type RustPenNativeModule,
} from "./penTransportBridge";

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
    const rejection = expect(open1).rejects.toThrow("ERR_PEN_DIAL");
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
});
