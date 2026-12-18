import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { claimPenDirectHintOwner } from "./penDirectAddrs";
import { penTransportLaunch, resetPenTransportSwitchForTests } from "./penTransportSwitch";
import { onPhoneUnlisted } from "./offlineRevocation";

const wipe = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("./revocation-wipe", () => ({ wipeRevokedEnvironment: wipe }));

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
  addNetworkPathListener: vi.fn((_listener: (event: { summary: string; satisfied: boolean }) => void) => ({ remove() {} })),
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
  // The process-wide Rust relay tunnel retirement (penRustPaths.ts), recorded on the double's eviction counter.
  penRetireTunnels: vi.fn(() => {
    void native.evictPenTunnelSessions();
    return 0;
  }),
  penForgetPaths: vi.fn(),
}));
vi.mock("expo", () => ({ requireOptionalNativeModule: (name: string) => name === "GoatPenRs" ? core : null }));

const platformHooks = vi.hoisted(() => ({
  networkListeners: new Set<(state: { isConnected?: boolean; type?: string }) => void>(),
  appStateListeners: new Set<(state: string) => void>(),
  currentAppState: "active" as string,
  initialNetworkState: { isConnected: true, type: "WIFI" } as { isConnected?: boolean; type?: string },
}));

// Mobile Pen L3-A: sockets, relay winners and the network signals run on Rust and the Go-free shell. The double above
// stands behind the Rust transport adapter and GoatPenShell, so the platform's expectations hold on them.
vi.mock("./penTransportBridge", () => {
  const adapter = () => ({
    ...native,
    compiledRelays: () => ["wss://relay.example"],
    socketPath: async () => "direct",
    forgetNodeRelayWinner: async () => {},
  });
  return { resolveRustPenAdapter: async () => adapter(), activeRustPenAdapter: () => adapter() };
});
vi.mock("./penShell", () => ({
  loadPenShell: async () => ({
    lanCandidates: () => [],
    lanDiscoveryStatus: async () => null,
    networkPathSummary: () => native.networkPathSummary(),
    localTailnet: () => native.localTailnet(),
    addNetworkPathListener: (listener: (event: { summary: string; satisfied: boolean }) => void) => native.addNetworkPathListener(listener),
    addLanCandidateListener: (listener: (event: { nodeId: string }) => void) => native.addLanCandidateListener(listener),
    addBackgroundQuiesceListener: (listener: () => void) => native.addBackgroundQuiesceListener(listener),
    goNativeEntries: () => [],
  }),
  goFreeLanCandidates: async () => [],
}));
// The account room broadcast goes through the pairing group's routing (L2-A-wire), which tells each room on its backend.
vi.mock("./penPairingServices", () => ({
  penPairingServices: () => ({
    updateActiveAccountRoomsNetworkState: (state: string) =>
      (native.updateActiveAccountRoomsNetworkState as (value: string) => Promise<void>)(state),
  }),
}));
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
import { readPhoneHello } from "@goat2/client/phone-hello";
import { Exit, Scope } from "effect";
import { makeGoat2Wire } from "../../../../packages/client-runtime/src/goat2/wire.ts";
import * as modules from "../native/lazyNativeModules";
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
  const coldTarget = {
    nodeId: "cold-node", noisePub: "pub", phoneKeyRef: "key", environmentId: "cold-env",
    relays: ["wss://unlisted.example", "wss://relay.example"],
  };

  beforeEach(() => {
    let seq = 0;
    native.openSocket.mockReset().mockImplementation(async () => `native-sock-${++seq}`);
    native.cancelOpen.mockReset().mockResolvedValue(undefined);
    native.sendText.mockReset().mockResolvedValue(undefined);
    native.closeSocket.mockReset().mockResolvedValue(undefined);
    native.onSocketMessage.mockReset().mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockReset().mockImplementation(() => ({ remove() {} }));
  });

  it.each([15, 60, 0])("overlaps a %i ms core lookup with a 40 ms machine dial before phone_hello", async (lookupMs) => {
    const dialStarted = Promise.withResolvers<void>();
    const expo = await modules.loadExpo();
    core.attachSocket.mockClear();
    const lookup = vi.spyOn(modules, "loadExpo");
    const scope = Effect.runSync(Scope.make());
    vi.useFakeTimers();
    try {
      const start = Date.now();
      const elapsed = () => Date.now() - start;
      // Only the dial and module load take simulated time. The bridge already queued the hello at open.
      // discipline-allow: test-fixed-sleep fake timers model native completion, no wall-clock wait
      const delay = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
      lookup.mockImplementationOnce(async () => {
        if (lookupMs > 0) await delay(lookupMs);
        return expo;
      });
      native.openSocket.mockImplementationOnce(async () => {
        dialStarted.resolve();
        await delay(40);
        return "cold";
      });
      native.onSocketMessage.mockImplementationOnce((socketId, receive) => {
        receive({ socketId, text: JSON.stringify({
          type: "phone_hello", environmentId: "cold-env", label: "Computer", phoneId: "paaaaaaaaaaaaaaaaaaaaaaaaa",
          hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
        }) });
        return { remove() {} };
      });
      const socket = createMobilePenSocket(coldTarget);
      const wire = Effect.runSync(Scope.provide(scope)(makeGoat2Wire(socket)));
      const hello = readPhoneHello(socket);
      const acceptedAt = Effect.runPromise(wire.hello).then(() => elapsed());
      await dialStarted.promise;
      await vi.advanceTimersByTimeAsync(39);
      expect(core.attachSocket).not.toHaveBeenCalled();
      expect(socket.readyState).toBe(0);
      await vi.advanceTimersByTimeAsync(1 + lookupMs);
      expect((await hello).environmentId).toBe("cold-env");
      expect(native.openSocket).toHaveBeenCalledOnce();
      expect(native.openSocket).toHaveBeenCalledWith(expect.objectContaining({ relays: ["wss://relay.example"] }));
      expect(lookup).toHaveBeenCalledOnce();
      expect(native.openSocket).toHaveBeenCalledBefore(lookup);
      expect(core.attachSocket).toHaveBeenCalledWith("cold");
      expect(await acceptedAt).toBe(Math.max(40, lookupMs));
    } finally {
      Effect.runSync(Scope.close(scope, Exit.void));
      native.onSocketClose.mock.calls[0]?.[1]({ code: 1000, reason: "", clean: true });
      lookup.mockRestore();
      vi.useRealTimers();
    }
  });

  it("does not attach a prepared core when the dial is cancelled and returns a late socket", async () => {
    const dial = Promise.withResolvers<string>();
    const started = Promise.withResolvers<void>();
    const closed = Promise.withResolvers<void>();
    native.openSocket.mockImplementationOnce(() => {
      started.resolve();
      return dial.promise;
    });
    native.closeSocket.mockImplementationOnce(async () => closed.resolve());
    const lookup = vi.spyOn(modules, "loadExpo");
    const socket = createMobilePenSocket(coldTarget);
    try {
      await started.promise;
      socket.close();
      dial.resolve("late");
      await closed.promise;
      expect(lookup).toHaveBeenCalledOnce();
      expect(native.cancelOpen).toHaveBeenCalledOnce();
      expect(core.attachSocket).not.toHaveBeenCalledWith("late");
      expect(socket.readyState).toBe(3);
    } finally {
      lookup.mockRestore();
    }
  });

  it("keeps a dial refusal authoritative if the optional module also fails", async () => {
    const refused = Object.assign(new Error("refused"), { code: "ERR_PEN_REFUSED" });
    const lookup = vi.spyOn(modules, "loadExpo").mockRejectedValueOnce(new Error("unavailable"));
    native.openSocket.mockRejectedValueOnce(refused);
    const socket = createMobilePenSocket(coldTarget);
    try {
      await expect(waitForOpen(socket)).rejects.toThrow("refused");
      expect(socket.failure).toBe(refused);
      expect(lookup).toHaveBeenCalledOnce();
      expect(native.openSocket).toHaveBeenCalledOnce();
    } finally {
      lookup.mockRestore();
    }
  });

  it("skips attachment when closed after the dial but before lookup completes", async () => {
    const expo = await modules.loadExpo();
    const pending = Promise.withResolvers<typeof expo>();
    const lookup = vi.spyOn(modules, "loadExpo").mockReturnValueOnce(pending.promise);
    const closed = Promise.withResolvers<void>();
    native.closeSocket.mockImplementationOnce(async () => closed.resolve());
    native.openSocket.mockResolvedValueOnce("cancel-core");
    const socket = createMobilePenSocket(coldTarget);
    try {
      await vi.dynamicImportSettled();
      expect(lookup).toHaveBeenCalledOnce();
      expect(socket.readyState).toBe(0);
      socket.close();
      pending.resolve(expo);
      await closed.promise;
      expect(native.cancelOpen).not.toHaveBeenCalled();
      expect(core.attachSocket).not.toHaveBeenCalledWith("cancel-core");
      expect(native.closeSocket).toHaveBeenCalledOnce();
    } finally {
      pending.resolve(expo);
      lookup.mockRestore();
    }
  });

  it("keeps JS routing on a successful dial if the optional lookup rejects", async () => {
    const lookup = vi.spyOn(modules, "loadExpo").mockRejectedValueOnce(new Error("unavailable"));
    const socket = createMobilePenSocket(coldTarget);
    try {
      await waitForOpen(socket);
      expect(lookup).toHaveBeenCalledOnce();
      expect(socket.clientCoreAttached()).toBe(false);
      expect(native.openSocket).toHaveBeenCalledOnce();
    } finally {
      socket.close();
      native.onSocketClose.mock.calls[0]?.[1]({ code: 1000, reason: "", clean: true });
      lookup.mockRestore();
    }
  });

  it.each([{ racing: true }, { racing: true, preferDirect: true }])(
    "keeps replacement lookup after dial success for %o",
    async (options) => {
      const lookup = vi.spyOn(modules, "loadExpo");
      native.openSocket.mockRejectedValueOnce(new Error("replacement failed"));
      try {
        const socket = createMobilePenSocket(coldTarget, options);
        await expect(waitForOpen(socket)).rejects.toThrow("replacement failed");
        expect(lookup).not.toHaveBeenCalled();

        const dial = Promise.withResolvers<string>();
        native.openSocket.mockReturnValueOnce(dial.promise);
        const replacement = createMobilePenSocket(coldTarget, options);
        try {
          await vi.dynamicImportSettled();
          expect(native.openSocket).toHaveBeenCalledTimes(2);
          expect(lookup).not.toHaveBeenCalled();
          dial.resolve("replacement");
          await waitForOpen(replacement);
          expect(lookup).toHaveBeenCalledOnce();
          expect(replacement.clientCoreAttached()).toBe(true);
        } finally {
          replacement.close();
          native.onSocketClose.mock.calls[0]?.[1]({ code: 1000, reason: "", clean: true });
        }
      } finally {
        lookup.mockRestore();
      }
    },
  );

  // A relay list this build does not dial is no longer refused in JS: the Rust transport decides from its own
  // identity-bound direct cache (a cache-only reconnect), so only the background case is checked here.
  it("does no early lookup on background opens", async () => {
    const lookup = vi.spyOn(modules, "loadExpo");
    try {
      platformHooks.currentAppState = "background";
      native.openSocket.mockRejectedValueOnce(new Error("offline"));
      await expect(waitForOpen(createMobilePenSocket(coldTarget))).rejects.toThrow("offline");
      expect(native.openSocket).toHaveBeenCalledOnce();
      expect(lookup).not.toHaveBeenCalled();
    } finally {
      platformHooks.currentAppState = "active";
      lookup.mockRestore();
    }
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

  /** The phone sleeps with GOAT in the foreground: the 5 s wake-watch tick sees the wall clock jump 25 s. */
  async function wakeFromForegroundSleep(): Promise<void> {
    const dateNowSpy = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 25_000);
    await vi.advanceTimersByTimeAsync(5_000);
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

  function claimRustHints() {
    vi.stubGlobal("__GOAT_PEN_DIRECT_HINT_OWNER__", undefined);
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch({ isDurable: () => false }).hintFile).toBe(true);
    const directHintsNetworkChanged = vi.fn(async () => {});
    claimPenDirectHintOwner(() => ({
      claimDirectHints: () => true,
      directHintsReady: async () => true,
      directHintsForget: vi.fn(),
      directHintsForgetStoredBefore: vi.fn(),
      directHintsClear: vi.fn(),
      directHintsNetworkChanged,
    }), true);
    return directHintsNetworkChanged;
  }

  it("resets Rust hint cooldowns on a type change through the claimed hint store alone", async () => {
    const changed = claimRustHints();
    const fiber = Effect.runFork(
      Effect.gen(function* () {
        const wakeups = yield* Wakeups.ConnectionWakeups;
        yield* Stream.runDrain(wakeups.changes);
      }).pipe(Effect.provide(layerWakeups)),
    );
    try {
      await vi.waitFor(() => expect(platformHooks.networkListeners.size).toBeGreaterThan(0));
      for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "WIFI" });
      for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "CELLULAR" });
      await vi.waitFor(() => expect(changed).toHaveBeenCalledOnce());
      // The hint store's network change also forgets every Rust path; the socket adapter is not asked again.
      expect(native.forgetRelayWinners).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
      resetPenTransportSwitchForTests();
      await Effect.runPromise(Fiber.interrupt(fiber));
    }
  });

  it("re-races direct against relay on a wake from foreground sleep when Tailscale changed meanwhile", async () => {
    vi.useFakeTimers();
    const directHintsNetworkChanged = claimRustHints();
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

        // The hint store forgets every Rust path (relay winners included) on the re-race.
        expect(native.forgetRelayWinners).not.toHaveBeenCalled();
        expect(received).toContain("application-active-long");
        expect(received).toContain("network-changed");
        expect(directHintsNetworkChanged).toHaveBeenCalledOnce();
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.unstubAllGlobals();
      resetPenTransportSwitchForTests();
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
        // One shared ref-counted app-state listener and one shared ref-counted expo-network listener
        // across connectivity, path tracker, and direct re-race; one native path monitor subscription.
        expect(platformHooks.appStateListeners.size).toBe(1);
        expect(platformHooks.networkListeners.size).toBe(1);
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
  it("sends a resume wakeup only after the Rust tunnel retirement it started", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-14T08:00:00.000Z"));
      const order: Array<string> = [];
      native.evictPenTunnelSessions.mockReset().mockImplementation(async () => {
        order.push("retire");
        return 0;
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
        await vi.waitFor(() => expect(platformHooks.appStateListeners.size).toBeGreaterThan(0));
        // A long background: the return retires the Rust relay tunnels (synchronously, penRetireTunnels) and only then
        // sends the wakeup, so no replacement rides a tunnel that died in the suspension.
        for (const listener of platformHooks.appStateListeners) listener("background");
        vi.setSystemTime(new Date("2026-12-14T08:01:00.000Z"));
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.advanceTimersByTimeAsync(100);
        // The background transition sends its own wakeup (it pauses redials); the resume follows the retirement.
        expect(order.filter((entry) => entry !== "background")).toEqual(["retire", "application-active-long"]);
        expect(order.indexOf("background")).toBeLessThan(order.indexOf("application-active-long"));
        expect(core.penRetireTunnels).toHaveBeenCalledTimes(1);
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("drops a foreground wake still waiting on tunnel retirement when the app went back to the background", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-14T08:00:00.000Z"));
      const order: Array<string> = [];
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
        await vi.waitFor(() => expect(platformHooks.appStateListeners.size).toBeGreaterThan(0));
        await vi.advanceTimersByTimeAsync(2_000);
        // The network moves while away, so the return's wake waits for the relay winners to be forgotten.
        native.forgetRelayWinners.mockReset().mockImplementation(() => new Promise<void>(() => undefined));
        platformHooks.currentAppState = "background";
        for (const listener of platformHooks.appStateListeners) listener("background");
        await vi.advanceTimersByTimeAsync(1_000);
        platformHooks.initialNetworkState = { isConnected: true, type: "CELLULAR" };
        for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "CELLULAR" });
        await vi.advanceTimersByTimeAsync(1_000);
        platformHooks.currentAppState = "active";
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.advanceTimersByTimeAsync(10);
        platformHooks.currentAppState = "background";
        for (const listener of platformHooks.appStateListeners) listener("background");
        await vi.advanceTimersByTimeAsync(10_000);
        // Before: the older wake arrived after the second background and resumed redials there.
        expect(order).toEqual(["background", "background"]);
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      platformHooks.currentAppState = "active";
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
        await vi.advanceTimersByTimeAsync(5_000);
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
        // Only the background transition itself, which pauses redials.
        expect(received).toEqual(["background"]);
        received.length = 0;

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

  it("notifies mounted drafts on explicit unlisting before the wipe settles, never for plain 4401", async () => {
    const retired = vi.fn();
    const stop = onPhoneUnlisted(retired);
    const pending = Promise.withResolvers<void>();
    wipe.mockReturnValueOnce(pending.promise);
    const dial = (message: string) => {
      native.openSocket.mockRejectedValueOnce(Object.assign(new Error(message), { code: "ERR_PEN_REFUSED" }));
      return createMobilePenSocket({
        nodeId: "draft-node", noisePub: "fixture", relays: ["wss://relay.example"],
        phoneKeyRef: "fixture-key", environmentId: "draft-env",
      }, { capEnabled: false, loadNoiseKey: async () => "fixture-key" });
    };
    try {
      const plain = dial("ERR_PEN_REFUSED: refused (4401)");
      await vi.waitFor(() => expect(plain.readyState).toBe(3));
      expect(retired).not.toHaveBeenCalled();
      expect(wipe).not.toHaveBeenCalled();
      const gone = dial("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed");
      await vi.waitFor(() => expect(gone.readyState).toBe(3));
      expect(retired).toHaveBeenCalledExactlyOnceWith("draft-env");
      await vi.waitFor(() => expect(wipe).toHaveBeenCalledExactlyOnceWith("draft-env", "ws-4401"));
    } finally {
      pending.resolve();
      stop();
    }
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

describe("mobile roaming storm discipline, delayed reads, background/offline gating, and bounded listeners", () => {
  beforeEach(() => {
    platformHooks.networkListeners.clear();
    platformHooks.appStateListeners.clear();
    platformHooks.currentAppState = "active";
    platformHooks.initialNetworkState = { isConnected: true, type: "WIFI" };
    native.evictPenTunnelSessions.mockReset().mockResolvedValue(0);
    native.updateActiveAccountRoomsNetworkState.mockReset().mockResolvedValue(undefined);
    native.addNetworkPathListener.mockReset().mockImplementation(() => ({ remove() {} }));
    native.networkPathSummary.mockReset().mockResolvedValue("satisfied|wifi|wifi:en0");
    native.localTailnet.mockReset().mockResolvedValue(false);
    native.forgetRelayWinners.mockReset().mockResolvedValue(undefined);
    native.lanCandidateListeners.clear();
    native.addLanCandidateListener.mockReset().mockImplementation((listener: (event: { nodeId: string }) => void) => {
      native.lanCandidateListeners.add(listener);
      return { remove: () => void native.lanCandidateListeners.delete(listener) };
    });
  });

  it("prevents a delayed getNetworkStateAsync refresh from overriding a newer live offline or online event", async () => {
    const Network = await import("expo-network");
    let resolveStaleRead: ((state: { isConnected?: boolean; type?: string }) => void) | null = null;
    vi.mocked(Network.getNetworkStateAsync).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveStaleRead = resolve as (state: { isConnected?: boolean; type?: string }) => void;
        }),
    );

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
      await vi.waitFor(() => expect(platformHooks.appStateListeners.size).toBeGreaterThan(0));
      // App returns active -> triggers async getNetworkStateAsync (in-flight stale "online" read).
      for (const listener of platformHooks.appStateListeners) listener("active");
      await vi.waitFor(() => expect(resolveStaleRead).not.toBeNull());
      // Newer live event says offline BEFORE the stale read resolves.
      for (const listener of platformHooks.networkListeners) listener({ isConnected: false, type: "NONE" });
      await vi.waitFor(() => expect(statuses).toEqual(["offline"]));
      // Stale read resolves with old "online": MUST be discarded so offline is never hidden.
      resolveStaleRead!({ isConnected: true, type: "WIFI" });
      await Promise.resolve();
      await Promise.resolve();
      // A subsequent live "unknown" event flushes the stream deterministically without any sleep:
      // if the stale "online" had been offered, it would appear before "unknown".
      for (const listener of platformHooks.networkListeners) listener({ isConnected: undefined });
      await vi.waitFor(() => expect(statuses).toEqual(["offline", "unknown"]));
    } finally {
      await Effect.runPromise(Fiber.interrupt(fiber));
      vi.mocked(Network.getNetworkStateAsync).mockImplementation(
        async () => platformHooks.initialNetworkState as Awaited<ReturnType<typeof Network.getNetworkStateAsync>>,
      );
    }
  });

  it("cuts 100+ Wi-Fi <-> cellular roaming transitions by >10x and stays completely quiet during a 10-minute idle window", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-14T10:00:00.000Z"));
      let nativePathCb: ((event: { summary: string; satisfied: boolean }) => void) | undefined;
      native.addNetworkPathListener.mockImplementation((cb: (event: { summary: string; satisfied: boolean }) => void) => {
        nativePathCb = cb;
        return { remove: () => void (nativePathCb = undefined) };
      });
      const emitNativePath = (summary: string, satisfied = true) => {
        nativePathCb?.({ summary, satisfied });
      };
      const wakeupTimes: Array<{ reason: string; atMs: number }> = [];
      const startMs = Date.now();
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const wakeups = yield* Wakeups.ConnectionWakeups;
          yield* Stream.runForEach(wakeups.changes, (reason) =>
            Effect.sync(() => {
              wakeupTimes.push({ reason, atMs: Date.now() - startMs });
            }),
          );
        }).pipe(Effect.provide(layerWakeups)),
      );
      try {
        await vi.waitFor(() => expect(native.localTailnet).toHaveBeenCalled());
        await vi.advanceTimersByTimeAsync(2_000);
        expect(wakeupTimes).toEqual([]);
        const roamStartMs = Date.now() - startMs;

        // 1. 120 fake path transitions over 24 s (60 Wi-Fi <-> Cellular flips + 60 iOS standby/lingering updates).
        for (let i = 0; i < 60; i++) {
          const cellular = i % 2 === 0;
          const nextState = { isConnected: true, type: cellular ? "CELLULAR" : "WIFI" };
          platformHooks.initialNetworkState = nextState;
          for (const listener of platformHooks.networkListeners) listener(nextState);
          emitNativePath(
            cellular
              ? "satisfied|cellular|cellular:pdp_ip0,wifi:en0"
              : "satisfied|wifi|cellular:pdp_ip0,other:awdl0,wifi:en0",
            true,
          );
          await vi.advanceTimersByTimeAsync(200);
          // Secondary lingering-interface removal on the same active transport.
          emitNativePath(
            cellular ? "satisfied|cellular|cellular:pdp_ip0" : "satisfied|wifi|wifi:en0",
            true,
          );
          await vi.advanceTimersByTimeAsync(200);
        }
        await vi.advanceTimersByTimeAsync(3_000);

        const networkWakeups = wakeupTimes.filter((w) => w.reason === "network-changed");
        // First transition recovered immediately (0 ms delay from roam start), total across 120 path events <= 4 (>10x fewer than 60+ flaps).
        expect(networkWakeups.length).toBeGreaterThanOrEqual(1);
        expect(networkWakeups.length).toBeLessThanOrEqual(4);
        expect(networkWakeups[0]!.atMs - roamStartMs).toBeLessThanOrEqual(50);
        expect(native.forgetRelayWinners.mock.calls.length).toBeLessThanOrEqual(4);
        expect(native.evictPenTunnelSessions.mock.calls.length).toBeLessThanOrEqual(4);

        // 2. 10-minute stable idle window on steady Wi-Fi with periodic standby interface & same-state noise: 0 wakeups, 0 evictions.
        wakeupTimes.length = 0;
        native.forgetRelayWinners.mockClear();
        native.evictPenTunnelSessions.mockClear();
        native.localTailnet.mockClear();
        for (let minute = 0; minute < 10; minute++) {
          emitNativePath("satisfied|wifi|other:awdl0,wifi:en0", true);
          for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "WIFI" });
          await vi.advanceTimersByTimeAsync(30_000);
          emitNativePath("satisfied|wifi|wifi:en0", true);
          await vi.advanceTimersByTimeAsync(30_000);
        }
        expect(wakeupTimes).toEqual([]);
        expect(native.forgetRelayWinners).not.toHaveBeenCalled();
        expect(native.evictPenTunnelSessions).not.toHaveBeenCalled();
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not evict live tunnels on additive Tailscale on healthy Wi-Fi, but evicts when Tailscale disconnects", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-14T11:00:00.000Z"));
      let nativePathCb: ((event: { summary: string; satisfied: boolean }) => void) | undefined;
      native.addNetworkPathListener.mockImplementation((cb: (event: { summary: string; satisfied: boolean }) => void) => {
        nativePathCb = cb;
        return { remove: () => void (nativePathCb = undefined) };
      });
      const emitNativePath = (summary: string, satisfied = true) => {
        nativePathCb?.({ summary, satisfied });
      };
      const received: Array<string> = [];
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const wakeups = yield* Wakeups.ConnectionWakeups;
          yield* Stream.runForEach(wakeups.changes, (reason) =>
            Effect.sync(() => {
              received.push(reason);
            }),
          );
        }).pipe(Effect.provide(layerWakeups)),
      );
      try {
        await vi.waitFor(() => expect(native.localTailnet).toHaveBeenCalled());
        await vi.advanceTimersByTimeAsync(2_000);

        // Tailscale turns ON while Wi-Fi remains healthy -> forget winners + network-changed, ZERO tunnel eviction.
        native.localTailnet.mockResolvedValue(true);
        emitNativePath("satisfied|wifi,other|other:utun4,wifi:en0", true);
        await vi.advanceTimersByTimeAsync(2_000);
        expect(native.forgetRelayWinners).toHaveBeenCalledTimes(1);
        expect(received).toEqual(["network-changed"]);
        expect(native.evictPenTunnelSessions).not.toHaveBeenCalled();

        // Tailscale turns OFF -> tunnels routed over Tailscale may be dead, MUST evict.
        native.localTailnet.mockResolvedValue(false);
        emitNativePath("satisfied|wifi|wifi:en0", true);
        await vi.advanceTimersByTimeAsync(2_000);
        expect(native.forgetRelayWinners).toHaveBeenCalledTimes(2);
        expect(received).toEqual(["network-changed", "network-changed"]);
        expect(native.evictPenTunnelSessions).toHaveBeenCalledTimes(1);
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("suppresses network wakeups and tunnel evictions while backgrounded, reconciles once on iOS background -> inactive -> active, and keeps Control Center inactive working", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-14T12:00:00.000Z"));
      const received: Array<string> = [];
      const statuses: Array<string> = [];
      const fiber = Effect.runFork(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          const wakeups = yield* Wakeups.ConnectionWakeups;
          yield* Effect.forkChild(
            Stream.runForEach(connectivity.changes, (status) =>
              Effect.sync(() => {
                statuses.push(status);
              }),
            ),
          );
          yield* Stream.runForEach(wakeups.changes, (reason) =>
            Effect.sync(() => {
              received.push(reason);
            }),
          );
        }).pipe(Effect.provide(Layer.mergeAll(layerConnectivity, layerWakeups))),
      );
      try {
        await vi.waitFor(() => expect(native.localTailnet).toHaveBeenCalled());
        await vi.advanceTimersByTimeAsync(2_000);
        native.forgetRelayWinners.mockClear();
        native.evictPenTunnelSessions.mockClear();
        native.updateActiveAccountRoomsNetworkState.mockClear();
        native.localTailnet.mockClear();

        // 1. Control Center brief inactive -> toggle offline -> online -> active (<10s): account rooms MUST recover.
        platformHooks.currentAppState = "inactive";
        for (const listener of platformHooks.appStateListeners) listener("inactive");
        for (const listener of platformHooks.networkListeners) listener({ isConnected: false, type: "NONE" });
        for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "WIFI" });
        await vi.advanceTimersByTimeAsync(1_000);
        platformHooks.currentAppState = "active";
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.advanceTimersByTimeAsync(500);
        await vi.waitFor(() =>
          expect(
            native.updateActiveAccountRoomsNetworkState.mock.calls.map((call) => (call as ReadonlyArray<unknown>)[0]),
          ).toEqual(["offline", "wifi"]),
        );

        // 2. Background roaming: 20 Wi-Fi <-> Cellular transitions in background produce ZERO wakeups/evictions/forgets.
        received.length = 0;
        native.forgetRelayWinners.mockClear();
        native.evictPenTunnelSessions.mockClear();
        native.localTailnet.mockClear();
        platformHooks.currentAppState = "background";
        for (const listener of platformHooks.appStateListeners) listener("background");
        await vi.advanceTimersByTimeAsync(2_000);
        for (let i = 0; i < 20; i++) {
          const nextState = { isConnected: true, type: i % 2 === 0 ? "CELLULAR" : "WIFI" };
          platformHooks.initialNetworkState = nextState;
          for (const listener of platformHooks.networkListeners) listener(nextState);
          await vi.advanceTimersByTimeAsync(200);
        }
        // Final background state is CELLULAR.
        platformHooks.initialNetworkState = { isConnected: true, type: "CELLULAR" };
        for (const listener of platformHooks.networkListeners) listener({ isConnected: true, type: "CELLULAR" });
        await vi.advanceTimersByTimeAsync(2_000);
        // Only the background transition itself (it pauses redials); no network wakeup in the background.
        expect(received).toEqual(["background"]);
        received.length = 0;
        expect(native.forgetRelayWinners).not.toHaveBeenCalled();
        expect(native.evictPenTunnelSessions).not.toHaveBeenCalled();
        expect(native.localTailnet).not.toHaveBeenCalled();

        // 3. iOS foreground return: background -> inactive -> active (short <10s bg with roam while away) reconciles ONCE
        // without a duplicate network-changed 1.5s later.
        platformHooks.currentAppState = "inactive";
        for (const listener of platformHooks.appStateListeners) listener("inactive");
        await vi.advanceTimersByTimeAsync(50);
        platformHooks.currentAppState = "active";
        for (const listener of platformHooks.appStateListeners) listener("active");
        await vi.advanceTimersByTimeAsync(5_000);

        expect(received).toEqual(["application-active-probe"]);
        expect(native.forgetRelayWinners).toHaveBeenCalledTimes(1);
        expect(native.evictPenTunnelSessions).toHaveBeenCalledTimes(1);
      } finally {
        await Effect.runPromise(Fiber.interrupt(fiber));
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("shares a single native LAN candidate listener across 15 concurrent leases and removes it when all end", async () => {
    const fibers = Array.from({ length: 15 }, (_, idx) =>
      Effect.runFork(Stream.runDrain(penDirectCandidates(`node-${idx}`))),
    );
    try {
      await vi.waitFor(() => expect(native.lanCandidateListeners.size).toBe(1));
      expect(native.addLanCandidateListener).toHaveBeenCalledTimes(1);
    } finally {
      for (const fiber of fibers) await Effect.runPromise(Fiber.interrupt(fiber));
    }
    expect(native.lanCandidateListeners.size).toBe(0);
  });
});
