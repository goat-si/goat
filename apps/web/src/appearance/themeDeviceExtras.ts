// Theme parts a host cannot keep (host_status.themeStudio absent: marks, a background image, CSS its sanitizer refuses).
// An older host drops unknown fields and refuses the whole theme list over one stylesheet, so these stay on this device,
// keyed by theme id, and are put back on the themes the host answers with.
import type { ImportedThemePalette } from "../appearanceThemeImport.ts";
import { readThemeExtras, type ThemeExtras } from "./themeExtras.ts";

export const THEME_DEVICE_EXTRAS_STORAGE_KEY = "goat2:theme-device-extras";

export interface DeviceThemeExtras extends ThemeExtras {
  readonly css?: string;
}

let cached: Record<string, DeviceThemeExtras> | null = null;

function all(): Record<string, DeviceThemeExtras> {
  if (cached) return cached;
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(THEME_DEVICE_EXTRAS_STORAGE_KEY) ?? "{}");
    cached = parsed && typeof parsed === "object" ? { ...(parsed as Record<string, DeviceThemeExtras>) } : {};
  } catch {
    cached = {};
  }
  return cached;
}

/** Keeps (or, for null, forgets) a theme's device-only parts. False when this device could not store them. */
export function setDeviceThemeExtras(id: string, extras: DeviceThemeExtras | null): boolean {
  const next = { ...all() };
  if (extras) next[id] = extras;
  else if (id in next) delete next[id];
  else return true;
  cached = next;
  try {
    if (Object.keys(next).length === 0) window.localStorage.removeItem(THEME_DEVICE_EXTRAS_STORAGE_KEY);
    else window.localStorage.setItem(THEME_DEVICE_EXTRAS_STORAGE_KEY, JSON.stringify(next));
    return true;
  } catch {
    return false;
  }
}

export function hasDeviceThemeExtras(id: string): boolean {
  return id in all();
}

/** A theme as the host has it, with this device's parts where the host has none. */
export function withDeviceExtras(theme: ImportedThemePalette): ImportedThemePalette {
  const extras = all()[theme.id];
  if (!extras) return theme;
  return { ...(typeof extras.css === "string" ? { css: extras.css } : {}), ...readThemeExtras(extras), ...theme };
}

/** What an older host may be sent of a theme: no parts it does not know, and no CSS it refused. */
export function withoutStudioParts(theme: ImportedThemePalette): ImportedThemePalette {
  const { marks: _marks, backgroundImage: _backgroundImage, variantMarks: _variantMarks, css, ...rest } = theme;
  return css && all()[theme.id]?.css !== css ? { ...rest, css } : rest;
}

export function __resetDeviceThemeExtrasForTests(): void {
  cached = null;
}
