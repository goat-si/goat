import type * as Electron from "electron";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { MACOS_WINDOW_BUTTON_RADIUS, MACOS_WINDOW_BUTTON_X } from "./macosWindowButtons.ts";

export { MACOS_WINDOW_BUTTON_RADIUS, MACOS_WINDOW_BUTTON_X } from "./macosWindowButtons.ts";

const TITLEBAR_HEIGHT = 40;
// Keep in sync with --workspace-topbar-height in apps/web/src/index.css.
export const MACOS_WORKSPACE_TOPBAR_HEIGHT = 40;

const TITLEBAR_COLOR = "#01000000"; // #00000000 does not work correctly on Linux
const TITLEBAR_LIGHT_SYMBOL_COLOR = "#1f2937";
const TITLEBAR_DARK_SYMBOL_COLOR = "#f8fafc";

type WindowTitleBarOptions = Pick<
  Electron.BrowserWindowConstructorOptions,
  "titleBarOverlay" | "titleBarStyle" | "trafficLightPosition"
>;

// --goat2-bg in apps/web/src/app.css (html, body background): the colour the page paints before any palette.
export const DEFAULT_DARK_WINDOW_BACKGROUND = "#0B0B0D";
export const DEFAULT_LIGHT_WINDOW_BACKGROUND = "#F1F2F4";

/** The page's last palette background (did-change-theme-color) and whether the OS was dark when it was reported. */
export interface KeptWindowBackground {
  readonly color: string;
  readonly dark: boolean;
}

// A system theme may have switched palettes since the last window closed.
export function getInitialWindowBackgroundColor(
  shouldUseDarkColors: boolean,
  kept: KeptWindowBackground | null = null,
): string {
  const color = kept && kept.dark === shouldUseDarkColors ? normalizeWindowBackground(kept.color) : null;
  return color ?? (shouldUseDarkColors ? DEFAULT_DARK_WINDOW_BACKGROUND : DEFAULT_LIGHT_WINDOW_BACKGROUND);
}

export function normalizeWindowBackground(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const value = raw.trim().toLowerCase();
  return /^#[0-9a-f]{6}$/.test(value) ? value : null;
}

function srgbLinearChannel(byte: number): number {
  const s = byte / 255;
  return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
}

// Black and white symbols have equal WCAG contrast at about 0.179 relative luminance.
export function isDarkWindowBackground(raw: unknown): boolean | null {
  const hex = normalizeWindowBackground(raw);
  if (hex === null) return null;
  const r = srgbLinearChannel(Number.parseInt(hex.slice(1, 3), 16));
  const g = srgbLinearChannel(Number.parseInt(hex.slice(3, 5), 16));
  const b = srgbLinearChannel(Number.parseInt(hex.slice(5, 7), 16));
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return luminance < 0.179;
}

export function readWindowBackground(file: string): KeptWindowBackground | null {
  try {
    const raw: unknown = JSON.parse(readFileSync(file, "utf8"));
    if (typeof raw !== "object" || raw === null) return null;
    const { backgroundColor, dark } = raw as Record<string, unknown>;
    const color = normalizeWindowBackground(backgroundColor);
    return color && typeof dark === "boolean" ? { color, dark } : null;
  } catch {
    return null;
  }
}

export function writeWindowBackground(file: string, kept: KeptWindowBackground): void {
  const temporary = `${file}.tmp`;
  writeFileSync(temporary, JSON.stringify({ backgroundColor: kept.color, dark: kept.dark }));
  renameSync(temporary, file);
}

interface ThemeColorSource {
  on(event: "did-change-theme-color", listener: (event: unknown, color: string | null) => void): unknown;
}

// Electron reports null on navigation. Keep the last colour in case the page crashes
// or starts in safe mode before it supplies a new theme colour.
export function rememberWindowBackground(
  contents: ThemeColorSource,
  file: string,
  isDark: () => boolean,
  log: (line: string) => void = () => {},
): void {
  let last = readWindowBackground(file);
  contents.on("did-change-theme-color", (_event, raw) => {
    const color = normalizeWindowBackground(raw);
    if (color === null) return;
    const next = { color, dark: isDark() };
    if (next.color === last?.color && next.dark === last.dark) return;
    try {
      writeWindowBackground(file, next);
      last = next;
    } catch (error) {
      log(`window background: could not save ${file}: ${error instanceof Error ? error.message : String(error)}`);
    }
  });
}

export function getWindowTitleBarOptions(
  shouldUseDarkColors: boolean,
  platform: NodeJS.Platform,
): WindowTitleBarOptions {
  if (platform === "darwin") {
    return {
      titleBarStyle: "hiddenInset",
      trafficLightPosition: macosWindowButtonPosition(1),
    };
  }

  return {
    titleBarStyle: "hidden",
    titleBarOverlay: {
      color: TITLEBAR_COLOR,
      height: TITLEBAR_HEIGHT,
      symbolColor: shouldUseDarkColors ? TITLEBAR_DARK_SYMBOL_COLOR : TITLEBAR_LIGHT_SYMBOL_COLOR,
    },
  };
}

// Native buttons stay the same size. Clamp the vertical offset at low zoom.
export function macosWindowButtonPosition(zoomFactor: number): { x: number; y: number } {
  const zoom = Number.isFinite(zoomFactor) && zoomFactor > 0 ? zoomFactor : 1;
  return {
    x: MACOS_WINDOW_BUTTON_X,
    y: Math.max(0, Math.round((MACOS_WORKSPACE_TOPBAR_HEIGHT * zoom) / 2 - MACOS_WINDOW_BUTTON_RADIUS)),
  };
}

// Lifted from v1 apps/desktop/src/window/DesktopWindow.ts (syncMacosWindowButtons): keeps the
// buttons centred in the top bar when the app zoom changes. It only sets the position (no frame resize), so it is safe
// on Tahoe's scene-backed windows, where a reentrant setSize/setBounds "jiggle" can deadlock AppKit.
export function syncMacosWindowButtons(window: Electron.BrowserWindow): void {
  if (window.isDestroyed() || window.isFullScreen()) return;
  window.setWindowButtonPosition(macosWindowButtonPosition(window.webContents.getZoomFactor()));
}

export function syncTitleBarOverlay(
  window: Electron.BrowserWindow,
  shouldUseDarkColors: boolean,
  platform: NodeJS.Platform,
): boolean {
  if (platform === "darwin" || window.isDestroyed()) return false;
  if (typeof window.setTitleBarOverlay !== "function") return false;
  const { titleBarOverlay } = getWindowTitleBarOptions(shouldUseDarkColors, platform);
  if (typeof titleBarOverlay !== "object" || titleBarOverlay === null) return false;
  try {
    window.setTitleBarOverlay(titleBarOverlay);
    return true;
  } catch {
    return false;
  }
}
