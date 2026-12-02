// GOAT 2 seam (Wave 6-W3, Part 6 Appearance + #6C Typography): applies live appearance CSS variables and data
// attributes onto document.documentElement from ClientSettings (interface/prompt/code/terminal font families and sizes,
// font smoothing, chat width, diff color scheme, high contrast), host-synced appearance palette state (with localStorage
// cache fallback), plus device-local reduced-motion and advanced-typography preferences, delegating font CSS variable
// application to verbatim-lifted apps/web/src/v1/appearanceFonts.ts (@916b5ccc1b2; see docs/PROVENANCE.md).
import { useSyncExternalStore } from "react";
import {
  DEFAULT_APPEARANCE_CONTRAST,
  DEFAULT_CLIENT_SETTINGS,
  type ChatWidth,
  type ClientSettings,
} from "@goat/contracts";
import {
  TYPOGRAPHY_ADVANCED_STORAGE_KEY,
  applyAppearanceFontVariables,
} from "../../appearanceFonts";
import {
  __resetAppearanceHostSyncForTests,
  connectAppearanceHost,
  getAppearancePaletteState,
  registerAppearanceDomHooks,
  reloadAppearancePaletteFromStorage,
} from "../goat2/appearanceHostSync.ts";
import {
  ACTIVE_THEME_PALETTE_STORAGE_KEY,
  CUSTOM_THEMES_STORAGE_KEY,
  __resetThemePaletteForTests,
  applyThemePaletteToDom,
} from "../goat2/appearanceThemeImport.ts";
import { getClientSettings, subscribeClientSettings, updateClientSettings } from "./useSettings.ts";
import {
  getRenderedAppearance,
  initializeTheme,
  subscribeRenderedAppearance,
} from "./useTheme.ts";

export { connectAppearanceHost };

export const REDUCED_MOTION_STORAGE_KEY = "goat2:reduced-motion";
export const HIGH_CONTRAST_VALUE = 135;

const LOCAL_STORAGE_CHANGE_EVENT = "goat:local_storage_change";

const reducedMotionListeners = new Set<() => void>();
let cachedReducedMotion: boolean | null = null;
let clientSettingsUnsubscribe: (() => void) | null = null;
let renderedAppearanceUnsubscribe: (() => void) | null = null;
let storageListenerBound = false;

function readStoredReducedMotion(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return window.localStorage.getItem(REDUCED_MOTION_STORAGE_KEY) === "true";
  } catch {
    return false;
  }
}

function readTypographyAdvanced(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return window.localStorage.getItem(TYPOGRAPHY_ADVANCED_STORAGE_KEY) === "true";
  } catch {
    return false;
  }
}

export function getReducedMotion(): boolean {
  if (typeof window === "undefined") return false;
  if (cachedReducedMotion === null) {
    cachedReducedMotion = readStoredReducedMotion();
  }
  return cachedReducedMotion;
}

export function setReducedMotion(enabled: boolean): boolean {
  const next = Boolean(enabled);
  cachedReducedMotion = next;
  let persisted = true;
  if (typeof window !== "undefined") {
    try {
      if (next) {
        window.localStorage.setItem(REDUCED_MOTION_STORAGE_KEY, "true");
      } else {
        window.localStorage.removeItem(REDUCED_MOTION_STORAGE_KEY);
      }
    } catch {
      persisted = false;
    }
  }
  applyAppearanceDom();
  for (const listener of reducedMotionListeners) listener();
  return persisted;
}

export function subscribeReducedMotion(listener: () => void): () => void {
  reducedMotionListeners.add(listener);
  return () => {
    reducedMotionListeners.delete(listener);
  };
}

export function useReducedMotion(): boolean {
  return useSyncExternalStore(subscribeReducedMotion, getReducedMotion, () => false);
}

function sanitizeFontFamilyInput(value: unknown): string {
  if (typeof value !== "string") return "";
  // Strip ASCII control characters, backslashes, and stray quote characters so corrupted localStorage
  // values cannot throw or inject unexpected CSS syntax when applyAppearanceFontVariables runs.
  return value.replace(/[\u0000-\u001f\u007f\\"'`]/g, "").trim();
}

/** Syncs all live appearance CSS custom properties and data attributes to document.documentElement. */
export function applyAppearanceDom(): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  if (!root) return;

  const settings = getClientSettings();
  applyAppearanceFontVariables(root, {
    sans: sanitizeFontFamilyInput(settings.fontFamilySans),
    code: sanitizeFontFamilyInput(settings.fontFamilyCode),
    composer: sanitizeFontFamilyInput(settings.fontFamilyComposer),
    sizeInterface: settings.fontSizeInterface,
    sizePrompt: settings.fontSizePrompt,
    sizeCode: settings.fontSizeCode,
    smoothing: Boolean(settings.fontSmoothing),
    separate: readTypographyAdvanced(),
  });

  // Mirror custom font-family stacks onto --goat2-font-sans / --goat2-font-mono so [data-v1]
  // surfaces inherit runtime overrides cleanly despite Tailwind @theme scoping :root -> [data-v1].
  const appliedSans = root.style.getPropertyValue("--font-sans");
  if (appliedSans) {
    root.style.setProperty("--goat2-font-sans", appliedSans);
  } else {
    root.style.removeProperty("--goat2-font-sans");
  }
  const appliedMono = root.style.getPropertyValue("--font-mono");
  if (appliedMono) {
    root.style.setProperty("--goat2-font-mono", appliedMono);
  } else {
    root.style.removeProperty("--goat2-font-mono");
  }

  const chatWidth: ChatWidth =
    settings.chatWidth === "wide" || settings.chatWidth === "full" ? settings.chatWidth : "comfortable";
  if (chatWidth === "comfortable") {
    root.removeAttribute("data-chat-width");
  } else {
    root.setAttribute("data-chat-width", chatWidth);
  }

  const diffScheme: ClientSettings["diffColorScheme"] =
    settings.diffColorScheme === "blue-orange" ? "blue-orange" : "red-green";
  if (diffScheme === "blue-orange") {
    root.setAttribute("data-diff-color-scheme", "blue-orange");
  } else {
    root.removeAttribute("data-diff-color-scheme");
  }

  const highContrast = settings.appearanceContrast > DEFAULT_APPEARANCE_CONTRAST;
  if (highContrast) {
    root.setAttribute("data-high-contrast", "true");
  } else {
    root.removeAttribute("data-high-contrast");
  }

  if (getReducedMotion()) {
    root.setAttribute("data-reduced-motion", "true");
  } else {
    root.removeAttribute("data-reduced-motion");
  }

  const paletteState = getAppearancePaletteState();
  applyThemePaletteToDom(
    paletteState.activePaletteId,
    getRenderedAppearance(),
    paletteState.customThemes,
    paletteState.environmentTheme,
  );
}

registerAppearanceDomHooks({ applyDom: applyAppearanceDom });

function handleStorageEvent(event: StorageEvent): void {
  if (event.key === null || event.key === REDUCED_MOTION_STORAGE_KEY) {
    cachedReducedMotion = event.key === null ? readStoredReducedMotion() : event.newValue === "true";
    applyAppearanceDom();
    for (const listener of reducedMotionListeners) listener();
    return;
  }
  if (event.key === TYPOGRAPHY_ADVANCED_STORAGE_KEY) {
    applyAppearanceDom();
    return;
  }
  if (
    event.key === ACTIVE_THEME_PALETTE_STORAGE_KEY ||
    event.key === CUSTOM_THEMES_STORAGE_KEY
  ) {
    reloadAppearancePaletteFromStorage();
  }
}

function handleLocalStorageChangeEvent(event: Event): void {
  const detail = (event as CustomEvent<{ readonly key?: string }>).detail;
  if (detail?.key === TYPOGRAPHY_ADVANCED_STORAGE_KEY) {
    applyAppearanceDom();
  }
}

/** Bootstraps theme + live appearance DOM variables and keeps them synced with client settings changes. */
export function initializeAppearance(): void {
  initializeTheme();
  reloadAppearancePaletteFromStorage();
  applyAppearanceDom();
  if (clientSettingsUnsubscribe === null) {
    clientSettingsUnsubscribe = subscribeClientSettings(() => {
      applyAppearanceDom();
    });
  }
  if (renderedAppearanceUnsubscribe === null) {
    renderedAppearanceUnsubscribe = subscribeRenderedAppearance(() => {
      applyAppearanceDom();
    });
  }
  if (!storageListenerBound && typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("storage", handleStorageEvent);
    window.addEventListener(LOCAL_STORAGE_CHANGE_EVENT, handleLocalStorageChangeEvent);
    storageListenerBound = true;
  }
}

export async function resetAppearancePreferences(): Promise<boolean> {
  const okSettings = await updateClientSettings({
    fontFamilySans: DEFAULT_CLIENT_SETTINGS.fontFamilySans,
    fontFamilyCode: DEFAULT_CLIENT_SETTINGS.fontFamilyCode,
    fontFamilyComposer: DEFAULT_CLIENT_SETTINGS.fontFamilyComposer,
    fontFamilyTerminal: DEFAULT_CLIENT_SETTINGS.fontFamilyTerminal,
    fontSizeInterface: DEFAULT_CLIENT_SETTINGS.fontSizeInterface,
    fontSizePrompt: DEFAULT_CLIENT_SETTINGS.fontSizePrompt,
    fontSizeCode: DEFAULT_CLIENT_SETTINGS.fontSizeCode,
    fontSizeTerminal: DEFAULT_CLIENT_SETTINGS.fontSizeTerminal,
    fontSmoothing: DEFAULT_CLIENT_SETTINGS.fontSmoothing,
    wordWrap: DEFAULT_CLIENT_SETTINGS.wordWrap,
    chatWidth: DEFAULT_CLIENT_SETTINGS.chatWidth,
    diffColorScheme: DEFAULT_CLIENT_SETTINGS.diffColorScheme,
    appearanceContrast: DEFAULT_CLIENT_SETTINGS.appearanceContrast,
  });
  const okMotion = setReducedMotion(false);
  return okSettings && okMotion;
}

export function __resetAppearancePrefsForTests(): void {
  if (clientSettingsUnsubscribe !== null) {
    clientSettingsUnsubscribe();
    clientSettingsUnsubscribe = null;
  }
  if (renderedAppearanceUnsubscribe !== null) {
    renderedAppearanceUnsubscribe();
    renderedAppearanceUnsubscribe = null;
  }
  if (storageListenerBound && typeof window !== "undefined" && typeof window.removeEventListener === "function") {
    window.removeEventListener("storage", handleStorageEvent);
    window.removeEventListener(LOCAL_STORAGE_CHANGE_EVENT, handleLocalStorageChangeEvent);
    storageListenerBound = false;
  }
  cachedReducedMotion = null;
  __resetAppearanceHostSyncForTests();
  __resetThemePaletteForTests();
  if (typeof document !== "undefined" && document.documentElement) {
    const root = document.documentElement;
    root.style.removeProperty("font-size");
    root.style.removeProperty("--font-sans");
    root.style.removeProperty("--font-mono");
    root.style.removeProperty("--goat2-font-sans");
    root.style.removeProperty("--goat2-font-mono");
    root.style.removeProperty("--font-composer");
    root.style.removeProperty("--list-marker-sans");
    root.style.removeProperty("--font-size-prompt");
    root.style.removeProperty("--font-size-code");
    root.style.removeProperty("--diffs-font-size");
    root.style.removeProperty("-webkit-font-smoothing");
    root.removeAttribute("data-chat-width");
    root.removeAttribute("data-diff-color-scheme");
    root.removeAttribute("data-high-contrast");
    root.removeAttribute("data-reduced-motion");
  }
}
