import { EnvironmentRegistry } from "@goat2/client-runtime/connection";
import { type ClientActivityReportInput, EnvironmentId, WS_METHODS } from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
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
      const entries = yield* SubscriptionRef.make(thirtyEntries);
      const calledEnvs: Array<EnvironmentId> = [];
      const registry = EnvironmentRegistry.EnvironmentRegistry.of({
        entries,
        run: (envId: EnvironmentId, effect: Effect.Effect<void>) => {
          calledEnvs.push(envId);
          return effect;
        },
      } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]);
      const secureStorage = MobileSecureStorage.MobileSecureStorage.of({
        getItem: () => Effect.succeed("device"),
        setItem: () => Effect.void,
        removeItem: () => Effect.void,
      });

      yield* Layer.build(
        layerReporter.pipe(
          Layer.provide(MobileStorage.layer),
          Layer.provide(Layer.succeed(MobileSecureStorage.MobileSecureStorage, secureStorage)),
          Layer.provide(Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registry)),
        ),
      );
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

        const entries = yield* SubscriptionRef.make(penOnlyEntries);
        const calledEnvs: Array<EnvironmentId> = [];
        const registry = EnvironmentRegistry.EnvironmentRegistry.of({
          entries,
          run: (envId: EnvironmentId, effect: Effect.Effect<void>) => {
            calledEnvs.push(envId);
            return effect;
          },
        } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]);
        const secureStorage = MobileSecureStorage.MobileSecureStorage.of({
          getItem: () => Effect.succeed("device"),
          setItem: () => Effect.void,
          removeItem: () => Effect.void,
        });

        yield* Layer.build(
          layerReporter.pipe(
            Layer.provide(MobileStorage.layer),
            Layer.provide(Layer.succeed(MobileSecureStorage.MobileSecureStorage, secureStorage)),
            Layer.provide(Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registry)),
          ),
        );

        yield* TestClock.adjust("1 second");
        changeAppState("background");
        yield* TestClock.adjust("1 second");
        changeAppState("active");
        yield* TestClock.adjust("1 second");

        expect(calledEnvs).toEqual([]);
        expect(reports).toEqual([]);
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
        const entries = yield* SubscriptionRef.make(new Map());
        const registry = EnvironmentRegistry.EnvironmentRegistry.of({
          entries,
          run: (_envId: EnvironmentId, effect: Effect.Effect<void>) => effect,
        } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"]);
        const secureStorage = MobileSecureStorage.MobileSecureStorage.of({
          getItem: () => Effect.succeed("device"),
          setItem: () => Effect.void,
          removeItem: () => Effect.void,
        });

        yield* Effect.scoped(
          Effect.gen(function* () {
            yield* Layer.build(
              layerReporter.pipe(
                Layer.provide(MobileStorage.layer),
                Layer.provide(Layer.succeed(MobileSecureStorage.MobileSecureStorage, secureStorage)),
                Layer.provide(Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registry)),
              ),
            );
            listeners.get("onBackgroundQuiesce")?.({ markMs: 10_000, lowPowerMode: false });
            listeners.get("onBackgroundQuiesce")?.({ markMs: 30_000, lowPowerMode: true });
            expect(spy).toHaveBeenCalledTimes(2);
          }),
        );

        expect(removed).toContain("onBackgroundQuiesce");
        expect(removed).toContain("onLowPowerModeChanged");
      } finally {
        spy.mockRestore();
        vi.unstubAllGlobals();
      }
    }),
  );
});
