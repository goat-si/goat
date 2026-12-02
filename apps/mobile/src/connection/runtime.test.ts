import { describe, expect, it } from "@effect/vitest";
import {
  ConnectionDriver,
  ConnectionTransientError,
  Connectivity,
  CredentialStore,
  EnvironmentRegistry,
  Goat2PenConnectionTarget,
  ProfileStore,
  Wakeups,
  type ConnectionCatalogEntry,
  type ConnectionRoute,
  type PreparedConnection,
  type SupervisorConnectionState,
} from "@goat/client-runtime/connection";
import { ClientCapabilities, Persistence } from "@goat/client-runtime/platform";
import type { RpcSession } from "@goat/client-runtime/rpc";
import { EnvironmentId } from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { vi } from "vite-plus/test";

vi.mock("@goat/mobile-pen-native", () => ({
  openSocket: vi.fn(async () => "sock"),
  cancelOpen: vi.fn(async () => {}),
  sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}),
  onSocketMessage: vi.fn(() => ({ remove() {} })),
  onSocketClose: vi.fn(() => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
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
  getNetworkStateAsync: vi.fn(async () => ({ isConnected: true, type: "WIFI" })),
  addNetworkStateListener: vi.fn(() => ({ remove: () => {} })),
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
    currentState: "active",
    addEventListener: vi.fn(() => ({ remove: () => {} })),
  },
  Platform: { OS: "ios", Version: "18.0" },
}));
vi.mock("../lib/runtime", async () => {
  const L = await import("effect/Layer");
  return { layer: L.empty };
});

import {
  createMobileSocketGovernor,
  type MobileSocketGovernor,
} from "./mobile-socket-governor";
import { resolvePenSocketGovernor } from "./platform";
import {
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  handleMobileSocketEviction,
  isMobileHybridSocketCapEnabled,
  resolveMobileMaxConcurrentConnections,
  syncMobileRegistryDemandEffect,
  type MobileDemandState,
  type MobileDemandSyncInput,
} from "./runtime";

function makePenTarget(index: number): Goat2PenConnectionTarget {
  return new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make(`pen-env-${index}`),
    label: `Machine ${index}`,
    connectionId: `pen:node-${index}`,
    nodeId: `node-${index}`,
    noisePub: "pub",
    relays: ["wss://relay.example"],
    phoneKeyRef: `key-${index}`,
  });
}

const awaitConnectionState = (
  registry: EnvironmentRegistry.EnvironmentRegistry["Service"],
  environmentId: EnvironmentId,
  predicate: (state: SupervisorConnectionState) => boolean,
) =>
  Effect.gen(function* () {
    const current = yield* registry.state(environmentId);
    if (predicate(current)) return current;
    return yield* registry
      .stateChanges(environmentId)
      .pipe(Stream.filter(predicate), Stream.runHead, Effect.map(Option.getOrThrow));
  });

const makeMobileRegistryHarness = (options: {
  readonly targets: ReadonlyArray<Goat2PenConnectionTarget>;
  readonly capEnabled: boolean;
  readonly governor: MobileSocketGovernor;
}) =>
  Effect.gen(function* () {
    const dialedNodeIds = yield* Ref.make<ReadonlyArray<string>>([]);
    const releasedCount = yield* Ref.make(0);
    const networkStatus = yield* SubscriptionRef.make<"unknown" | "offline" | "online">("online");
    let socketSeq = 0;

    const connectRoute = (_entry: ConnectionCatalogEntry, route: ConnectionRoute) =>
      Effect.gen(function* () {
        const target = route.target;
        if (target._tag !== "Goat2PenConnectionTarget") {
          return yield* Effect.die(new Error("Expected Goat2PenConnectionTarget"));
        }
        yield* Ref.update(dialedNodeIds, (current) => [...current, target.nodeId]);
        const closed = yield* Deferred.make<never, ConnectionTransientError>();
        const gov = resolvePenSocketGovernor(options.capEnabled, options.governor);
        const socketId = `pen-sock-${++socketSeq}`;
        const lease =
          gov !== undefined
            ? gov.acquireSocket({
                socketId,
                nodeId: target.nodeId,
                routeKind: "relay",
                close: () => {
                  Deferred.doneUnsafe(
                    closed,
                    Exit.fail(
                      new ConnectionTransientError({
                        reason: "transport",
                        detail: "governor-evicted",
                      }),
                    ),
                  );
                },
              })
            : undefined;

        const session = yield* Effect.acquireRelease(
          Effect.succeed({
            client: {} as RpcSession["client"],
            initialConfig: Effect.die(new Error("unused")),
            subscribeServerConfig: () => Stream.never,
            ready: Effect.void,
            probe: Effect.void,
            inboundFrames: Effect.succeed(0),
            closed: Deferred.await(closed),
          } satisfies RpcSession),
          () =>
            Effect.sync(() => {
              lease?.release();
            }).pipe(Effect.andThen(Ref.update(releasedCount, (n) => n + 1))),
        );

        const prepared: PreparedConnection = {
          environmentId: target.environmentId,
          label: target.label,
          httpBaseUrl: "https://pen.local",
          socketUrl: "wss://pen.local/ws",
          httpAuthorization: null,
          target,
        };
        return {
          prepared,
          session,
          refusedRouteIds: [],
          openProbeSocket: Effect.fail(
            new ConnectionTransientError({
              reason: "endpoint-unavailable",
              detail: "unused",
            }),
          ),
        };
      });

    const driver = ConnectionDriver.of({
      connect: (entry, reportProgress) =>
        reportProgress({ stage: "preparing" }).pipe(
          Effect.andThen(connectRoute(entry, { target: entry.target, profile: entry.profile })),
        ),
      checkHost: () => Effect.succeed("unchecked" as const),
      checkRoute: () => Effect.succeed("unchecked" as const),
      preflight: () => Effect.succeed(false),
    });

    const deps = Layer.mergeAll(
      Layer.succeed(
        Persistence.ConnectionTargetStore,
        Persistence.ConnectionTargetStore.of({
          list: Effect.succeed(options.targets),
          listDisabled: Effect.succeed([]),
        }),
      ),
      Layer.succeed(
        Persistence.ConnectionRegistrationStore,
        Persistence.ConnectionRegistrationStore.of({
          register: () => Effect.void,
          setRoutes: () => Effect.void,
          remove: () => Effect.void,
          setEnabled: () => Effect.void,
        }),
      ),
      Layer.succeed(
        Persistence.EnvironmentCacheStore,
        Persistence.EnvironmentCacheStore.of({
          loadShellMeta: () => Effect.succeedNone,
          saveShellMeta: () => Effect.void,
          loadShell: () => Effect.succeedNone,
          saveShell: () => Effect.void,
          loadThread: () => Effect.succeedNone,
          saveThread: () => Effect.void,
          removeThread: () => Effect.void,
          loadServerConfig: () => Effect.succeedNone,
          saveServerConfig: () => Effect.void,
          loadVcsRefs: () => Effect.succeedNone,
          saveVcsRefs: () => Effect.void,
          removeVcsRefs: () => Effect.void,
          clearVcsRefs: () => Effect.void,
          clear: () => Effect.void,
        }),
      ),
      Layer.succeed(
        Persistence.EnvironmentOwnedDataCleanup,
        Persistence.EnvironmentOwnedDataCleanup.of({ clear: () => Effect.void }),
      ),
      Layer.succeed(
        ProfileStore.ConnectionProfileStore,
        ProfileStore.ConnectionProfileStore.of({
          get: () => Effect.succeedNone,
          put: () => Effect.void,
          remove: () => Effect.void,
        }),
      ),
      Layer.succeed(
        CredentialStore.ConnectionCredentialStore,
        CredentialStore.ConnectionCredentialStore.of({
          get: () => Effect.succeedNone,
          put: () => Effect.void,
          remove: () => Effect.void,
        }),
      ),
      Layer.succeed(
        Connectivity.Connectivity,
        Connectivity.Connectivity.of({
          status: SubscriptionRef.get(networkStatus),
          changes: SubscriptionRef.changes(networkStatus),
        }),
      ),
      Layer.succeed(
        Wakeups.ConnectionWakeups,
        Wakeups.ConnectionWakeups.of({ changes: Stream.never }),
      ),
      Layer.succeed(ConnectionDriver, driver),
      Layer.succeed(
        ClientCapabilities.SshEnvironmentGateway,
        ClientCapabilities.SshEnvironmentGateway.of({
          provision: () => Effect.die(new Error("unused")),
          prepare: () => Effect.die(new Error("unused")),
          disconnect: () => Effect.void,
        }),
      ),
    );

    const maxConcurrentConnections = resolveMobileMaxConcurrentConnections(options.capEnabled);
    const registryLayer = EnvironmentRegistry.layerWithOptions(
      maxConcurrentConnections !== undefined ? { maxConcurrentConnections } : {},
    ).pipe(Layer.provide(deps));

    return { registryLayer, dialedNodeIds, releasedCount };
  });

describe("mobile connection runtime governor + registry coordination", () => {
  it("re-exports the hybrid cap switch in lockstep with governor-instance", () => {
    expect(MOBILE_HYBRID_SOCKET_CAP_ENABLED).toBe(false);
    expect(isMobileHybridSocketCapEnabled({})).toBe(false);
    expect(isMobileHybridSocketCapEnabled({ EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP: "1" })).toBe(
      true,
    );
    expect(resolveMobileMaxConcurrentConnections(false)).toBeUndefined();
    expect(resolveMobileMaxConcurrentConnections(true)).toBe(2);
  });

  it.effect(
    "default build (capEnabled = false) with 4 paired Pen machines stays connected concurrently with zero eviction/redial thrash",
    () =>
      Effect.gen(function* () {
        const targets = [1, 2, 3, 4].map(makePenTarget);
        const evictions: Array<{ nodeId: string; reason: string }> = [];
        const gov = createMobileSocketGovernor({
          onSocketEvicted: (info) => evictions.push({ nodeId: info.nodeId, reason: info.reason }),
        });

        const harness = yield* makeMobileRegistryHarness({
          targets,
          capEnabled: false,
          governor: gov,
        });

        yield* Effect.gen(function* () {
          const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
          yield* registry.start;
          for (const target of targets) {
            yield* awaitConnectionState(registry, target.environmentId, (s) => s.phase === "connected");
          }

          // Advance time significantly; zero evictions and zero redials occur across all 4 machines.
          yield* TestClock.adjust("10 seconds");
          for (const target of targets) {
            expect((yield* registry.state(target.environmentId)).phase).toBe("connected");
          }
          expect(evictions).toEqual([]);
          expect(gov.getActiveSocketCount()).toBe(0);
          expect([...(yield* Ref.get(harness.dialedNodeIds))].sort()).toEqual([
            "node-1",
            "node-2",
            "node-3",
            "node-4",
          ]);
          expect(yield* Ref.get(harness.releasedCount)).toBe(0);
        }).pipe(
          Effect.provide(harness.registryLayer),
          Effect.scoped,
          Effect.ensuring(Effect.sync(() => gov.dispose())),
        );
      }),
  );

  it.effect(
    "capped build (capEnabled = true) coordinates activeDemandIds + governor with zero thrash and zero Slot-#2 refill after idle/background eviction",
    () =>
      Effect.gen(function* () {
        const targets = [1, 2, 3, 4].map(makePenTarget);
        const [env1, env2, env3, env4] = targets.map((t) => t.environmentId) as [
          EnvironmentId,
          EnvironmentId,
          EnvironmentId,
          EnvironmentId,
        ];
        const pendingSyncs: Array<MobileDemandSyncInput> = [];
        const demandState: MobileDemandState = {
          homeEnvironmentId: env1,
          focusedEnvironmentId: null,
          focusedNodeId: null,
        };
        const evictions: Array<{ nodeId: string; reason: string }> = [];
        const gov = createMobileSocketGovernor({
          onSocketEvicted: (info) => {
            evictions.push({ nodeId: info.nodeId, reason: info.reason });
            handleMobileSocketEviction(info, demandState, (input) => {
              pendingSyncs.push(input);
            });
          },
        });

        const harness = yield* makeMobileRegistryHarness({
          targets,
          capEnabled: true,
          governor: gov,
        });

        yield* Effect.gen(function* () {
          const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
          const flushPendingSyncs = Effect.gen(function* () {
            while (pendingSyncs.length > 0) {
              const next = pendingSyncs.shift()!;
              yield* syncMobileRegistryDemandEffect(next, {
                governor: gov,
                state: demandState,
              });
            }
          });

          yield* registry.start;
          yield* awaitConnectionState(registry, env1, (s) => s.phase === "connected");
          yield* TestClock.adjust("1 second");

          // Cold start opens ONLY Home Socket #1 (never Socket #2).
          expect(gov.getActiveSocketCount()).toBe(1);
          expect(gov.getActiveNodeIds()).toEqual(["node-1"]);
          expect(yield* Ref.get(harness.dialedNodeIds)).toEqual(["node-1"]);
          expect((yield* registry.state(env2)).phase).toBe("available");

          // Focus env-3 -> opens Socket #2 cleanly (env-1 + env-3).
          demandState.focusedEnvironmentId = env3;
          demandState.focusedNodeId = "node-3";
          gov.focusMachine({ nodeId: "node-3", name: "Machine 3" });
          yield* syncMobileRegistryDemandEffect(
            { ...demandState },
            { governor: gov, state: demandState },
          );
          yield* awaitConnectionState(registry, env3, (s) => s.phase === "connected");
          expect(gov.getActiveSocketCount()).toBe(2);
          expect(gov.getActiveNodeIds()).toEqual(["node-1", "node-3"]);

          // Switch focus to env-4 -> env-3 disconnects cleanly, env-4 connects (<= 2 active, zero thrash).
          demandState.focusedEnvironmentId = env4;
          demandState.focusedNodeId = "node-4";
          gov.focusMachine({ nodeId: "node-4", name: "Machine 4" });
          yield* syncMobileRegistryDemandEffect(
            { ...demandState },
            { governor: gov, state: demandState },
          );
          yield* awaitConnectionState(registry, env3, (s) => !s.desired && s.phase === "available");
          yield* awaitConnectionState(registry, env4, (s) => s.phase === "connected");
          expect(gov.getActiveSocketCount()).toBe(2);
          expect(gov.getActiveNodeIds()).toEqual(["node-1", "node-4"]);
          expect(evictions).toEqual([]);

          // Idle eviction of Socket #2 (node-4) releases demand and drops to 1 Home socket with ZERO refill.
          handleMobileSocketEviction(
            { slot: "direct", socketId: "sock-4", nodeId: "node-4", reason: "idle" },
            demandState,
            (input) => pendingSyncs.push(input),
          );
          yield* flushPendingSyncs;
          yield* awaitConnectionState(registry, env4, (s) => !s.desired && s.phase === "available");
          yield* TestClock.adjust("10 seconds");

          expect(demandState.focusedEnvironmentId).toBeNull();
          expect(demandState.focusedNodeId).toBeNull();
          expect((yield* registry.activeDemandIds!)?.size).toBe(1);
          expect((yield* registry.activeDemandIds!)?.has(env1)).toBe(true);
          expect(gov.getActiveSocketCount()).toBe(1);
          expect(gov.getActiveNodeIds()).toEqual(["node-1"]);
          expect((yield* registry.state(env2)).phase).toBe("available");
          expect((yield* registry.state(env4)).phase).toBe("available");

          // Focus env-3 with fallback focusedNodeId === String(env3) (resolved via focusedEnvironmentId),
          // then trigger background eviction for node-3 -> still releases focus cleanly!
          demandState.focusedEnvironmentId = env3;
          demandState.focusedNodeId = String(env3);
          gov.focusMachine({ nodeId: String(env3), name: "Machine 3" });
          yield* syncMobileRegistryDemandEffect(
            { ...demandState },
            { governor: gov, state: demandState },
          );
          yield* awaitConnectionState(registry, env3, (s) => s.phase === "connected");
          expect(gov.getActiveSocketCount()).toBe(2);

          handleMobileSocketEviction(
            { slot: "direct", socketId: "sock-3", nodeId: "node-3", reason: "background" },
            demandState,
            (input) => pendingSyncs.push(input),
          );
          yield* flushPendingSyncs;
          yield* awaitConnectionState(registry, env3, (s) => !s.desired && s.phase === "available");
          yield* TestClock.adjust("10 seconds");

          expect(demandState.focusedEnvironmentId).toBeNull();
          expect(demandState.focusedNodeId).toBeNull();
          expect((yield* registry.activeDemandIds!)?.size).toBe(1);
          expect(gov.getActiveSocketCount()).toBe(1);
          expect(gov.getActiveNodeIds()).toEqual(["node-1"]);

          // Switch-grace eviction for old node-3 after focus already moved to env-4 must NOT clobber env-4.
          demandState.focusedEnvironmentId = env4;
          demandState.focusedNodeId = "node-4";
          yield* syncMobileRegistryDemandEffect(
            { ...demandState },
            { governor: gov, state: demandState },
          );
          yield* awaitConnectionState(registry, env4, (s) => s.phase === "connected");
          handleMobileSocketEviction(
            { slot: "direct", socketId: "stale-3", nodeId: "node-3", reason: "switch-grace" },
            demandState,
            (input) => pendingSyncs.push(input),
          );
          yield* flushPendingSyncs;
          yield* TestClock.adjust("2 seconds");

          expect(demandState.focusedEnvironmentId).toBe(env4);
          expect(demandState.focusedNodeId).toBe("node-4");
          expect(gov.getActiveSocketCount()).toBe(2);
          expect(gov.getActiveNodeIds()).toEqual(["node-1", "node-4"]);

          // env-2 was NEVER dialed at any point; exact 5 intentional dials total (node-1, node-3, node-4, node-3, node-4).
          expect(yield* Ref.get(harness.dialedNodeIds)).toEqual([
            "node-1",
            "node-3",
            "node-4",
            "node-3",
            "node-4",
          ]);
        }).pipe(
          Effect.provide(harness.registryLayer),
          Effect.scoped,
          Effect.ensuring(Effect.sync(() => gov.dispose())),
        );
      }),
  );
});
