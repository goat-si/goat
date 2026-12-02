// Canonical reactive appearance palette & host sync store for GOAT 2.
// Syncs themeMode, activePaletteId, customThemes, host environmentTheme, and machineColor with
// HostClient appearance RPCs (or an installed AppearanceHostPort), with localStorage as an
// instant offline/disconnected/unmounted cache fallback.
import { useSyncExternalStore } from "react";
import type {
  ClientAppearanceSettings,
  EnvironmentThemeRecord,
  MachineColorRecord,
} from "@goat2/contracts-rs";
import type { AppearanceSettingsPatch, HostClient } from "../../../host/client.ts";
import {
  BUILT_IN_THEMES,
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
  type ThemeAppearance,
  type ThemeColors,
  type ThemeDefinition,
} from "../../packages/shared/src/themePalettes";
import {
  DEFAULT_THEME_PALETTE_ID,
  MIN_IMPORT_CONTRAST,
  applyThemePaletteToDom,
  computeCompositedContrast,
  isSafeCssColor,
  parseColorToRgba,
  readStoredActivePaletteId,
  readStoredCustomThemes,
  sanitizeThemeColorMap,
  writeStoredActivePaletteId,
  writeStoredCustomThemes,
  type ImportedThemePalette,
} from "./appearanceThemeImport.ts";

export type HostAppearanceSyncStatus = "local" | "syncing" | "synced" | "unsupported";

export interface AppearancePaletteSnapshot {
  readonly activePaletteId: string;
  readonly customThemes: ReadonlyArray<ImportedThemePalette>;
  readonly environmentTheme: ImportedThemePalette | null;
  readonly machineColor: MachineColorRecord | null;
  readonly hostSyncStatus: HostAppearanceSyncStatus;
}

export interface AppearanceHostPort {
  readonly read: () => Promise<ClientAppearanceSettings | null>;
  readonly save: (patch: AppearanceSettingsPatch) => Promise<boolean>;
  readonly subscribe?: (listener: (next: ClientAppearanceSettings) => void) => () => void;
}

type ThemeModeLike = "system" | "light" | "dark";

const SERVER_SNAPSHOT: AppearancePaletteSnapshot = {
  activePaletteId: DEFAULT_THEME_PALETTE_ID,
  customThemes: [],
  environmentTheme: null,
  machineColor: null,
  hostSyncStatus: "local",
};

const listeners = new Set<() => void>();
let initialized = false;
let state: AppearancePaletteSnapshot = SERVER_SNAPSHOT;
let activePort: AppearanceHostPort | null = null;
let connectedClient: HostClient | null = null;
let connectedClientRefCount = 0;
let connectedClientCleanup: (() => void) | null = null;
let hostUnsupported = false;
let applyDomHook: (() => void) | null = null;
let applyHostThemeModeHook: ((mode: ThemeModeLike) => void) | null = null;
let getResolvedAppearanceHook: (() => ThemeAppearance) | null = null;

function emit(): void {
  for (const listener of listeners) listener();
}

function parseThemeMode(raw: unknown): ThemeModeLike | null {
  if (raw === "system" || raw === "light" || raw === "dark") return raw;
  return null;
}

function recordToImportedTheme(
  record: EnvironmentThemeRecord,
  source: "native-json" | "host-environment",
): ImportedThemePalette | null {
  const id = typeof record.id === "string" ? record.id.trim() : "";
  const label = typeof record.label === "string" ? record.label.trim() : "";
  const appearance: ThemeAppearance | null =
    record.appearance === "light" ? "light" : record.appearance === "dark" ? "dark" : null;
  const safeColors = sanitizeThemeColorMap(record.colors);
  if (!id || !label || !appearance || !safeColors) return null;
  const canvas = safeColors["canvas"];
  const text = safeColors["text"];
  if (!canvas || !text) return null;
  const canvasRgba = parseColorToRgba(canvas);
  const textRgba = parseColorToRgba(text);
  if (!canvasRgba || !textRgba) return null;
  if (computeCompositedContrast(canvasRgba, textRgba) < MIN_IMPORT_CONTRAST) return null;

  let variants: Partial<Record<ThemeAppearance, Readonly<Record<string, string>>>> | undefined;
  if (record.variants) {
    const light = record.variants.light ? sanitizeThemeColorMap(record.variants.light) : null;
    const dark = record.variants.dark ? sanitizeThemeColorMap(record.variants.dark) : null;
    if (light || dark) {
      variants = {
        ...(light ? { light } : {}),
        ...(dark ? { dark } : {}),
      };
    }
  }

  return {
    id,
    label,
    appearance,
    colors: safeColors,
    ...(variants ? { variants } : {}),
    source,
  };
}

function importedThemeToRecord(theme: ImportedThemePalette): EnvironmentThemeRecord {
  const colors: Record<string, string> = { ...theme.colors };
  const lightVariant = theme.variants?.light ? { ...theme.variants.light } : undefined;
  const darkVariant = theme.variants?.dark ? { ...theme.variants.dark } : undefined;
  return {
    id: theme.id,
    label: theme.label,
    appearance: theme.appearance,
    colors,
    ...(lightVariant || darkVariant
      ? {
          variants: {
            ...(lightVariant ? { light: lightVariant } : {}),
            ...(darkVariant ? { dark: darkVariant } : {}),
          },
        }
      : {}),
    updatedAt: new Date().toISOString(),
  };
}

function sanitizeMachineColor(raw: MachineColorRecord | null | undefined): MachineColorRecord | null {
  if (!raw || typeof raw !== "object") return null;
  const color = typeof raw.color === "string" && isSafeCssColor(raw.color) ? raw.color.trim() : undefined;
  const label = typeof raw.label === "string" && raw.label.trim().length > 0 ? raw.label.trim() : undefined;
  if (!color && !label) return null;
  return {
    ...(color ? { color } : {}),
    ...(label ? { label } : {}),
    ...(typeof raw.updatedAt === "string" ? { updatedAt: raw.updatedAt } : {}),
  };
}

function applyMachineColorToDom(machineColor: MachineColorRecord | null): void {
  if (typeof document === "undefined" || !document.documentElement) return;
  const root = document.documentElement;
  if (machineColor?.color && isSafeCssColor(machineColor.color)) {
    root.style.setProperty("--goat2-machine-color", machineColor.color);
  } else {
    root.style.removeProperty("--goat2-machine-color");
  }
}

function ensureInitialized(): void {
  if (initialized) return;
  initialized = true;
  if (typeof window === "undefined") {
    state = SERVER_SNAPSHOT;
    return;
  }
  state = {
    activePaletteId: readStoredActivePaletteId(),
    customThemes: readStoredCustomThemes(),
    environmentTheme: null,
    machineColor: null,
    hostSyncStatus: activePort ? (hostUnsupported ? "unsupported" : "syncing") : "local",
  };
}

function triggerDomSync(): void {
  applyMachineColorToDom(state.machineColor);
  if (applyDomHook) {
    applyDomHook();
    return;
  }
  const resolved: ThemeAppearance = getResolvedAppearanceHook
    ? getResolvedAppearanceHook()
    : typeof document !== "undefined" && document.documentElement?.classList.contains("dark")
      ? "dark"
      : "light";
  applyThemePaletteToDom(state.activePaletteId, resolved, state.customThemes, state.environmentTheme);
}

function setState(next: AppearancePaletteSnapshot): void {
  state = next;
  triggerDomSync();
  emit();
}

/** Registers theme-store hooks without introducing circular imports between useTheme/useAppearancePrefs. */
export function registerAppearanceDomHooks(hooks: {
  readonly applyDom?: () => void;
  readonly applyHostThemeMode?: (mode: ThemeModeLike) => void;
  readonly getResolvedAppearance?: () => ThemeAppearance;
}): void {
  if (hooks.applyDom) applyDomHook = hooks.applyDom;
  if (hooks.applyHostThemeMode) applyHostThemeModeHook = hooks.applyHostThemeMode;
  if (hooks.getResolvedAppearance) getResolvedAppearanceHook = hooks.getResolvedAppearance;
}

export function getAppearancePaletteState(): AppearancePaletteSnapshot {
  ensureInitialized();
  return state;
}

export function subscribeAppearancePalette(listener: () => void): () => void {
  ensureInitialized();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useAppearancePaletteState(): AppearancePaletteSnapshot {
  return useSyncExternalStore(
    subscribeAppearancePalette,
    getAppearancePaletteState,
    () => SERVER_SNAPSHOT,
  );
}

/** Reloads palette and custom themes from localStorage (e.g. on cross-tab storage events). */
export function reloadAppearancePaletteFromStorage(): void {
  ensureInitialized();
  const nextActive = readStoredActivePaletteId();
  const nextCustom = readStoredCustomThemes();
  if (
    state.activePaletteId === nextActive &&
    JSON.stringify(state.customThemes) === JSON.stringify(nextCustom)
  ) {
    triggerDomSync();
    return;
  }
  setState({
    ...state,
    activePaletteId: nextActive,
    customThemes: nextCustom,
  });
}

function persistPatchToHost(patch: AppearanceSettingsPatch): void {
  if (!activePort || hostUnsupported) return;
  const port = activePort;
  void port.save(patch).catch(() => {
    // Keep local optimistic state + localStorage cache when host write fails transiently.
  });
}

/** Syncs a user-initiated themeMode change to the connected host (no-op when offline/unsupported). */
export function syncThemeModeToHost(mode: ThemeModeLike): void {
  persistPatchToHost({ themeMode: mode });
}

/** Selects a color theme palette (or "default"), applies to DOM, caches in localStorage, and persists to host. */
export function setActiveThemePalette(paletteId: string): boolean {
  ensureInitialized();
  const normalized = paletteId.trim() || DEFAULT_THEME_PALETTE_ID;
  const persisted = writeStoredActivePaletteId(normalized);
  setState({
    ...state,
    activePaletteId: normalized,
  });
  persistPatchToHost({
    themeId: normalized === DEFAULT_THEME_PALETTE_ID ? null : normalized,
  });
  return persisted;
}

/** Adds or replaces an imported custom theme, activates it, caches in localStorage, and persists to host. */
export function addImportedCustomTheme(theme: ImportedThemePalette): boolean {
  ensureInitialized();
  const nextThemes = [...state.customThemes.filter((item) => item.id !== theme.id), theme];
  const savedThemes = writeStoredCustomThemes(nextThemes);
  const savedActive = writeStoredActivePaletteId(theme.id);
  setState({
    ...state,
    activePaletteId: theme.id,
    customThemes: nextThemes,
  });
  persistPatchToHost({
    themeId: theme.id,
    customThemes: nextThemes.map(importedThemeToRecord),
  });
  return savedThemes && savedActive;
}

/** Removes an imported custom theme, reverting to Default if active, and persists to localStorage + host. */
export function removeImportedCustomTheme(id: string): boolean {
  ensureInitialized();
  const nextThemes = state.customThemes.filter((item) => item.id !== id);
  const nextActive = state.activePaletteId === id ? DEFAULT_THEME_PALETTE_ID : state.activePaletteId;
  const savedThemes = writeStoredCustomThemes(nextThemes);
  const savedActive = writeStoredActivePaletteId(nextActive);
  setState({
    ...state,
    activePaletteId: nextActive,
    customThemes: nextThemes,
  });
  persistPatchToHost({
    themeId: nextActive === DEFAULT_THEME_PALETTE_ID ? null : nextActive,
    customThemes: nextThemes.map(importedThemeToRecord),
  });
  return savedThemes && savedActive;
}

/** Applies a host-provided ClientAppearanceSettings snapshot into reactive state, localStorage cache, and DOM. */
export function applyHostAppearanceSnapshot(remote: ClientAppearanceSettings): void {
  ensureInitialized();
  const nextCustomThemes: ImportedThemePalette[] = [];
  for (const record of remote.customThemes ?? []) {
    const converted = recordToImportedTheme(record, "native-json");
    if (converted) nextCustomThemes.push(converted);
  }
  const nextEnvTheme = remote.environmentTheme
    ? recordToImportedTheme(remote.environmentTheme, "host-environment")
    : null;
  const nextMachineColor = sanitizeMachineColor(remote.machineColor);

  const rawThemeId = typeof remote.themeId === "string" ? remote.themeId.trim() : "";
  const nextActiveId = rawThemeId.length > 0 ? rawThemeId : DEFAULT_THEME_PALETTE_ID;

  // Update localStorage cache so cold reloads start with zero flash.
  writeStoredCustomThemes(nextCustomThemes);
  writeStoredActivePaletteId(nextActiveId);

  const remoteMode = parseThemeMode(remote.themeMode);
  if (remoteMode && applyHostThemeModeHook) {
    applyHostThemeModeHook(remoteMode);
  }

  setState({
    activePaletteId: nextActiveId,
    customThemes: nextCustomThemes,
    environmentTheme: nextEnvTheme,
    machineColor: nextMachineColor,
    hostSyncStatus: "synced",
  });
}

/** Returns true if paletteId matches Default, a built-in theme, an imported custom theme, or the host environment theme. */
export function isKnownThemePaletteId(paletteId: string): boolean {
  ensureInitialized();
  const id = paletteId.trim();
  if (id === DEFAULT_THEME_PALETTE_ID) return true;
  if (BUILT_IN_THEMES.some((item) => item.id === id)) return true;
  if (state.customThemes.some((item) => item.id === id)) return true;
  if (state.environmentTheme && state.environmentTheme.id === id) return true;
  return false;
}

/** Returns the supported appearance modes for a known palette id (e.g. ["dark"] for Iris, ["light", "dark"] for Grove). */
export function getPaletteSupportedModes(paletteId: string): ReadonlyArray<ThemeAppearance> | null {
  ensureInitialized();
  const collectModes = (
    appearance: ThemeAppearance,
    variants: Readonly<Partial<Record<ThemeAppearance, unknown>>> | undefined,
  ): ReadonlyArray<ThemeAppearance> => {
    const modes: ThemeAppearance[] = [];
    if (appearance === "light" || variants?.light) modes.push("light");
    if (appearance === "dark" || variants?.dark) modes.push("dark");
    return modes.length > 0 ? modes : [appearance];
  };
  const builtIn = BUILT_IN_THEMES.find((item) => item.id === paletteId);
  if (builtIn) {
    return collectModes(builtIn.appearance, builtIn.variants);
  }
  const match =
    state.customThemes.find((item) => item.id === paletteId) ??
    (state.environmentTheme?.id === paletteId ? state.environmentTheme : null);
  if (!match) return null;
  return collectModes(match.appearance, match.variants);
}

/** Converts an ImportedThemePalette to a lifted v1 ThemeDefinition for CommandPaletteThemeItems. */
export function toThemeDefinition(palette: ImportedThemePalette): ThemeDefinition {
  const baseDefaults =
    palette.appearance === "dark" ? GOAT_DARK_THEME_COLORS : GOAT_LIGHT_THEME_COLORS;
  const mergedColors: ThemeColors = { ...baseDefaults, ...palette.colors };
  const lightVariant = palette.variants?.light
    ? ({ ...GOAT_LIGHT_THEME_COLORS, ...palette.variants.light } as ThemeColors)
    : undefined;
  const darkVariant = palette.variants?.dark
    ? ({ ...GOAT_DARK_THEME_COLORS, ...palette.variants.dark } as ThemeColors)
    : undefined;
  return {
    id: palette.id,
    label: palette.label,
    appearance: palette.appearance,
    colors: mergedColors,
    ...(lightVariant || darkVariant
      ? {
          variants: {
            ...(lightVariant ? { light: lightVariant } : {}),
            ...(darkVariant ? { dark: darkVariant } : {}),
          },
        }
      : {}),
  };
}

/** Installs an explicit AppearanceHostPort (primarily for tests or custom transports), hydrating immediately. */
export function installAppearanceHostPort(port: AppearanceHostPort | null): () => void {
  ensureInitialized();
  if (connectedClientCleanup) {
    const teardown = connectedClientCleanup;
    connectedClient = null;
    connectedClientRefCount = 0;
    connectedClientCleanup = null;
    teardown();
  }
  activePort = port;
  hostUnsupported = false;
  if (!port) {
    if (state.hostSyncStatus !== "local") {
      setState({ ...state, hostSyncStatus: "local" });
    }
    return () => {};
  }

  let disposed = false;
  setState({ ...state, hostSyncStatus: "syncing" });
  void port.read().then(
    (snapshot) => {
      if (disposed || activePort !== port) return;
      if (snapshot) {
        applyHostAppearanceSnapshot(snapshot);
      } else {
        hostUnsupported = true;
        setState({ ...state, hostSyncStatus: "unsupported" });
      }
    },
    () => {
      if (disposed || activePort !== port) return;
      setState({ ...state, hostSyncStatus: "local" });
    },
  );

  const unsubscribe = port.subscribe
    ? port.subscribe((next) => {
        if (disposed || activePort !== port) return;
        applyHostAppearanceSnapshot(next);
      })
    : undefined;

  return () => {
    disposed = true;
    unsubscribe?.();
    if (activePort === port) {
      activePort = null;
      hostUnsupported = false;
      setState({ ...state, hostSyncStatus: "local" });
    }
  };
}

/** Connects the appearance store to a live HostClient (ref-counted per client with automatic reconnect re-sync and localStorage fallback). */
export function connectAppearanceHost(client: HostClient): () => void {
  ensureInitialized();
  if (
    typeof client.readAppearance !== "function" ||
    typeof client.updateAppearance !== "function"
  ) {
    return () => {};
  }

  if (connectedClient === client && connectedClientCleanup) {
    connectedClientRefCount += 1;
    let released = false;
    return () => {
      if (released) return;
      released = true;
      if (connectedClient !== client) return;
      connectedClientRefCount = Math.max(0, connectedClientRefCount - 1);
      if (connectedClientRefCount === 0) {
        const teardown = connectedClientCleanup;
        connectedClient = null;
        connectedClientCleanup = null;
        teardown?.();
      }
    };
  }

  if (connectedClientCleanup) {
    const teardown = connectedClientCleanup;
    connectedClient = null;
    connectedClientRefCount = 0;
    connectedClientCleanup = null;
    teardown();
  }

  let disposed = false;
  let lastConnection = client.getSnapshot().connection;
  let readInFlight = false;

  const port: AppearanceHostPort = {
    read: async () => {
      const answer = await client.readAppearance();
      if (answer.ok) return answer.value;
      if (answer.unsupported) {
        hostUnsupported = true;
      }
      return null;
    },
    save: async (patch) => {
      const answer = await client.updateAppearance(patch);
      if (answer.ok) return true;
      if (answer.unsupported) {
        hostUnsupported = true;
        if (!disposed && activePort === port) {
          setState({ ...state, hostSyncStatus: "unsupported" });
        }
      }
      return false;
    },
  };

  activePort = port;
  hostUnsupported = false;

  const syncFromHost = () => {
    if (disposed || activePort !== port || readInFlight) return;
    const conn = client.getSnapshot().connection;
    if (conn !== "open") {
      if (state.hostSyncStatus !== "local") {
        setState({ ...state, hostSyncStatus: "local" });
      }
      return;
    }
    readInFlight = true;
    hostUnsupported = false;
    if (state.hostSyncStatus !== "syncing") {
      setState({ ...state, hostSyncStatus: "syncing" });
    }
    void client.readAppearance().then(
      (answer) => {
        readInFlight = false;
        if (disposed || activePort !== port) return;
        if (answer.ok) {
          applyHostAppearanceSnapshot(answer.value);
        } else if (answer.unsupported) {
          hostUnsupported = true;
          setState({ ...state, hostSyncStatus: "unsupported" });
        } else {
          setState({ ...state, hostSyncStatus: "local" });
        }
      },
      () => {
        readInFlight = false;
        if (disposed || activePort !== port) return;
        setState({ ...state, hostSyncStatus: "local" });
      },
    );
  };

  const stopConn = client.subscribe(() => {
    if (disposed || activePort !== port) return;
    const nextConnection = client.getSnapshot().connection;
    if (nextConnection === lastConnection) return;
    lastConnection = nextConnection;
    syncFromHost();
  });

  const teardownConnection = () => {
    disposed = true;
    stopConn();
    if (activePort === port) {
      activePort = null;
      hostUnsupported = false;
      state = { ...state, hostSyncStatus: "local" };
      emit();
    }
  };

  connectedClient = client;
  connectedClientRefCount = 1;
  connectedClientCleanup = teardownConnection;

  syncFromHost();

  let released = false;
  return () => {
    if (released) return;
    released = true;
    if (connectedClient !== client) return;
    connectedClientRefCount = Math.max(0, connectedClientRefCount - 1);
    if (connectedClientRefCount === 0) {
      const teardown = connectedClientCleanup;
      connectedClient = null;
      connectedClientCleanup = null;
      teardown?.();
    }
  };
}

export function __resetAppearanceHostSyncForTests(): void {
  if (connectedClientCleanup) {
    const teardown = connectedClientCleanup;
    connectedClient = null;
    connectedClientRefCount = 0;
    connectedClientCleanup = null;
    teardown();
  }
  initialized = false;
  activePort = null;
  connectedClient = null;
  connectedClientRefCount = 0;
  connectedClientCleanup = null;
  hostUnsupported = false;
  state = SERVER_SNAPSHOT;
  applyMachineColorToDom(null);
  emit();
}
