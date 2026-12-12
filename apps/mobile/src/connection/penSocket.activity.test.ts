import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

// PRD Part 12 P12-9: the Rust client core keeps a socket's text deltas from JS, so no "message" arrives for them. The
// socket's own heartbeat (GoatPenRs onTransportActivity, named by socket id) keeps its governor lease and its wire's 90 s
// silence watchdog alive; another socket's heartbeat never does. The real goat-pen wrapper, PenSocket, wire and
// governor run here; only the two Expo native modules are fakes.

type Listener = (event: unknown) => void;
const fakes = vi.hoisted(() => ({
  goatPen: {
    openSocket: vi.fn(async (options: { nodeId: string }) => `sock-${options.nodeId}`),
    closeSocket: vi.fn(async () => {}),
    cancelOpen: vi.fn(async () => {}),
    sendText: vi.fn(async () => {}),
    allowedRelays: vi.fn(async () => ["wss://relay.example"]),
  },
  heartbeats: new Set<(event: unknown) => void>(),
}));
vi.mock("expo", () => ({
  requireNativeModule: () =>
    new Proxy({ addListener: () => ({ remove() {} }) } as Record<string, unknown>, {
      get(target, prop: string) {
        if (prop in target) return target[prop];
        return fakes.goatPen[prop as keyof typeof fakes.goatPen];
      },
    }),
  requireOptionalNativeModule: (name: string) =>
    name === "GoatPenRs"
      ? {
          addListener: (_event: string, listener: Listener) => {
            fakes.heartbeats.add(listener);
            return { remove: () => fakes.heartbeats.delete(listener) };
          },
        }
      : null,
}));

import { Effect, Exit, Scope } from "effect";
import { HOST_SILENCE_TIMEOUT_MS, makeGoat2Wire } from "../../../../packages/client-runtime/src/goat2/wire.ts";
import { DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS, createMobileSocketGovernor } from "./mobile-socket-governor";
import { PenSocket } from "./penSocket";

/** What GoatPenRs sends for one socket: native code kept 40 frames from JS since the last one. */
/** A valid base64url Noise key (the wrapper checks the shape). */
const KEY = "A".repeat(43);

function heartbeat(event: unknown) {
  for (const listener of [...fakes.heartbeats]) listener(event);
}

function closedWith(socketId: string) {
  return fakes.goatPen.closeSocket.mock.calls
    .filter((call: unknown[]) => call[0] === socketId)
    .map((call: unknown[]) => ({ code: call[1], reason: call[2] }));
}

describe("PenSocket transport activity", () => {
  beforeEach(() => {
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
      heartbeat({ socketId: "sock-a", sequence: second, frames: 40, bytes: 4_000 });
      heartbeat({ sequence: second, frames: 40, bytes: 4_000 });
      heartbeat({ socketId: "sock-gone", sequence: second, frames: 1, bytes: 1 });
      if (second < 90) expect(closedWith("sock-home")).toEqual([]);
      // Host B sent nothing: its wire gives up at 90 s, whatever A does.
      if (second === 90) expect(closedWith("sock-home")).toEqual([{ code: 4000, reason: "host stopped responding" }]);
    }
    expect(closedWith("sock-a")).toEqual([]);
    expect(evicted).toEqual([]);
    expect(a.readyState).toBe(1);
    expect(wireA.responsive).toBe(true);
    expect(wireA.inboundFrames).toBe(0);
    expect(wireB.responsive).toBe(false);
    expect(activity).toEqual({ a: 120, b: 0 });

    // A goes quiet: its lease closes it after the relay idle window.
    vi.advanceTimersByTime(DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS);
    expect(evicted).toEqual(["a"]);
    expect(closedWith("sock-a")).toEqual([{ code: 1000, reason: "governor-evicted" }]);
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

