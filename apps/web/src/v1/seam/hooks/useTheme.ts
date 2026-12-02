// Seam (lane F, wp7 / Wave 6-W3): replaces v1 apps/web/src/hooks/useTheme.ts @916b5ccc1b2.
// Reactive theme store ("system" | "light" | "dark") + color theme palette bridge persisted via
// host appearance sync with localStorage["goat2:theme"] cache fallback, following
// window.matchMedia("(prefers-color-scheme: dark)") when mode is "system", and syncing
// document.documentElement (.dark class, data-theme, data-theme-mode, color-scheme, palette CSS vars)
// so both GOAT 2's shell CSS and lifted [data-v1] @variant dark rules switch live together.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useSyncExternalStore } from "react";
import {
  getAppearancePaletteState,
  getPaletteSupportedModes,
  isKnownThemePaletteId,
  registerAppearanceDomHooks,
  setActiveThemePalette,
  subscribeAppearancePalette,
  syncThemeModeToHost,
} from "../goat2/appearanceHostSync.ts";
import { DEFAULT_THEME_PALETTE_ID } from "../goat2/appearanceThemeImport.ts";

export type ThemeMode = "system" | "light" | "dark";
export type ResolvedAppearance = "light" | "dark";

export const THEME_STORAGE_KEY = "goat2:theme";
/** Built-in, imported custom, and host environment color palettes are live across shell chrome and v1 surfaces. */
export const COLOR_PALETTES_SUPPORTED: boolean = true;
/** Liquid Glass window/surface preset is not applied by GOAT 2's shell yet. */
export const LIQUID_GLASS_SUPPORTED: boolean = false;
const MEDIA_QUERY = "(prefers-color-scheme: dark)";

export type ThemeHalves = Readonly<Record<ResolvedAppearance, string | null>>;

export interface ThemeSnapshot {
  readonly theme: ThemeMode;
  readonly resolvedTheme: ResolvedAppearance;
  readonly systemDark: boolean;
  readonly themeHalves: ThemeHalves | null;
}

const DEFAULT_THEME_MODE: ThemeMode = "system";
const SERVER_SNAPSHOT: ThemeSnapshot = {
  theme: DEFAULT_THEME_MODE,
  resolvedTheme: "light",
  systemDark: false,
  themeHalves: null,
};

const themeListeners = new Set<() => void>();
const renderedListeners = new Set<() => void>();

let currentMode: ThemeMode | null = null;
let cachedSnapshot: ThemeSnapshot | null = null;
let lastResolvedAppearance: ResolvedAppearance | null = null;

let boundMediaQueryList: MediaQueryList | null = null;
let mediaChangeHandler: (() => void) | null = null;
let storageEventBound = false;
let paletteUnsubscribe: (() => void) | null = null;

function parseThemeMode(raw: string | null | undefined): ThemeMode | null {
  if (raw === "system" || raw === "light" || raw === "dark") return raw;
  return null;
}

function readStoredThemeMode(): ThemeMode {
  if (typeof window === "undefined") return DEFAULT_THEME_MODE;
  try {
    const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
    return parseThemeMode(raw) ?? DEFAULT_THEME_MODE;
  } catch {
    return DEFAULT_THEME_MODE;
  }
}

function readSystemDark(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  try {
    return Boolean(window.matchMedia(MEDIA_QUERY)?.matches);
  } catch {
    return false;
  }
}

function resolveAppearance(mode: ThemeMode, systemDark: boolean): ResolvedAppearance {
  if (mode === "dark") return "dark";
  if (mode === "light") return "light";
  return systemDark ? "dark" : "light";
}

function computeThemeHalves(): ThemeHalves | null {
  const { activePaletteId } = getAppearancePaletteState();
  if (!activePaletteId || activePaletteId === DEFAULT_THEME_PALETTE_ID) {
    return null;
  }
  const modes = getPaletteSupportedModes(activePaletteId);
  if (modes && modes.length === 1) {
    return modes[0] === "dark"
      ? { light: null, dark: activePaletteId }
      : { light: activePaletteId, dark: null };
  }
  return { light: activePaletteId, dark: activePaletteId };
}

function themeHalvesEqual(a: ThemeHalves | null, b: ThemeHalves | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  return a.light === b.light && a.dark === b.dark;
}

function applyThemeToDocument(mode: ThemeMode, resolved: ResolvedAppearance): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  if (!root) return;
  root.classList.toggle("dark", resolved === "dark");
  root.setAttribute("data-theme", resolved);
  root.setAttribute("data-theme-mode", mode);
  root.style.colorScheme = resolved;
}

function detachMediaListener(): void {
  if (!boundMediaQueryList || !mediaChangeHandler) return;
  try {
    if (typeof boundMediaQueryList.removeEventListener === "function") {
      boundMediaQueryList.removeEventListener("change", mediaChangeHandler);
    } else if (typeof boundMediaQueryList.removeListener === "function") {
      boundMediaQueryList.removeListener(mediaChangeHandler);
    }
  } catch {
    // Ignore teardown failures in non-standard WebView / test mocks.
  }
  boundMediaQueryList = null;
  mediaChangeHandler = null;
}

function handleEnvironmentChange(): void {
  refreshFromEnvironment();
}

function handleStorageEvent(event: StorageEvent): void {
  if (event.key !== null && event.key !== THEME_STORAGE_KEY) return;
  currentMode = parseThemeMode(event.newValue) ?? readStoredThemeMode();
  refreshFromEnvironment();
}

function ensureEnvironmentListeners(): void {
  if (typeof window === "undefined") return;
  if (typeof window.matchMedia === "function") {
    try {
      const mql = window.matchMedia(MEDIA_QUERY);
      if (mql && mql !== boundMediaQueryList) {
        detachMediaListener();
        boundMediaQueryList = mql;
        mediaChangeHandler = handleEnvironmentChange;
        if (typeof mql.addEventListener === "function") {
          mql.addEventListener("change", mediaChangeHandler);
        } else if (typeof mql.addListener === "function") {
          mql.addListener(mediaChangeHandler);
        }
      }
    } catch {
      // matchMedia unavailable or threw; keep safe light fallback.
    }
  }
  if (!storageEventBound && typeof window.addEventListener === "function") {
    window.addEventListener("storage", handleStorageEvent);
    storageEventBound = true;
  }
  if (paletteUnsubscribe === null) {
    paletteUnsubscribe = subscribeAppearancePalette(() => {
      const previous = cachedSnapshot;
      const next = computeSnapshot();
      emitChanges(previous, next);
    });
  }
}

function computeSnapshot(): ThemeSnapshot {
  if (typeof window === "undefined") return SERVER_SNAPSHOT;
  ensureEnvironmentListeners();
  const mode = currentMode ?? (currentMode = readStoredThemeMode());
  const systemDark = readSystemDark();
  const resolvedTheme = resolveAppearance(mode, systemDark);
  const themeHalves = computeThemeHalves();
  if (
    cachedSnapshot !== null &&
    cachedSnapshot.theme === mode &&
    cachedSnapshot.resolvedTheme === resolvedTheme &&
    cachedSnapshot.systemDark === systemDark &&
    themeHalvesEqual(cachedSnapshot.themeHalves, themeHalves)
  ) {
    return cachedSnapshot;
  }
  cachedSnapshot = {
    theme: mode,
    resolvedTheme,
    systemDark,
    themeHalves,
  };
  return cachedSnapshot;
}

function emitChanges(previousSnapshot: ThemeSnapshot | null, nextSnapshot: ThemeSnapshot): void {
  const modeOrPaletteChanged =
    previousSnapshot === null ||
    previousSnapshot.theme !== nextSnapshot.theme ||
    previousSnapshot.systemDark !== nextSnapshot.systemDark ||
    previousSnapshot.resolvedTheme !== nextSnapshot.resolvedTheme ||
    !themeHalvesEqual(previousSnapshot.themeHalves, nextSnapshot.themeHalves);
  const resolvedChanged =
    lastResolvedAppearance !== null && lastResolvedAppearance !== nextSnapshot.resolvedTheme;
  lastResolvedAppearance = nextSnapshot.resolvedTheme;

  if (modeOrPaletteChanged) {
    for (const listener of themeListeners) listener();
  }
  if (resolvedChanged) {
    for (const listener of renderedListeners) listener();
  }
}

function refreshFromEnvironment(): ThemeSnapshot {
  const previous = cachedSnapshot;
  const next = computeSnapshot();
  applyThemeToDocument(next.theme, next.resolvedTheme);
  emitChanges(previous, next);
  return next;
}

function commitModeChange(
  normalized: ThemeMode,
  options?: { readonly syncHost?: boolean },
): boolean {
  const previous = cachedSnapshot ?? getThemeSnapshot();
  currentMode = normalized;
  let persisted = true;
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, normalized);
    } catch {
      persisted = false;
    }
  }
  const snapshot = computeSnapshot();
  applyThemeToDocument(snapshot.theme, snapshot.resolvedTheme);
  emitChanges(previous, snapshot);
  if (options?.syncHost !== false) {
    syncThemeModeToHost(normalized);
  }
  return persisted;
}

/** Applies a host-provided theme mode without echoing a write back to the host. */
export function applyHostThemeMode(mode: ThemeMode): void {
  commitModeChange(mode, { syncHost: false });
}

/** Syncs the stored theme and OS color-scheme listener to document.documentElement immediately. */
export function initializeTheme(): ThemeSnapshot {
  return refreshFromEnvironment();
}

export function getThemeSnapshot(): ThemeSnapshot {
  const snap = computeSnapshot();
  if (lastResolvedAppearance === null) {
    lastResolvedAppearance = snap.resolvedTheme;
    applyThemeToDocument(snap.theme, snap.resolvedTheme);
  }
  return snap;
}

export function getThemeMode(): ThemeMode {
  return getThemeSnapshot().theme;
}

/** Updates theme mode or activates a named color palette, applies DOM classes/tokens immediately,
 * persists to localStorage cache, and syncs to the connected host. */
export function setTheme(next: ThemeMode | (string & {})): boolean {
  const parsed = parseThemeMode(next);
  if (parsed !== null) {
    const previous = cachedSnapshot ?? getThemeSnapshot();
    const { activePaletteId } = getAppearancePaletteState();
    // Lifted CommandPaletteThemeItems selects Default palette by calling setTheme(appearanceMode)
    // with the already-active mode; reset the active palette cleanly in that case while preserving
    // an active palette when switching between Light / Dark / System modes.
    if (parsed === previous.theme && activePaletteId !== DEFAULT_THEME_PALETTE_ID) {
      return setActiveThemePalette(DEFAULT_THEME_PALETTE_ID);
    }
    return commitModeChange(parsed, { syncHost: true });
  }
  const candidate = next.trim();
  if (candidate === DEFAULT_THEME_PALETTE_ID) {
    return setActiveThemePalette(DEFAULT_THEME_PALETTE_ID);
  }
  if (isKnownThemePaletteId(candidate)) {
    return setActiveThemePalette(candidate);
  }
  return false;
}

export function setAppearanceMode(next: ThemeMode): boolean {
  return commitModeChange(next, { syncHost: true });
}

export function setThemeHalf(mode: ResolvedAppearance, themeId: string): boolean {
  const parsedMode = parseThemeMode(themeId);
  if (parsedMode !== null) {
    return commitModeChange(mode, { syncHost: true });
  }
  const candidate = themeId.trim();
  const snap = getThemeSnapshot();
  const shouldSwitchMode = !(snap.theme === "system" && snap.resolvedTheme === mode) && snap.resolvedTheme !== mode;
  if (candidate === DEFAULT_THEME_PALETTE_ID) {
    const modeOk = shouldSwitchMode ? commitModeChange(mode, { syncHost: true }) : true;
    const paletteOk = setActiveThemePalette(DEFAULT_THEME_PALETTE_ID);
    return modeOk && paletteOk;
  }
  if (isKnownThemePaletteId(candidate)) {
    const modeOk = shouldSwitchMode ? commitModeChange(mode, { syncHost: true }) : true;
    const paletteOk = setActiveThemePalette(candidate);
    return modeOk && paletteOk;
  }
  return false;
}

export function subscribeTheme(listener: () => void): () => void {
  ensureEnvironmentListeners();
  themeListeners.add(listener);
  return () => {
    themeListeners.delete(listener);
  };
}

// P3-D (lifted DiffWorkerPoolProvider.tsx follows the rendered appearance).
export function getRenderedAppearance(): ResolvedAppearance {
  return getThemeSnapshot().resolvedTheme;
}

export function subscribeRenderedAppearance(listener: () => void): () => void {
  ensureEnvironmentListeners();
  // Ensure baseline resolved appearance is captured so the first real transition notifies listeners.
  if (lastResolvedAppearance === null) {
    lastResolvedAppearance = computeSnapshot().resolvedTheme;
  }
  renderedListeners.add(listener);
  return () => {
    renderedListeners.delete(listener);
  };
}

export function useRenderedAppearance(): ResolvedAppearance {
  return useSyncExternalStore(
    subscribeRenderedAppearance,
    getRenderedAppearance,
    () => SERVER_SNAPSHOT.resolvedTheme,
  );
}

registerAppearanceDomHooks({
  applyHostThemeMode,
  getThemeMode,
  getResolvedAppearance: getRenderedAppearance,
});

// P3-W (lifted RightPanelTabs.tsx reads resolvedTheme for file tab icons).
// P3-F (lifted FontViewer / DocumentPages read theme, resolvedTheme, and themeHalves).
// G20 (lifted CommandPalette & CommandPaletteThemeItems read appearanceMode, setAppearanceMode, setThemeHalf).
export function useTheme(): {
  readonly theme: ThemeMode;
  readonly resolvedTheme: ResolvedAppearance;
  readonly systemDark: boolean;
  readonly appearanceMode: ThemeMode;
  readonly setTheme: (next: ThemeMode | (string & {})) => boolean;
  readonly setAppearanceMode: (next: ThemeMode) => boolean;
  readonly setThemeHalf: (mode: ResolvedAppearance, themeId: string) => boolean;
  readonly themeHalves: ThemeHalves | null;
} {
  const snapshot = useSyncExternalStore(
    subscribeTheme,
    getThemeSnapshot,
    () => SERVER_SNAPSHOT,
  );
  return {
    theme: snapshot.theme,
    resolvedTheme: snapshot.resolvedTheme,
    systemDark: snapshot.systemDark,
    appearanceMode: snapshot.theme,
    setTheme,
    setAppearanceMode,
    setThemeHalf,
    themeHalves: snapshot.themeHalves,
  };
}

/** Test-only reset to clear cached state and rebind matchMedia between tests. */
export function __resetThemeStoreForTests(): void {
  detachMediaListener();
  if (paletteUnsubscribe !== null) {
    paletteUnsubscribe();
    paletteUnsubscribe = null;
  }
  if (storageEventBound && typeof window !== "undefined" && typeof window.removeEventListener === "function") {
    window.removeEventListener("storage", handleStorageEvent);
    storageEventBound = false;
  }
  currentMode = null;
  cachedSnapshot = null;
  lastResolvedAppearance = null;
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.classList.remove("dark");
    document.documentElement.removeAttribute("data-theme");
    document.documentElement.removeAttribute("data-theme-mode");
    document.documentElement.style.colorScheme = "";
  }
}
