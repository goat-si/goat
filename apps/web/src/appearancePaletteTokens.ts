// The CSS custom properties a palette paints, in the order the applier sets them (appearanceThemeImport.ts
// applyThemePaletteToDom). Pure: the applier and the boot cache (appearanceBootCache.ts) both read this list, so the
// colours theme-boot.js paints before the app loads are the ones the app paints after it.
import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import { pickReadableForeground, semanticShellTokens } from "./appearancePaletteScope.ts";

/** Every palette property and its value; undefined where the palette has no value. Callers check colour safety. */
export function paletteDeclarations(
  colors: Readonly<Record<string, string>>,
  appearance: ThemeAppearance,
): ReadonlyArray<readonly [string, string | undefined]> {
  const canvas = colors["canvas"];
  const surface = colors["surface"] ?? canvas;
  const surfaceRaised = colors["surfaceRaised"] ?? colors["muted"] ?? surface;
  const surfaceOverlay = colors["surfaceOverlay"] ?? surface;
  const text = colors["text"];
  const textMuted = colors["mutedForeground"] ?? colors["textMuted"];
  const textFaint = colors["placeholder"] ?? colors["secondaryLabel"] ?? textMuted;
  const accent = colors["accent"];
  const accentForeground = colors["accentForeground"];
  const primary = colors["messageAction"] ?? accent;
  const primaryForeground = pickReadableForeground(
    primary,
    colors["messageActionForeground"] ?? accentForeground,
  );
  // Shell primary buttons paint --goat2-ink (text) as background and --goat2-primary-ink as text.
  // Prefer messageActionForeground when messageAction matches text, else canvas, and enforce >= 4.5:1 opaque contrast.
  const preferredOnInk =
    colors["messageAction"] && text && colors["messageAction"].toLowerCase() === text.toLowerCase()
      ? (colors["messageActionForeground"] ?? canvas)
      : (canvas ?? primaryForeground);
  const onInkPrimary = pickReadableForeground(text, preferredOnInk);
  const secondary = colors["secondary"] ?? surfaceRaised;
  const secondaryForeground = colors["secondaryForeground"] ?? text;
  const muted = colors["muted"] ?? surfaceRaised;
  const accentSurface = colors["accentSurface"] ?? secondary;
  const accentSurfaceForeground = colors["accentSurfaceForeground"] ?? text;
  const border = colors["border"];
  const input = colors["input"] ?? border;
  const focus = colors["focus"] ?? accent;
  const sidebar = colors["sidebar"] ?? canvas;
  const sidebarForeground = colors["sidebarForeground"] ?? text;
  const sidebarBorder = colors["sidebarBorder"] ?? border;
  const sidebarMuted = colors["sidebarControlSurface"] ?? muted ?? sidebar;
  const rowHover = colors["sidebarRowHover"] ?? accentSurface;
  const rowActive = colors["sidebarRowActive"] ?? colors["sidebarRowSelected"] ?? surfaceRaised;
  const rowSelected = colors["sidebarRowSelected"] ?? accentSurface ?? secondary;
  const messageBot = colors["messageSurface"] ?? surface;
  const messageForeground = colors["messageForeground"] ?? text;

  return [
    // Lifted [data-v1] semantic tokens
    ["--background", canvas],
    ["--foreground", text],
    ["--card", surface],
    ["--card-foreground", text],
    ["--popover", surfaceOverlay],
    ["--popover-foreground", text],
    ["--primary", primary],
    ["--primary-foreground", primaryForeground],
    ["--secondary", secondary],
    ["--secondary-foreground", secondaryForeground],
    ["--muted", muted],
    ["--muted-foreground", textMuted],
    ["--placeholder", textFaint],
    ["--secondary-label", textFaint],
    ["--icon-muted", colors["iconMuted"] ?? textFaint],
    ["--accent", accentSurface],
    ["--accent-foreground", accentSurfaceForeground],
    ["--border", border],
    ["--input", input],
    ["--ring", focus],
    ["--sidebar", sidebar],
    ["--sidebar-foreground", sidebarForeground],
    ["--sidebar-border", sidebarBorder],
    ["--sidebar-row-hover", rowHover],
    ["--sidebar-row-active", rowActive],
    ["--sidebar-row-selected", rowSelected],
    ["--code-background", colors["codeBackground"] ?? surfaceRaised],
    ["--code-foreground", colors["codeForeground"] ?? text],

    // GOAT 2 shell chrome variables (apps/web/src/app.css)
    ["--goat2-bg", colors["chrome"] ?? (appearance === "dark" ? sidebar : canvas)],
    ["--goat2-canvas", canvas],
    ["--goat2-surface", surface],
    ["--goat2-surface-subtle", surfaceRaised],
    ["--goat2-surface-muted", muted],
    ["--goat2-popover", surfaceOverlay],
    ["--goat2-composer", surfaceRaised],
    ["--goat2-rail", colors["chrome"] ?? sidebar],
    ["--goat2-sidebar", sidebar],
    ["--goat2-sidebar-muted", sidebarMuted],
    ["--goat2-input-bg", colors["input"] ?? surfaceRaised],
    ["--goat2-row-selected", rowSelected],
    ["--goat2-popover-selected", rowSelected],
    ["--goat2-selected-strong", rowSelected],
    ["--goat2-seg-track", muted],
    ["--goat2-seg-active", surfaceRaised],
    ["--goat2-ink", text],
    ["--goat2-ink-soft", text],
    ["--goat2-ink-body", text],
    ["--goat2-ink-secondary", secondaryForeground],
    ["--goat2-muted", textMuted],
    ["--goat2-muted-soft", textMuted],
    ["--goat2-faint", textFaint],
    ["--goat2-border", border],
    ["--goat2-border-soft", border],
    ["--goat2-border-strong", sidebarBorder],
    ["--goat2-input-border", border],
    ["--goat2-line", border],
    ["--goat2-card-border", border],
    ["--goat2-accent-blue", accent],
    ["--goat2-focus-ring", focus],
    ["--goat2-primary-ink", onInkPrimary],
    ["--goat2-message-bot", messageBot],
    ["--goat2-message-user", messageBot],
    ["--goat2-message-user-ink", messageForeground],
    ["--goat2-analysis-bg", canvas],

    // Legacy palette mirror tokens
    ["--goat2-palette-canvas", canvas],
    ["--goat2-palette-surface", surface],
    ["--goat2-palette-text", text],
    ["--goat2-palette-accent", accent],
    ["--goat2-palette-sidebar", sidebar],

    ...semanticShellTokens(colors, appearance),
  ];
}

const THEME_COLOR_META_ATTRIBUTE = "data-goat2-palette";

/** --goat2-bg of the default look (apps/web/src/app.css :root and html.dark), as the page reports it. */
export const DEFAULT_THEME_COLOR: Readonly<Record<ThemeAppearance, string>> = { light: "#f1f2f4", dark: "#0b0b0d" };

/** #rrggbb for channels in 0..1 (appearanceThemeImport.ts parseColorToRgba); alpha is dropped. */
export function toHexColor(rgb: { readonly r: number; readonly g: number; readonly b: number }): string {
  const channel = (value: number) =>
    Math.round(Math.min(1, Math.max(0, value)) * 255)
      .toString(16)
      .padStart(2, "0");
  return `#${channel(rgb.r)}${channel(rgb.g)}${channel(rgb.b)}`;
}

/**
 * Keeps <meta name="theme-color"> equal to the painted background (null removes it). The Desktop shell reads it
 * through did-change-theme-color to paint its next window in that colour before the page loads.
 */
export function syncThemeColorMeta(color: string | null): void {
  if (typeof document === "undefined" || !document.head) return;
  const existing = document.head.querySelector(`meta[name="theme-color"][${THEME_COLOR_META_ATTRIBUTE}]`);
  if (color === null) {
    existing?.remove();
    return;
  }
  if (existing?.getAttribute("content") === color) return;
  const meta = existing ?? document.createElement("meta");
  meta.setAttribute("name", "theme-color");
  meta.setAttribute(THEME_COLOR_META_ATTRIBUTE, "");
  meta.setAttribute("content", color);
  if (!existing) document.head.appendChild(meta);
}

