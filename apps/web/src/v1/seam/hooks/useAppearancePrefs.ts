// GOAT 2 seam (Wave 6-W3, Part 6 Appearance): applies live appearance CSS variables and data attributes
// onto document.documentElement from ClientSettings (interface/code font sizes, chat width, diff color scheme,
// high contrast) plus device-local reduced-motion preference, adapted from GOAT 1 appearanceFonts.ts
// & AppearanceSettingsPanel.tsx @916b5ccc1b2 (see docs/PROVENANCE.md).
import { useSyncExternalStore } from "react";
import {
  DEFAULT_APPEARANCE_CONTRAST,
  DEFAULT_CLIENT_SETTINGS,
  DEFAULT_CODE_FONT_SIZE,
  DEFAULT_INTERFACE_FONT_SIZE,
  MAX_CODE_FONT_SIZE,
  MAX_INTERFACE_FONT_SIZE,
  MIN_CODE_FONT_SIZE,
  MIN_INTERFACE_FONT_SIZE,
  type ChatWidth,
  type ClientSettings,
} from "@goat/contracts";
import { getClientSettings, subscribeClientSettings, updateClientSettings } from "./useSettings.ts";
import { initializeTheme } from "./useTheme.ts";

export const REDUCED_MOTION_STORAGE_KEY = "goat2:reduced-motion";
export const HIGH_CONTRAST_VALUE = 135;

const reducedMotionListeners = new Set<() => void>();
let cachedReducedMotion: boolean | null = null;
let clientSettingsUnsubscribe: (() => void) | null = null;
let storageListenerBound = false;

function readStoredReducedMotion(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return window.localStorage.getItem(REDUCED_MOTION_STORAGE_KEY) === "true";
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

function clampInt(value: number, min: number, max: number, fallback: number): number {
  if (!Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, Math.round(value)));
}

/** Syncs all live appearance CSS custom properties and data attributes to document.documentElement. */
export function applyAppearanceDom(): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  if (!root) return;

  const settings = getClientSettings();
  const interfaceSize = clampInt(
    settings.fontSizeInterface,
    MIN_INTERFACE_FONT_SIZE,
    MAX_INTERFACE_FONT_SIZE,
    DEFAULT_INTERFACE_FONT_SIZE,
  );
  if (interfaceSize === DEFAULT_INTERFACE_FONT_SIZE) {
    root.style.removeProperty("font-size");
  } else {
    root.style.fontSize = `${interfaceSize}px`;
  }

  const codeSize = clampInt(
    settings.fontSizeCode,
    MIN_CODE_FONT_SIZE,
    MAX_CODE_FONT_SIZE,
    DEFAULT_CODE_FONT_SIZE,
  );
  root.style.setProperty("--font-size-code", `${codeSize}px`);
  root.style.setProperty("--diffs-font-size", `${codeSize}px`);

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
}

function handleReducedMotionStorage(event: StorageEvent): void {
  if (event.key !== null && event.key !== REDUCED_MOTION_STORAGE_KEY) return;
  cachedReducedMotion = event.newValue === "true";
  applyAppearanceDom();
  for (const listener of reducedMotionListeners) listener();
}

/** Bootstraps theme + live appearance DOM variables and keeps them synced with client settings changes. */
export function initializeAppearance(): void {
  initializeTheme();
  applyAppearanceDom();
  if (clientSettingsUnsubscribe === null) {
    clientSettingsUnsubscribe = subscribeClientSettings(() => {
      applyAppearanceDom();
    });
  }
  if (!storageListenerBound && typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("storage", handleReducedMotionStorage);
    storageListenerBound = true;
  }
}

export async function resetAppearancePreferences(): Promise<boolean> {
  const okSettings = await updateClientSettings({
    fontSizeInterface: DEFAULT_CLIENT_SETTINGS.fontSizeInterface,
    fontSizeCode: DEFAULT_CLIENT_SETTINGS.fontSizeCode,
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
  if (storageListenerBound && typeof window !== "undefined" && typeof window.removeEventListener === "function") {
    window.removeEventListener("storage", handleReducedMotionStorage);
    storageListenerBound = false;
  }
  cachedReducedMotion = null;
  if (typeof document !== "undefined" && document.documentElement) {
    const root = document.documentElement;
    root.style.removeProperty("font-size");
    root.style.removeProperty("--font-size-code");
    root.style.removeProperty("--diffs-font-size");
    root.removeAttribute("data-chat-width");
    root.removeAttribute("data-diff-color-scheme");
    root.removeAttribute("data-high-contrast");
    root.removeAttribute("data-reduced-motion");
  }
}
