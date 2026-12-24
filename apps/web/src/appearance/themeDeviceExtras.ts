// Theme parts a host cannot keep (host_status.themeStudio absent: marks, a background image, CSS its sanitizer refuses).
// An older host drops unknown fields and refuses the whole theme list over one stylesheet, so these stay on this device,
// keyed by theme id, and are put back on the themes the host answers with.
import type { ImportedThemePalette } from "../appearanceThemeImport.ts";
import { readThemeExtras, type ThemeExtras } from "./themeExtras.ts";

export const THEME_DEVICE_EXTRAS_STORAGE_KEY = "goat2:theme-device-extras";
/** The address of an image kept in this device's IndexedDB (themeBackground.ts). No host can serve it. */
export const DEVICE_SCHEME = "goat2-device:";

export interface DeviceThemeExtras extends ThemeExtras {
  readonly css?: string;
}
type Extras = Readonly<Record<string, DeviceThemeExtras>>;

let cached: { readonly raw: string | null; readonly value: Extras } | null = null;

// Read again each time: another window of this device writes the same record.
function all(): Extras {
  let raw: string | null = null;
  try {
    raw = window.localStorage.getItem(THEME_DEVICE_EXTRAS_STORAGE_KEY);
    if (cached?.raw === raw) return cached.value;
    const parsed: unknown = JSON.parse(raw ?? "{}");
    cached = { raw, value: parsed && typeof parsed === "object" ? (parsed as Extras) : {} };
  } catch {
    cached = { raw, value: {} };
  }
  return cached.value;
}

/** Keeps (or, for null, forgets) a theme's device-only parts. False when this device could not store them. */
export function setDeviceThemeExtras(id: string, extras: DeviceThemeExtras | null): boolean {
  const { [id]: known, ...others } = all();
  if (JSON.stringify(known ?? null) === JSON.stringify(extras)) return true;
  const next = extras ? { ...others, [id]: extras } : others;
  try {
    if (Object.keys(next).length === 0) window.localStorage.removeItem(THEME_DEVICE_EXTRAS_STORAGE_KEY);
    else window.localStorage.setItem(THEME_DEVICE_EXTRAS_STORAGE_KEY, JSON.stringify(next));
    return true;
  } catch {
    return false;
  }
}

/** A theme as the host answered with it, with this device's parts where the host has none. */
export function withDeviceExtras(theme: ImportedThemePalette, studioSupported: boolean): ImportedThemePalette {
  if (!studioSupported) noteHostCss(theme.id, theme.css);
  const extras = all()[theme.id];
  if (!extras) return theme;
  return { ...(typeof extras.css === "string" ? { css: extras.css } : {}), ...readThemeExtras(extras), ...theme };
}

/** A host with the Theme Studio took these themes with every part. From now on what it lacks was taken away on purpose. */
export function settleDeviceExtras(themes: ReadonlyArray<{ readonly id: string }>): void {
  for (const { id } of themes) {
    const backgroundImage = all()[id]?.backgroundImage;
    // Its image is still only here.
    setDeviceThemeExtras(id, backgroundImage ? { backgroundImage } : null);
  }
}

export function hasDeviceImage(theme: ImportedThemePalette): boolean {
  const url = theme.backgroundImage?.["url"];
  return typeof url === "string" && url.startsWith(DEVICE_SCHEME);
}

// The CSS the connected older host is known to take, by theme id: what it answered with, or is being asked about.
const takenCss = new Map<string, string>();

export function noteHostCss(id: string, css: string | undefined): void {
  if (css === undefined) takenCss.delete(id);
  else takenCss.set(id, css);
}

/** Another host is connected, or the same one was updated: what it takes is not known yet. */
export function forgetHostCss(): void {
  takenCss.clear();
}

/** What a host may be sent of a theme. Any part left out is kept on this device first. */
export function forHost(theme: ImportedThemePalette, studioSupported: boolean): ImportedThemePalette {
  const { marks, backgroundImage, variantMarks, css, ...rest } = theme;
  if (studioSupported) {
    if (!backgroundImage || !hasDeviceImage(theme)) return theme;
    setDeviceThemeExtras(theme.id, { backgroundImage });
    const { backgroundImage: _image, ...sent } = theme;
    return sent;
  }
  const sendCss = css !== undefined && takenCss.get(theme.id) === css;
  const kept = {
    ...(css !== undefined && !sendCss ? { css } : {}),
    ...(marks ? { marks } : {}),
    ...(variantMarks ? { variantMarks } : {}),
    ...(backgroundImage ? { backgroundImage } : {}),
  };
  setDeviceThemeExtras(theme.id, Object.keys(kept).length > 0 ? kept : null);
  return sendCss ? { ...rest, css } : rest;
}

/** Forgets what this device keeps of a removed theme. */
export function forgetDeviceTheme(theme: ImportedThemePalette | undefined): void {
  if (!theme) return;
  setDeviceThemeExtras(theme.id, null);
  if (hasDeviceImage(theme)) void import("./themeBackground.ts").then((m) => m.deleteDeviceBackground(theme.id)).catch(() => {});
}

export function __resetDeviceThemeExtrasForTests(): void {
  cached = null;
  takenCss.clear();
}
