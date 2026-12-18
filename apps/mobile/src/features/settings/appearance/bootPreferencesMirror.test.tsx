// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { resetHotShellStoreForTests } from "../../../persistence/hot-shell-store";
import type { Preferences } from "../../../persistence/mobile-preferences";

const {
  mockPreferencesAtom,
  mockPreferencesConfirmedAtom,
  mockUpdatePreferencesAtom,
} = await vi.hoisted(async () => {
  const Reactivity = await import("effect/reactivity");
  const prefs = Reactivity.Atom.make<AsyncResult.AsyncResult<Preferences, never>>(
    Reactivity.AsyncResult.initial<Preferences, never>(),
  );
  const confirmed = Reactivity.Atom.make(false);
  const updatePrefs = Reactivity.Atom.writable(
    () => undefined,
    (ctx, patch: Partial<Preferences>) => {
      const current = ctx.get(prefs);
      const prev = Reactivity.AsyncResult.isSuccess(current) ? current.value : {};
      ctx.set(prefs, Reactivity.AsyncResult.success({ ...prev, ...patch }));
      ctx.set(confirmed, true);
    },
  );
  return {
    mockPreferencesAtom: prefs,
    mockPreferencesConfirmedAtom: confirmed,
    mockUpdatePreferencesAtom: updatePrefs,
  };
});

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
vi.mock("../../../state/preferences", () => ({
  mobilePreferencesAtom: mockPreferencesAtom,
  mobilePreferencesConfirmedAtom: mockPreferencesConfirmedAtom,
  updateMobilePreferencesAtom: mockUpdatePreferencesAtom,
}));
vi.mock("gt-react-native", () => ({
  initializeGT: vi.fn(),
  GTProvider: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  useGT: () => (source: string) => source,
  useLocale: () => "en",
}));

import {
  readBootPreferencesMirrorSync,
  writeBootPreferencesMirrorAsync,
} from "../../../persistence/boot-preferences-cache";
import { useLanguagePreference } from "../../../i18n/I18nProvider";
import {
  AppearancePreferencesProvider,
  useAppearancePreferences,
} from "./AppearancePreferencesProvider";

describe("mirrored boot appearance and locale preferences", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    resetHotShellStoreForTests();
  });

  afterEach(() => {
    resetHotShellStoreForTests();
  });

  it("renders mirrored dark theme, font size, and locale on Frame 0 before mobilePreferencesAtom resolves", async () => {
    await writeBootPreferencesMirrorAsync({
      themeMode: "dark",
      darkThemeId: "goat-chat",
      baseFontSize: 18,
      language: "ko",
    });

    const registry = AtomRegistry.make();
    registry.set(mockPreferencesAtom, AsyncResult.initial());
    const observed: Array<{
      readonly isReady: boolean;
      readonly isBootAppearanceReady: boolean;
      readonly themeMode: string;
      readonly themeAppearance: string;
      readonly themeId: string;
      readonly baseFontSize: number;
      readonly language: string;
    }> = [];

    function Probe() {
      const appearance = useAppearancePreferences();
      const language = useLanguagePreference();
      observed.push({
        isReady: appearance.isReady,
        isBootAppearanceReady: appearance.isBootAppearanceReady,
        themeMode: appearance.themeMode,
        themeAppearance: appearance.themeAppearance,
        themeId: appearance.themeId,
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

      // Frame 0 render used the synchronous mirror with zero light-mode/en flash.
      expect(observed[0]).toEqual({
        isReady: false,
        isBootAppearanceReady: true,
        themeMode: "dark",
        themeAppearance: "dark",
        themeId: "goat-chat",
        baseFontSize: 18,
        language: "ko",
      });
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });

  it("keeps the hot-shell boot mirror synced when appearance preferences update", async () => {
    const registry = AtomRegistry.make();
    registry.set(mockPreferencesAtom, AsyncResult.success({ themeMode: "light", language: "en" }));
    registry.set(mockPreferencesConfirmedAtom, true);
    let api!: ReturnType<typeof useAppearancePreferences>;

    function Capture() {
      api = useAppearancePreferences();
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
              <Capture />
            </AppearancePreferencesProvider>
          </RegistryContext.Provider>,
        );
      });

      await act(async () => {
        api.setThemeMode("dark");
        api.setBaseFontSize(17);
      });

      expect(readBootPreferencesMirrorSync()).toMatchObject({
        themeMode: "dark",
        baseFontSize: 17,
        language: "en",
      });
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });

  it("preserves mirrored dark theme and locale without overwriting when preference load fails into fallback {}", async () => {
    await writeBootPreferencesMirrorAsync({
      themeMode: "dark",
      darkThemeId: "goat-chat",
      baseFontSize: 18,
      language: "ko",
    });

    const registry = AtomRegistry.make();
    // Simulate a failed MobilePreferencesStore.load that degraded to Success {} with confirmed = false.
    registry.set(mockPreferencesAtom, AsyncResult.success({}));
    registry.set(mockPreferencesConfirmedAtom, false);

    let lastObserved:
      | {
          readonly themeMode: string;
          readonly themeAppearance: string;
          readonly baseFontSize: number;
          readonly language: string;
        }
      | undefined;

    function Probe() {
      const appearance = useAppearancePreferences();
      const language = useLanguagePreference();
      lastObserved = {
        themeMode: appearance.themeMode,
        themeAppearance: appearance.themeAppearance,
        baseFontSize: appearance.appearance.baseFontSize,
        language,
      };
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

      expect(lastObserved).toEqual({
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

  it("retries boot mirror persistence after a failed async flush", async () => {
    const store = new Map<string, string>();
    let failFirst = true;
    const kv = {
      getStringSync: (key: string) => store.get(key) ?? null,
      setStringSync: (key: string, value: string) => {
        store.set(key, value);
      },
      deleteKeySync: (key: string) => {
        store.delete(key);
      },
      clearAllSync: () => {
        store.clear();
      },
      flushBatchAsync: vi.fn(async (entries: ReadonlyArray<readonly [string, string | null]>) => {
        if (failFirst) {
          failFirst = false;
          throw new Error("disk busy");
        }
        for (const [key, value] of entries) {
          if (value === null) store.delete(key);
          else store.set(key, value);
        }
      }),
    };
    resetHotShellStoreForTests(kv);

    await writeBootPreferencesMirrorAsync({ themeMode: "dark", language: "ko" });
    expect(store.size).toBe(0);

    // Same payload retried must not be suppressed by a stale lastSerialized marker.
    await writeBootPreferencesMirrorAsync({ themeMode: "dark", language: "ko" });
    expect(kv.flushBatchAsync).toHaveBeenCalledTimes(2);
    expect(store.size).toBe(1);
  });
});
