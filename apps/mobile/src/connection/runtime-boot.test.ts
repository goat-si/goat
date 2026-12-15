import { describe, expect, it } from "@effect/vitest";
import {
  Connectivity,
  EnvironmentRegistry,
  type NetworkStatus,
} from "@goat2/client-runtime/connection";
import { type ClientActivityReportInput, EnvironmentId } from "@goat2/contracts";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Queue from "effect/Queue";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { vi } from "vite-plus/test";

const reporterProbes = vi.hoisted(() => ({
  appStateListeners: new Set<(next: string) => void>(),
  quiesceListeners: new Set<() => void>(),
  lowPowerListeners: new Set<() => void>(),
  reports: [] as Array<ClientActivityReportInput>,
}));

vi.mock("react-native", () => ({
  AppState: {
    currentState: "active",
    addEventListener: (_event: string, listener: (next: string) => void) => {
      reporterProbes.appStateListeners.add(listener);
      return {
        remove: () => {
          reporterProbes.appStateListeners.delete(listener);
        },
      };
    },
  },
}));

vi.mock("@goat2/client-runtime/rpc", async (importOriginal) => {
  const { void: sent } = await import("effect/Effect");
  return {
    ...(await importOriginal<typeof import("@goat2/client-runtime/rpc")>()),
    request: (_method: string, input: ClientActivityReportInput) => {
      reporterProbes.reports.push(input);
      return sent;
    },
  };
});

vi.mock("./background-ergonomics", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./background-ergonomics")>();
  return {
    ...actual,
    subscribeNativeBackgroundQuiesce: (listener: () => void) => {
      reporterProbes.quiesceListeners.add(listener);
      return () => {
        reporterProbes.quiesceListeners.delete(listener);
      };
    },
    subscribeLowPowerMode: (listener: () => void) => {
      reporterProbes.lowPowerListeners.add(listener);
      return () => {
        reporterProbes.lowPowerListeners.delete(listener);
      };
    },
  };
});

vi.mock("expo-secure-store", () => ({
  deleteItemAsync: vi.fn(),
  getItemAsync: vi.fn(),
  setItemAsync: vi.fn(),
}));

import * as MobileStorage from "../persistence/mobile-storage";
import * as BackgroundActivity from "./background-activity";
import { forkLayerInScope, withBootConnectivityCoalescing } from "./runtime-boot";

class CapturedConnectivity extends Context.Service<
  CapturedConnectivity,
  Connectivity.Connectivity["Service"]
>()("@goat/mobile/test/CapturedConnectivity") {}

function makeControllableConnectivity(initial: NetworkStatus) {
  return Effect.gen(function* () {
    let current = initial;
    let statusCalls = 0;
    let changeSubscribers = 0;
    const changesQueue = yield* Queue.unbounded<NetworkStatus>();
    const changes = Stream.unwrap(
      Effect.sync(() => {
        changeSubscribers += 1;
        return Stream.fromQueue(changesQueue).pipe(
          Stream.ensuring(
            Effect.sync(() => {
              changeSubscribers -= 1;
            }),
          ),
        );
      }),
    );
    const service = Connectivity.Connectivity.of({
      status: Effect.sync(() => {
        statusCalls += 1;
        return current;
      }),
      changes,
    });
    const set = (next: NetworkStatus, emit = true) =>
      Effect.gen(function* () {
        current = next;
        if (emit) yield* Queue.offer(changesQueue, next);
      });
    return {
      service,
      set,
      statusCalls: () => statusCalls,
      changeSubscribers: () => changeSubscribers,
    };
  });
}

describe("withBootConnectivityCoalescing", () => {
  it.effect("coalesces duplicate boot reads and stops immediately after boot finishes (zero cross-wake TTL)", () =>
    Effect.gen(function* () {
      const ctrl = yield* makeControllableConnectivity("online");
      const bootReads: Array<NetworkStatus> = [];

      const inner = Layer.effect(
        CapturedConnectivity,
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          // Registry initial read, then Supervisor initial read during boot:
          bootReads.push(yield* connectivity.status);
          bootReads.push(yield* connectivity.status);
          return connectivity;
        }),
      );

      // Wrapping must not eagerly subscribe to connectivity.changes.
      const wrapped = withBootConnectivityCoalescing(inner).pipe(
        Layer.provide(Layer.succeed(Connectivity.Connectivity, ctrl.service)),
      );
      expect(ctrl.changeSubscribers()).toBe(0);

      const ctx = yield* Layer.build(wrapped);
      expect(bootReads).toEqual(["online", "online"]);
      expect(ctrl.statusCalls()).toBe(1);
      expect(ctrl.changeSubscribers()).toBe(0);

      // Immediately after boot completes (0ms later, zero TTL), every read goes live:
      const captured = Context.get(ctx, CapturedConnectivity);
      yield* ctrl.set("offline", false);
      expect(yield* captured.status).toBe("offline");
      expect(ctrl.statusCalls()).toBe(2);

      yield* ctrl.set("online", false);
      expect(yield* captured.status).toBe("online");
      expect(ctrl.statusCalls()).toBe(3);
    }),
  );

  it.effect("preserves initial offline status and invalidates immediately if connectivity changes mid-boot", () =>
    Effect.gen(function* () {
      const ctrl = yield* makeControllableConnectivity("offline");
      const bootReads: Array<NetworkStatus> = [];

      const inner = Layer.effectDiscard(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          bootReads.push(yield* connectivity.status);
          // Second read while still offline coalesces to "offline":
          bootReads.push(yield* connectivity.status);
          // Attach changes watcher (as EnvironmentRegistry does) and flip offline -> online mid-boot:
          const sawChange = yield* Deferred.make<void>();
          yield* connectivity.changes.pipe(
            Stream.runForEach(() => Deferred.succeed(sawChange, undefined).pipe(Effect.asVoid)),
            Effect.forkScoped,
          );
          yield* Effect.yieldNow;
          yield* ctrl.set("online", true);
          yield* Deferred.await(sawChange);
          // Next boot read MUST NOT replay stale "offline":
          bootReads.push(yield* connectivity.status);
        }),
      );

      yield* Layer.build(
        withBootConnectivityCoalescing(inner).pipe(
          Layer.provide(Layer.succeed(Connectivity.Connectivity, ctrl.service)),
        ),
      );
      expect(bootReads).toEqual(["offline", "offline", "online"]);
      expect(ctrl.statusCalls()).toBe(2);
    }),
  );

  it.effect("invalidates cached online status immediately when going offline mid-boot", () =>
    Effect.gen(function* () {
      const ctrl = yield* makeControllableConnectivity("online");
      const bootReads: Array<NetworkStatus> = [];

      const inner = Layer.effectDiscard(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          bootReads.push(yield* connectivity.status);
          const sawOffline = yield* Deferred.make<void>();
          yield* connectivity.changes.pipe(
            Stream.runForEach(() => Deferred.succeed(sawOffline, undefined).pipe(Effect.asVoid)),
            Effect.forkScoped,
          );
          yield* Effect.yieldNow;
          yield* ctrl.set("offline", true);
          yield* Deferred.await(sawOffline);
          bootReads.push(yield* connectivity.status);
        }),
      );

      yield* Layer.build(
        withBootConnectivityCoalescing(inner).pipe(
          Layer.provide(Layer.succeed(Connectivity.Connectivity, ctrl.service)),
        ),
      );
      expect(bootReads).toEqual(["online", "offline"]);
      expect(ctrl.statusCalls()).toBe(2);
    }),
  );

  it.effect("does not cache an in-flight status read overtaken by a connectivity change", () =>
    Effect.gen(function* () {
      let current: NetworkStatus = "online";
      let statusCalls = 0;
      const firstStarted = yield* Deferred.make<void>();
      const releaseFirst = yield* Deferred.make<NetworkStatus>();
      const changesQueue = yield* Queue.unbounded<NetworkStatus>();

      const service = Connectivity.Connectivity.of({
        status: Effect.gen(function* () {
          statusCalls += 1;
          if (statusCalls === 1) {
            yield* Deferred.succeed(firstStarted, undefined);
            return yield* Deferred.await(releaseFirst);
          }
          return current;
        }),
        changes: Stream.fromQueue(changesQueue),
      });

      const bootReads: Array<NetworkStatus> = [];
      const inner = Layer.effectDiscard(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          const sawOffline = yield* Deferred.make<void>();
          yield* connectivity.changes.pipe(
            Stream.runForEach(() => Deferred.succeed(sawOffline, undefined).pipe(Effect.asVoid)),
            Effect.forkScoped,
          );
          yield* Effect.yieldNow;

          const firstFiber = yield* Effect.forkScoped(connectivity.status);
          yield* Deferred.await(firstStarted);

          // Network goes offline while 1st status read is still in-flight:
          current = "offline";
          yield* Queue.offer(changesQueue, "offline");
          yield* Deferred.await(sawOffline);

          // Now the stale 1st call returns "online"; it must NOT be cached.
          yield* Deferred.succeed(releaseFirst, "online");
          bootReads.push(yield* Fiber.join(firstFiber));
          // 2nd boot read must read live "offline".
          bootReads.push(yield* connectivity.status);
        }),
      );

      yield* Layer.build(
        withBootConnectivityCoalescing(inner).pipe(
          Layer.provide(Layer.succeed(Connectivity.Connectivity, service)),
        ),
      );
      expect(bootReads).toEqual(["online", "offline"]);
      expect(statusCalls).toBe(2);
    }),
  );

  it.effect("never caches 'unknown' status and isolates state across repeated builds", () =>
    Effect.gen(function* () {
      const ctrl = yield* makeControllableConnectivity("unknown");
      const reads: Array<NetworkStatus> = [];
      const inner = Layer.effectDiscard(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          reads.push(yield* connectivity.status);
          yield* ctrl.set("online", false);
          reads.push(yield* connectivity.status);
          reads.push(yield* connectivity.status);
        }),
      );
      const wrapped = withBootConnectivityCoalescing(inner).pipe(
        Layer.provide(Layer.succeed(Connectivity.Connectivity, ctrl.service)),
      );

      yield* Layer.build(wrapped);
      expect(reads).toEqual(["unknown", "online", "online"]);
      expect(ctrl.statusCalls()).toBe(2);

      // Rebuilding the same layer starts a fresh boot cycle (HMR/test safety):
      // 1st read sees "offline" and caches it for the fresh boot (1 IPC, not 3).
      yield* ctrl.set("offline", false);
      yield* Layer.build(wrapped);
      expect(reads).toEqual(["unknown", "online", "online", "offline", "offline", "offline"]);
      expect(ctrl.statusCalls()).toBe(3);
    }),
  );

  it.effect("disables coalescing via scope finalizer if the wrapped layer fails mid-build", () =>
    Effect.gen(function* () {
      const ctrl = yield* makeControllableConnectivity("online");
      let captured: Connectivity.Connectivity["Service"] | undefined;
      const failingInner = Layer.effectDiscard(
        Effect.gen(function* () {
          const connectivity = yield* Connectivity.Connectivity;
          captured = connectivity;
          expect(yield* connectivity.status).toBe("online");
          return yield* Effect.fail("boot-failed");
        }),
      );

      const exit = yield* Layer.build(
        withBootConnectivityCoalescing(failingInner).pipe(
          Layer.provide(Layer.succeed(Connectivity.Connectivity, ctrl.service)),
        ),
      ).pipe(Effect.exit);
      expect(Exit.isFailure(exit)).toBe(true);
      expect(ctrl.statusCalls()).toBe(1);
      expect(captured).toBeDefined();

      // Finalizer must have disabled boot coalescing so subsequent reads go live immediately.
      yield* ctrl.set("offline", false);
      expect(yield* captured!.status).toBe("offline");
      expect(ctrl.statusCalls()).toBe(2);
    }),
  );
});

describe("forkLayerInScope", () => {
  function resetReporterProbes() {
    reporterProbes.appStateListeners.clear();
    reporterProbes.quiesceListeners.clear();
    reporterProbes.lowPowerListeners.clear();
    reporterProbes.reports.length = 0;
  }

  function makeFakeRegistry(envId: EnvironmentId) {
    return Effect.gen(function* () {
      const entries = yield* SubscriptionRef.make(
        new Map([[envId, { enabled: true } as never]]),
      );
      return EnvironmentRegistry.EnvironmentRegistry.of({
        entries,
        networkStatus: yield* SubscriptionRef.make<NetworkStatus>("online"),
        run: (_id: EnvironmentId, effect: Effect.Effect<unknown, unknown, unknown>) => effect as never,
      } as never);
    });
  }

  it.effect("cleans up all BackgroundActivity listeners and stream fibers on Scope.close (after completion)", () =>
    Effect.gen(function* () {
      resetReporterProbes();
      const envId = EnvironmentId.make("env-scope-after");
      const registry = yield* makeFakeRegistry(envId);
      const deviceIdGate = yield* Deferred.make<string>();
      const readDeviceId = vi.fn(() => Deferred.await(deviceIdGate));
      const storage = MobileStorage.MobileStorage.of({
        loadOrCreateAgentAwarenessDeviceId: Effect.suspend(readDeviceId),
      } as never);

      const scope = yield* Scope.make();
      // Layer.buildWithScope returns immediately while deviceIdGate is unresolved:
      yield* Layer.buildWithScope(
        forkLayerInScope(BackgroundActivity.layerReporter).pipe(
          Layer.provide(
            Layer.merge(
              Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registry),
              Layer.succeed(MobileStorage.MobileStorage, storage),
            ),
          ),
        ),
        scope,
      );
      yield* TestClock.adjust("0 millis");
      yield* TestClock.adjust("249 millis");
      expect(readDeviceId).not.toHaveBeenCalled();
      expect(reporterProbes.appStateListeners.size).toBe(1);
      expect(reporterProbes.quiesceListeners.size).toBe(1);
      expect(reporterProbes.lowPowerListeners.size).toBe(1);

      yield* TestClock.adjust("1 millis");
      expect(readDeviceId).toHaveBeenCalledTimes(1);
      expect(reporterProbes.reports).toHaveLength(0);
      yield* Deferred.succeed(deviceIdGate, "dev-after");
      yield* TestClock.adjust("300 millis");
      expect(reporterProbes.reports).toHaveLength(1);
      expect(reporterProbes.reports[0]?.clientId).toBe("mobile-dev-after");

      // Closing scope MUST remove every listener and interrupt the debounce stream fiber:
      yield* Scope.close(scope, Exit.void);
      expect(reporterProbes.appStateListeners.size).toBe(0);
      expect(reporterProbes.quiesceListeners.size).toBe(0);
      expect(reporterProbes.lowPowerListeners.size).toBe(0);
    }),
  );

  it.effect("interrupts pending BackgroundActivity device ID read on early Scope.close with zero listener leak", () =>
    Effect.gen(function* () {
      resetReporterProbes();
      const envId = EnvironmentId.make("env-scope-early");
      const registry = yield* makeFakeRegistry(envId);
      const deviceIdGate = yield* Deferred.make<string>();
      const interrupted = vi.fn();
      const storage = MobileStorage.MobileStorage.of({
        loadOrCreateAgentAwarenessDeviceId: Deferred.await(deviceIdGate).pipe(
          Effect.onInterrupt(() => Effect.sync(interrupted)),
        ),
      } as never);

      const scope = yield* Scope.make();
      yield* Layer.buildWithScope(
        forkLayerInScope(BackgroundActivity.layerReporter).pipe(
          Layer.provide(
            Layer.merge(
              Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registry),
              Layer.succeed(MobileStorage.MobileStorage, storage),
            ),
          ),
        ),
        scope,
      );
      yield* TestClock.adjust("0 millis");
      yield* TestClock.adjust("300 millis");
      expect(reporterProbes.appStateListeners.size).toBe(1);
      // Close scope BEFORE Keychain read resolves:
      yield* Scope.close(scope, Exit.void);
      expect(interrupted).toHaveBeenCalledTimes(1);
      // Resolving afterward must NOT attach any listeners or emit any reports:
      yield* Deferred.succeed(deviceIdGate, "dev-late");
      yield* Effect.yieldNow;
      yield* TestClock.adjust("500 millis");
      expect(reporterProbes.appStateListeners.size).toBe(0);
      expect(reporterProbes.quiesceListeners.size).toBe(0);
      expect(reporterProbes.lowPowerListeners.size).toBe(0);
      expect(reporterProbes.reports).toHaveLength(0);
    }),
  );

  it.effect("logs unexpected failure or defect instead of failing silently, and does not log clean scope interruption", () =>
    Effect.gen(function* () {
      const logged: Array<{ readonly level: string; readonly message: unknown }> = [];
      const captureLogger = Logger.make(({ logLevel, message }) => {
        logged.push({ level: String(logLevel), message });
      });

      const runWithCapture = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
        effect.pipe(Effect.provide(Logger.layer([captureLogger])));

      // 1. Typed failure is logged as a warning:
      const failedGate = yield* Deferred.make<void>();
      const failingLayer = Layer.effectDiscard(
        Deferred.succeed(failedGate, undefined).pipe(Effect.andThen(Effect.fail("boom-typed"))),
      );
      const scope1 = yield* Scope.make();
      yield* runWithCapture(
        Layer.buildWithScope(forkLayerInScope(failingLayer, "typed-failure-label"), scope1),
      );
      yield* Deferred.await(failedGate);
      yield* Effect.yieldNow;
      yield* Effect.yieldNow;
      yield* Scope.close(scope1, Exit.void);
      expect(logged.some((entry) => JSON.stringify(entry.message).includes("typed-failure-label"))).toBe(
        true,
      );

      // 2. Unexpected defect is logged as a warning:
      logged.length = 0;
      const defectGate = yield* Deferred.make<void>();
      const defectLayer = Layer.effectDiscard(
        Deferred.succeed(defectGate, undefined).pipe(
          Effect.andThen(Effect.die(new Error("boom-defect"))),
        ),
      );
      const scope2 = yield* Scope.make();
      yield* runWithCapture(
        Layer.buildWithScope(forkLayerInScope(defectLayer, "defect-failure-label"), scope2),
      );
      yield* Deferred.await(defectGate);
      yield* Effect.yieldNow;
      yield* Effect.yieldNow;
      yield* Scope.close(scope2, Exit.void);
      expect(logged.some((entry) => JSON.stringify(entry.message).includes("defect-failure-label"))).toBe(
        true,
      );

      // 3. Clean scope interruption logs ZERO warnings:
      logged.length = 0;
      const waitForever = Layer.effectDiscard(Effect.never);
      const scope3 = yield* Scope.make();
      yield* runWithCapture(
        Layer.buildWithScope(forkLayerInScope(waitForever, "interrupted-label"), scope3),
      );
      yield* Effect.yieldNow;
      yield* Scope.close(scope3, Exit.void);
      yield* Effect.yieldNow;
      expect(logged).toEqual([]);
    }),
  );
});
