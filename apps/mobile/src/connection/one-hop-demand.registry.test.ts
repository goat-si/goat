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
  type PreparedConnection,
  type SupervisorConnectionState,
} from "@goat2/client-runtime/connection";
import { ClientCapabilities, Persistence } from "@goat2/client-runtime/platform";
import type { RpcSession } from "@goat2/client-runtime/rpc";
import { EnvironmentId } from "@goat2/contracts";
import * as Clock from "effect/Clock";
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

// storage.ts (the hub store service) loads the secure-store catalog backend.
vi.mock("react-native", () => ({ Platform: { OS: "ios" } }));
vi.mock("expo-secure-store", () => ({
  deleteItemAsync: vi.fn(),
  getItemAsync: vi.fn(),
  setItemAsync: vi.fn(),
}));

import { resolveMobileMaxConcurrentConnections } from "./governor-instance";
import {
  HUB_FAILBACK_PROBE_BASE_MS,
  HUB_FAILBACK_STABLE_MS,
  HUB_FAILOVER_GRACE_MS,
} from "./hubFailover";
import { MAX_ACTIVE_MOBILE_SOCKETS, createMobileSocketGovernor } from "./mobile-socket-governor";
import type { MobileSocketGovernor } from "./mobile-socket-governor";
import {
  MOBILE_PEER_IDLE_RELEASE_MS,
  createMobileOneHopDemand,
  type MobileOneHopDemandOptions,
} from "./one-hop-demand";
import { entryHostFirstTargetStoreLayer } from "./one-hop-boot-order";
import {
  MOBILE_BACKGROUND_PEER_RELEASE_MS,
  MOBILE_RESUME_SETTLE_MS,
  releaseEvictedPeer,
  runMobileOneHopDemand,
  type MobileDemandState,
} from "./one-hop-demand-loop";
import { HubEnvironmentStore } from "./storage";

/**
 * 1-hop (D6) against a real EnvironmentRegistry built with the production registry options
 * (resolveMobileMaxConcurrentConnections() with no build flags) and fake Pen dials.
 */

function penTarget(index: number): Goat2PenConnectionTarget {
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

const env = (index: number) => EnvironmentId.make(`pen-env-${index}`);

function makeHarness(options: {
  readonly targets: ReadonlyArray<Goat2PenConnectionTarget>;
  readonly failingNodeIds?: ReadonlyArray<string>;
  readonly network?: "online" | "offline";
  /** Stored hub and last active entry: the registry gets the production boot-order store. */
  readonly bootOrder?: {
    readonly hubId: EnvironmentId | null;
    readonly lastActiveEntryId: EnvironmentId | null;
  };
  /** The hybrid-cap build: every socket takes a governor lease, as platform.ts does. */
  readonly governor?: MobileSocketGovernor;
}) {
  return Effect.gen(function* () {
    const dialed = yield* Ref.make<ReadonlyArray<string>>([]);
    const network = yield* SubscriptionRef.make<"unknown" | "offline" | "online">(
      options.network ?? "online",
    );
    const failing = new Set(options.failingNodeIds ?? []);
    /** Open sockets by node: drop() closes one as a machine going offline would. */
    const open = new Map<string, Deferred.Deferred<never, ConnectionTransientError>>();
    let socketSeq = 0;

    const driver = ConnectionDriver.of({
      connect: (entry) =>
        Effect.gen(function* () {
          const target = entry.target;
          if (target._tag !== "Goat2PenConnectionTarget") {
            return yield* Effect.die(new Error("Expected Goat2PenConnectionTarget"));
          }
          yield* Ref.update(dialed, (current) => [...current, target.nodeId]);
          if (failing.has(target.nodeId)) {
            return yield* new ConnectionTransientError({
              reason: "endpoint-unavailable",
              detail: "machine asleep",
            });
          }
          const closed = yield* Deferred.make<never, ConnectionTransientError>();
          open.set(target.nodeId, closed);
          socketSeq += 1;
          const lease = options.governor?.acquireSocket({
            socketId: `sock-${socketSeq}`,
            nodeId: target.nodeId,
            routeKind: "relay",
            close: () => {
              Deferred.doneUnsafe(
                closed,
                Exit.fail(
                  new ConnectionTransientError({ reason: "transport", detail: "governor-closed" }),
                ),
              );
            },
          });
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
            () => Effect.sync(() => lease?.release()),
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
              new ConnectionTransientError({ reason: "endpoint-unavailable", detail: "unused" }),
            ),
          };
        }),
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
          status: SubscriptionRef.get(network),
          changes: SubscriptionRef.changes(network),
        }),
      ),
      Layer.succeed(Wakeups.ConnectionWakeups, Wakeups.ConnectionWakeups.of({ changes: Stream.never })),
      Layer.succeed(ConnectionDriver, driver),
      Layer.succeed(
        ClientCapabilities.SshEnvironmentGateway,
        ClientCapabilities.SshEnvironmentGateway.of({
          provision: () => Effect.die(new Error("unused")),
          prepare: () => Effect.die(new Error("unused")),
          disconnect: () => Effect.void,
        }),
      ),
      Layer.succeed(
        HubEnvironmentStore,
        HubEnvironmentStore.of({
          readHub: Effect.succeed(options.bootOrder?.hubId ?? null),
          setHub: () => Effect.void,
        }),
      ),
    );

    // Production registry options: no EXPO_PUBLIC_ build flags set.
    const maxConcurrentConnections = resolveMobileMaxConcurrentConnections();
    const bootOrder = options.bootOrder;
    const registryLayer = EnvironmentRegistry.layerWithOptions({
      ...(maxConcurrentConnections === undefined ? {} : { maxConcurrentConnections }),
      useFullJitterReconnectBackoff: true,
    }).pipe(
      Layer.provide(
        bootOrder === undefined
          ? Layer.empty
          : entryHostFirstTargetStoreLayer({
              enabled: true,
              readLastActiveEntry: () => bootOrder.lastActiveEntryId,
            }),
      ),
      Layer.provide(deps),
    );
    /** The machine goes offline: its open socket closes and every redial fails. */
    const drop = (nodeId: string) => {
      failing.add(nodeId);
      const closed = open.get(nodeId);
      if (closed !== undefined) {
        Deferred.doneUnsafe(
          closed,
          Exit.fail(new ConnectionTransientError({ reason: "transport", detail: "machine offline" })),
        );
      }
    };
    return { registryLayer, dialed, network, failing, drop };
  });
}

/** Manual timer for the controller's idle release, so the test decides when it fires. */
function manualTimers() {
  const pending = new Map<number, () => void>();
  let next = 0;
  const options: Pick<MobileOneHopDemandOptions, "setTimer" | "clearTimer"> = {
    setTimer: (callback) => {
      next += 1;
      pending.set(next, callback);
      return next;
    },
    clearTimer: (handle) => {
      pending.delete(handle as number);
    },
  };
  const fireAll = () => {
    const callbacks = [...pending.values()];
    pending.clear();
    for (const callback of callbacks) callback();
  };
  return { options, fireAll, pendingCount: () => pending.size };
}

const awaitPhase = (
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

/** Environments whose supervisor wants a connection right now (dialing or connected). */
const desiredIds = (
  registry: EnvironmentRegistry.EnvironmentRegistry["Service"],
  ids: ReadonlyArray<EnvironmentId>,
) =>
  Effect.gen(function* () {
    const desired: Array<EnvironmentId> = [];
    for (const id of ids) {
      if ((yield* registry.state(id)).desired) desired.push(id);
    }
    return desired;
  });

const FIVE = [1, 2, 3, 4, 5].map(penTarget);
const FIVE_IDS = FIVE.map((target) => target.environmentId);

describe("mobile 1-hop connection demand (D6)", () => {
  it.effect("production registry boot with 5 saved machines dials exactly one", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness({ targets: FIVE });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* awaitPhase(registry, env(1), (state) => state.phase === "connected");
        yield* TestClock.adjust("10 seconds");
        expect(yield* Ref.get(harness.dialed)).toEqual(["node-1"]);
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);
      }).pipe(Effect.provide(harness.registryLayer), Effect.scoped);
    }),
  );

  it.effect("Bots boot dials only the entry host: stored Home, else last active (3-5 saved)", () =>
    Effect.gen(function* () {
      for (const count of [3, 4, 5]) {
        for (const source of ["hub", "last-active"] as const) {
          const targets = FIVE.slice(0, count);
          const ids = targets.map((target) => target.environmentId);
          const entry = source === "hub" ? env(count) : env(2);
          const hubId = source === "hub" ? entry : null;
          const harness = yield* makeHarness({
            targets,
            bootOrder: { hubId, lastActiveEntryId: source === "hub" ? env(1) : entry },
          });
          const governor = createMobileSocketGovernor();
          const demand = createMobileOneHopDemand({
            readConfiguredHome: () => hubId,
            readLastActiveEntry: () => (source === "hub" ? env(1) : entry),
          });
          yield* Effect.gen(function* () {
            const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
            yield* registry.start;
            yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor }));
            // The shell's own fallback is its first enabled machine.
            demand.setHome(hubId ?? env(1));
            yield* awaitPhase(registry, entry, (state) => state.phase === "connected");
            yield* TestClock.adjust("30 seconds");
            const node = entry.replace("pen-env-", "node-");
            expect(yield* Ref.get(harness.dialed)).toEqual([node]);
            expect(yield* desiredIds(registry, ids)).toEqual([entry]);
            expect(governor.getSnapshot().homeNodeId).toBe(node);
          }).pipe(
            Effect.provide(harness.registryLayer),
            Effect.scoped,
            Effect.ensuring(Effect.sync(() => governor.dispose())),
          );
        }
      }
    }),
  );

  it.effect("an unreachable entry host fails over to exactly one next machine", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness({ targets: FIVE, failingNodeIds: ["node-1"] });
      const governor = createMobileSocketGovernor();
      const written: Array<EnvironmentId> = [];
      const demand = createMobileOneHopDemand({
        readConfiguredHome: () => env(1),
        writeLastActiveEntry: (id) => written.push(id),
      });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor }));
        demand.setHome(env(1));
        for (let step = 0; step < 20; step += 1) {
          yield* TestClock.adjust("5 seconds");
          if ((yield* registry.state(env(2))).phase === "connected") break;
        }
        yield* awaitPhase(registry, env(2), (state) => state.phase === "connected");
        yield* TestClock.adjust("30 seconds");
        const dialed = yield* Ref.get(harness.dialed);
        // Home tried until it counts as unreachable, then one fallback; nobody else woken.
        expect(dialed.filter((node) => node === "node-1").length).toBeGreaterThanOrEqual(3);
        expect(dialed.filter((node) => node !== "node-1")).toEqual(["node-2"]);
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(2)]);
        expect(demand.snapshot().entryId).toBe(env(2));
        expect(written).toEqual([env(2)]);
        expect(governor.getSnapshot().homeNodeId).toBe("node-2");
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(Effect.sync(() => governor.dispose())),
      );
    }),
  );

  it.effect("an offline phone never fails over (it would wake every machine)", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness({ targets: FIVE, network: "offline" });
      const governor = createMobileSocketGovernor();
      const demand = createMobileOneHopDemand({ readConfiguredHome: () => env(1) });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor }));
        demand.setHome(env(1));
        yield* TestClock.adjust("120 seconds");
        expect(yield* Ref.get(harness.dialed)).toEqual([]);
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);
        expect(demand.snapshot().hubFailover.failedOver).toBe(false);
        // Back online: the same single entry host connects.
        yield* SubscriptionRef.set(harness.network, "online");
        yield* awaitPhase(registry, env(1), (state) => state.phase === "connected");
        expect(yield* Ref.get(harness.dialed)).toEqual(["node-1"]);
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(Effect.sync(() => governor.dispose())),
      );
    }),
  );

  it.effect("Threads, a machine screen and an explicit pick dial their peer on demand", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness({ targets: FIVE });
      const governor = createMobileSocketGovernor();
      const timers = manualTimers();
      const demand = createMobileOneHopDemand({
        ...timers.options,
        readConfiguredHome: () => env(1),
        // The persisted focused machine is the Threads tab's peer at boot.
        readFocusedMachine: () => env(4),
      });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor }));
        demand.setHome(env(1));
        yield* awaitPhase(registry, env(1), (state) => state.phase === "connected");
        yield* TestClock.adjust("5 seconds");
        expect(yield* Ref.get(harness.dialed)).toEqual(["node-1"]);

        // Threads tab: the focused peer dials at once.
        demand.setSurface({ tab: "threads" });
        yield* awaitPhase(registry, env(4), (state) => state.phase === "connected");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(4)]);

        // Opening a thread on another machine swaps the one peer slot to it.
        demand.setSurface({ routeEnvironmentId: env(5) });
        yield* awaitPhase(registry, env(5), (state) => state.phase === "connected");
        yield* TestClock.adjust("1 second");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(5)]);

        // Back to the Bots list: the peer lingers for the idle window, then is released.
        demand.setSurface({ routeEnvironmentId: null, tab: "bots" });
        yield* TestClock.adjust("1 second");
        expect(timers.pendingCount()).toBe(1);
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(5)]);
        timers.fireAll();
        yield* TestClock.adjust("2 seconds");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);

        // An explicit pick (focus from a list, a new pairing) dials from Bots too.
        demand.requestPeer({ environmentId: env(2), nodeId: null });
        yield* awaitPhase(registry, env(2), (state) => state.phase === "connected");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(2)]);

        expect(yield* Ref.get(harness.dialed)).toEqual(["node-1", "node-4", "node-5", "node-2"]);
        expect(MOBILE_PEER_IDLE_RELEASE_MS).toBe(60_000);
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(Effect.sync(() => governor.dispose())),
      );
    }),
  );

  it.effect("a thread left open through a governor background close redials on foreground", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness({ targets: FIVE });
      const governor = createMobileSocketGovernor();
      const demand = createMobileOneHopDemand({
        ...manualTimers().options,
        readConfiguredHome: () => env(1),
      });
      const state: MobileDemandState = {
        homeEnvironmentId: null,
        focusedEnvironmentId: null,
        focusedNodeId: null,
      };
      const foregroundListeners = new Set<() => void>();
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(
          runMobileOneHopDemand(demand, {
            governor,
            state,
            subscribeForeground: (listener) => {
              foregroundListeners.add(listener);
              return () => foregroundListeners.delete(listener);
            },
          }),
        );
        demand.setHome(env(1));
        // A thread on machine 5 is open (deep link or tap), then the phone is backgrounded.
        demand.setSurface({ routeEnvironmentId: env(5) });
        yield* awaitPhase(registry, env(5), (current) => current.phase === "connected");
        expect(state.focusedNodeId).toBe("node-5");

        // The hybrid-cap governor closes the direct socket after 30s in the background.
        releaseEvictedPeer(
          { slot: "direct", socketId: "sock-5", nodeId: "node-5", reason: "background" },
          state,
          demand,
        );
        yield* TestClock.adjust("2 seconds");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);
        // Still in the background: no redial behind the governor's back.
        yield* TestClock.adjust("60 seconds");
        // Home and the opened thread's machine dial concurrently at boot.
        expect([...(yield* Ref.get(harness.dialed))].sort()).toEqual(["node-1", "node-5"]);

        // Foreground with the same thread still on screen (no navigation or focus change).
        for (const listener of foregroundListeners) listener();
        yield* awaitPhase(
          registry,
          env(5),
          (current) => current.desired && current.phase === "connected",
        );
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(5)]);
        expect([...(yield* Ref.get(harness.dialed))].sort()).toEqual(["node-1", "node-5", "node-5"]);
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(Effect.sync(() => governor.dispose())),
      );
    }),
  );

  it.effect("background releases peer and active cancels or restores", () =>
    Effect.gen(function* () {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      const governor = createMobileSocketGovernor();
      const harness = yield* makeHarness({ targets: FIVE });
      const demand = createMobileOneHopDemand({ ...manualTimers().options, readConfiguredHome: () => env(1) });
      let change: (state: "background" | "active") => void = () => {};
      let unsubscribed = false;
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, {
          governor,
          subscribeBackground: (listener: (state: "background" | "active") => void) => {
            change = listener;
            return () => { unsubscribed = true; };
          },
        }));
        demand.setHome(env(1));
        demand.setSurface({ routeEnvironmentId: env(5) });
        yield* awaitPhase(registry, env(5), (state) => state.phase === "connected");
        change("background");
        vi.advanceTimersByTime(5_000);
        change("active");
        vi.advanceTimersByTime(5_000);
        yield* TestClock.adjust("1 second");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(5)]);
        change("background");
        vi.advanceTimersByTime(9_999 + MOBILE_RESUME_SETTLE_MS);
        expect(demand.activePeer()).not.toBeNull();
        vi.advanceTimersByTime(1);
        yield* TestClock.adjust("1 second");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);
        change("active");
        yield* awaitPhase(registry, env(5), (state) => state.desired && state.phase === "connected");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(5)]);
        change("background");
      }).pipe(Effect.provide(harness.registryLayer), Effect.scoped, Effect.ensuring(Effect.sync(() => {
        governor.dispose();
        vi.useRealTimers();
      })));
      expect(unsubscribed).toBe(true);
    }),
  );

  // ResumeFreeze-L2: iOS suspends JS a few seconds into the background. On the return its timers restart before React
  // Native reports "active", so the 10 s release timer fired late, at the moment of the return, and dropped the machine
  // on screen: the registry disconnected it and redialed it from scratch a few ms later (the warm-resume freeze).
  it.effect("a release timer that fires late after a suspension defers to the resume instead of dropping the viewed peer", () =>
    Effect.gen(function* () {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      const governor = createMobileSocketGovernor();
      const harness = yield* makeHarness({ targets: FIVE });
      const demand = createMobileOneHopDemand({ ...manualTimers().options, readConfiguredHome: () => env(1) });
      let change: (state: "background" | "active") => void = () => {};
      let nowMs = 7_000_000;
      const peerStates: Array<boolean> = [];
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, {
          governor,
          now: () => nowMs,
          subscribeBackground: (listener: (state: "background" | "active") => void) => {
            change = listener;
            return () => undefined;
          },
        }));
        demand.setHome(env(1));
        demand.setSurface({ routeEnvironmentId: env(5) });
        yield* awaitPhase(registry, env(5), (state) => state.phase === "connected");
        yield* Effect.forkScoped(
          registry.stateChanges(env(5)).pipe(
            Stream.runForEach((state) => Effect.sync(() => peerStates.push(state.desired))),
            Effect.ignoreCause,
          ),
        );
        yield* TestClock.adjust("1 second");
        peerStates.length = 0;

        // A return 11 s in: the timer runs only 1 s late, still a moment before "active".
        change("background");
        nowMs += 11_000;
        vi.advanceTimersByTime(MOBILE_BACKGROUND_PEER_RELEASE_MS);
        expect(demand.activePeer()).not.toBeNull();
        change("active");
        vi.advanceTimersByTime(60_000);
        expect(demand.activePeer()).not.toBeNull();

        // Backgrounded, suspended for a minute: the wall clock moves, the timer does not.
        change("background");
        nowMs += 60_000;
        // The return: the overdue timer runs before the "active" event.
        vi.advanceTimersByTime(MOBILE_BACKGROUND_PEER_RELEASE_MS);
        expect(demand.activePeer()).not.toBeNull();
        change("active");
        yield* TestClock.adjust("1 second");
        vi.advanceTimersByTime(60_000);
        yield* TestClock.adjust("1 second");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(5)]);
        // The viewed machine never lost demand, so it was never torn down and redialed.
        expect(peerStates.filter((desired) => !desired)).toEqual([]);

        // A late timer while the app really stays in the background (an iOS background wake) still releases.
        change("background");
        nowMs += 60_000;
        vi.advanceTimersByTime(MOBILE_BACKGROUND_PEER_RELEASE_MS);
        expect(demand.activePeer()).not.toBeNull();
        // Suspended again past the settle window: the second late run does not defer again.
        nowMs += 60_000;
        vi.advanceTimersByTime(MOBILE_RESUME_SETTLE_MS);
        yield* TestClock.adjust("1 second");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);
      }).pipe(Effect.provide(harness.registryLayer), Effect.scoped, Effect.ensuring(Effect.sync(() => {
        governor.dispose();
        vi.useRealTimers();
      })));
    }),
  );

  it.effect("a native background mark releases the peer while JS timers are paused", () =>
    Effect.gen(function* () {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      const governor = createMobileSocketGovernor();
      const harness = yield* makeHarness({ targets: FIVE });
      const demand = createMobileOneHopDemand({ ...manualTimers().options, readConfiguredHome: () => env(1) });
      let change: (state: "background" | "active") => void = () => {};
      let mark: () => void = () => {};
      let nowMs = 5_000_000;
      let quiesceUnsubscribed = false;
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, {
          governor,
          now: () => nowMs,
          subscribeBackground: (listener: (state: "background" | "active") => void) => {
            change = listener;
            return () => undefined;
          },
          subscribeBackgroundQuiesce: (listener: () => void) => {
            mark = listener;
            return () => { quiesceUnsubscribed = true; };
          },
        }));
        demand.setHome(env(1));
        demand.setSurface({ routeEnvironmentId: env(5) });
        yield* awaitPhase(registry, env(5), (state) => state.phase === "connected");

        // A mark after a foreground return releases nothing.
        change("background");
        nowMs += 3_000;
        change("active");
        nowMs += MOBILE_BACKGROUND_PEER_RELEASE_MS;
        mark();
        expect(demand.activePeer()).not.toBeNull();

        // Backgrounded: the setTimeout never fires (fake timers stay put); only the clock and the marks move.
        change("background");
        nowMs += 5_000;
        mark();
        expect(demand.activePeer()).not.toBeNull();
        nowMs += MOBILE_BACKGROUND_PEER_RELEASE_MS - 5_000 - 5;
        mark();
        yield* TestClock.adjust("1 second");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);
        change("active");
        yield* awaitPhase(registry, env(5), (state) => state.desired && state.phase === "connected");
      }).pipe(Effect.provide(harness.registryLayer), Effect.scoped, Effect.ensuring(Effect.sync(() => {
        governor.dispose();
        vi.useRealTimers();
      })));
      expect(quiesceUnsubscribed).toBe(true);
    }),
  );

  it.effect("hybrid cap: focus picks alone own the peer, so no visible socket is closed as switched away", () =>
    Effect.gen(function* () {
      // The governor's close timers run on setTimeout; Effect's scheduler and TestClock do not.
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      const evictions: Array<{ readonly nodeId: string; readonly reason: string }> = [];
      // The hybrid-cap build (one-hop-demand-instance.ts): explicit focus picks only.
      const demand = createMobileOneHopDemand({
        ...manualTimers().options,
        readConfiguredHome: () => env(1),
        explicitPeersOnly: true,
      });
      const state: MobileDemandState = {
        homeEnvironmentId: null,
        focusedEnvironmentId: null,
        focusedNodeId: null,
      };
      // Wired as runtime.ts wires the app's governor.
      const governor = createMobileSocketGovernor({
        onSocketEvicted: (info) => {
          evictions.push({ nodeId: info.nodeId, reason: info.reason });
          releaseEvictedPeer(info, state, demand);
        },
      });
      // What focusMobileMachine does: the governor focus and the peer request move together.
      const focusMachine = (index: number) => {
        governor.focusMachine({ nodeId: `node-${index}`, name: `Machine ${index}` });
        demand.requestPeer({ environmentId: env(index), nodeId: null });
      };
      governor.setHomeMachine("node-1");
      const harness = yield* makeHarness({ targets: FIVE, governor });
      const pastSwitchGrace = Effect.gen(function* () {
        vi.advanceTimersByTime(20_000);
        yield* TestClock.adjust("2 seconds");
      });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor, state }));
        demand.setHome(env(1));
        yield* awaitPhase(registry, env(1), (current) => current.phase === "connected");

        // R2 order: machine 2 picked, then machine 3's settings screen opens.
        focusMachine(2);
        yield* awaitPhase(registry, env(2), (current) => current.phase === "connected");
        demand.setSurface({ routeEnvironmentId: env(3) });
        yield* pastSwitchGrace;
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(2)]);
        expect((yield* registry.state(env(2))).phase).toBe("connected");

        // R3 order: machine 3's screen stays open while machine 4 is picked.
        focusMachine(4);
        yield* awaitPhase(registry, env(4), (current) => current.phase === "connected");
        yield* pastSwitchGrace;
        expect(governor.getSnapshot().focusedNodeId).toBe("node-4");
        expect(governor.getSnapshot().directSocket?.nodeId).toBe("node-4");
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1), env(4)]);
        expect((yield* registry.state(env(4))).phase).toBe("connected");

        // No visible socket was closed as switched away, and the route never dialed its machine.
        expect(evictions.filter((eviction) => eviction.reason !== "replaced")).toEqual([]);
        const dialed = yield* Ref.get(harness.dialed);
        expect(dialed).toEqual(["node-1", "node-2", "node-4"]);
        expect(governor.getActiveSocketCount()).toBe(2);
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(
          Effect.sync(() => {
            governor.dispose();
            vi.useRealTimers();
          }),
        ),
      );
    }),
  );
});

describe("mobile hub failover through the real registry", () => {
  it.effect("a hub offline past the grace hands Socket #1 to one standby within the socket cap", () =>
    Effect.gen(function* () {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      const governor = createMobileSocketGovernor();
      const harness = yield* makeHarness({ targets: FIVE, failingNodeIds: ["node-1"], governor });
      const demand = createMobileOneHopDemand({ readConfiguredHome: () => env(1) });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor }));
        demand.setHome(env(1));
        let maxSockets = 0;
        let maxDesired = 0;
        let promotedAtMs: number | null = null;
        for (let second = 1; second <= 30; second += 1) {
          yield* TestClock.adjust("1 second");
          maxSockets = Math.max(maxSockets, governor.getActiveSocketCount());
          maxDesired = Math.max(maxDesired, (yield* desiredIds(registry, FIVE_IDS)).length);
          if (promotedAtMs === null && (yield* Ref.get(harness.dialed)).includes("node-2")) {
            promotedAtMs = second * 1_000;
          }
        }
        // Not before the grace ran out, and soon after it.
        expect(promotedAtMs).not.toBeNull();
        expect(promotedAtMs!).toBeGreaterThanOrEqual(HUB_FAILOVER_GRACE_MS);
        expect(promotedAtMs!).toBeLessThanOrEqual(HUB_FAILOVER_GRACE_MS + 2_000);
        yield* awaitPhase(registry, env(2), (state) => state.phase === "connected");
        expect(demand.hubFailover()).toMatchObject({
          preferredHubId: env(1),
          activeHubId: env(2),
          failedOver: true,
          failoverReason: "preferred-unreachable",
        });
        // Mac Studio now holds the hub slot; nobody else was woken and the cap held throughout.
        expect(governor.getSnapshot().homeNodeId).toBe("node-2");
        expect(governor.getSnapshot().homeSocket?.nodeId).toBe("node-2");
        expect((yield* Ref.get(harness.dialed)).filter((node) => node !== "node-1")).toEqual([
          "node-2",
        ]);
        expect(maxSockets).toBeLessThanOrEqual(MAX_ACTIVE_MOBILE_SOCKETS);
        expect(maxDesired).toBeLessThanOrEqual(MAX_ACTIVE_MOBILE_SOCKETS);
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(2)]);
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(
          Effect.sync(() => {
            governor.dispose();
            vi.useRealTimers();
          }),
        ),
      );
    }),
  );

  it.effect("a connected, settled hub that goes offline fails over with no other event (review P1)", () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness({ targets: FIVE });
      const demand = createMobileOneHopDemand({ readConfiguredHome: () => env(1) });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand));
        demand.setHome(env(1));
        yield* awaitPhase(registry, env(1), (state) => state.phase === "connected");
        // Settled on the healthy hub: nothing pending.
        yield* TestClock.adjust("2 minutes");
        expect(demand.nextDeadlineMs(yield* Clock.currentTimeMillis)).toBeNull();
        harness.drop("node-1");
        for (let second = 0; second < HUB_FAILOVER_GRACE_MS / 1_000 + 5; second += 1) {
          yield* TestClock.adjust("1 second");
        }
        yield* awaitPhase(registry, env(2), (state) => state.phase === "connected");
        expect(demand.hubFailover()).toMatchObject({ activeHubId: env(2), failedOver: true });
      }).pipe(Effect.provide(harness.registryLayer), Effect.scoped);
    }),
  );

  it.effect("the phone fails back to its preferred hub through one probe once it stays healthy", () =>
    Effect.gen(function* () {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      const governor = createMobileSocketGovernor();
      const harness = yield* makeHarness({ targets: FIVE, failingNodeIds: ["node-1"], governor });
      const demand = createMobileOneHopDemand({ readConfiguredHome: () => env(1) });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor }));
        demand.setHome(env(1));
        yield* TestClock.adjust(`${HUB_FAILOVER_GRACE_MS + 2_000} millis`);
        yield* awaitPhase(registry, env(2), (state) => state.phase === "connected");
        expect(demand.hubFailover().activeHubId).toBe(env(2));

        // The MacBook Pro wakes up. Nothing dials it until the probe is due.
        harness.failing.delete("node-1");
        const node1Dials = () =>
          Ref.get(harness.dialed).pipe(
            Effect.map((dialed) => dialed.filter((node) => node === "node-1").length),
          );
        const dialsBeforeProbe = yield* node1Dials();
        yield* TestClock.adjust(`${HUB_FAILBACK_PROBE_BASE_MS - 5_000} millis`);
        expect(yield* node1Dials()).toBe(dialsBeforeProbe);

        let maxDesired = 0;
        for (let second = 0; second < 40; second += 1) {
          yield* TestClock.adjust("1 second");
          vi.advanceTimersByTime(1_000);
          maxDesired = Math.max(maxDesired, (yield* desiredIds(registry, FIVE_IDS)).length);
        }
        // Probe, a stable cool-down, then back on the preferred hub alone.
        yield* awaitPhase(registry, env(1), (state) => state.phase === "connected");
        expect(demand.hubFailover()).toMatchObject({
          activeHubId: env(1),
          failedOver: false,
          failbackProbeId: null,
        });
        expect(HUB_FAILBACK_STABLE_MS).toBe(15_000);
        expect(maxDesired).toBeLessThanOrEqual(MAX_ACTIVE_MOBILE_SOCKETS);
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);
        expect(governor.getSnapshot().homeNodeId).toBe("node-1");
        expect(governor.getActiveSocketCount()).toBeLessThanOrEqual(MAX_ACTIVE_MOBILE_SOCKETS);
        expect((yield* Ref.get(harness.dialed)).filter((node) => node !== "node-1")).toEqual([
          "node-2",
        ]);
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(
          Effect.sync(() => {
            governor.dispose();
            vi.useRealTimers();
          }),
        ),
      );
    }),
  );

  it.effect("late shell hydration setHome does not publish activeHubId: null or falsely fail over an already-connected hub (P1-10)", () =>
    Effect.gen(function* () {
      const governor = createMobileSocketGovernor();
      const harness = yield* makeHarness({ targets: FIVE, governor });
      const demand = createMobileOneHopDemand({ readConfiguredHome: () => env(1) });
      const observedActiveHubIds: Array<EnvironmentId | null> = [];
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor }));
        yield* awaitPhase(registry, env(1), (state) => state.phase === "connected");
        // Hub is already connected and watched before shell hydrates setHome.
        yield* TestClock.adjust("2 seconds");
        const unsubscribe = demand.subscribe(() => {
          observedActiveHubIds.push(demand.hubFailover().activeHubId);
        });
        demand.setHome(env(1));
        unsubscribe();
        expect(observedActiveHubIds).not.toContain(null);
        expect(demand.hubFailover().activeHubId).toBe(env(1));

        // Past the 10s failover grace, the already-connected hub must stay active with no failover.
        yield* TestClock.adjust("30 seconds");
        expect(demand.hubFailover()).toMatchObject({
          preferredHubId: env(1),
          activeHubId: env(1),
          failedOver: false,
        });
        expect(yield* desiredIds(registry, FIVE_IDS)).toEqual([env(1)]);
        expect(yield* Ref.get(harness.dialed)).toEqual(["node-1"]);
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(Effect.sync(() => governor.dispose())),
      );
    }),
  );

  it.effect("stale governor focusedMachine does not sabotage a 15s failback probe via switch-grace (P1-11)", () =>
    Effect.gen(function* () {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      let governorNowMs = 0;
      const advanceGovernor = (ms: number) => {
        governorNowMs += ms;
        vi.advanceTimersByTime(ms);
      };
      const evictions: Array<{ readonly nodeId: string; readonly reason: string }> = [];
      const demand = createMobileOneHopDemand({
        ...manualTimers().options,
        readConfiguredHome: () => env(1),
        explicitPeersOnly: true,
      });
      const state: MobileDemandState = {
        homeEnvironmentId: null,
        focusedEnvironmentId: null,
        focusedNodeId: null,
      };
      const governor = createMobileSocketGovernor({
        now: () => governorNowMs,
        onSocketEvicted: (info) => {
          evictions.push({ nodeId: info.nodeId, reason: info.reason });
          releaseEvictedPeer(info, state, demand);
        },
      });
      const harness = yield* makeHarness({ targets: FIVE, failingNodeIds: ["node-1"], governor });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* Effect.forkScoped(runMobileOneHopDemand(demand, { governor, state }));
        demand.setHome(env(1));
        yield* TestClock.adjust(`${HUB_FAILOVER_GRACE_MS + 2_000} millis`);
        yield* awaitPhase(registry, env(2), (current) => current.phase === "connected");
        expect(demand.hubFailover().activeHubId).toBe(env(2));

        // Focus another machine, then let idle eviction close directSlot for node-3.
        governor.focusMachine({ nodeId: "node-3", name: "Machine 3" });
        demand.requestPeer({ environmentId: env(3), nodeId: null });
        yield* awaitPhase(registry, env(3), (current) => current.phase === "connected");
        advanceGovernor(60_000);
        yield* TestClock.adjust("1 second");
        expect(demand.activePeer()).toBeNull();
        // Also simulate stale focus on the standby hub itself (not held in directSlot).
        governor.focusMachine({ nodeId: "node-2", name: "Machine 2" });

        // Preferred hub wakes up; advance up to just before the probe is due, then tick
        // governor timers and TestClock in lockstep so a 15s switch-grace armed at t_dial
        // deterministically kills the probe before HUB_FAILBACK_STABLE_MS (15s after t_conn).
        harness.failing.delete("node-1");
        yield* TestClock.adjust(`${HUB_FAILBACK_PROBE_BASE_MS - 5_000} millis`);
        for (let second = 0; second < 30; second += 1) {
          advanceGovernor(1_000);
          yield* TestClock.adjust("1 second");
        }
        expect(evictions.filter((e) => e.nodeId === "node-1" && e.reason === "switch-grace")).toEqual([]);
        expect(demand.hubFailover()).toMatchObject({
          activeHubId: env(1),
          failedOver: false,
          failbackProbeId: null,
        });
      }).pipe(
        Effect.provide(harness.registryLayer),
        Effect.scoped,
        Effect.ensuring(
          Effect.sync(() => {
            governor.dispose();
            vi.useRealTimers();
          }),
        ),
      );
    }),
  );
});

