import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

// PRD Part 12 P12-9: the Rust client core keeps a socket's text deltas from JS, so no "message" arrives for them. The
// socket's own heartbeat (GoatPenRs onTransportActivity, named by socket id) keeps its governor lease and its wire's 90 s
// silence watchdog alive; another socket's heartbeat never does. The real Rust adapter (penTransportBridge.ts),
// PenSocket, wire and governor run here; only the GoatPenRs Expo native module is a fake (mobile Pen L3-A: Rust only).

const fakes = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: unknown) => void>>();
  const emit = (name: string, event: unknown) => {
    for (const listener of [...(listeners.get(name) ?? [])]) listener(event);
  };
  /** The socket id the adapter chose for each node's dial. */
  const socketIds = new Map<string, string>();
  const closes: Array<readonly [string, number, string]> = [];
  const native = {
    penTransportAvailable: () => true,
    penOpenSocket: (options: { socketId: string; generation: number; nodeId: string }) => {
      socketIds.set(options.nodeId, options.socketId);
      queueMicrotask(() =>
        emit("onPenSocketOpen", { socketId: options.socketId, generation: options.generation, path: "relay" }),
      );
      return true;
    },
    penCancelOpen: () => true,
    penSendText: () => true,
    penOfferSchemaBinary: () => true,
    penSendSchemaBinary: () => true,
    penCloseSocket: (socketId: string, code: number, reason: string) => {
      closes.push([socketId, code, reason]);
      return true;
    },
    penSocketPath: () => "relay",
    penForgetRelayWinners: () => undefined,
    penForgetNodeRelayWinner: () => undefined,
    penForgetDirectAddrs: () => undefined,
    penClearDirectAddrs: () => undefined,
    penCompiledRelays: () => ["wss://relay.example"],
    addListener: (name: string, listener: (event: unknown) => void) => {
      const set = listeners.get(name) ?? new Set();
      set.add(listener);
      listeners.set(name, set);
      return { remove: () => set.delete(listener) };
    },
  };
  return { native, emit, socketIds, closes };
});
vi.mock("@goat/mobile-pen-native", () => {
  throw new Error("the Go Pen module was loaded");
});
vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) => (name === "GoatPenRs" ? fakes.native : null),
}));

import { Effect, Exit, Scope } from "effect";
import { HOST_SILENCE_TIMEOUT_MS, makeGoat2Wire } from "../../../../packages/client-runtime/src/goat2/wire.ts";
import { DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS, createMobileSocketGovernor } from "./mobile-socket-governor";
import { PenSocket } from "./penSocket";

/** What GoatPenRs sends for one socket: native code kept 40 frames from JS since the last one. */
/** A valid base64url Noise key (the wrapper checks the shape). */
const KEY = "A".repeat(43);

function heartbeat(event: unknown) {
  fakes.emit("onTransportActivity", event);
}

/** The socket id of a node's dial. */
function socketOf(nodeId: string): string {
  const id = fakes.socketIds.get(nodeId);
  if (id === undefined) throw new Error("no dial to " + nodeId);
  return id;
}

function closedWith(nodeId: string) {
  const socketId = socketOf(nodeId);
  return fakes.closes.filter(([id]) => id === socketId).map(([, code, reason]) => ({ code, reason }));
}

describe("PenSocket transport activity", () => {
  beforeEach(() => {
    fakes.socketIds.clear();
    fakes.closes.length = 0;
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("keeps a streaming socket's lease and wire alive for 120 s while a dead host's wire still closes at 90 s", async () => {
    expect(HOST_SILENCE_TIMEOUT_MS).toBe(90_000);
    expect(DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS).toBeLessThan(120_000);
    const evicted: string[] = [];
    const governor = createMobileSocketGovernor({ onSocketEvicted: (info) => evicted.push(info.nodeId) });
    governor.setHomeMachine("home");
    // Host A holds the direct slot (relay route: closed after 60 s without traffic); Host B is the home socket.
    const options = { noisePub: KEY, relays: ["wss://relay.example"], loadNoiseKey: async () => KEY, governor, routeKind: "relay" as const };
    const a = new PenSocket({ ...options, nodeId: "a" });
    const b = new PenSocket({ ...options, nodeId: "home" });
    await vi.waitFor(() => expect([a.readyState, b.readyState]).toEqual([1, 1]));
    const activity = { a: 0, b: 0 };
    a.addEventListener("activity", () => activity.a++);
    b.addEventListener("activity", () => activity.b++);
    const scopes = [Effect.runSync(Scope.make()), Effect.runSync(Scope.make())] as const;
    const wireA = Effect.runSync(Scope.provide(scopes[0])(makeGoat2Wire(a)));
    const wireB = Effect.runSync(Scope.provide(scopes[1])(makeGoat2Wire(b)));

    // Host A streams for 120 s; every delta stays native, so JS sees only A's heartbeat, once a second. Events that
    // name no socket, or a socket nobody holds, reach nobody.
    for (let second = 1; second <= 120; second++) {
      vi.advanceTimersByTime(1_000);
      heartbeat({ socketId: socketOf("a"), sequence: second, frames: 40, bytes: 4_000 });
      heartbeat({ sequence: second, frames: 40, bytes: 4_000 });
      heartbeat({ socketId: "sock-gone", sequence: second, frames: 1, bytes: 1 });
      if (second < 90) expect(closedWith("home")).toEqual([]);
      // Host B sent nothing: its wire gives up at 90 s, whatever A does.
      if (second === 90) expect(closedWith("home")).toEqual([{ code: 4000, reason: "host stopped responding" }]);
    }
    expect(closedWith("a")).toEqual([]);
    expect(evicted).toEqual([]);
    expect(a.readyState).toBe(1);
    expect(wireA.responsive).toBe(true);
    expect(wireA.inboundFrames).toBe(0);
    expect(wireB.responsive).toBe(false);
    expect(activity).toEqual({ a: 120, b: 0 });

    // A goes quiet: its lease closes it after the relay idle window.
    vi.advanceTimersByTime(DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS);
    expect(evicted).toEqual(["a"]);
    expect(closedWith("a")).toEqual([{ code: 1000, reason: "governor-evicted" }]);
    for (const scope of scopes) Effect.runSync(Scope.close(scope, Exit.void));
  });

  it("the same stream without heartbeats loses the lease at 60 s and the wire at 90 s (what the heartbeat prevents)", async () => {
    const evicted: string[] = [];
    const governor = createMobileSocketGovernor({ onSocketEvicted: (info) => evicted.push(info.nodeId) });
    governor.setHomeMachine("home");
    const quiet = new PenSocket({ nodeId: "q", noisePub: KEY, relays: ["wss://relay.example"], loadNoiseKey: async () => KEY, governor, routeKind: "relay" });
    await vi.waitFor(() => expect(quiet.readyState).toBe(1));
    const scope = Effect.runSync(Scope.make());
    Effect.runSync(Scope.provide(scope)(makeGoat2Wire(quiet)));
    vi.advanceTimersByTime(DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS);
    expect(evicted).toEqual(["q"]);
    Effect.runSync(Scope.close(scope, Exit.void));
  });
});
