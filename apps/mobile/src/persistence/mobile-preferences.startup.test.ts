// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

import { AppearancePreferencesProvider } from "../features/settings/appearance/AppearancePreferencesProvider";
import { currentWorkspaceSelections, hydrateWorkspaceSelections } from "../features/workspace/workspace-selection-store";
import { runtime } from "../lib/runtime";
import { appAtomRegistry } from "../state/atom-registry";
import { mobilePreferencesAtom } from "../state/preferences";

const io = vi.hoisted(() => ({
  unlocked: Promise.withResolvers<boolean>(),
  protected: vi.fn(),
  reads: [] as string[],
}));
vi.mock("react-native", () => ({
  useColorScheme: () => "light",
  Appearance: { setColorScheme: () => {}, getColorScheme: () => "light" },
  Platform: { OS: "ios", select: (opts: { ios: unknown }) => opts.ios },
  Dimensions: {},
  AppState: { currentState: "inactive", addEventListener: () => ({ remove() {} }) },
}));
vi.mock("expo", () => ({
  requireOptionalNativeModule: () => ({
    isProtectedDataAvailable: () => {
      io.protected();
      return io.unlocked.promise;
    },
  }),
}));
vi.mock("expo-secure-store", () => ({
  getItemAsync: async (key: string) => {
    io.reads.push(key);
    return null;
  },
}));
vi.mock("./mobile-database-migration", () => ({
  openMigratedMobileDatabase: async () => ({
    execAsync: async () => {},
    closeAsync: async () => {},
    withExclusiveTransactionAsync: async (run: (db: unknown) => Promise<void>) =>
      run({ execAsync: async () => {} }),
    getFirstAsync: async (sql: string) => {
      if (sql.includes("user_version")) return { user_version: 100 };
      if (!sql.includes("FROM client_preferences")) throw new Error("unexpected read");
      io.reads.push("SELECT");
      await new Promise<void>((resolve) => setImmediate(resolve));
      return {
        payload: JSON.stringify({
          language: "ko",
          workspaceSelections: { threads: { threadId: "t", environmentId: "a" } },
        }),
        updatedAt: 1,
      };
    },
  }),
}));

// Leave the shared runtime, storage adapters and both consumers real. Exclude unrelated
// UI, networking and observability services from this cold launch.
vi.mock("uniwind", () => ({
  Uniwind: { updateCSSVariables: () => {} }, ScopedTheme: "div", ScopedVariables: "div",
}));
vi.mock("./host-appearance-cache", () => ({
  readCachedHostAppearanceSync: () => null,
  readCachedSyncHostThemeSync: () => true,
}));
vi.mock("../lib/materialYouPalette", () => ({
  isSystemColorsAvailable: false, readSystemColorPalettes: () => null,
}));
vi.mock("expo-linking", () => ({}));
vi.mock("../lib/layout", () => ({}));
vi.mock("../native/NativeWorkspaceColumns", () => ({}));
vi.mock("../native/native-layout-metrics", () => ({}));
vi.mock("../state/presentation", () => ({}));
vi.mock("../state/threads", () => ({}));
vi.mock("../connection/catalog", () => ({}));
vi.mock("../features/workspace/connection-surface", () => ({}));
vi.mock("../state/foreground-resume-coordinator", () => ({
  attachForegroundResumeAppState() {}, foregroundResumeCoordinator: { subscribeLeave() {} },
}));
vi.mock("../features/cloud/publicConfig", () => ({ resolveCloudPublicConfig: () => ({ relay: {} }) }));
vi.mock("../features/cloud/dpop", async () => ({ layer: (await import("effect/Layer")).empty }));
vi.mock("../features/cloud/managedRelayLayer", async () => {
  const { empty } = await import("effect/Layer");
  return { layer: () => empty };
});
vi.mock("../features/observability/tracing", async () => ({ layer: (await import("effect/Layer")).empty }));
vi.mock("../lib/webSocketConstructor", async () => ({
  layerWebSocketConstructor: (await import("effect/Layer")).empty,
}));
vi.mock("@goat2/client-runtime/rpc", async () => {
  const { empty } = await import("effect/Layer");
  return { layerRemoteHttpClient: () => empty };
});

// App.tsx starts workspace hydration before AppProviders mounts the appearance provider.
it("reads iOS workspace and appearance preferences together after protected data unlocks", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const hydration = hydrateWorkspaceSelections();
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => {
      root.render(createElement(RegistryContext.Provider, { value: appAtomRegistry },
        createElement(AppearancePreferencesProvider, { children: null })));
    });
    expect(io.protected).toHaveBeenCalledOnce();
    expect(io.reads).toEqual([]);
    await act(async () => {
      io.unlocked.resolve(true);
      await hydration;
      await vi.waitFor(() => expect(AsyncResult.isSuccess(appAtomRegistry.get(mobilePreferencesAtom))).toBe(true));
    });
    expect(currentWorkspaceSelections().threads?.threadId).toBe("t");
    const state = appAtomRegistry.get(mobilePreferencesAtom);
    expect(AsyncResult.isSuccess(state) && state.value.language).toBe("ko");
    expect(io.reads).toEqual(["SELECT", "goat.preferences.fallback", "t3code.preferences.fallback"]);
  } finally {
    io.unlocked.resolve(true);
    await act(async () => root.unmount());
    appAtomRegistry.dispose();
    await runtime.dispose();
    vi.unstubAllGlobals();
  }
});
