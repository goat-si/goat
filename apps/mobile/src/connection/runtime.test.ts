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
  type Goat2ThreadCursorPersistence,
  type PreparedConnection,
  type SupervisorConnectionState,
} from "@goat2/client-runtime/connection";
import { ClientCapabilities, Persistence } from "@goat2/client-runtime/platform";
import type { RpcSession } from "@goat2/client-runtime/rpc";
import { EnvironmentId } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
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

const installed = vi.hoisted(() => ({ thread: null as Goat2ThreadCursorPersistence | null }));
vi.mock("@goat2/client-runtime/connection", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@goat2/client-runtime/connection")>();
  return {
    ...actual,
    setDefaultGoat2ThreadCursorPersistence(persistence: Goat2ThreadCursorPersistence | null) {
      installed.thread = persistence;
      actual.setDefaultGoat2ThreadCursorPersistence(persistence);
    },
  };
});
const cache = vi.hoisted(() => ({
  start: vi.fn(async () => {}),
  loadBaseline: vi.fn(async () => null),
  saveBaseline: vi.fn(),
  listScopes: vi.fn(),
  removeScopes: vi.fn(),
  clear: vi.fn(),
}));
vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) => name === "GoatConversationCache" ? cache : null,
}));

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
  createMemoryKvBackend,
  defaultHotShellKvStore,
  resetHotShellStoreForTests,
} from "../persistence/hot-shell-store";
import {
  createMobileSocketGovernor,
  type MobileSocketGovernor,
} from "./mobile-socket-governor";
import { resolvePenSocketGovernor } from "./platform";
import {
  MAX_PERSISTED_THREAD_BASELINES,
  MAX_PERSISTED_THREAD_BASELINE_TOTAL_BYTES,
  MAX_SHELL_BASELINE_BYTES,
  MAX_THREAD_BASELINE_BYTES,
  MOBILE_BOT_ROSTER_WAIT_MS,
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  createMobileGoat2CursorPersistence,
  flushGoat2CursorPersistenceSync,
  handleMobileSocketEviction,
  isMobileHybridSocketCapEnabled,
  mobileGoat2ShellCursorPersistence,
  mobileGoat2ThreadCursorPersistence,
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
  /** The 1-hop switch (EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP); off restores dial-everything boot. */
  readonly oneHopEnabled: boolean;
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

    const maxConcurrentConnections = resolveMobileMaxConcurrentConnections(
      options.capEnabled,
      options.oneHopEnabled,
    );
    const registryLayer = EnvironmentRegistry.layerWithOptions(
      maxConcurrentConnections !== undefined ? { maxConcurrentConnections } : {},
    ).pipe(Layer.provide(deps));

    return { registryLayer, dialedNodeIds, releasedCount };
  });

describe("mobile connection runtime governor + registry coordination", () => {
  it("gives every bot roster read the phone's longer budget at startup", async () => {
    const { goat2BotRosterListWaitMs } = await import("@goat2/client-runtime/connection");
    expect(MOBILE_BOT_ROSTER_WAIT_MS).toBe(15_000);
    expect(goat2BotRosterListWaitMs()).toBe(MOBILE_BOT_ROSTER_WAIT_MS);
  });

  it("re-exports the hybrid cap switch in lockstep with governor-instance", () => {
    expect(MOBILE_HYBRID_SOCKET_CAP_ENABLED).toBe(false);
    expect(isMobileHybridSocketCapEnabled({})).toBe(false);
    expect(isMobileHybridSocketCapEnabled({ EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP: "1" })).toBe(
      true,
    );
    expect(resolveMobileMaxConcurrentConnections(false, false)).toBeUndefined();
    expect(resolveMobileMaxConcurrentConnections(false, true)).toBe(2);
    expect(resolveMobileMaxConcurrentConnections(true)).toBe(2);
  });

  it.effect(
    "1-hop switched off (EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP=0) and cap off: 4 paired Pen machines stay connected concurrently with zero eviction/redial thrash",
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
          oneHopEnabled: false,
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
          oneHopEnabled: true,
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

it("uses one linked conversation cache for concurrent runtime baseline reads", async () => {
  const persistence = installed.thread;
  if (!persistence?.loadBaseline) throw new Error("Runtime did not register baseline persistence");
  await Promise.all([
    persistence.loadBaseline("env", "one"),
    persistence.loadBaseline("env", "two"),
  ]);
  expect(cache.start).toHaveBeenCalledTimes(1);
  expect(cache.loadBaseline).toHaveBeenCalledWith(JSON.stringify(["env", "one"]));
  expect(cache.loadBaseline).toHaveBeenCalledWith(JSON.stringify(["env", "two"]));
});

describe("mobile GOAT 2 cursor + baseline KV persistence", () => {
  const makeCard = (id: string, cardSeq: number, title = `Card ${id}`) => ({
    id,
    kind: "human" as const,
    title,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle" as const,
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "steer" as const,
    archivedAt: null,
    updatedAt: "2026-11-01T00:00:00.000Z",
    epoch: "ep-1",
    appliedSeq: cardSeq,
    cardSeq,
  });

  const makeThreadBaseline = (threadId: string, seq: number, padding = "") => {
    const createdAt = DateTime.makeUnsafe("2026-11-01T10:00:00.000Z");
    const updatedAt = DateTime.makeUnsafe("2026-11-01T10:05:00.000Z");
    const pinnedAt = DateTime.makeUnsafe("2026-11-01T10:06:00.000Z");
    return {
      cursor: { epoch: "ep-t", seq },
      state: {
        threadId,
        caughtUp: true,
        cursor: { epoch: "ep-t", seq },
        lines: [
          {
            v: 1 as const,
            seq: 1,
            at: "2026-11-01T10:00:00.000Z",
            type: "thread.created" as const,
            kind: "human" as const,
            title: `Thread ${threadId}${padding}`,
            projectId: null,
            botId: null,
            parent: null,
            engine: {
              providerInstanceId: "codex",
              modelSelection: { instanceId: "codex", model: "gpt-5" },
              runtimeMode: "full-access",
              cwd: "/repo",
            },
            followUpMode: "steer" as const,
          },
        ],
        oldestSeq: 1,
        hasOlder: false,
        retainedMeta: {
          title: `Thread ${threadId}`,
          projectId: null,
          cwd: "/repo",
          providerInstanceId: "codex",
          runtimeMode: "full-access",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          branch: null,
          worktreePath: null,
          parentThreadId: null,
          relationshipToParent: null,
          sideChatOf: null,
          forkedFrom: null,
          latestAnswerExcerpt: "",
          pinOrderKey: null,
          settledOverride: null,
          createdAt,
          updatedAt,
          archivedAt: null,
          settledAt: null,
          unsettledAt: null,
          snoozedUntil: null,
          snoozedAt: null,
          lastSnoozeWakeAt: null,
          pinnedAt,
          autoSettleDisabledAt: null,
        },
        checkpointCard: null,
        checkpointFold: null,
        streaming: {},
        streamKinds: {},
        running: {},
        toolOutput: {},
        usage: null,
        resetCount: 0,
      },
    };
  };

  it("clears a forgotten machine's KV cursors and baselines without matching another id by prefix", async () => {
    resetHotShellStoreForTests();
    const { clearMobileResumeData } = await import("./runtime");
    const cursor = { epoch: "e", cardSeq: 4 };
    for (const id of ["a", "a:b"]) {
      const baseline = makeThreadBaseline("channel-bot:main", 7);
      mobileGoat2ShellCursorPersistence.saveCursor(id, cursor);
      mobileGoat2ShellCursorPersistence.saveBaseline(id, { cursor, cards: [makeCard("t", 4) as never] });
      mobileGoat2ThreadCursorPersistence.saveCursor(id, "channel-bot:main", baseline.cursor);
      mobileGoat2ThreadCursorPersistence.saveBaseline(id, "channel-bot:main", baseline as never);
    }
    clearMobileResumeData("a");
    expect(mobileGoat2ShellCursorPersistence.loadCursor("a")).toBeNull();
    expect(mobileGoat2ShellCursorPersistence.loadBaseline("a")).toBeNull();
    expect(mobileGoat2ThreadCursorPersistence.loadCursor("a", "channel-bot:main")).toBeNull();
    expect(mobileGoat2ThreadCursorPersistence.loadBaseline("a", "channel-bot:main")).toBeNull();
    expect(mobileGoat2ShellCursorPersistence.loadCursor("a:b")).toEqual(cursor);
    expect(mobileGoat2ThreadCursorPersistence.loadBaseline("a:b", "channel-bot:main")).not.toBeNull();
    const another = makeThreadBaseline("b:simple", 8);
    mobileGoat2ThreadCursorPersistence.saveBaseline("a", "b:simple", another as never);
    clearMobileResumeData("a:b");
    expect(mobileGoat2ThreadCursorPersistence.loadBaseline("a", "b:simple")).not.toBeNull();
  });

  it("wires shell & thread baseline persistence onto defaultHotShellKvStore and round-trips DateTime.Utc cleanly", () => {
    resetHotShellStoreForTests();
    const envId = "env-default-kv";
    const shellCursor = { epoch: "ep-1", cardSeq: 4 };
    const card1 = makeCard("t-1", 4);

    mobileGoat2ShellCursorPersistence.saveCursor(envId, shellCursor);
    mobileGoat2ShellCursorPersistence.saveBaseline?.(envId, {
      cursor: shellCursor,
      cards: [card1 as never],
      inbox: [],
    });

    expect(mobileGoat2ShellCursorPersistence.loadCursor(envId)).toEqual(shellCursor);
    const loadedShell = mobileGoat2ShellCursorPersistence.loadBaseline?.(envId);
    expect(loadedShell).toEqual({
      cursor: shellCursor,
      cards: [card1],
      inbox: [],
    });

    const threadBaseline = makeThreadBaseline("thr-1", 7);
    mobileGoat2ThreadCursorPersistence.saveCursor(envId, "thr-1", threadBaseline.cursor);
    mobileGoat2ThreadCursorPersistence.saveBaseline?.(envId, "thr-1", threadBaseline as never);

    expect(mobileGoat2ThreadCursorPersistence.loadCursor(envId, "thr-1")).toEqual(
      threadBaseline.cursor,
    );
    const loadedThread = mobileGoat2ThreadCursorPersistence.loadBaseline?.(envId, "thr-1");
    expect(loadedThread?.cursor).toEqual(threadBaseline.cursor);
    expect(loadedThread?.state.threadId).toBe("thr-1");
    expect(DateTime.isDateTime(loadedThread?.state.retainedMeta?.createdAt)).toBe(true);
    expect(DateTime.isDateTime(loadedThread?.state.retainedMeta?.updatedAt)).toBe(true);
    expect(DateTime.isDateTime(loadedThread?.state.retainedMeta?.pinnedAt)).toBe(true);
    expect(DateTime.formatIso(loadedThread!.state.retainedMeta!.createdAt!)).toBe(
      "2026-11-01T10:00:00.000Z",
    );
    expect(DateTime.formatIso(loadedThread!.state.retainedMeta!.pinnedAt!)).toBe(
      "2026-11-01T10:06:00.000Z",
    );
    expect(loadedThread?.state.retainedMeta?.archivedAt).toBeNull();

    // Flush coalesced writes before injecting corrupt JSON directly into the underlying KV store.
    flushGoat2CursorPersistenceSync();
    // Corrupt JSON in KV returns null safely without throwing.
    defaultHotShellKvStore.setStringSync(`goat2:shell-baseline:${envId}`, "{bad-json");
    defaultHotShellKvStore.setStringSync(`goat2:shell-index:${envId}`, "{bad-json");
    defaultHotShellKvStore.setStringSync(`goat2:thread-baseline:${envId}:thr-1`, JSON.stringify({ cursor: { epoch: "e", seq: 1 }, state: { threadId: "wrong-id" } }));
    expect(mobileGoat2ShellCursorPersistence.loadBaseline?.(envId)).toBeNull();
    expect(mobileGoat2ThreadCursorPersistence.loadBaseline?.(envId, "thr-1")).toBeNull();
  });

  it("enforces shell/thread byte budgets (deleting stale cursor+baseline on overflow) and LRU cap on thread baselines", () => {
    expect(MAX_SHELL_BASELINE_BYTES).toBe(1024 * 1024);
    expect(MAX_THREAD_BASELINE_BYTES).toBe(256 * 1024);
    expect(MAX_PERSISTED_THREAD_BASELINES).toBe(24);

    const kv = createMemoryKvBackend();
    const persistence = createMobileGoat2CursorPersistence(kv);

    // 1. Oversized shell baseline deletes BOTH baseline AND cursor so cold start falls back to full snapshot.
    const envId = "env-budget";
    const shellCursor = { epoch: "ep-big", cardSeq: 10 };
    persistence.shell.saveCursor(envId, shellCursor);
    persistence.shell.saveBaseline?.(envId, {
      cursor: shellCursor,
      cards: [makeCard("huge", 10, "x".repeat(MAX_SHELL_BASELINE_BYTES + 1024)) as never],
      inbox: [],
    });
    expect(persistence.shell.loadBaseline?.(envId)).toBeNull();
    expect(persistence.shell.loadCursor(envId)).toBeNull();

    // 2. Oversized thread baseline deletes BOTH baseline AND cursor.
    const hugeThread = makeThreadBaseline("thr-huge", 3, "y".repeat(MAX_THREAD_BASELINE_BYTES + 1024));
    persistence.thread.saveCursor(envId, "thr-huge", hugeThread.cursor);
    persistence.thread.saveBaseline?.(envId, "thr-huge", hugeThread as never);
    expect(persistence.thread.loadBaseline?.(envId, "thr-huge")).toBeNull();
    expect(persistence.thread.loadCursor(envId, "thr-huge")).toBeNull();

    // 3. Thread baseline LRU cap evicts oldest threads' baselines AND cursors once > 24 are saved.
    for (let i = 1; i <= MAX_PERSISTED_THREAD_BASELINES + 2; i++) {
      const tid = `thr-${i}`;
      const baseline = makeThreadBaseline(tid, i);
      persistence.thread.saveCursor(envId, tid, baseline.cursor);
      persistence.thread.saveBaseline?.(envId, tid, baseline as never);
    }
    // Oldest 2 (thr-1, thr-2) were evicted (both baseline & cursor).
    expect(persistence.thread.loadBaseline?.(envId, "thr-1")).toBeNull();
    expect(persistence.thread.loadCursor(envId, "thr-1")).toBeNull();
    expect(persistence.thread.loadBaseline?.(envId, "thr-2")).toBeNull();
    expect(persistence.thread.loadCursor(envId, "thr-2")).toBeNull();
    // Newest 24 (thr-3..thr-26) remain intact.
    expect(persistence.thread.loadBaseline?.(envId, "thr-3")?.cursor).toEqual({ epoch: "ep-t", seq: 3 });
    expect(persistence.thread.loadBaseline?.(envId, "thr-22")?.cursor).toEqual({
      epoch: "ep-t",
      seq: 22,
    });

    // 4. Oversized thread baselines skip synchronous JSON.stringify completely via lower-bound check.
    const stringifySpy = vi.spyOn(JSON, "stringify");
    const hugeLines = Array.from({ length: 120 }, (_, i) => ({
      v: 1,
      seq: i + 1,
      at: "2026-12-05T00:00:00.000Z",
      type: "item.completed",
      runId: "run-1",
      item: {
        id: `msg-${i}`,
        type: "assistant_message",
        text: "z".repeat(2_500),
      },
      engineLocator: null,
    }));
    const oversizedByLines = {
      cursor: { epoch: "ep-big-lines", seq: 120 },
      state: {
        ...makeThreadBaseline("thr-huge-lines", 120).state,
        cursor: { epoch: "ep-big-lines", seq: 120 },
        lines: hugeLines,
      },
    };
    persistence.thread.saveCursor(envId, "thr-huge-lines", oversizedByLines.cursor);
    stringifySpy.mockClear();
    persistence.thread.saveBaseline?.(envId, "thr-huge-lines", oversizedByLines as never);
    expect(stringifySpy).not.toHaveBeenCalled();
    expect(persistence.thread.loadBaseline?.(envId, "thr-huge-lines")).toBeNull();
    expect(persistence.thread.loadCursor(envId, "thr-huge-lines")).toBeNull();
    stringifySpy.mockRestore();
  });

  describe("thread baseline retention (bot conversations last, ordinary threads LRU)", () => {
    const save = (
      persistence: ReturnType<typeof createMobileGoat2CursorPersistence>,
      envId: string,
      threadId: string,
      padding = "",
    ) => {
      const baseline = makeThreadBaseline(threadId, 1, padding);
      persistence.thread.saveCursor(envId, threadId, baseline.cursor);
      persistence.thread.saveBaseline?.(envId, threadId, baseline as never);
    };
    const kept = (
      persistence: ReturnType<typeof createMobileGoat2CursorPersistence>,
      envId: string,
      threadId: string,
    ) => persistence.thread.loadBaseline?.(envId, threadId)?.state.threadId === threadId;

    it("keeps the main and member bot conversations through 60 opens of other threads", () => {
      const persistence = createMobileGoat2CursorPersistence(createMemoryKvBackend());
      save(persistence, "env-a", "channel-bot:main");
      save(persistence, "env-b", "channel-member-bot:writer");
      save(persistence, "env-a", "goat-bot-session:chat-1");
      for (let i = 1; i <= 60; i++) save(persistence, i % 2 === 0 ? "env-a" : "env-b", `thr-${i}`);
      expect(kept(persistence, "env-a", "channel-bot:main")).toBe(true);
      expect(kept(persistence, "env-b", "channel-member-bot:writer")).toBe(true);
      expect(kept(persistence, "env-a", "goat-bot-session:chat-1")).toBe(true);
      expect(persistence.thread.loadCursor("env-a", "channel-bot:main")).not.toBeNull();
    });

    it("keeps the 24 most recently opened ordinary threads, counting an open as use", () => {
      expect(MAX_PERSISTED_THREAD_BASELINES).toBe(24);
      const persistence = createMobileGoat2CursorPersistence(createMemoryKvBackend());
      for (let i = 1; i <= 24; i++) save(persistence, "env-a", `thr-${i}`);
      // Opening thr-1 again makes thr-2 the least recently used one.
      expect(kept(persistence, "env-a", "thr-1")).toBe(true);
      save(persistence, "env-a", "thr-25");
      expect(kept(persistence, "env-a", "thr-2")).toBe(false);
      expect(persistence.thread.loadCursor("env-a", "thr-2")).toBeNull();
      for (const i of [1, 3, 12, 24, 25]) expect(kept(persistence, "env-a", `thr-${i}`)).toBe(true);
    });

    it("stays under the total byte budget by dropping ordinary threads before bot conversations", () => {
      expect(MAX_PERSISTED_THREAD_BASELINE_TOTAL_BYTES).toBe(3 * 1024 * 1024);
      const kv = createMemoryKvBackend();
      const persistence = createMobileGoat2CursorPersistence(kv);
      // Each baseline is just under the per-thread cap; the budget holds about 12 of them.
      const padding = "p".repeat(MAX_THREAD_BASELINE_BYTES - 4 * 1024);
      const total = (threadIds: ReadonlyArray<string>) =>
        threadIds.reduce(
          (sum, threadId) => sum + (kv.getStringSync(`goat2:thread-baseline:env-a:${threadId}`)?.length ?? 0),
          0,
        );
      const bots = Array.from({ length: 6 }, (_, i) => `channel-member-bot:m${i}`);
      const ordinary = Array.from({ length: 10 }, (_, i) => `thr-${i}`);
      for (const threadId of bots) save(persistence, "env-a", threadId, padding);
      for (const threadId of ordinary) save(persistence, "env-a", threadId, padding);
      expect(total([...bots, ...ordinary])).toBeLessThanOrEqual(MAX_PERSISTED_THREAD_BASELINE_TOTAL_BYTES);
      for (const threadId of bots) expect(kept(persistence, "env-a", threadId)).toBe(true);
      // The newest ordinary thread stays; the oldest ones made room.
      expect(kept(persistence, "env-a", "thr-9")).toBe(true);
      expect(kept(persistence, "env-a", "thr-0")).toBe(false);

      // Bot conversations alone past the budget: ordinary threads go first, then the oldest bots.
      const moreBots = Array.from({ length: 14 }, (_, i) => `goat-bot-session:chat-${i}`);
      for (const threadId of moreBots) save(persistence, "env-a", threadId, padding);
      const everything = [...bots, ...ordinary, ...moreBots];
      expect(total(everything)).toBeLessThanOrEqual(MAX_PERSISTED_THREAD_BASELINE_TOTAL_BYTES);
      for (const threadId of ordinary) expect(kept(persistence, "env-a", threadId)).toBe(false);
      expect(kept(persistence, "env-a", "channel-member-bot:m0")).toBe(false);
      expect(persistence.thread.loadCursor("env-a", "channel-member-bot:m0")).toBeNull();
      expect(kept(persistence, "env-a", "goat-bot-session:chat-13")).toBe(true);
    });
  });

});
