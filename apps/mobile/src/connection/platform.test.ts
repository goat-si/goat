import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  openSocket: vi.fn(),
  cancelOpen: vi.fn(async () => {}),
  sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}),
  onSocketMessage: vi.fn(),
  onSocketClose: vi.fn(),
  onTransportActivity: vi.fn(() => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
  evictPenTunnelSessions: vi.fn(async () => 0),
  updateActiveAccountRoomsNetworkState: vi.fn(async () => {}),
  addNetworkPathListener: vi.fn(() => ({ remove() {} })),
  networkPathSummary: vi.fn(async (): Promise<string | null> => "wifi"),
  localTailnet: vi.fn(async (): Promise<boolean | null> => false),
  forgetRelayWinners: vi.fn(async () => {}),
  lanCandidateListeners: new Set<(event: { nodeId: string }) => void>(),
  addLanCandidateListener: vi.fn(),
  backgroundQuiesceListeners: new Set<() => void>(),
  addBackgroundQuiesceListener: vi.fn(),
}));

const core = vi.hoisted(() => ({
  attachSocket: vi.fn(() => true),
  detachSocket: vi.fn(() => true),
  routeSubscription: vi.fn(() => true),
  unrouteSubscription: vi.fn(() => true),
}));
vi.mock("expo", () => ({ requireOptionalNativeModule: (name: string) => name === "GoatPenRs" ? core : null }));

const platformHooks = vi.hoisted(() => ({
  networkListeners: new Set<(state: { isConnected?: boolean; type?: string }) => void>(),
  appStateListeners: new Set<(state: string) => void>(),
  currentAppState: "active" as string,
  initialNetworkState: { isConnected: true, type: "WIFI" } as { isConnected?: boolean; type?: string },
}));

vi.mock("@goat/mobile-pen-native", () => native);
vi.mock("expo-crypto", () => ({
  randomUUID: () => "uuid-1",
  getRandomBytes: (size: number) => new Uint8Array(size),
  digest: async () => new ArrayBuffer(32),
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
}));
vi.mock("expo-constants", () => ({ default: { expoConfig: { version: "1.0.0" } } }));
vi.mock("expo-device", () => ({
  DeviceType: { PHONE: 1, TABLET: 2 },
  deviceType: 1,
  modelName: "iPhone",
  osVersion: "18.0",
}));
vi.mock("expo-network", () => ({
  NetworkStateType: {
    NONE: "NONE",
    UNKNOWN: "UNKNOWN",
    CELLULAR: "CELLULAR",
    WIFI: "WIFI",
    BLUETOOTH: "BLUETOOTH",
    ETHERNET: "ETHERNET",
    WIMAX: "WIMAX",
    VPN: "VPN",
    OTHER: "OTHER",
  },
  getNetworkStateAsync: vi.fn(async () => platformHooks.initialNetworkState),
  addNetworkStateListener: vi.fn((listener: (state: { isConnected?: boolean; type?: string }) => void) => {
    platformHooks.networkListeners.add(listener);
    return {
      remove: () => {
        platformHooks.networkListeners.delete(listener);
      },
    };
  }),
}));
vi.mock("expo-secure-store", () => ({
  getItemAsync: vi.fn(async () => "noise-key"),
  setItemAsync: vi.fn(async () => {}),
  deleteItemAsync: vi.fn(async () => {}),
}));
vi.mock("expo-sqlite", () => ({
  openDatabaseSync: vi.fn(() => ({
    execSync: vi.fn(),
    getFirstSync: vi.fn(() => null),
    getAllSync: vi.fn(() => []),
    runSync: vi.fn(),
  })),
}));
vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return platformHooks.currentAppState;
    },
    addEventListener: vi.fn((_event: string, listener: (state: string) => void) => {
      platformHooks.appStateListeners.add(listener);
      return {
        remove: () => {
          platformHooks.appStateListeners.delete(listener);
        },
      };
    }),
  },
  Platform: { OS: "ios", Version: "18.0" },
}));
vi.mock("../lib/runtime", async () => {
  const Layer = await import("effect/Layer");
  return { layer: Layer.empty };
});

import { Connectivity, Wakeups } from "@goat2/client-runtime/connection";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import {
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  isMobileHybridSocketCapEnabled,
  mobileSocketGovernor,
  resolveMobileMaxConcurrentConnections,
} from "./governor-instance";
import { MAX_ACTIVE_MOBILE_SOCKETS, createMobileSocketGovernor } from "./mobile-socket-governor";
import { PEN_TUNNEL_EVICTION_WAIT_MS } from "./penHttpTunnel";
import {
  createMobilePenSocket,
  layerConnectivity,
  layerWakeups,
  penDirectCandidates,
  penSocketOpenOptions,
  resolvePenSocketGovernor,
  subscribePenBackgroundQuiesce,
} from "./platform";

async function waitForOpen(socket: {
  readonly readyState: number;
  readonly failure?: unknown;
  addEventListener: (
    type: "open" | "close" | "error",
    listener: () => void,
    options?: { readonly once?: boolean },
  ) => void;
}): Promise<void> {
  if (socket.readyState === 1) return;
  if (socket.readyState >= 2) {
    throw new Error(`Socket closed before open: ${String(socket.failure)}`);
  }
  await new Promise<void>((resolve, reject) => {
    socket.addEventListener("open", () => resolve(), { once: true });
    socket.addEventListener(
      "close",
      () => reject(new Error(`Socket closed before open: ${String(socket.failure)}`)),
      { once: true },
    );
  });
}

describe("mobile connection platform PenSocket governor gating", () => {
  beforeEach(() => {
    let seq = 0;
    native.openSocket.mockReset().mockImplementation(async () => `native-sock-${++seq}`);
    native.cancelOpen.mockReset().mockResolvedValue(undefined);
    native.sendText.mockReset().mockResolvedValue(undefined);
    native.closeSocket.mockReset().mockResolvedValue(undefined);
    native.onSocketMessage.mockReset().mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockReset().mockImplementation(() => ({ remove() {} }));
  });

  it("attaches the linked core when a machine socket opens and detaches on close", async () => {
    const socket = createMobilePenSocket(
      { nodeId: "node", noisePub: "pub", relays: ["wss://relay.example"], phoneKeyRef: "key" },
      { capEnabled: false, loadNoiseKey: async () => "key" },
    );
    try {
      await waitForOpen(socket);
      expect(socket.clientCoreAttached()).toBe(true);
      expect(core.attachSocket).toHaveBeenCalledWith("native-sock-1");
    } finally {
      socket.close();
    }
    // The native close event completes the asynchronous close request.
    const [, onClose] = native.onSocketClose.mock.calls[0] ?? [];
    onClose({ code: 1000, reason: "done", clean: true });
    expect(core.detachSocket).toHaveBeenCalledWith("native-sock-1");
  });

  it("gates the governor and maxConcurrentConnections from the exact same hybrid cap switch", () => {
    expect(isMobileHybridSocketCapEnabled({})).toBe(false);
    expect(isMobileHybridSocketCapEnabled({ EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP: "0" })).toBe(
      false,
    );
    expect(isMobileHybridSocketCapEnabled({ EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP: "1" })).toBe(
      true,
    );

    // Default environment leaves the hybrid cap disabled, so the governor is NOT attached. The
    // registry stays demand-gated by the 1-hop policy; only both switches off leave it uncapped.
    expect(MOBILE_HYBRID_SOCKET_CAP_ENABLED).toBe(false);
    expect(resolvePenSocketGovernor(false)).toBeUndefined();
    expect(resolveMobileMaxConcurrentConnections(false)).toBe(MAX_ACTIVE_MOBILE_SOCKETS);
    expect(resolveMobileMaxConcurrentConnections(false, false)).toBeUndefined();

    // When enabled, both governor and maxConcurrentConnections turn on in strict lockstep.
    expect(resolvePenSocketGovernor(true)).toBe(mobileSocketGovernor);
    expect(resolveMobileMaxConcurrentConnections(true)).toBe(MAX_ACTIVE_MOBILE_SOCKETS);
  });

  it("default build (capEnabled = false) opens 3+ paired Pen machines with zero governor evictions or thrash", async () => {
    const evicted: Array<{ nodeId: string; reason: string }> = [];
    const gov = createMobileSocketGovernor({
      onSocketEvicted: (info) => evicted.push({ nodeId: info.nodeId, reason: info.reason }),
    });

    const sockets = [];
    for (const index of [1, 2, 3, 4]) {
      const socket = createMobilePenSocket(
        {
          nodeId: `node-${index}`,
          noisePub: "pub",
          relays: ["wss://relay.example"],
          phoneKeyRef: `key-${index}`,
        },
        {
          capEnabled: false,
          governor: gov,
          loadNoiseKey: async () => `key-${index}`,
        },
      );
      await waitForOpen(socket);
      sockets.push(socket);
    }

    // All 4 sockets stay open concurrently; the evicting governor was never attached.
    expect(sockets.map((socket) => socket.readyState)).toEqual([1, 1, 1, 1]);
    expect(evicted).toEqual([]);
    expect(gov.getActiveSocketCount()).toBe(0);
    expect(native.closeSocket).not.toHaveBeenCalled();

    for (const socket of sockets) socket.close();
    gov.dispose();
  });

  it("capped build (capEnabled = true) attaches the governor and enforces <= 2 active Pen sockets", async () => {
    const evicted: Array<{ nodeId: string; reason: string }> = [];
    const gov = createMobileSocketGovernor({
      onSocketEvicted: (info) => evicted.push({ nodeId: info.nodeId, reason: info.reason }),
    });
    gov.setHomeMachine("node-1");

    const s1 = createMobilePenSocket(
      { nodeId: "node-1", noisePub: "pub", relays: ["wss://relay.example"], phoneKeyRef: "key-1" },
      { capEnabled: true, governor: gov, loadNoiseKey: async () => "key-1" },
    );
    await waitForOpen(s1);

    const s2 = createMobilePenSocket(
      { nodeId: "node-2", noisePub: "pub", relays: ["wss://relay.example"], phoneKeyRef: "key-2" },
      { capEnabled: true, governor: gov, loadNoiseKey: async () => "key-2" },
    );
    await waitForOpen(s2);
    expect(gov.getActiveSocketCount()).toBe(2);
    expect(gov.getActiveNodeIds()).toEqual(["node-1", "node-2"]);

    const s3 = createMobilePenSocket(
      { nodeId: "node-3", noisePub: "pub", relays: ["wss://relay.example"], phoneKeyRef: "key-3" },
      { capEnabled: true, governor: gov, loadNoiseKey: async () => "key-3" },
    );
    await waitForOpen(s3);

    expect(gov.getActiveSocketCount()).toBe(2);
    expect(gov.getActiveNodeIds()).toEqual(["node-1", "node-3"]);
    expect(s1.readyState).toBe(1);
    expect(s2.readyState).toBeGreaterThanOrEqual(2);
    expect(s3.readyState).toBe(1);
    expect(evicted).toEqual([{ nodeId: "node-2", reason: "replaced" }]);

    s1.close();
    s3.close();
    gov.dispose();
  });
});

describe("mobile connection platform wakeups and network transitions", () => {
  it("maps the runtime's open options: a replacement races, an upgrade races with direct first", () => {
    expect(penSocketOpenOptions(undefined)).toEqual({});
    expect(penSocketOpenOptions({ replacement: true })).toEqual({ racing: true });
    expect(penSocketOpenOptions({ replacement: true, preferDirect: true })).toEqual({ racing: true, preferDirect: true });
    expect(penSocketOpenOptions({ preferDirect: true })).toEqual({});
  });

  it("emits the machine's resolved LAN candidates only, and stops listening when the lease ends", async () => {
    native.addLanCandidateListener.mockReset().mockImplementation((listener: (event: { nodeId: string }) => void) => {
      native.lanCandidateListeners.add(listener);
      return { remove: () => void native.lanCandidateListeners.delete(listener) };
    });
    let seen = 0;
    const fiber = Effect.runFork(
      Stream.runForEach(penDirectCandidates("node-a"), () =>
        Effect.sync(() => {
          seen += 1;
        }),
      ),
    );
    try {
      await vi.waitFor(() => expect(native.lanCandidateListeners.size).toBe(1));
      for (const listener of native.lanCandidateListeners) listener({ nodeId: "node-b" });
      for (const listener of native.lanCandidateListeners) listener({ nodeId: "node-a" });
      await vi.waitFor(() => expect(seen).toBe(1));
    } finally {
      await Effect.runPromise(Fiber.interrupt(fiber));
    }
    expect(native.lanCandidateListeners.size).toBe(0);
  });

  beforeEach(() => {
    platformHooks.networkListeners.clear();
    platformHooks.appStateListeners.clear();
    platformHooks.currentAppState = "active";
    platformHooks.initialNetworkState = { isConnected: true, type: "WIFI" };
    native.evictPenTunnelSessions.mockReset().mockResolvedValue(0);
    native.updateActiveAccountRoomsNetworkState.mockReset().mockResolvedValue(undefined);
    native.addNetworkPathListener.mockReset().mockImplementation(() => ({ remove() {} }));
    native.networkPathSummary.mockReset().mockResolvedValue("wifi");
    native.localTailnet.mockReset().mockResolvedValue(false);
    native.forgetRelayWinners.mockReset().mockResolvedValue(undefined);
  });

  /** The phone sleeps with GOAT in the foreground: the 2 s wake-watch tick sees the wall clock jump 25 s. */
  async function wakeFromForegroundSleep(): Promise<void> {
    const dateNowSpy = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 25_000);
    await vi.advanceTimersByTimeAsync(2_000);
    dateNowSpy.mockRestore();
  }

  it("reads the network again on a wake from foreground sleep, so a missed online event does not leave it offline", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-10T09:00:00.000Z"));
      platformHooks.initialNetworkState = { isConnected: false, type: "NONE" };
      const statuses: Array<string> = [];
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          const wakeups = yield* Wakeups.ConnectionWakeups;
          yield* Effect.forkChild(Stream.runDrain(wakeups.changes));
          yield* Stream.runForEach(connectivity.changes, (status) =>
            Effect.sync(() => {
              statuses.push(status);
            }),
          );
        }).pipe(Effect.provide(Layer.mergeAll(layerConnectivity, layerWakeups))),
      );
      try {
        await vi.waitFor(() => expect(platformHooks.appStateListeners.size).toBeGreaterThan(0));
        await vi.advanceTimersByTimeAsync(0);
        // The network came back while the phone slept, and its event never reached JavaScript.
        platformHooks.initialNetworkState = { isConnected: true, type: "WIFI" };
        expect(statuses).toEqual([]);

        await wakeFromForegroundSleep();

        await vi.waitFor(() => expect(statuses).toContain("online"));
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("re-races direct against relay on a wake from foreground sleep when Tailscale changed meanwhile", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-10T10:00:00.000Z"));
      const received: Array<string> = [];
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const wakeups = yield* Wakeups.ConnectionWakeups;
          yield* Stream.runForEach(wakeups.changes, (event) =>
            Effect.sync(() => {
              received.push(event);
            }),
          );
        }).pipe(Effect.provide(layerWakeups)),
      );
      try {
        // The re-race starts once the native module loads and seeds the current path (Tailscale off).
        await vi.waitFor(() => expect(native.localTailnet).toHaveBeenCalled());
        await vi.advanceTimersByTimeAsync(5_000);
        expect(native.forgetRelayWinners).not.toHaveBeenCalled();
        expect(received).toEqual([]);

        // Tailscale connected while the phone slept with GOAT in the foreground: no path event arrives.
        native.localTailnet.mockResolvedValue(true);
        await wakeFromForegroundSleep();
        // The re-race debounce (1.5 s) settles.
        await vi.advanceTimersByTimeAsync(2_000);

        expect(native.forgetRelayWinners).toHaveBeenCalledTimes(1);
        expect(received).toContain("application-active-long");
        expect(received).toContain("network-changed");
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("reads the network again on a return to the foreground when connectivity runs without a wakeups subscriber", async () => {
    platformHooks.initialNetworkState = { isConnected: false, type: "NONE" };
    const statuses: Array<string> = [];
    const fiber = Effect.runFork(
      Effect.gen(function* () {
        const connectivity = yield* Connectivity.Connectivity;
        yield* Stream.runForEach(connectivity.changes, (status) =>
          Effect.sync(() => {
            statuses.push(status);
          }),
        );
      }).pipe(Effect.provide(layerConnectivity)),
    );
    try {
      await vi.waitFor(() => expect(platformHooks.appStateListeners.size).toBe(1));
      platformHooks.initialNetworkState = { isConnected: true, type: "WIFI" };
      for (const listener of platformHooks.appStateListeners) listener("active");
      await vi.waitFor(() => expect(statuses).toEqual(["online"]));
    } finally {
      await Effect.runPromise(Fiber.interrupt(fiber));
    }
  });

  it("reads the path and the network once on one wake, however many wakeups subscribers watch", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-10T11:00:00.000Z"));
      platformHooks.initialNetworkState = { isConnected: false, type: "NONE" };
      const statuses: Array<string> = [];
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          const wakeups = yield* Wakeups.ConnectionWakeups;
          // Two independent subscribers, like the supervisors of two machines.
          yield* Effect.forkChild(Stream.runDrain(wakeups.changes));
          yield* Effect.forkChild(Stream.runDrain(wakeups.changes));
          yield* Stream.runForEach(connectivity.changes, (status) =>
            Effect.sync(() => {
              statuses.push(status);
            }),
          );
        }).pipe(Effect.provide(Layer.mergeAll(layerConnectivity, layerWakeups))),
      );
      try {
        await vi.waitFor(() => expect(native.localTailnet).toHaveBeenCalledTimes(1));
        await vi.advanceTimersByTimeAsync(5_000);
        native.localTailnet.mockClear();
        platformHooks.initialNetworkState = { isConnected: true, type: "WIFI" };

        await wakeFromForegroundSleep();
        await vi.advanceTimersByTimeAsync(2_000);

        // Both subscribers share one re-race: one path read for the wake.
        expect(native.localTailnet).toHaveBeenCalledTimes(1);
        expect(statuses).toEqual(["online"]);
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("watches app state, the network and the native path once however many supervisors subscribe", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-11T08:00:00.000Z"));
      const received: Array<string> = [];
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          const wakeups = yield* Wakeups.ConnectionWakeups;
          // Three saved machines and the discovery registry: every one subscribes both streams.
          for (let index = 0; index < 3; index++) {
            yield* Effect.forkChild(Stream.runDrain(wakeups.changes));
            yield* Effect.forkChild(Stream.runDrain(connectivity.changes));
          }
          yield* Effect.forkChild(Stream.runDrain(connectivity.changes));
          yield* Stream.runForEach(wakeups.changes, (event) =>
            Effect.sync(() => {
              received.push(event);
            }),
          );
        }).pipe(Effect.provide(Layer.mergeAll(layerConnectivity, layerWakeups))),
      );
      try {
        await vi.waitFor(() => expect(native.localTailnet).toHaveBeenCalled());
        await vi.advanceTimersByTimeAsync(5_000);
        // One app-state listener for wakeups and one for connectivity; one expo-network listener for connectivity,
        // one for the path tracker and one for the direct re-race; one native path monitor subscription.
        expect(platformHooks.appStateListeners.size).toBe(2);
        expect(platformHooks.networkListeners.size).toBe(3);
        expect(native.addNetworkPathListener).toHaveBeenCalledTimes(1);
        expect(native.localTailnet).toHaveBeenCalledTimes(1);

        // A short background: the idle tunnels are retired once, and every subscriber still gets the wakeup.
        for (const listener of platformHooks.appStateListeners) listener("background");
        await vi.advanceTimersByTimeAsync(2_000);
        native.evictPenTunnelSessions.mockClear();
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.advanceTimersByTimeAsync(0);
        await vi.waitFor(() => expect(received).toContain("application-active-probe"));
        expect(native.evictPenTunnelSessions).toHaveBeenCalledTimes(1);
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
      // The last subscriber leaving removes every listener.
      expect(platformHooks.appStateListeners.size).toBe(0);
      expect(platformHooks.networkListeners.size).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  // ResumeFreeze-L2 (with L1): Pen dials open their stream over the relay's multiplexed tunnels. The wakeup went out in
  // the same tick as the fire-and-forget tunnel eviction, so a resume-race replacement or a redial could ride a tunnel
  // that died in the suspension and hang until its open timeout.
  it("sends a resume wakeup only after the tunnel eviction it started settled, and at most after the wait bound", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-14T08:00:00.000Z"));
      const received: Array<string> = [];
      let finishEviction: () => void = () => undefined;
      native.evictPenTunnelSessions.mockReset().mockImplementation(
        () => new Promise<number>((resolve) => {
          finishEviction = () => resolve(0);
        }),
      );
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const wakeups = yield* Wakeups.ConnectionWakeups;
          yield* Stream.runForEach(wakeups.changes, (event) =>
            Effect.sync(() => {
              received.push(event);
            }),
          );
        }).pipe(Effect.provide(layerWakeups)),
      );
      try {
        await vi.waitFor(() => expect(platformHooks.appStateListeners.size).toBeGreaterThan(0));
        // A long background: the return retires the tunnels and waits for that before the wakeup.
        for (const listener of platformHooks.appStateListeners) listener("background");
        vi.setSystemTime(new Date("2026-12-14T08:01:00.000Z"));
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.advanceTimersByTimeAsync(100);
        expect(native.evictPenTunnelSessions).toHaveBeenCalledTimes(1);
        expect(received).toEqual([]);
        finishEviction();
        await vi.advanceTimersByTimeAsync(10);
        expect(received).toEqual(["application-active-long"]);

        // An eviction that never answers holds the wakeup back no longer than the bound.
        for (const listener of platformHooks.appStateListeners) listener("background");
        vi.setSystemTime(new Date("2026-12-14T08:02:00.000Z"));
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.advanceTimersByTimeAsync(PEN_TUNNEL_EVICTION_WAIT_MS - 50);
        expect(native.evictPenTunnelSessions).toHaveBeenCalledTimes(2);
        expect(received).toEqual(["application-active-long"]);
        await vi.advanceTimersByTimeAsync(100);
        expect(received).toEqual(["application-active-long", "application-active-long"]);
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("sends one network-changed on a Wi-Fi to cellular switch, after the relay winners are forgotten", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-11T09:00:00.000Z"));
      const order: Array<string> = [];
      native.forgetRelayWinners.mockImplementation(async () => {
        order.push("forget-relay-winners");
      });
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const wakeups = yield* Wakeups.ConnectionWakeups;
          yield* Stream.runForEach(wakeups.changes, (event) =>
            Effect.sync(() => {
              order.push(event);
            }),
          );
        }).pipe(Effect.provide(layerWakeups)),
      );
      try {
        await vi.waitFor(() => expect(native.localTailnet).toHaveBeenCalled());
        await vi.advanceTimersByTimeAsync(5_000);
        expect(order).toEqual([]);

        platformHooks.initialNetworkState = { isConnected: true, type: "CELLULAR" };
        native.networkPathSummary.mockResolvedValue("cellular");
        for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "CELLULAR" });
        await vi.advanceTimersByTimeAsync(0);
        // The switch wakes at once (no 1.5 s re-race debounce), and only after the relay winners are forgotten.
        await vi.waitFor(() => expect(order).toEqual(["forget-relay-winners", "network-changed"]));

        // The re-race does not send the same change a second time once its debounce settles.
        await vi.advanceTimersByTimeAsync(10_000);
        expect(order).toEqual(["forget-relay-winners", "network-changed"]);
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps account rooms paused in the background: a Wi-Fi or cellular event there passes only offline through", async () => {
    platformHooks.currentAppState = "background";
    const fiber = Effect.runFork(
      Effect.gen(function* () {
        const wakeups = yield* Wakeups.ConnectionWakeups;
        yield* Stream.runDrain(wakeups.changes);
      }).pipe(Effect.provide(layerWakeups)),
    );
    try {
      await vi.waitFor(() => expect(platformHooks.networkListeners.size).toBeGreaterThan(0));
      for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "CELLULAR" });
      for (const listener of platformHooks.networkListeners) listener({ isConnected: false, type: "NONE" });
      await vi.waitFor(() => expect(native.updateActiveAccountRoomsNetworkState).toHaveBeenCalledWith("offline"));
      for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "WIFI" });
      await new Promise((resolve) => setImmediate(resolve));
      // A "wifi" or "cellular" state would unpause the room's socket and its ping ticker while GOAT is in the background.
      expect(native.updateActiveAccountRoomsNetworkState.mock.calls.map((call) => (call as ReadonlyArray<unknown>)[0])).toEqual(["offline"]);
    } finally {
      await Effect.runPromise(Fiber.interrupt(fiber));
    }
  });

  it("emits network-changed, retires tunnels, and updates account room state on WIFI -> offline -> WIFI", async () => {
    const received: Array<string> = [];
    const fiber = Effect.runFork(
      Effect.gen(function* () {
        const wakeups = yield* Wakeups.ConnectionWakeups;
        yield* Stream.runForEach(wakeups.changes, (event) =>
          Effect.sync(() => {
            received.push(event);
          }),
        );
      }).pipe(Effect.provide(layerWakeups)),
    );

    try {
      await vi.waitFor(() => expect(platformHooks.networkListeners.size).toBeGreaterThan(0));
      // Allow initial getNetworkStateAsync seed to settle.
      await Promise.resolve();
      await Promise.resolve();

      for (const listener of platformHooks.networkListeners) {
        listener({ isConnected: false, type: "NONE" });
      }
      for (const listener of platformHooks.networkListeners) {
        listener({ isConnected: true, type: "WIFI" });
      }

      await vi.waitFor(() => expect(received).toContain("network-changed"));
      await vi.waitFor(() => expect(native.evictPenTunnelSessions).toHaveBeenCalled());
      await vi.waitFor(() => {
        expect(native.updateActiveAccountRoomsNetworkState).toHaveBeenCalledWith("offline");
        expect(native.updateActiveAccountRoomsNetworkState).toHaveBeenCalledWith("wifi");
      });
    } finally {
      await Effect.runPromise(Fiber.interrupt(fiber));
    }
  });

  it("detects foreground clock jumps, retires tunnels on short background resume, and syncs account room lifecycle", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-06T09:00:00.000Z"));
      const received: Array<string> = [];
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const wakeups = yield* Wakeups.ConnectionWakeups;
          yield* Stream.runForEach(wakeups.changes, (event) =>
            Effect.sync(() => {
              received.push(event);
            }),
          );
        }).pipe(Effect.provide(layerWakeups)),
      );

      try {
        await vi.waitFor(() => expect(platformHooks.appStateListeners.size).toBeGreaterThan(0));

        // 1. Short background -> active (< 10s) updates account rooms and retires idle tunnels.
        for (const listener of platformHooks.appStateListeners) listener("background");
        await vi.advanceTimersByTimeAsync(2_000);
        for (const listener of platformHooks.appStateListeners) listener("active");

        await vi.waitFor(() => expect(received).toContain("application-active-probe"));
        await vi.waitFor(() => expect(native.evictPenTunnelSessions).toHaveBeenCalled());
        await vi.waitFor(() => {
          expect(native.updateActiveAccountRoomsNetworkState).toHaveBeenCalledWith("background");
          expect(native.updateActiveAccountRoomsNetworkState).toHaveBeenCalledWith("foreground");
        });

        // 2. Foreground clock jump (>= 10s wall jump across OS sleep/Doze without background event).
        received.length = 0;
        native.evictPenTunnelSessions.mockClear();
        const jumpedNow = Date.now() + 25_000;
        const dateNowSpy = vi.spyOn(Date, "now").mockReturnValue(jumpedNow);
        await vi.advanceTimersByTimeAsync(2_000);
        dateNowSpy.mockRestore();

        await vi.waitFor(() => expect(received).toContain("application-active-long"));
        await vi.waitFor(() => expect(native.evictPenTunnelSessions).toHaveBeenCalled());

        // 3. While backgrounded, the foreground wake-watch timer is paused (zero spurious wakeups).
        received.length = 0;
        for (const listener of platformHooks.appStateListeners) listener("background");
        const bgJumpNow = Date.now() + 30_000;
        const bgDateSpy = vi.spyOn(Date, "now").mockReturnValue(bgJumpNow);
        await vi.advanceTimersByTimeAsync(6_000);
        bgDateSpy.mockRestore();
        expect(received).toEqual([]);

        // 4. Brief inactive -> active (< 10s, e.g. Control Center) stays silent; long inactive (>= 10s) wakes.
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.waitFor(() => expect(received).toContain("application-active-probe"));
        received.length = 0;
        native.evictPenTunnelSessions.mockClear();
        for (const listener of platformHooks.appStateListeners) listener("inactive");
        await vi.advanceTimersByTimeAsync(2_000);
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.advanceTimersByTimeAsync(0);
        expect(received).toEqual([]);
        expect(native.evictPenTunnelSessions).not.toHaveBeenCalled();

        for (const listener of platformHooks.appStateListeners) listener("inactive");
        await vi.advanceTimersByTimeAsync(15_000);
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.waitFor(() => expect(received).toContain("application-active-long"));
        await vi.waitFor(() => expect(native.evictPenTunnelSessions).toHaveBeenCalled());
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("subscribePenBackgroundQuiesce", () => {
  beforeEach(() => {
    native.backgroundQuiesceListeners.clear();
    native.addBackgroundQuiesceListener.mockImplementation((listener: () => void) => {
      native.backgroundQuiesceListeners.add(listener);
      return { remove: () => native.backgroundQuiesceListeners.delete(listener) };
    });
  });

  it("forwards native background marks until removed", async () => {
    const seen = vi.fn();
    const remove = subscribePenBackgroundQuiesce(seen);
    await vi.waitFor(() => expect(native.backgroundQuiesceListeners.size).toBe(1));
    for (const listener of native.backgroundQuiesceListeners) listener();
    expect(seen).toHaveBeenCalledTimes(1);
    remove();
    expect(native.backgroundQuiesceListeners.size).toBe(0);
  });

  it("never subscribes when removed before the native module loads", async () => {
    const removed = vi.fn();
    subscribePenBackgroundQuiesce(removed)();
    // A second, kept subscription proves the module load (and the first one's callback) has run.
    const kept = vi.fn();
    const remove = subscribePenBackgroundQuiesce(kept);
    await vi.waitFor(() => expect(native.backgroundQuiesceListeners.size).toBe(1));
    for (const listener of native.backgroundQuiesceListeners) listener();
    expect(kept).toHaveBeenCalledTimes(1);
    expect(removed).not.toHaveBeenCalled();
    remove();
  });
});

describe("mobile Pen socket and the offline approval data (P9-2)", () => {
  beforeEach(() => {
    native.cancelOpen.mockReset().mockResolvedValue(undefined);
    native.closeSocket.mockReset().mockResolvedValue(undefined);
    native.onSocketMessage.mockReset().mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockReset().mockImplementation(() => ({ remove() {} }));
  });

  it("fails the machine's offline data closed only when the machine no longer lists this phone", async () => {
    const refused = vi.fn(async (_environmentId: string | undefined, _phoneKeyRef: string) => {});
    const target = {
      nodeId: "node-offline-revocation",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      phoneKeyRef: "key-1",
      environmentId: "env-offline-revocation",
    };
    const options = { capEnabled: false, loadNoiseKey: async () => "key-1", offlineRevocation: { refused } };

    native.openSocket.mockReset().mockImplementation(async () => {
      throw Object.assign(new Error("ERR_PEN_REFUSED: refused (4401)"), { code: "ERR_PEN_REFUSED" });
    });
    const plain = createMobilePenSocket(target, options);
    await vi.waitFor(() => expect(plain.readyState).toBe(3));
    expect(refused).not.toHaveBeenCalled();

    native.openSocket.mockReset().mockImplementation(async () => {
      throw Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"), { code: "ERR_PEN_REFUSED" });
    });
    const unlisted = createMobilePenSocket(target, options);
    await vi.waitFor(() => expect(unlisted.readyState).toBe(3));
    expect(refused.mock.calls).toEqual([["env-offline-revocation", "key-1"]]);
  });
});
