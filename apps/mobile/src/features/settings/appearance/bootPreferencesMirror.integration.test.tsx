// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const testEnv = vi.hoisted(() => ({
  dbUnavailable: true,
  dbRow: null as { readonly payload: string; readonly updatedAt: number } | null,
  secureValues: new Map<string, string>(),
}));

vi.mock("react-native", () => ({
  AppState: { addEventListener: () => ({ remove: () => {} }) },
  Appearance: { getColorScheme: () => "light", setColorScheme: () => {} },
  Platform: { OS: "ios", select: (o: { ios?: unknown; default?: unknown }) => o.ios ?? o.default },
  TurboModuleRegistry: { get: () => ({ getNativeLocales: () => ["en-US", "en"] }) },
  View: ({ children }: { readonly children?: ReactNode }) => <div>{children}</div>,
  useColorScheme: () => "light",
}));
vi.mock("uniwind", () => ({
  ScopedTheme: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  ScopedVariables: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  Uniwind: { updateCSSVariables: () => {} },
}));
vi.mock("../../../lib/materialYouPalette", () => ({
  isSystemColorsAvailable: false,
  readSystemColorPalettes: () => null,
}));
vi.mock("gt-react-native", () => ({
  initializeGT: vi.fn(),
  GTProvider: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  useGT: () => (source: string) => source,
  useLocale: () => "en",
}));
vi.mock("expo-secure-store", () => ({
  getItemAsync: async (key: string) => testEnv.secureValues.get(key) ?? null,
  setItemAsync: async (key: string, value: string) => {
    testEnv.secureValues.set(key, value);
  },
  deleteItemAsync: async (key: string) => {
    testEnv.secureValues.delete(key);
  },
}));
vi.mock("../../../lib/runtime", async () => {
  const EffectMod = await import("effect/Effect");
  const LayerMod = await import("effect/Layer");
  const OptionMod = await import("effect/Option");
  const MobileDatabase = await import("../../../persistence/mobile-database");
  const MobileSecureStorage = await import("../../../persistence/mobile-secure-storage");
  const MobilePreferences = await import("../../../persistence/mobile-preferences");

  const unused = EffectMod.die(new Error("unused in preferences integration test"));
  const dbLayer = LayerMod.succeed(
    MobileDatabase.MobileDatabase,
    MobileDatabase.MobileDatabase.of({
      loadNoteOutbox: unused,
      saveNoteOutbox: () => unused,
      removeNoteOutbox: () => unused,
      loadCache: () => unused,
      listCache: () => unused,
      saveCache: () => unused,
      removeCache: () => unused,
      sweepBotSummaryCache: () => unused,
      deleteBotSummaryCache: () => unused,
      clearCacheKind: () => unused,
      clearEnvironmentCache: () => unused,
      clearAllCaches: unused,
      inspectCaches: unused,
      loadPreferencesJson: EffectMod.suspend(() =>
        testEnv.dbUnavailable
          ? EffectMod.fail(
              new MobileDatabase.MobileDatabaseError({
                operation: "load-preferences",
                cause: new Error("sqlite unavailable"),
              }),
            )
          : EffectMod.succeed(OptionMod.fromNullishOr(testEnv.dbRow)),
      ),
      savePreferencesJson: (payload, updatedAt) =>
        EffectMod.suspend(() =>
          testEnv.dbUnavailable
            ? EffectMod.fail(
                new MobileDatabase.MobileDatabaseError({
                  operation: "save-preferences",
                  cause: new Error("sqlite unavailable"),
                }),
              )
            : EffectMod.sync(() => {
                testEnv.dbRow = { payload, updatedAt };
              }),
        ),
    }),
  );

  const bootLayer = MobilePreferences.layer.pipe(
    LayerMod.provideMerge(dbLayer),
    LayerMod.provideMerge(MobileSecureStorage.layer),
  );
  return { bootLayer, layer: bootLayer };
});

import {
  readBootPreferencesMirrorSync,
  writeBootPreferencesMirrorAsync,
} from "../../../persistence/boot-preferences-cache";
import { resetHotShellStoreForTests } from "../../../persistence/hot-shell-store";
import { useLanguagePreference } from "../../../i18n/I18nProvider";
import {
  mobilePreferencesAtom,
  mobilePreferencesConfirmedAtom,
} from "../../../state/preferences";
import {
  AppearancePreferencesProvider,
  useAppearancePreferences,
} from "./AppearancePreferencesProvider";

describe("boot preferences mirror real store -> atom -> provider integration", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    testEnv.dbUnavailable = true;
    testEnv.dbRow = null;
    testEnv.secureValues.clear();
    resetHotShellStoreForTests();
  });

  afterEach(() => {
    resetHotShellStoreForTests();
  });

  it("keeps dark/ko boot mirror intact when SQLite load fails and Keychain fallback/legacy both return null", async () => {
    await writeBootPreferencesMirrorAsync({
      themeMode: "dark",
      darkThemeId: "goat-chat",
      baseFontSize: 18,
      language: "ko",
    });

    const registry = AtomRegistry.make();
    const observed: Array<{
      readonly themeMode: string;
      readonly themeAppearance: string;
      readonly baseFontSize: number;
      readonly language: string;
    }> = [];

    function Probe() {
      const appearance = useAppearancePreferences();
      const language = useLanguagePreference();
      observed.push({
        themeMode: appearance.themeMode,
        themeAppearance: appearance.themeAppearance,
        baseFontSize: appearance.appearance.baseFontSize,
        language,
      });
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <AppearancePreferencesProvider>
              <Probe />
            </AppearancePreferencesProvider>
          </RegistryContext.Provider>,
        );
      });

      await vi.waitFor(() => {
        expect(AsyncResult.isSuccess(registry.get(mobilePreferencesAtom))).toBe(true);
      });
      await act(async () => {});

      // Degraded SQLite failure + empty Keychain MUST NOT mark preferences confirmed or overwrite dark/ko mirror.
      expect(registry.get(mobilePreferencesConfirmedAtom)).toBe(false);
      expect(observed.at(-1)).toEqual({
        themeMode: "dark",
        themeAppearance: "dark",
        baseFontSize: 18,
        language: "ko",
      });
      expect(readBootPreferencesMirrorSync()).toMatchObject({
        themeMode: "dark",
        darkThemeId: "goat-chat",
        baseFontSize: 18,
        language: "ko",
      });
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });

  it("marks preferences confirmed and syncs mirror when SQLite cleanly returns saved preferences", async () => {
    testEnv.dbUnavailable = false;
    testEnv.dbRow = {
      payload: JSON.stringify({ themeMode: "dark", baseFontSize: 19, language: "ja" }),
      updatedAt: 5,
    };

    const registry = AtomRegistry.make();
    const observed: Array<{
      readonly themeMode: string;
      readonly baseFontSize: number;
      readonly language: string;
    }> = [];

    function Probe() {
      const appearance = useAppearancePreferences();
      const language = useLanguagePreference();
      observed.push({
        themeMode: appearance.themeMode,
        baseFontSize: appearance.appearance.baseFontSize,
        language,
      });
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <AppearancePreferencesProvider>
              <Probe />
            </AppearancePreferencesProvider>
          </RegistryContext.Provider>,
        );
      });

      await vi.waitFor(() => {
        expect(registry.get(mobilePreferencesConfirmedAtom)).toBe(true);
      });
      await act(async () => {});

      expect(observed.at(-1)).toEqual({
        themeMode: "dark",
        baseFontSize: 19,
        language: "ja",
      });
      expect(readBootPreferencesMirrorSync()).toMatchObject({
        themeMode: "dark",
        baseFontSize: 19,
        language: "ja",
      });
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });
});
