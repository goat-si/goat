// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { resetHotShellStoreForTests } from "../../../persistence/hot-shell-store";
import type { Preferences } from "../../../persistence/mobile-preferences";

const { mockPreferencesAtom, mockUpdatePreferencesAtom } = await vi.hoisted(async () => {
  const Reactivity = await import("effect/reactivity");
  const prefs = Reactivity.Atom.make<AsyncResult.AsyncResult<Preferences, never>>(
    Reactivity.AsyncResult.initial<Preferences, never>(),
  );
  const updatePrefs = Reactivity.Atom.writable(
    () => undefined,
    (ctx, patch: Partial<Preferences>) => {
      const current = ctx.get(prefs);
      const prev = Reactivity.AsyncResult.isSuccess(current) ? current.value : {};
      ctx.set(prefs, Reactivity.AsyncResult.success({ ...prev, ...patch }));
    },
  );
  return {
    mockPreferencesAtom: prefs,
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
});
