// Pure Electron-runtime-free cross-OS window chrome helpers for non-macOS menu bar hiding,
// live background/overlay symbol contrast sync, Linux Wayland/X11 CSD fallback safety (for popouts),
// and HiDPI DIP display work-area sanitization. Read-only consumer of DesktopWindowAppearance.ts.
import type * as Electron from "electron";
import { getWindowTitleBarOptions, normalizeWindowBackground } from "./DesktopWindowAppearance.ts";

const LIGHT_SYMBOL_COLOR = "#1f2937";
const DARK_SYMBOL_COLOR = "#f8fafc";

const LINUX_TILING_WMS = new Set([
  "i3",
  "sway",
  "hyprland",
  "bspwm",
  "dwm",
  "xmonad",
  "awesome",
  "qtile",
  "river",
  "niri",
]);

export interface MenuBarWindowLike {
  isDestroyed(): boolean;
  setAutoHideMenuBar?(hide: boolean): void;
  setMenuBarVisibility?(visible: boolean): void;
}

/**
 * Enforces autoHideMenuBar + hidden visibility on Windows and Linux so native Win32/GTK menu bars
 * stay Alt-accessible and never appear below custom titlebars (including after menu refreshes or popups).
 */
export function applyNonMacMenuBarPolicy(win: MenuBarWindowLike | undefined, platform: NodeJS.Platform): void {
  if (platform === "darwin" || win === undefined || win.isDestroyed()) return;
  win.setAutoHideMenuBar?.(true);
  win.setMenuBarVisibility?.(false);
}

function isDarkHexColor(hex: string): boolean {
  const r = Number.parseInt(hex.slice(1, 3), 16) / 255;
  const g = Number.parseInt(hex.slice(3, 5), 16) / 255;
  const b = Number.parseInt(hex.slice(5, 7), 16) / 255;
  const linear = (channel: number) => (channel <= 0.03928 ? channel / 12.92 : Math.pow((channel + 0.055) / 1.055, 2.4));
  const luminance = 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
  return luminance < 0.45;
}

export interface SurfaceWindowLike {
  isDestroyed(): boolean;
  setBackgroundColor?(backgroundColor: string): void;
  setTitleBarOverlay?(options: { readonly symbolColor?: string }): void;
}

/**
 * Syncs the native window backing color (preventing white/stale flash on resize, reload, or theme switch)
 * and updates non-macOS WCO symbolColor only (omitting color/height to stay disjoint from WinWCO-L).
 */
export function syncWindowSurfaceAppearance(
  win: SurfaceWindowLike | undefined,
  rawColor: unknown,
  platform: NodeJS.Platform,
): boolean {
  if (win === undefined || win.isDestroyed()) return false;
  const color = normalizeWindowBackground(rawColor);
  if (color === null) return false;
  win.setBackgroundColor?.(color);
  if (platform !== "darwin" && typeof win.setTitleBarOverlay === "function") {
    const symbolColor = isDarkHexColor(color) ? DARK_SYMBOL_COLOR : LIGHT_SYMBOL_COLOR;
    try {
      win.setTitleBarOverlay({ symbolColor });
    } catch {
      // Windows/Linux windows without an active titleBarOverlay (e.g. native frame fallback) throw here.
    }
  }
  return true;
}

function isLinuxTilingWindowManager(env: Readonly<Record<string, string | undefined>>): boolean {
  if (env.SWAYSOCK?.trim() || env.HYPRLAND_INSTANCE_SIGNATURE?.trim() || env.I3SOCK?.trim()) return true;
  const desktopTokens = [env.XDG_CURRENT_DESKTOP, env.DESKTOP_SESSION]
    .filter((value): value is string => typeof value === "string" && value.trim().length > 0)
    .flatMap((value) => value.toLowerCase().split(/[:;\s,/]+/u));
  return desktopTokens.some((token) => LINUX_TILING_WMS.has(token));
}

function prefersLinuxNativeFrame(env: Readonly<Record<string, string | undefined>>): boolean {
  const optOut = env.GOAT2_LINUX_NATIVE_FRAME?.trim().toLowerCase();
  if (optOut === "1" || optOut === "true" || optOut === "yes") return true;
  return isLinuxTilingWindowManager(env);
}

/**
 * Resolves BrowserWindow chrome options for thread popouts, delegating to DesktopWindowAppearance on
 * macOS/Windows and standard Linux desktops while safely falling back to native frames on Linux tiling
 * WMs or explicit GOAT2_LINUX_NATIVE_FRAME=1 opt-outs where CSD/WCO breaks.
 */
export function resolvePopoutWindowChromeOptions(input: {
  readonly platform: NodeJS.Platform;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly shouldUseDarkColors: boolean;
}): Pick<Electron.BrowserWindowConstructorOptions, "titleBarOverlay" | "titleBarStyle" | "trafficLightPosition"> {
  if (input.platform === "linux" && prefersLinuxNativeFrame(input.env)) {
    return {};
  }
  return getWindowTitleBarOptions(input.shouldUseDarkColors, input.platform);
}

export interface DisplayMetricsLike {
  readonly workArea?: Partial<Electron.Rectangle> | undefined;
  readonly bounds?: Partial<Electron.Rectangle> | undefined;
  readonly scaleFactor?: number | undefined;
}

function toValidDipRect(rect: Partial<Electron.Rectangle> | undefined): Electron.Rectangle | null {
  if (rect === undefined) return null;
  const { x, y, width, height } = rect;
  if (
    typeof x !== "number" ||
    typeof y !== "number" ||
    typeof width !== "number" ||
    typeof height !== "number" ||
    !Number.isFinite(x) ||
    !Number.isFinite(y) ||
    !Number.isFinite(width) ||
    !Number.isFinite(height) ||
    width <= 0 ||
    height <= 0
  ) {
    return null;
  }
  return {
    x: Math.round(x),
    y: Math.round(y),
    width: Math.max(1, Math.round(width)),
    height: Math.max(1, Math.round(height)),
  };
}

/**
 * Sanitizes Electron DIP display workAreas (already in DIPs under fractional HiDPI scaling; never divide
 * by scaleFactor), falling back to bounds when Wayland hotplug reports a degenerate zero workArea.
 */
export function sanitizeDisplayWorkAreas(displays: readonly DisplayMetricsLike[]): Electron.Rectangle[] {
  const areas: Electron.Rectangle[] = [];
  for (const display of displays) {
    const valid = toValidDipRect(display.workArea) ?? toValidDipRect(display.bounds);
    if (valid !== null) areas.push(valid);
  }
  return areas;
}
