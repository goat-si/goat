import { EnvironmentRegistry, type NetworkStatus } from "@goat2/client-runtime/connection";
import { type ClientActivityReportInput, EnvironmentId, WS_METHODS } from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { vi } from "vite-plus/test";

const appState = vi.hoisted(() => {
  const state: { current: string; listener: ((next: string) => void) | undefined } = {
    current: "active",
    listener: undefined,
  };
  return state;
});

vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return appState.current;
    },
    addEventListener: (_event: string, listener: (next: string) => void) => {
      appState.listener = listener;
      return { remove: () => (appState.listener = undefined) };
    },
  },
}));

const reports = vi.hoisted((): Array<ClientActivityReportInput> => []);

vi.mock("@goat2/client-runtime/rpc", async (importOriginal) => {
  const { void: sent } = await import("effect/Effect");
  return {
    ...(await importOriginal<typeof import("@goat2/client-runtime/rpc")>()),
    request: (_method: string, input: ClientActivityReportInput) => {
      reports.push(input);
      return sent;
    },
  };
});

vi.mock("expo-secure-store", () => ({
  deleteItemAsync: vi.fn(),
  getItemAsync: vi.fn(),
  setItemAsync: vi.fn(),
}));

import * as MobileSecureStorage from "../persistence/mobile-secure-storage";
import * as MobileStorage from "../persistence/mobile-storage";
import {
  layerReporter,
  type PresenceCandidateEntry,
  selectPrimaryPresenceEnvironmentId,
  supportsClientActivityReport,
} from "./background-activity";
import { mobileSocketGovernor } from "./governor-instance";
import {
  onRetainedMobileBackgroundScopesChange,
  observeMobileBackgroundActivitySubscription,
  retainedMobileBackgroundScopes,
} from "./background-activity-scopes";

function setup() {
  appState.current = "active";
  appState.listener = undefined;
  reports.length = 0;
}

function changeAppState(next: string) {
  appState.current = next;
  appState.listener?.(next);
}

const primary = EnvironmentId.make("primary");
const secondary = EnvironmentId.make("secondary");
const supported = { enabled: true, target: { _tag: "PrimaryConnectionTarget" } };
const pen = { enabled: true, target: { _tag: "Goat2PenConnectionTarget" } };

function startReporter(
  initial: ReadonlyMap<EnvironmentId, PresenceCandidateEntry>,
  deviceId: Effect.Effect<string, MobileSecureStorage.MobileSecureStorageError> = Effect.succeed("device"),
  network: NetworkStatus = "online",
) {
  return Effect.gen(function* () {
    const entries = yield* SubscriptionRef.make(initial);
    const networkStatus = yield* SubscriptionRef.make(network);
    const calledEnvs: Array<EnvironmentId> = [];
    const registry = EnvironmentRegistry.EnvironmentRegistry.of({
      entries,
      networkStatus,
      run: (envId: EnvironmentId, effect: Effect.Effect<void>) => {
        calledEnvs.push(envId);
        return effect;
      },
    } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]);
    const readDeviceId = vi.fn(() => deviceId);
    const secureStorage = MobileSecureStorage.MobileSecureStorage.of({
      getItem: () => Effect.suspend(readDeviceId),
      setItem: () => Effect.void,
      removeItem: () => Effect.void,
    });

    // Build independently so an eager, blocked read fails the listener assertion immediately.
    yield* Layer.build(
      layerReporter.pipe(
        Layer.provide(MobileStorage.layer),
        Layer.provide(Layer.succeed(MobileSecureStorage.MobileSecureStorage, secureStorage)),
        Layer.provide(Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registry)),
      ),
    ).pipe(Effect.forkScoped({ startImmediately: true }));
    yield* TestClock.adjust("0 millis");
    expect(appState.listener).toBeDefined();
    return { entries, networkStatus, calledEnvs, readDeviceId };
  });
}

describe("mobile background activity", () => {
  it.effect("retains VCS demand only while the mobile subscription is active", () =>
    Effect.gen(function* () {
      const environmentId = EnvironmentId.make("mobile-environment");
      const releasePassive = yield* observeMobileBackgroundActivitySubscription({
        environmentId,
        method: WS_METHODS.subscribeVcsStatus,
        input: { cwd: "/workspace", includeRemote: false },
      });
      expect(retainedMobileBackgroundScopes(environmentId)).toEqual([]);
      const release = yield* observeMobileBackgroundActivitySubscription({
        environmentId,
        method: WS_METHODS.subscribeVcsStatus,
        input: { cwd: "/workspace" },
      });

      expect(retainedMobileBackgroundScopes(environmentId)).toEqual([
        { type: "vcs-status", cwd: "/workspace" },
      ]);

      yield* releasePassive;
      expect(retainedMobileBackgroundScopes(environmentId)).toEqual([
        { type: "vcs-status", cwd: "/workspace" },
      ]);

      yield* release;
      expect(retainedMobileBackgroundScopes(environmentId)).toEqual([]);
    }),
  );

  it.effect("keeps delimiter-containing environment and scope values distinct", () =>
    Effect.gen(function* () {
      const firstEnvironmentId = EnvironmentId.make("a");
      const secondEnvironmentId = EnvironmentId.make("a:vcs-status:b");
      const releaseFirst = yield* observeMobileBackgroundActivitySubscription({
        environmentId: firstEnvironmentId,
        method: WS_METHODS.subscribeVcsStatus,
        input: { cwd: "b:vcs-status:c" },
      });
      const releaseSecond = yield* observeMobileBackgroundActivitySubscription({
        environmentId: secondEnvironmentId,
        method: WS_METHODS.subscribeVcsStatus,
        input: { cwd: "c" },
      });

      expect(retainedMobileBackgroundScopes(firstEnvironmentId)).toEqual([
        { type: "vcs-status", cwd: "b:vcs-status:c" },
      ]);
      expect(retainedMobileBackgroundScopes(secondEnvironmentId)).toEqual([
        { type: "vcs-status", cwd: "c" },
      ]);

      yield* Effect.all([releaseFirst, releaseSecond]);
    }),
  );

  it.effect("returns a release handle when a retained-scope listener throws", () =>
    Effect.gen(function* () {
      const environmentId = EnvironmentId.make("throwing-listener-environment");
      const removeListener = onRetainedMobileBackgroundScopesChange(() => {
        throw new Error("listener failed");
      });

      const release = yield* observeMobileBackgroundActivitySubscription({
        environmentId,
        method: WS_METHODS.subscribeVcsStatus,
        input: { cwd: "/workspace" },
      });
      expect(retainedMobileBackgroundScopes(environmentId)).toEqual([
        { type: "vcs-status", cwd: "/workspace" },
      ]);

      yield* release;
      expect(retainedMobileBackgroundScopes(environmentId)).toEqual([]);
      removeListener();
    }),
  );

  it.effect("emits presence once per AppState transition over Socket #1 only, with zero 25s polling across 30 environments", () =>
    Effect.gen(function* () {
      setup();
      const thirtyEntries = new Map(
        Array.from({ length: 30 }, (_, idx) => [
          EnvironmentId.make(`environment-reporter-${idx + 1}`),
          { enabled: true },
        ]),
      );
      const { calledEnvs, readDeviceId } = yield* startReporter(thirtyEntries);
      expect(readDeviceId).not.toHaveBeenCalled();
      // Startup sends exactly 1 foreground report over Socket #1 (NOT 30).
      yield* TestClock.adjust("1 second");
      expect(calledEnvs).toEqual([EnvironmentId.make("environment-reporter-1")]);
      expect(reports).toHaveLength(1);
      expect(reports.at(-1)).toMatchObject({
        environmentId: "environment-reporter-1",
        appState: "active",
        visible: true,
        focused: true,
      });

      // Staying foregrounded for 2 minutes fires ZERO periodic 25s reports.
      yield* TestClock.adjust("120 seconds");
      expect(calledEnvs).toHaveLength(1);
      expect(reports).toHaveLength(1);

      // active -> inactive stays foreground -> ZERO extra reports.
      changeAppState("inactive");
      yield* TestClock.adjust("30 seconds");
      expect(calledEnvs).toHaveLength(1);

      // Foreground -> background sends 1 away report over Socket #1.
      changeAppState("background");
      yield* TestClock.adjust("1 second");
      expect(calledEnvs).toHaveLength(2);
      expect(reports.at(-1)).toMatchObject({
        environmentId: "environment-reporter-1",
        appState: "background",
        visible: false,
        focused: false,
      });

      // Staying backgrounded for 2 minutes fires ZERO reports.
      yield* TestClock.adjust("120 seconds");
      expect(calledEnvs).toHaveLength(2);

      // Background -> active sends 1 foreground report over Socket #1.
      changeAppState("active");
      yield* TestClock.adjust("1 second");
      expect(calledEnvs).toHaveLength(3);
      expect(readDeviceId).toHaveBeenCalledTimes(1);
      expect(reports.at(-1)).toMatchObject({
        environmentId: "environment-reporter-1",
        appState: "active",
        visible: true,
        focused: true,
      });
    }),
  );

  it.effect(
    "skips Goat2PenConnectionTarget entries cleanly with zero server.reportClientActivity calls",
    () =>
      Effect.gen(function* () {
        setup();
        const penEnv1 = EnvironmentId.make("pen-env-1");
        const penEnv2 = EnvironmentId.make("pen-env-2");
        const penOnlyEntries = new Map([
          [penEnv1, { enabled: true, target: { _tag: "Goat2PenConnectionTarget" } }],
          [penEnv2, { enabled: true, target: { _tag: "Goat2PenConnectionTarget" } }],
        ]);
        expect(supportsClientActivityReport(penOnlyEntries.get(penEnv1))).toBe(false);
        expect(selectPrimaryPresenceEnvironmentId(penOnlyEntries)).toBeNull();

        // Mixed map skips Pen entries and picks the first supported entry.
        const primaryEnv = EnvironmentId.make("primary-env-1");
        const mixedEntries = new Map([
          [penEnv1, { enabled: true, target: { _tag: "Goat2PenConnectionTarget" } }],
          [primaryEnv, { enabled: true, target: { _tag: "PrimaryConnectionTarget" } }],
        ]);
        expect(selectPrimaryPresenceEnvironmentId(mixedEntries, penEnv1)).toBe(primaryEnv);

        const { calledEnvs, readDeviceId } = yield* startReporter(penOnlyEntries);
        yield* TestClock.adjust("1 second");
        changeAppState("background");
        yield* TestClock.adjust("1 second");
        changeAppState("active");
        yield* TestClock.adjust("1 second");

        expect(readDeviceId).not.toHaveBeenCalled();
        expect(calledEnvs).toEqual([]);
        expect(reports).toEqual([]);
      }),
  );

  it.effect("debounces the first supported target after empty boot and ignores canceled availability", () =>
    Effect.gen(function* () {
      setup();
      const { entries, readDeviceId, calledEnvs } = yield* startReporter(new Map());
      yield* TestClock.adjust("1 second");
      changeAppState("background");
      yield* SubscriptionRef.set(entries, new Map([[primary, supported]]));
      yield* TestClock.adjust("249 millis");
      yield* SubscriptionRef.set(entries, new Map([[primary, pen]]));
      yield* TestClock.adjust("1 second");
      expect(readDeviceId).not.toHaveBeenCalled();
      expect(calledEnvs).toEqual([]);

      yield* SubscriptionRef.set(entries, new Map([[primary, pen], [secondary, supported]]));
      yield* TestClock.adjust("249 millis");
      expect(readDeviceId).not.toHaveBeenCalled();
      yield* TestClock.adjust("1 millis");
      expect(readDeviceId).toHaveBeenCalledTimes(1);
      expect(calledEnvs).toEqual([secondary]);
      expect(reports[0]).toMatchObject({ appState: "background", visible: false, clientId: "mobile-device" });
    }),
  );

  it.effect("does not wake a disabled or unsupported target and cancels debounce on dispose", () =>
    Effect.gen(function* () {
      setup();
      const { readDeviceId, calledEnvs } = yield* Effect.scoped(
        Effect.gen(function* () {
          const reporter = yield* startReporter(new Map<EnvironmentId, PresenceCandidateEntry>([
            [primary, { ...supported, enabled: false }],
            [secondary, { ...supported, unsupportedReason: "unsupported" }],
          ]));
          yield* TestClock.adjust("1 second");
          yield* SubscriptionRef.set(reporter.entries, new Map([[primary, supported]]));
          yield* TestClock.adjust("249 millis");
          return reporter;
        }),
      );
      expect(appState.listener).toBeUndefined();
      yield* TestClock.adjust("1 second");
      expect(readDeviceId).not.toHaveBeenCalled();
      expect(calledEnvs).toEqual([]);
    }),
  );

  it.effect("keeps the debounce clock running while waiting for an ID across reconnect", () =>
    Effect.gen(function* () {
      setup();
      const gate = yield* Deferred.make<string>();
      const { networkStatus, calledEnvs, readDeviceId } = yield* startReporter(
        new Map([[primary, supported]]),
        Deferred.await(gate),
      );
      yield* TestClock.adjust("300 millis");
      expect(readDeviceId).toHaveBeenCalledTimes(1);
      yield* SubscriptionRef.set(networkStatus, "offline");
      yield* TestClock.adjust("1 second");
      changeAppState("background");
      yield* SubscriptionRef.set(networkStatus, "online");
      yield* TestClock.adjust("250 millis");
      expect(calledEnvs).toEqual([]);
      yield* Deferred.succeed(gate, "delayed");
      yield* TestClock.adjust("1 millis");
      expect(calledEnvs).toEqual([primary]);
      expect(reports[0]).toMatchObject({ appState: "background", visible: false });
      expect(readDeviceId).toHaveBeenCalledTimes(1);
    }),
  );

  it.effect("rechecks app state and primary after an ID wait and coalesces the replacement", () =>
    Effect.gen(function* () {
      setup();
      const gate = yield* Deferred.make<string>();
      const { entries, calledEnvs, readDeviceId } = yield* startReporter(
        new Map([[primary, supported]]),
        Deferred.await(gate),
      );
      yield* TestClock.adjust("300 millis");
      expect(readDeviceId).toHaveBeenCalledTimes(1);
      expect(calledEnvs).toEqual([]);
      changeAppState("background");
      yield* SubscriptionRef.set(entries, new Map([[secondary, supported]]));
      yield* Deferred.succeed(gate, "delayed");
      yield* TestClock.adjust("249 millis");
      expect(calledEnvs).toEqual([]);
      yield* TestClock.adjust("1 millis");
      expect(calledEnvs).toEqual([secondary]);
      expect(reports[0]).toMatchObject({ appState: "background", visible: false, clientId: "mobile-delayed" });
      expect(readDeviceId).toHaveBeenCalledTimes(1);
    }),
  );

  it.effect("drops the old foreground value when a background transition races the ID read", () =>
    Effect.gen(function* () {
      setup();
      const gate = yield* Deferred.make<string>();
      const { calledEnvs } = yield* startReporter(new Map([[primary, supported]]), Deferred.await(gate));
      yield* TestClock.adjust("300 millis");
      changeAppState("background");
      yield* Deferred.succeed(gate, "delayed");
      yield* TestClock.adjust("249 millis");
      expect(calledEnvs).toEqual([]);
      yield* TestClock.adjust("1 millis");
      expect(reports).toHaveLength(1);
      expect(reports[0]).toMatchObject({ appState: "background", visible: false });
    }),
  );

  it.effect("samples inactive during a pending foreground read without a second transition", () =>
    Effect.gen(function* () {
      setup();
      const gate = yield* Deferred.make<string>();
      yield* startReporter(new Map([[primary, supported]]), Deferred.await(gate));
      yield* TestClock.adjust("300 millis");
      changeAppState("inactive");
      yield* Deferred.succeed(gate, "delayed");
      yield* TestClock.adjust("1 second");
      expect(reports).toHaveLength(1);
      expect(reports[0]).toMatchObject({ appState: "inactive", visible: true });
    }),
  );

  it.effect("drops a pending report when the same target becomes Pen and reports on reactivation", () =>
    Effect.gen(function* () {
      setup();
      const gate = yield* Deferred.make<string>();
      const { entries, calledEnvs, readDeviceId } = yield* startReporter(
        new Map([[primary, supported]]),
        Deferred.await(gate),
      );
      yield* TestClock.adjust("300 millis");
      yield* SubscriptionRef.set(entries, new Map([[primary, pen]]));
      yield* Deferred.succeed(gate, "delayed");
      yield* TestClock.adjust("1 second");
      expect(calledEnvs).toEqual([]);
      expect(reports).toEqual([]);
      yield* SubscriptionRef.set(entries, new Map([[primary, supported]]));
      yield* TestClock.adjust("1 second");
      expect(calledEnvs).toEqual([primary]);
      expect(readDeviceId).toHaveBeenCalledTimes(1);
    }),
  );

  it.effect("waits offline and reuses the fallback ID on reconnect without duplicate reports", () =>
    Effect.gen(function* () {
      setup();
      const failure = new MobileSecureStorage.MobileSecureStorageError({
        operation: "read",
        key: "fixture",
        cause: new Error("unavailable"),
      });
      const { networkStatus, readDeviceId, calledEnvs } = yield* startReporter(
        new Map([[primary, supported]]),
        Effect.fail(failure),
        "offline",
      );
      yield* TestClock.adjust("1 second");
      expect(readDeviceId).not.toHaveBeenCalled();
      expect(calledEnvs).toEqual([]);
      yield* SubscriptionRef.set(networkStatus, "online");
      yield* TestClock.adjust("1 second");
      yield* SubscriptionRef.set(networkStatus, "online");
      yield* TestClock.adjust("1 second");
      expect(calledEnvs).toEqual([primary]);
      yield* SubscriptionRef.set(networkStatus, "offline");
      yield* TestClock.adjust("1 second");
      yield* SubscriptionRef.set(networkStatus, "online");
      yield* TestClock.adjust("1 second");
      expect(calledEnvs).toEqual([primary, primary]);
      expect(reports.map((report) => report.clientId)).toEqual([
        "ephemeral-mobile-client", "ephemeral-mobile-client",
      ]);
      expect(readDeviceId).toHaveBeenCalledTimes(1);
    }),
  );

  it.effect("wires native GoatBackgroundQuiesce events into mobileSocketGovernor.onBackgroundQuiesce", () =>
    Effect.gen(function* () {
      setup();
      const listeners = new Map<string, (event: unknown) => void>();
      const removed: Array<string> = [];
      vi.stubGlobal("expo", {
        modules: {
          GoatBackgroundQuiesce: {
            isLowPowerModeEnabled: () => false,
            addListener: (name: string, listener: (event: unknown) => void) => {
              listeners.set(name, listener);
              return {
                remove: () => {
                  removed.push(name);
                  listeners.delete(name);
                },
              };
            },
          },
        },
      });
      const spy = vi.spyOn(mobileSocketGovernor, "onBackgroundQuiesce").mockImplementation(() => {});

      try {
        yield* Effect.scoped(
          Effect.gen(function* () {
            const { readDeviceId } = yield* startReporter(new Map());
            expect(readDeviceId).not.toHaveBeenCalled();
            listeners.get("onBackgroundQuiesce")?.({ markMs: 10_000, lowPowerMode: false });
            listeners.get("onBackgroundQuiesce")?.({ markMs: 30_000, lowPowerMode: true });
            expect(spy).toHaveBeenCalledTimes(2);
          }),
        );

        expect(appState.listener).toBeUndefined();
        expect(removed).toContain("onBackgroundQuiesce");
        expect(removed).toContain("onLowPowerModeChanged");
      } finally {
        spy.mockRestore();
        vi.unstubAllGlobals();
      }
    }),
  );
});
