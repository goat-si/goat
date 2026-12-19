import {
  createContext,
  startTransition,
  use,
  useCallback,
  useEffect,
  useState,
  useLayoutEffect,
  useMemo,
  useRef,
  type ReactNode,
} from "react";
import { AppState, Appearance, Platform, useColorScheme } from "react-native";

import { useAtomSet, useAtomValue } from "@effect/atom-react";
import { AsyncResult, Atom } from "effect/reactivity";

import { ScopedTheme, ScopedVariables, Uniwind } from "uniwind";

import {
  resolveAppearance,
  resolveAppearancePreferences,
  type ResolvedAppearance,
} from "../../../lib/appearancePreferences";
import * as PreferencesState from "../../../state/preferences";
import {
  readCachedHostAppearanceSync,
  readCachedSyncHostThemeSync,
  writeCachedSyncHostThemeAsync,
} from "../../../persistence/host-appearance-cache";
import {
  extractBootPreferencesMirror,
  hasBootPreferencePatch,
  readBootPreferencesMirrorSync,
  writeBootPreferencesMirrorAsync,
  writeBootPreferencesMirrorPatchAsync,
} from "../../../persistence/boot-preferences-cache";
import type { Preferences } from "../../../persistence/mobile-preferences";
import { isSystemColorsAvailable, readSystemColorPalettes } from "../../../lib/materialYouPalette";
import { materialYouPaletteToMobileThemeVariables } from "../../../lib/materialYouTheme";
import { getMobileThemeRuntimeVariables } from "../../../lib/mobileThemeVariables";
import type { MobileThemeVariables } from "../../../lib/mobileTheme";
import {
  createMobileThemePairPatch,
  createMobileThemeSelectionPatch,
  normalizeMobileThemeMode,
  resolveMobileThemeIds,
  type MobileThemeAppearance,
  type MobileThemeId,
  type MobileThemeIds,
  type MobileThemeMode,
} from "../../../lib/mobileTheme";
import {
  resolveHostThemeVariables,
  resolveMobileLayoutTokens,
  type MobileHostAppearance as ClientAppearanceSettings,
  type MobileThemeAction as AppearanceThemeAction,
} from "../../../lib/hostAppearance";
import {
  createMobileThemeRuntimeOperations,
  getMobileUniwindThemeName,
  type MobileThemeRuntimeState,
} from "../../../lib/mobileThemeRuntime";

interface AppearancePreferencesContextValue {
  readonly appearance: ResolvedAppearance;
  readonly themeId: MobileThemeId;
  readonly themeIds: MobileThemeIds;
  readonly themeMode: MobileThemeMode;
  readonly themeAppearance: MobileThemeAppearance;
  readonly systemColorsAvailable: boolean;
  readonly systemColorsActive: boolean;
  readonly themeVariables: MobileThemeVariables;
  readonly themeVariablesByAppearance: Readonly<
    Record<MobileThemeAppearance, MobileThemeVariables>
  >;
  readonly systemColorPalettes: ReturnType<typeof readSystemColorPalettes>;
  readonly isReady: boolean;
  /** True as soon as either full preferences or the synchronous hot-shell boot mirror is ready. */
  readonly isBootAppearanceReady: boolean;
  readonly setThemeIdForAppearance: (
    appearance: MobileThemeAppearance,
    value: MobileThemeId,
  ) => void;
  readonly setThemeIdForBothAppearances: (value: MobileThemeId) => void;
  readonly setThemeMode: (value: MobileThemeMode) => void;
  readonly setBaseFontSize: (value: number) => void;
  readonly setTerminalFontSize: (value: number | null) => void;
  readonly setCodeFontSize: (value: number | null) => void;
  readonly setCodeWordBreak: (value: boolean) => void;
  readonly mathRenderingEnabled: boolean;
  readonly setMathRenderingEnabled: (value: boolean) => void;
  /** Whether custom colors and layout from the connected computer apply on this phone. */
  readonly syncHostTheme: boolean;
  readonly setSyncHostTheme: (value: boolean) => void;
  /** The focused machine's appearance (HostAppearanceBridge), or null. */
  readonly hostAppearance: ClientAppearanceSettings | null;
  /** Layout slots an agent set on the focused machine, as mobile tokens. */
  readonly layoutTokens: ReturnType<typeof resolveMobileLayoutTokens>;
  /** Keep / Undo / Restore / Reset on the focused machine; false when it is not reachable. */
  readonly hostAppearanceAction: (action: AppearanceThemeAction) => Promise<boolean>;
  readonly setHostAppearance: (
    value: ClientAppearanceSettings | null,
    act: (action: AppearanceThemeAction) => Promise<boolean>,
  ) => void;
}

const NO_HOST_ACTION = async () => false;

const AppearancePreferencesContext = createContext<AppearancePreferencesContextValue | null>(null);

const FALLBACK_CONFIRMED_ATOM = Atom.make<boolean | null>(null);

export function AppearancePreferencesProvider(props: { readonly children: ReactNode }) {
  const preferencesResult = useAtomValue(PreferencesState.mobilePreferencesAtom);
  const confirmedAtom = Object.hasOwn(PreferencesState, "mobilePreferencesConfirmedAtom")
    ? PreferencesState.mobilePreferencesConfirmedAtom
    : FALLBACK_CONFIRMED_ATOM;
  const confirmedFlag = useAtomValue(confirmedAtom);
  const savePreferences = useAtomSet(PreferencesState.updateMobilePreferencesAtom);
  const systemColorScheme = useColorScheme() === "dark" ? "dark" : "light";
  const [bootMirror, setBootMirror] = useState(readBootPreferencesMirrorSync);
  const storedPreferences = AsyncResult.isSuccess(preferencesResult)
    ? preferencesResult.value
    : null;
  const preferencesConfirmed =
    confirmedFlag === null ? storedPreferences !== null : confirmedFlag;
  // Never replace a good Frame-0 mirror with fallback {} from a failed load.
  const effectivePreferences =
    preferencesConfirmed && storedPreferences !== null
      ? storedPreferences
      : (bootMirror ?? storedPreferences);
  const preferences = useMemo(
    () => resolveAppearancePreferences(effectivePreferences),
    [effectivePreferences],
  );
  const themeMode = normalizeMobileThemeMode(effectivePreferences?.themeMode);
  const themeAppearance = themeMode === "system" ? systemColorScheme : themeMode;
  const resolvedThemeIds = resolveMobileThemeIds(effectivePreferences ?? {});
  const themeIds = useMemo<MobileThemeIds>(
    () => ({ light: resolvedThemeIds.light, dark: resolvedThemeIds.dark }),
    [resolvedThemeIds.dark, resolvedThemeIds.light],
  );
  const themeId = themeIds[themeAppearance];
  const systemColorsActive = themeId === "material-you" && isSystemColorsAvailable;
  const [systemColorPalettes, setSystemColorPalettes] = useState(readSystemColorPalettes);
  const [cachedSyncHostTheme, setCachedSyncHostTheme] = useState(readCachedSyncHostThemeSync);
  const syncHostTheme =
    effectivePreferences?.syncHostTheme !== undefined
      ? effectivePreferences.syncHostTheme
      : cachedSyncHostTheme;
  const [host, setHost] = useState<{
    readonly settings: ClientAppearanceSettings | null;
    readonly act: (action: AppearanceThemeAction) => Promise<boolean>;
  }>(() => ({
    settings: readCachedHostAppearanceSync(),
    act: NO_HOST_ACTION,
  }));
  const setHostAppearance = useCallback(
    (settings: ClientAppearanceSettings | null, act: (action: AppearanceThemeAction) => Promise<boolean>) =>
      setHost((previous) =>
        previous.settings === settings && previous.act === act ? previous : { settings, act },
      ),
    [],
  );
  const hostSettings = host.settings;
  const effectiveHostSettings = syncHostTheme ? hostSettings : null;
  const layoutTokens = useMemo(
    () => resolveMobileLayoutTokens(effectiveHostSettings?.layout),
    [effectiveHostSettings],
  );
  // oxlint-disable-next-line goat/react-effect-budget -- Keep the Frame-0 appearance and syncHostTheme mirrors aligned with confirmed stored preferences.
  useEffect(() => {
    if (storedPreferences === null || !preferencesConfirmed) return;
    setBootMirror(extractBootPreferencesMirror(storedPreferences));
    void writeBootPreferencesMirrorAsync(storedPreferences);
    if (storedPreferences.syncHostTheme !== undefined) {
      setCachedSyncHostTheme(storedPreferences.syncHostTheme);
      void writeCachedSyncHostThemeAsync(storedPreferences.syncHostTheme);
    }
  }, [preferencesConfirmed, storedPreferences]);
  useEffect(() => {
    if (!isSystemColorsAvailable) return;
    const refresh = () => {
      const next = readSystemColorPalettes();
      setSystemColorPalettes((previous) =>
        JSON.stringify(previous) === JSON.stringify(next) ? previous : next,
      );
    };
    const subscription = AppState.addEventListener("change", (state) => {
      if (state === "active") refresh();
    });
    const focusSubscription = AppState.addEventListener("focus", refresh);
    return () => {
      subscription.remove();
      focusSubscription.remove();
    };
  }, []);
  const themeVariablesByAppearance = useMemo(() => {
    const resolve = (appearance: MobileThemeAppearance) => {
      // An agent theme the focused machine shows (appearance.theme_set) wins while its themeId names it.
      const hostVariables = resolveHostThemeVariables(effectiveHostSettings, appearance);
      if (hostVariables) return hostVariables;
      const base = getMobileThemeRuntimeVariables(themeIds[appearance], appearance, Platform.OS);
      return themeIds[appearance] === "material-you" && systemColorPalettes
        ? materialYouPaletteToMobileThemeVariables(
            systemColorPalettes[appearance],
            appearance,
            base,
          )
        : base;
    };
    return { light: resolve("light"), dark: resolve("dark") };
  }, [themeIds, systemColorPalettes, effectiveHostSettings]);
  const themeVariables = themeVariablesByAppearance[themeAppearance];
  const activeThemeName = getMobileUniwindThemeName(themeId, themeAppearance);
  const { baseFontSize, codeFontSize, codeWordBreak, terminalFontSize } = preferences;
  const appearance = useMemo(
    () => resolveAppearance({ baseFontSize, codeFontSize, codeWordBreak, terminalFontSize }),
    [baseFontSize, codeFontSize, codeWordBreak, terminalFontSize],
  );
  const isReady = AsyncResult.isSuccess(preferencesResult);
  const isBootAppearanceReady = isReady || bootMirror !== null;
  const runtimeState = useMemo<MobileThemeRuntimeState>(
    () => ({
      baseFontSize,
      themeAppearance,
      themeMode,
    }),
    [baseFontSize, themeAppearance, themeMode],
  );
  const appliedRuntimeStateRef = useRef<MobileThemeRuntimeState | null>(null);
  const selectedThemeIdsRef = useRef(themeIds);

  const applyThemeRuntime = useCallback((next: MobileThemeRuntimeState) => {
    const operations = createMobileThemeRuntimeOperations(appliedRuntimeStateRef.current, next);
    for (const operation of operations) {
      if (operation.kind === "update-text-variables") {
        Uniwind.updateCSSVariables(operation.themeName, operation.variables);
        continue;
      }
      if (operation.kind === "set-appearance-mode") {
        Appearance.setColorScheme(
          operation.themeMode === "system" ? "unspecified" : operation.appearance,
        );
      }
    }
    appliedRuntimeStateRef.current = next;
  }, []);

  const syncThemeRuntime = useCallback(
    (next: MobileThemeRuntimeState) => applyThemeRuntime(next),
    [applyThemeRuntime],
  );

  const mirrorBootPatch = useCallback((patch: Partial<Preferences>) => {
    if (!hasBootPreferencePatch(patch)) return;
    setBootMirror((previous) => extractBootPreferencesMirror({ ...previous, ...patch }));
    void writeBootPreferencesMirrorPatchAsync(patch);
  }, []);

  const updatePreferences = useCallback(
    (patch: Partial<Preferences>) => {
      mirrorBootPatch(patch);
      startTransition(() => savePreferences(patch));
    },
    [mirrorBootPatch, savePreferences],
  );

  const updateThemePreferences = useCallback(
    (patch: Partial<Preferences>) => {
      mirrorBootPatch(patch);
      savePreferences(patch);
    },
    [mirrorBootPatch, savePreferences],
  );

  useLayoutEffect(() => {
    selectedThemeIdsRef.current = themeIds;
    syncThemeRuntime(runtimeState);
  }, [runtimeState, syncThemeRuntime, themeIds]);

  const setThemeIdForAppearance = useCallback(
    (appearance: MobileThemeAppearance, value: MobileThemeId) => {
      const patch = createMobileThemeSelectionPatch(
        selectedThemeIdsRef.current,
        themeAppearance,
        appearance,
        value,
      );
      selectedThemeIdsRef.current = resolveMobileThemeIds(patch);
      updateThemePreferences(patch);
    },
    [themeAppearance, updateThemePreferences],
  );

  const setThemeIdForBothAppearances = useCallback(
    (value: MobileThemeId) => {
      const patch = createMobileThemePairPatch(value);
      selectedThemeIdsRef.current = resolveMobileThemeIds(patch);
      updateThemePreferences(patch);
    },
    [updateThemePreferences],
  );

  const setThemeMode = useCallback(
    (value: MobileThemeMode) => {
      const current = appliedRuntimeStateRef.current ?? runtimeState;

      // Clear forced appearance before publishing System so useColorScheme batches the system palette into the preference commit.
      if (value === "system") {
        Appearance.setColorScheme("unspecified");
      }
      const nextAppearance =
        value === "system" ? (Appearance.getColorScheme() === "dark" ? "dark" : "light") : value;
      const next = {
        ...current,
        themeAppearance: nextAppearance,
        themeMode: value,
      };

      updateThemePreferences({ themeMode: value });
      if (value === "system") {
        appliedRuntimeStateRef.current = next;
      } else {
        syncThemeRuntime(next);
      }
    },
    [runtimeState, syncThemeRuntime, updateThemePreferences],
  );

  const setBaseFontSize = useCallback(
    (value: number) => {
      const current = appliedRuntimeStateRef.current ?? runtimeState;
      syncThemeRuntime({ ...current, baseFontSize: value });
      updatePreferences({ baseFontSize: value });
    },
    [runtimeState, syncThemeRuntime, updatePreferences],
  );

  const setTerminalFontSize = useCallback(
    (value: number | null) => {
      updatePreferences({ terminalFontSize: value });
    },
    [updatePreferences],
  );

  const setCodeFontSize = useCallback(
    (value: number | null) => {
      updatePreferences({ codeFontSize: value });
    },
    [updatePreferences],
  );

  const setCodeWordBreak = useCallback(
    (value: boolean) => {
      updatePreferences({ codeWordBreak: value });
    },
    [updatePreferences],
  );

  const mathRenderingEnabled = effectivePreferences?.mathRenderingEnabled !== false;
  const setMathRenderingEnabled = useCallback(
    (value: boolean) => updatePreferences({ mathRenderingEnabled: value }),
    [updatePreferences],
  );
  const setSyncHostTheme = (value: boolean) => {
    setCachedSyncHostTheme(value);
    void writeCachedSyncHostThemeAsync(value);
    updateThemePreferences({ syncHostTheme: value });
  };

  const value = useMemo(
    (): AppearancePreferencesContextValue => ({
      appearance,
      themeId,
      themeIds,
      themeMode,
      themeAppearance,
      systemColorsAvailable: isSystemColorsAvailable,
      systemColorsActive,
      themeVariables,
      themeVariablesByAppearance,
      systemColorPalettes,
      isReady,
      isBootAppearanceReady,
      setThemeIdForAppearance,
      setThemeIdForBothAppearances,
      setThemeMode,
      setBaseFontSize,
      setTerminalFontSize,
      setCodeFontSize,
      setCodeWordBreak,
      mathRenderingEnabled,
      setMathRenderingEnabled,
      syncHostTheme,
      setSyncHostTheme,
      hostAppearance: hostSettings,
      layoutTokens,
      hostAppearanceAction: host.act,
      setHostAppearance,
    }),
    [
      hostSettings,
      layoutTokens,
      host.act,
      setHostAppearance,
      appearance,
      themeId,
      themeIds,
      themeMode,
      themeAppearance,
      systemColorsActive,
      themeVariables,
      themeVariablesByAppearance,
      systemColorPalettes,
      isReady,
      isBootAppearanceReady,
      setThemeIdForAppearance,
      setThemeIdForBothAppearances,
      setThemeMode,
      setBaseFontSize,
      setTerminalFontSize,
      setCodeFontSize,
      setCodeWordBreak,
      mathRenderingEnabled,
      setMathRenderingEnabled,
      syncHostTheme,
      setSyncHostTheme,
    ],
  );

  return (
    <AppearancePreferencesContext.Provider value={value}>
      <ScopedTheme theme={activeThemeName}>
        <ScopedVariables variables={themeVariables}>{props.children}</ScopedVariables>
      </ScopedTheme>
    </AppearancePreferencesContext.Provider>
  );
}

const DEFAULT_LAYOUT_TOKENS = resolveMobileLayoutTokens(undefined);

/** The layout slot tokens, or the defaults outside the provider (surfaces rendered alone in tests or previews). */
export function useAppearanceLayoutTokens(): ReturnType<typeof resolveMobileLayoutTokens> {
  return use(AppearancePreferencesContext)?.layoutTokens ?? DEFAULT_LAYOUT_TOKENS;
}

export function useAppearancePreferences(): AppearancePreferencesContextValue {
  const context = use(AppearancePreferencesContext);
  if (!context) {
    throw new Error("useAppearancePreferences must be used within AppearancePreferencesProvider");
  }
  return context;
}
