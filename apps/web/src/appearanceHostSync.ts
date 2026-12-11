// Canonical reactive appearance palette & host sync store for GOAT 2.
// Syncs themeMode, activePaletteId, customThemes, host environmentTheme, and machineColor with
// HostClient appearance RPCs (or an installed AppearanceHostPort), with localStorage as an
// instant offline/disconnected/unmounted cache fallback.
import { useSyncExternalStore } from "react";
import type {
  AppearanceLayoutSlots,
  AppearanceThemeAction,
  AppearanceThemeReview,
  AppearanceThemeSnapshot,
  ClientAppearanceSettings,
  EnvironmentThemeRecord,
  MachineColorRecord,
} from "@goat2/contracts-rs";
import type { AppearanceSettingsPatch, HostClient } from "./host/client.ts";
import {
  BUILT_IN_THEMES,
  type ThemeAppearance,
  type ThemeColors,
  type ThemeDefinition,
} from "@goat2/client/theme-palettes";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "./themePaletteColors.ts";
import {
  DEFAULT_THEME_PALETTE_ID,
  MIN_IMPORT_CONTRAST,
  applyThemePaletteToDom,
  computeCompositedContrast,
  isSafeCssColor,
  parseColorToRgba,
  readStoredActivePaletteId,
  readStoredCustomThemes,
  readThemeCss,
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
  /** Agent-owned layout slots (appearance.theme_set layout); null = default structure. */
  readonly layout: AppearanceLayoutSlots | null;
  /** An agent change waiting for the person's Keep; the host reverts it at expiresAt. */
  readonly themeReview: AppearanceThemeReview | null;
  /** Confirmed looks a person can go back to, newest first. */
  readonly themeHistory: ReadonlyArray<AppearanceThemeSnapshot>;
  /** The host takes themeAction (host_status.appearanceReview). */
  readonly reviewSupported: boolean;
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
  layout: null,
  themeReview: null,
  themeHistory: [],
  reviewSupported: false,
};

const listeners = new Set<() => void>();
let initialized = false;
let state: AppearancePaletteSnapshot = SERVER_SNAPSHOT;
let activePort: AppearanceHostPort | null = null;
let connectedClient: HostClient | null = null;
let connectedClientRefCount = 0;
let connectedClientCleanup: (() => void) | null = null;
let hostUnsupported = false;
let localMutationSeq = 0;
let applyDomHook: (() => void) | null = null;
let applyHostThemeModeHook: ((mode: ThemeModeLike) => void) | null = null;
let getThemeModeHook: (() => ThemeModeLike) | null = null;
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

  const validateVariantColors = (
    rawVariant: Readonly<Record<string, string>> | undefined,
  ): Readonly<Record<string, string>> | null => {
    if (!rawVariant) return null;
    const sanitized = sanitizeThemeColorMap(rawVariant);
    if (!sanitized) return null;
    const variantCanvas = sanitized["canvas"] ?? canvas;
    const variantText = sanitized["text"] ?? text;
    const variantCanvasRgba = parseColorToRgba(variantCanvas);
    const variantTextRgba = parseColorToRgba(variantText);
    if (!variantCanvasRgba || !variantTextRgba) return null;
    if (computeCompositedContrast(variantCanvasRgba, variantTextRgba) < MIN_IMPORT_CONTRAST) {
      return null;
    }
    return sanitized;
  };

  const css = readThemeCss(record.css);
  let variants: Partial<Record<ThemeAppearance, Readonly<Record<string, string>>>> | undefined;
  if (record.variants) {
    const light = validateVariantColors(record.variants.light);
    const dark = validateVariantColors(record.variants.dark);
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
    ...(css ? { css } : {}),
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
    ...(theme.css ? { css: theme.css } : {}),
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
    layout: null,
    themeReview: null,
    themeHistory: [],
    reviewSupported: false,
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
  readonly getThemeMode?: () => ThemeModeLike;
  readonly getResolvedAppearance?: () => ThemeAppearance;
}): void {
  if (hooks.applyDom) applyDomHook = hooks.applyDom;
  if (hooks.applyHostThemeMode) applyHostThemeModeHook = hooks.applyHostThemeMode;
  if (hooks.getThemeMode) getThemeModeHook = hooks.getThemeMode;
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
  localMutationSeq += 1;
  persistPatchToHost({ themeMode: mode });
}

/** Selects a color theme palette (or "default"), applies to DOM, caches in localStorage, and persists to host. */
export function setActiveThemePalette(paletteId: string): boolean {
  ensureInitialized();
  localMutationSeq += 1;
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
  localMutationSeq += 1;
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

/** Removes the custom themes `remove` matches, adds `themes` in one save and (unless select is false) activates the first. */
export function replaceImportedCustomThemes(
  remove: (theme: ImportedThemePalette) => boolean,
  themes: ReadonlyArray<ImportedThemePalette>,
  select = true,
): boolean {
  const [first] = themes;
  if (!first) return true;
  ensureInitialized();
  localMutationSeq += 1;
  const incoming = new Set(themes.map((theme) => theme.id));
  const nextThemes = [
    ...state.customThemes.filter((item) => !incoming.has(item.id) && !remove(item)),
    ...themes,
  ];
  const savedThemes = writeStoredCustomThemes(nextThemes);
  const savedActive = !select || writeStoredActivePaletteId(first.id);
  setState({
    ...state,
    activePaletteId: select ? first.id : state.activePaletteId,
    customThemes: nextThemes,
  });
  persistPatchToHost({
    ...(select ? { themeId: first.id } : {}),
    customThemes: nextThemes.map(importedThemeToRecord),
  });
  return savedThemes && savedActive;
}

/** Adds or replaces several imported themes in one save and (unless select is false) activates the first of them. */
export function addImportedCustomThemes(themes: ReadonlyArray<ImportedThemePalette>, select = true): boolean {
  return replaceImportedCustomThemes(() => false, themes, select);
}

/**
 * Adds one imported theme with CSS to the list, without selecting it, and keeps it only if the host accepts the save:
 * the host checks theme CSS with its own sanitizer, which also refuses low-contrast rules, as GOAT 1 asked the host
 * before saving a theme with CSS (validateThemeCssForSave.ts @916b5ccc1b2). The theme joins the list at once, so any
 * other change made while the host answers saves a list that includes it; a refusal then takes out only this theme
 * (putting back a theme it replaced) from the list as it is by then, and saves that. Offline when this window is not
 * synced with a host.
 */
export async function addImportedCustomThemeThroughHost(
  theme: ImportedThemePalette,
): Promise<"saved" | "refused" | "offline"> {
  ensureInitialized();
  const port = activePort;
  if (!port || hostUnsupported || state.hostSyncStatus !== "synced") return "offline";
  const replaced = state.customThemes.find((item) => item.id === theme.id);
  localMutationSeq += 1;
  const added = [...state.customThemes.filter((item) => item.id !== theme.id), theme];
  writeStoredCustomThemes(added);
  setState({ ...state, customThemes: added });
  const accepted = await port.save({ customThemes: added.map(importedThemeToRecord) }).catch(() => false);
  if (accepted) return "saved";
  if (!state.customThemes.includes(theme)) return "refused";
  localMutationSeq += 1;
  const rolledBack = replaced
    ? state.customThemes.map((item) => (item === theme ? replaced : item))
    : state.customThemes.filter((item) => item !== theme);
  const unselect = !replaced && state.activePaletteId === theme.id;
  writeStoredCustomThemes(rolledBack);
  if (unselect) writeStoredActivePaletteId(DEFAULT_THEME_PALETTE_ID);
  setState({
    ...state,
    customThemes: rolledBack,
    ...(unselect ? { activePaletteId: DEFAULT_THEME_PALETTE_ID } : {}),
  });
  persistPatchToHost({ customThemes: rolledBack.map(importedThemeToRecord), ...(unselect ? { themeId: null } : {}) });
  return "refused";
}

/** Removes an imported custom theme, reverting to Default if active, and persists to localStorage + host. */
export function removeImportedCustomTheme(id: string): boolean {
  ensureInitialized();
  localMutationSeq += 1;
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

function isPristineHostAppearance(remote: ClientAppearanceSettings): boolean {
  const mode = parseThemeMode(remote.themeMode) ?? "system";
  const rawThemeId = typeof remote.themeId === "string" ? remote.themeId.trim() : "";
  const hasThemeId = rawThemeId.length > 0 && rawThemeId !== DEFAULT_THEME_PALETTE_ID;
  const hasCustomThemes = (remote.customThemes ?? []).length > 0;
  return (
    mode === "system" &&
    !hasThemeId &&
    !hasCustomThemes &&
    !remote.environmentTheme &&
    !remote.machineColor
  );
}

function readLocalAppearancePatch(): AppearanceSettingsPatch | null {
  ensureInitialized();
  const localMode = getThemeModeHook ? getThemeModeHook() : "system";
  const hasCustom = state.customThemes.length > 0;
  const hasPalette = state.activePaletteId !== DEFAULT_THEME_PALETTE_ID;
  if (localMode === "system" && !hasCustom && !hasPalette) {
    return null;
  }
  return {
    themeMode: localMode,
    themeId: hasPalette ? state.activePaletteId : null,
    customThemes: state.customThemes.map(importedThemeToRecord),
  };
}

function reconcileInitialHostRead(
  remote: ClientAppearanceSettings,
  port: AppearanceHostPort,
  seqAtReadStart: number,
): void {
  if (localMutationSeq !== seqAtReadStart) {
    // A user edit occurred while the initial host read was in flight; preserve local state.
    if (state.hostSyncStatus !== "synced") {
      setState({ ...state, hostSyncStatus: "synced" });
    }
    return;
  }
  if (isPristineHostAppearance(remote)) {
    const localPatch = readLocalAppearancePatch();
    if (localPatch) {
      // First-sync migration: push existing local customizations rather than wiping them.
      if (state.hostSyncStatus !== "synced") {
        setState({ ...state, hostSyncStatus: "synced" });
      }
      void port.save(localPatch).catch(() => {});
      return;
    }
  }
  applyHostAppearanceSnapshot(remote);
}

interface HostAppearanceState {
  readonly themeMode: ThemeModeLike | null;
  readonly activePaletteId: string;
  readonly customThemes: ReadonlyArray<ImportedThemePalette>;
  readonly environmentTheme: ImportedThemePalette | null;
  readonly machineColor: MachineColorRecord | null;
  readonly layout: AppearanceLayoutSlots | null;
  readonly themeReview: AppearanceThemeReview | null;
  readonly themeHistory: ReadonlyArray<AppearanceThemeSnapshot>;
}

function readLayout(raw: unknown): AppearanceLayoutSlots | null {
  return raw && typeof raw === "object" && !Array.isArray(raw) && Object.keys(raw).length > 0
    ? (raw as AppearanceLayoutSlots)
    : null;
}

function readReview(raw: unknown): AppearanceThemeReview | null {
  if (!raw || typeof raw !== "object") return null;
  const review = raw as Partial<AppearanceThemeReview>;
  return typeof review.generation === "number" &&
    typeof review.snapshotId === "string" &&
    typeof review.expiresAt === "string"
    ? (review as AppearanceThemeReview)
    : null;
}

function readHistory(raw: unknown): ReadonlyArray<AppearanceThemeSnapshot> {
  if (!Array.isArray(raw)) return [];
  return raw.filter(
    (entry): entry is AppearanceThemeSnapshot =>
      !!entry && typeof entry === "object" && typeof entry.id === "string" && typeof entry.savedAt === "string",
  );
}

function hostAppearanceToState(remote: ClientAppearanceSettings): HostAppearanceState {
  const nextCustomThemes: ImportedThemePalette[] = [];
  for (const record of remote.customThemes ?? []) {
    const converted = recordToImportedTheme(record, "native-json");
    if (converted) nextCustomThemes.push(converted);
  }
  const rawThemeId = typeof remote.themeId === "string" ? remote.themeId.trim() : "";
  return {
    themeMode: parseThemeMode(remote.themeMode),
    activePaletteId: rawThemeId.length > 0 ? rawThemeId : DEFAULT_THEME_PALETTE_ID,
    customThemes: nextCustomThemes,
    environmentTheme: remote.environmentTheme
      ? recordToImportedTheme(remote.environmentTheme, "host-environment")
      : null,
    machineColor: sanitizeMachineColor(remote.machineColor),
    layout: readLayout(remote.layout),
    themeReview: readReview(remote.themeReview),
    themeHistory: readHistory(remote.themeHistory),
  };
}

function sameJson(a: unknown, b: unknown): boolean {
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

/** What a theme looks like, independent of where it came from and when the host stamped it. */
function themeKey(theme: ImportedThemePalette | null): string {
  if (!theme) return "";
  const normalized = recordToImportedTheme(importedThemeToRecord(theme), "native-json") ?? theme;
  return JSON.stringify([
    normalized.id,
    normalized.label,
    normalized.appearance,
    normalized.colors,
    normalized.variants ?? null,
    normalized.css ?? null,
  ]);
}

function sameThemeList(
  a: ReadonlyArray<ImportedThemePalette>,
  b: ReadonlyArray<ImportedThemePalette>,
): boolean {
  return a.length === b.length && a.every((theme, index) => themeKey(theme) === themeKey(b[index] ?? null));
}

function sameMachineColor(a: MachineColorRecord | null, b: MachineColorRecord | null): boolean {
  return (a?.color ?? null) === (b?.color ?? null) && (a?.label ?? null) === (b?.label ?? null);
}

function sameHostAppearance(a: ClientAppearanceSettings, b: ClientAppearanceSettings): boolean {
  const left = hostAppearanceToState(a);
  const right = hostAppearanceToState(b);
  return (
    left.themeMode === right.themeMode &&
    left.activePaletteId === right.activePaletteId &&
    sameThemeList(left.customThemes, right.customThemes) &&
    themeKey(left.environmentTheme) === themeKey(right.environmentTheme) &&
    sameMachineColor(left.machineColor, right.machineColor) &&
    sameJson(left.layout, right.layout) &&
    sameJson(left.themeReview, right.themeReview) &&
    sameJson(left.themeHistory, right.themeHistory)
  );
}

/**
 * Applies a host-provided ClientAppearanceSettings snapshot (initial read, re-read or live push) into reactive state,
 * localStorage cache, and DOM. Parts equal to the current state keep their objects, and a fully equal snapshot
 * notifies nobody, so repeated host values cause no re-render.
 */
export function applyHostAppearanceSnapshot(remote: ClientAppearanceSettings): void {
  ensureInitialized();
  const next = hostAppearanceToState(remote);

  let modeChanged = false;
  if (next.themeMode && applyHostThemeModeHook) {
    const currentMode = getThemeModeHook ? getThemeModeHook() : null;
    if (currentMode !== next.themeMode) {
      applyHostThemeModeHook(next.themeMode);
      modeChanged = true;
    }
  }

  const sameThemes = sameThemeList(state.customThemes, next.customThemes);
  const sameEnvironment = themeKey(state.environmentTheme) === themeKey(next.environmentTheme);
  const sameMachine = sameMachineColor(state.machineColor, next.machineColor);
  const sameLayout = sameJson(state.layout, next.layout);
  const sameReview = sameJson(state.themeReview, next.themeReview);
  const sameHistory = sameJson(state.themeHistory, next.themeHistory);
  if (
    state.activePaletteId === next.activePaletteId &&
    sameThemes &&
    sameEnvironment &&
    sameMachine &&
    sameLayout &&
    sameReview &&
    sameHistory
  ) {
    if (state.hostSyncStatus !== "synced") {
      setState({ ...state, hostSyncStatus: "synced" });
    } else if (modeChanged) {
      triggerDomSync();
    }
    return;
  }

  const nextCustomThemes = sameThemes ? state.customThemes : next.customThemes;
  // Update localStorage cache so cold reloads start with zero flash.
  writeStoredCustomThemes(nextCustomThemes);
  writeStoredActivePaletteId(next.activePaletteId);

  setState({
    ...state,
    activePaletteId: next.activePaletteId,
    customThemes: nextCustomThemes,
    environmentTheme: sameEnvironment ? state.environmentTheme : next.environmentTheme,
    machineColor: sameMachine ? state.machineColor : next.machineColor,
    layout: sameLayout ? state.layout : next.layout,
    themeReview: sameReview ? state.themeReview : next.themeReview,
    themeHistory: sameHistory ? state.themeHistory : next.themeHistory,
    hostSyncStatus: "synced",
  });
}

/**
 * Sends the person's answer to an agent theme review, or a history restore or reset, to the host
 * (`update_appearance` `themeAction`). False when no host that takes it is connected or the host refused it; the
 * host's answer and push update the state either way.
 */
export function sendAppearanceThemeAction(action: AppearanceThemeAction): Promise<boolean> {
  ensureInitialized();
  const port = activePort;
  if (!port || hostUnsupported || !state.reviewSupported) return Promise.resolve(false);
  localMutationSeq += 1;
  return port.save({ themeAction: action }).catch(() => false);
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
  const hasHostStatusWatch = typeof client.watchHostStatus === "function";
  let capabilityKnown = !hasHostStatusWatch;
  let capabilitySupported = !hasHostStatusWatch;

  // Live pushes (appearance_updated, sent to every window after any change, this window's own writes included).
  // Ordering rule, relying on the host connection delivering frames in order:
  // 1. A push that lands while this window's update_appearance is pending may predate that write, so it is held,
  //    never applied. When the last pending write settles, the held push is applied if it equals the host's answer
  //    to that write (the echo of this window's own change); otherwise the window reads the host again and the
  //    host's latest value wins. The UI never flips back to a value older than a local change.
  // 2. Otherwise a push that lands while a read is in flight is not applied: the host answers a read inline while a
  //    separate task sends pushes, so such a push may be newer or older than the read's answer. The window keeps the
  //    last one, and when the answer differs from it, reads the host once more after the answer; that read is sent
  //    after the push arrived, so its answer is at least as new. An equal push (the client's replay of an earlier
  //    connection's last value, or the same change) costs nothing.
  // 3. Any other push goes through applyHostAppearanceSnapshot, which ignores values equal to the current state.
  // Reads follow rule 1 too: an answer that lands while this window's update_appearance is pending may predate that
  // write (a re-sync after the host advertised appearance sync again, say), so it is not applied; the window reads the
  // host again once its writes settle. Otherwise a theme whose CSS the host is still checking would leave the list.
  // Pushed and read values are never written back with update_appearance.
  let stopPushes: (() => void) | null = null;
  let pendingSaves = 0;
  let heldPush: ClientAppearanceSettings | null = null;
  let pushDuringRead: ClientAppearanceSettings | null = null;
  let refreshQueued = false;

  const hostReachable = () =>
    !disposed && activePort === port && !hostUnsupported && client.getSnapshot().connection === "open";

  const stopListening = () => {
    const stop = stopPushes;
    stopPushes = null;
    heldPush = null;
    pushDuringRead = null;
    refreshQueued = false;
    stop?.();
  };

  /** Rule 2: after a read's answer, read again when a push that landed during the read differs from it. */
  const recheckPushDuringRead = (answered: ClientAppearanceSettings) => {
    const pushed = pushDuringRead;
    pushDuringRead = null;
    if (pushed && !sameHostAppearance(pushed, answered)) refreshQueued = true;
  };

  const runQueuedRefresh = () => {
    if (refreshQueued && !readInFlight && pendingSaves === 0) refreshFromHost();
  };

  function refreshFromHost(): void {
    if (!hostReachable()) return;
    if (readInFlight || pendingSaves > 0) {
      refreshQueued = true;
      return;
    }
    refreshQueued = false;
    readInFlight = true;
    pushDuringRead = null;
    const seqAtReadStart = localMutationSeq;
    void client.readAppearance().then(
      (answer) => {
        readInFlight = false;
        if (!hostReachable()) return;
        if (answer.ok) {
          recheckPushDuringRead(answer.value);
          if (localMutationSeq === seqAtReadStart && pendingSaves === 0) {
            applyHostAppearanceSnapshot(answer.value);
          } else {
            // A local change raced this read: read again once its write settled.
            refreshQueued = true;
          }
        } else if (answer.unsupported) {
          hostUnsupported = true;
          stopListening();
          setState({ ...state, hostSyncStatus: "unsupported" });
          return;
        }
        runQueuedRefresh();
      },
      () => {
        readInFlight = false;
      },
    );
  }

  const settleLocalWrites = (written: ClientAppearanceSettings | null) => {
    const held = heldPush;
    heldPush = null;
    if (!hostReachable()) return;
    if (held) {
      if (written && sameHostAppearance(held, written)) {
        applyHostAppearanceSnapshot(held);
      } else {
        refreshQueued = true;
      }
    }
    runQueuedRefresh();
  };

  const onPush = (remote: ClientAppearanceSettings) => {
    if (!hostReachable()) return;
    if (pendingSaves > 0) {
      heldPush = remote;
      return;
    }
    if (readInFlight) {
      pushDuringRead = remote;
      return;
    }
    applyHostAppearanceSnapshot(remote);
  };

  const startListening = () => {
    if (stopPushes || typeof client.watchAppearance !== "function") return;
    stopPushes = client.watchAppearance(onPush);
  };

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
      if (hasHostStatusWatch && !capabilitySupported) return false;
      pendingSaves += 1;
      let answer: Awaited<ReturnType<HostClient["updateAppearance"]>> | null = null;
      try {
        answer = await client.updateAppearance(patch);
      } catch {
        answer = null;
      }
      pendingSaves = Math.max(0, pendingSaves - 1);
      if (answer && !answer.ok && answer.unsupported) {
        hostUnsupported = true;
        if (!disposed && activePort === port) {
          stopListening();
          setState({ ...state, hostSyncStatus: "unsupported" });
        }
      }
      if (pendingSaves === 0) settleLocalWrites(answer?.ok ? (answer.value ?? null) : null);
      return answer?.ok === true;
    },
  };

  activePort = port;
  hostUnsupported = hasHostStatusWatch;

  const syncFromHost = () => {
    if (disposed || activePort !== port || readInFlight) return;
    const conn = client.getSnapshot().connection;
    if (conn !== "open") {
      stopListening();
      if (state.hostSyncStatus !== "local") {
        setState({ ...state, hostSyncStatus: "local" });
      }
      return;
    }
    if (hasHostStatusWatch) {
      if (!capabilityKnown) return;
      if (!capabilitySupported) {
        hostUnsupported = true;
        stopListening();
        if (state.hostSyncStatus !== "unsupported") {
          setState({ ...state, hostSyncStatus: "unsupported" });
        }
        return;
      }
    }
    readInFlight = true;
    hostUnsupported = false;
    pushDuringRead = null;
    // Listen before the answer arrives so no change made during or after this read is missed (rule 2).
    startListening();
    const seqAtReadStart = localMutationSeq;
    if (state.hostSyncStatus !== "syncing") {
      setState({ ...state, hostSyncStatus: "syncing" });
    }
    void client.readAppearance().then(
      (answer) => {
        readInFlight = false;
        if (disposed || activePort !== port) return;
        if (answer.ok) {
          const pushed = pushDuringRead;
          pushDuringRead = null;
          if (pushed && !sameHostAppearance(pushed, answer.value)) {
            // Another window changed the host during this read, so the answer may be older than that change. Never
            // reconcile against it: a stale pristine answer would upload this window's cached appearance over the
            // other window's change. Read again and reconcile against the fresh answer.
            syncFromHost();
            return;
          }
          if (pendingSaves > 0) {
            // This window's own write is still unanswered (rule 1): keep the local state and read again once it settles.
            refreshQueued = true;
            if (state.hostSyncStatus !== "synced") setState({ ...state, hostSyncStatus: "synced" });
            return;
          }
          reconcileInitialHostRead(answer.value, port, seqAtReadStart);
          runQueuedRefresh();
        } else if (answer.unsupported) {
          hostUnsupported = true;
          stopListening();
          setState({ ...state, hostSyncStatus: "unsupported" });
        } else {
          stopListening();
          setState({ ...state, hostSyncStatus: "local" });
        }
      },
      () => {
        readInFlight = false;
        if (disposed || activePort !== port) return;
        stopListening();
        setState({ ...state, hostSyncStatus: "local" });
      },
    );
  };

  const stopStatus = hasHostStatusWatch
    ? client.watchHostStatus((status) => {
        if (disposed || activePort !== port) return;
        if (status === null) {
          capabilityKnown = false;
          capabilitySupported = false;
          hostUnsupported = true;
          stopListening();
          return;
        }
        capabilityKnown = true;
        const advertised = (status as { readonly appearanceSync?: unknown }).appearanceSync === true;
        const reviewSupported = (status as { readonly appearanceReview?: unknown }).appearanceReview === true;
        if (reviewSupported !== state.reviewSupported) setState({ ...state, reviewSupported });
        const becameSupported = !capabilitySupported && advertised;
        capabilitySupported = advertised;
        hostUnsupported = !advertised;
        if (!advertised) {
          stopListening();
          if (state.hostSyncStatus !== "unsupported") {
            setState({ ...state, hostSyncStatus: "unsupported" });
          }
          return;
        }
        if (becameSupported || state.hostSyncStatus !== "synced") {
          syncFromHost();
        }
      })
    : () => {};

  const stopConn = client.subscribe(() => {
    if (disposed || activePort !== port) return;
    const nextConnection = client.getSnapshot().connection;
    if (nextConnection === lastConnection) return;
    lastConnection = nextConnection;
    syncFromHost();
  });

  const teardownConnection = () => {
    disposed = true;
    stopListening();
    stopStatus();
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
  localMutationSeq = 0;
  state = SERVER_SNAPSHOT;
  applyMachineColorToDom(null);
  emit();
}
