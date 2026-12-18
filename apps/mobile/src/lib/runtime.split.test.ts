import * as Effect from "effect/Effect";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const spies = vi.hoisted(() => ({
  dbOpens: 0,
  dpopBuilds: 0,
  relayBuilds: 0,
  tracingBuilds: 0,
  httpBuilds: 0,
  wsBuilds: 0,
  envCacheBuilds: 0,
  prCacheBuilds: 0,
}));

vi.mock("react-native", () => ({
  AppState: { currentState: "active", addEventListener: () => ({ remove() {} }) },
  Platform: { OS: "ios" },
}));
vi.mock("expo", () => ({ requireOptionalNativeModule: () => null }));
vi.mock("expo-secure-store", () => ({
  getItemAsync: vi.fn(async () => null),
  setItemAsync: vi.fn(async () => {}),
  deleteItemAsync: vi.fn(async () => {}),
}));
vi.mock("../persistence/mobile-database-migration", () => ({
  openMigratedMobileDatabase: async () => {
    spies.dbOpens += 1;
    return {
      execAsync: async () => {},
      closeAsync: async () => {},
      withExclusiveTransactionAsync: async (run: (db: unknown) => Promise<void>) =>
        run({ execAsync: async () => {} }),
      getFirstAsync: async (sql: string) => {
        if (sql.includes("user_version")) return { user_version: 2, required_objects: 7 };
        return null;
      },
      runAsync: async () => {},
    };
  },
}));
vi.mock("../persistence/mobile-database-legacy-caches", () => ({
  migrateLegacyFileCaches: async () => true,
  removeMigratedLegacyFileCaches: async () => {},
}));
vi.mock("../features/cloud/publicConfig", () => ({
  resolveCloudPublicConfig: () => ({ relay: { url: "https://relay.example.com" } }),
}));
vi.mock("../features/cloud/dpop", async () => {
  const Layer = await import("effect/Layer");
  const EffectMod = await import("effect/Effect");
  return {
    layer: Layer.effectDiscard(
      EffectMod.sync(() => {
        spies.dpopBuilds += 1;
      }),
    ),
  };
});
vi.mock("../features/cloud/managedRelayLayer", async () => {
  const Layer = await import("effect/Layer");
  const EffectMod = await import("effect/Effect");
  return {
    layer: () =>
      Layer.effectDiscard(
        EffectMod.sync(() => {
          spies.relayBuilds += 1;
        }),
      ),
  };
});
vi.mock("../features/observability/tracing", async () => {
  const Layer = await import("effect/Layer");
  const EffectMod = await import("effect/Effect");
  return {
    layer: Layer.effectDiscard(
      EffectMod.sync(() => {
        spies.tracingBuilds += 1;
      }),
    ),
  };
});
vi.mock("@goat2/client-runtime/rpc", async () => {
  const Layer = await import("effect/Layer");
  const EffectMod = await import("effect/Effect");
  return {
    layerRemoteHttpClient: () =>
      Layer.effectDiscard(
        EffectMod.sync(() => {
          spies.httpBuilds += 1;
        }),
      ),
  };
});
vi.mock("./webSocketConstructor", async () => {
  const Layer = await import("effect/Layer");
  const EffectMod = await import("effect/Effect");
  return {
    layerWebSocketConstructor: Layer.effectDiscard(
      EffectMod.sync(() => {
        spies.wsBuilds += 1;
      }),
    ),
  };
});
vi.mock("../connection/environment-cache-store", async () => {
  const Layer = await import("effect/Layer");
  const EffectMod = await import("effect/Effect");
  return {
    layer: Layer.effectDiscard(
      EffectMod.sync(() => {
        spies.envCacheBuilds += 1;
      }),
    ),
  };
});
vi.mock("../connection/pull-request-cache-store", async () => {
  const Layer = await import("effect/Layer");
  const EffectMod = await import("effect/Effect");
  return {
    layer: Layer.effectDiscard(
      EffectMod.sync(() => {
        spies.prCacheBuilds += 1;
      }),
    ),
  };
});

import * as MobileDatabase from "../persistence/mobile-database";
import * as MobilePreferences from "../persistence/mobile-preferences";
import * as MobileStorage from "../persistence/mobile-storage";
import * as Runtime from "./runtime";

describe("split mobile Runtime layers", () => {
  afterEach(async () => {
    await Runtime.runtime.dispose();
  });

  it("builds secureRuntime and bootRuntime without constructing Dpop, Relay, Tracing, or cache stores, and shares one DB with full runtime", async () => {
    // 1. Secure-only tier: reads MobileStorage without opening MobileDatabase or network layers.
    const saved = await Runtime.secureRuntime.runPromise(
      MobileStorage.MobileStorage.pipe(Effect.flatMap((storage) => storage.loadSavedConnections)),
    );
    expect(saved).toEqual([]);
    expect(spies.dbOpens).toBe(0);
    expect(spies.dpopBuilds).toBe(0);
    expect(spies.relayBuilds).toBe(0);
    expect(spies.tracingBuilds).toBe(0);

    // 2. Boot persistence tier: loads preferences via MobileDatabase without building Dpop/Relay/Tracing/cache stores.
    const [prefs, bootDb] = await Runtime.bootRuntime.runPromise(
      Effect.all([
        MobilePreferences.MobilePreferencesStore.pipe(Effect.flatMap((store) => store.load)),
        MobileDatabase.MobileDatabase,
      ]),
    );
    expect(prefs).toEqual({});
    expect(spies.dbOpens).toBe(1);
    expect(spies.dpopBuilds).toBe(0);
    expect(spies.relayBuilds).toBe(0);
    expect(spies.tracingBuilds).toBe(0);
    expect(spies.httpBuilds).toBe(0);
    expect(spies.wsBuilds).toBe(0);
    expect(spies.envCacheBuilds).toBe(0);
    expect(spies.prCacheBuilds).toBe(0);

    // 3. Full runtime reuses the exact same MobileDatabase instance (no duplicate SQLite open!).
    const fullDb = await Runtime.runtime.runPromise(MobileDatabase.MobileDatabase);
    expect(fullDb).toBe(bootDb);
    expect(spies.dbOpens).toBe(1);
    expect(spies.dpopBuilds).toBe(1);
    expect(spies.relayBuilds).toBe(1);
    expect(spies.tracingBuilds).toBe(1);

    // 4. Disposing runtime tears down all tiers so bootLayer/secureLayer reject instead of returning disposed services.
    await Runtime.runtime.dispose();
    const afterDisposeBoot = await Effect.runPromiseExit(
      MobileDatabase.MobileDatabase.pipe(Effect.provide(Runtime.bootLayer)),
    );
    const afterDisposeSecure = await Effect.runPromiseExit(
      MobileStorage.MobileStorage.pipe(Effect.provide(Runtime.secureLayer)),
    );
    expect(afterDisposeBoot._tag).toBe("Failure");
    expect(afterDisposeSecure._tag).toBe("Failure");
  });
});
