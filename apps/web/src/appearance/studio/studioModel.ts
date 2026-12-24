// The Theme Studio's draft: a complete theme that only this window shows until the person keeps it. Pure, apart from
// saveStudioTheme, which writes it to the host or, for an older one, partly to this device.
import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import {
  addImportedCustomTheme,
  addImportedCustomThemeThroughHost,
  getAppearancePaletteState,
  removeImportedCustomTheme,
  setActiveThemePalette,
  setThemePreview,
  type AppearancePaletteSnapshot,
} from "../../appearanceHostSync.ts";
import {
  DEFAULT_THEME_PALETTE_ID,
  MIN_IMPORT_CONTRAST,
  computeCompositedContrast,
  parseColorToRgba,
  resolvePaletteColors,
  type ImportedThemePalette,
} from "../../appearanceThemeImport.ts";
import { toHexColor } from "../../appearancePaletteTokens.ts";
import { BUILT_IN_THEMES, GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "../../lib/themePaletteColors.ts";
import { findThemeCssProblem, type ThemeCssProblem } from "../../lib/themeCssSanitizer.ts";
import { hasDeviceImage, setDeviceThemeExtras } from "../themeDeviceExtras.ts";
import { deleteDeviceBackground, readDeviceBackground, storeDeviceBackground } from "../themeBackground.ts";
import { deleteThemeBackground, putThemeBackground } from "../themeStudioApi.ts";

export const COLOR_AREAS = {
  base: ["canvas", "surface", "surfaceRaised", "surfaceOverlay", "chrome", "border"],
  text: ["text", "mutedForeground", "placeholder"],
  accent: ["accent", "accentForeground", "messageAction", "messageActionForeground"],
  sidebar: ["sidebar", "sidebarForeground", "sidebarRowHover", "sidebarRowSelected"],
  message: ["messageSurface", "messageForeground", "codeBackground", "codeForeground"],
} as const;
export type ColorArea = keyof typeof COLOR_AREAS;
export type StudioColorRole = (typeof COLOR_AREAS)[ColorArea][number];

/** The color the studio edits for a role a hook names. Roles without a field open the nearest one that has. */
export function studioRole(role: string): StudioColorRole {
  const roles: readonly StudioColorRole[] = Object.values(COLOR_AREAS).flat();
  const near: Readonly<Record<string, StudioColorRole>> = { input: "border", accentSurface: "surfaceRaised" };
  return roles.find((known) => known === role) ?? near[role] ?? "canvas";
}

const stock = (mode: ThemeAppearance): Readonly<Record<string, string>> =>
  mode === "dark" ? GOAT_DARK_THEME_COLORS : GOAT_LIGHT_THEME_COLORS;

function hexColors(colors: Readonly<Record<string, string>>): Record<string, string> {
  return Object.fromEntries(
    Object.entries(colors).map(([role, value]) => {
      const color = parseColorToRgba(value);
      return [role, color && color.a >= 1 ? toHexColor(color) : value];
    }),
  );
}

export function freeThemeId(label: string, taken: ReadonlySet<string>): string {
  const slug = label.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 48) || "theme";
  for (let suffix = 1; ; suffix += 1) {
    const id = `custom-${slug}${suffix === 1 ? "" : `-${suffix}`}`;
    if (!taken.has(id)) return id;
  }
}

/** The person's own theme on screen, or a copy of the palette on screen, which GOAT owns. */
export function startingTheme(state: AppearancePaletteSnapshot, copyName: (name: string) => string, stockName: string): ImportedThemePalette {
  const { activePaletteId: id, customThemes, environmentTheme } = state;
  const builtIn = BUILT_IN_THEMES.find((theme) => theme.id === id);
  const own = builtIn ? undefined : customThemes.find((theme) => theme.id === id);
  if (own) return own;
  const source = builtIn ?? (environmentTheme?.id === id ? environmentTheme : null);
  const label = copyName(source?.label ?? stockName);
  const paletteId = source ? id : DEFAULT_THEME_PALETTE_ID;
  const half = (mode: ThemeAppearance) =>
    hexColors({ ...stock(mode), ...resolvePaletteColors(paletteId, mode, customThemes, environmentTheme) });
  const { css, marks, variantMarks } = source && "source" in source ? source : { css: undefined, marks: undefined, variantMarks: undefined };
  return {
    id: freeThemeId(label, new Set(customThemes.map((theme) => theme.id))),
    label,
    appearance: "light",
    colors: half("light"),
    variants: { light: half("light"), dark: half("dark") },
    ...(css ? { css } : {}),
    ...(marks ? { marks } : {}),
    ...(variantMarks ? { variantMarks } : {}),
    source: "native-json",
  };
}

export function colorsOf(theme: ImportedThemePalette, mode: ThemeAppearance): Readonly<Record<string, string>> {
  return { ...stock(mode), ...(theme.variants?.[mode] ?? (theme.appearance === mode ? theme.colors : {})) };
}

export function withColor(theme: ImportedThemePalette, mode: ThemeAppearance, role: string, value: string): ImportedThemePalette {
  const colors = { ...colorsOf(theme, mode), [role]: value };
  return {
    ...theme,
    ...(theme.appearance === mode ? { colors } : {}),
    variants: { ...theme.variants, [mode]: colors },
  };
}

export type StudioProblem =
  | { readonly kind: "contrast"; readonly mode: ThemeAppearance; readonly ratio: number }
  | { readonly kind: "css"; readonly problem: ThemeCssProblem }
  | { readonly kind: "name" };

/** What stops a draft from being shown. The host and the next start refuse the same things. */
export function draftProblem(theme: ImportedThemePalette): StudioProblem | null {
  if (theme.label.trim().length === 0) return { kind: "name" };
  for (const mode of ["light", "dark"] as const) {
    const colors = colorsOf(theme, mode);
    const canvas = parseColorToRgba(colors["canvas"] ?? "");
    const text = parseColorToRgba(colors["text"] ?? "");
    const ratio = canvas && text ? computeCompositedContrast(canvas, text) : 0;
    if (ratio < MIN_IMPORT_CONTRAST) return { kind: "contrast", mode, ratio };
  }
  const problem = theme.css ? findThemeCssProblem(theme.css) : null;
  return problem ? { kind: "css", problem } : null;
}

/** The theme as the JSON editor shows it. The id and the image's address are GOAT's. */
export function themeToJson(theme: ImportedThemePalette): string {
  const { label, appearance, colors, variants, css, marks, variantMarks } = theme;
  const half = (mode: ThemeAppearance) => {
    const own = variants?.[mode];
    const modeMarks = variantMarks?.[mode];
    return own ? { [mode]: { ...own, ...(modeMarks ? { marks: modeMarks } : {}) } } : {};
  };
  return JSON.stringify(
    { label, appearance, colors, ...(variants ? { variants: { ...half("light"), ...half("dark") } } : {}), ...(marks ? { marks } : {}), ...(css ? { css } : {}) },
    null,
    2,
  );
}

/** Text after Tab (or Shift+Tab) in an editor: the caret's line, or every selected line, two spaces in or out. */
export function indentLines(text: string, start: number, end: number, out: boolean) {
  if (!out && start === end) return { from: start, to: end, insert: "  ", start: start + 2, end: start + 2 };
  const from = text.lastIndexOf("\n", start - 1) + 1;
  const last = end > start && text.charAt(end - 1) === "\n" ? end - 1 : end;
  const next = text.indexOf("\n", last);
  const to = next < 0 ? text.length : next;
  const lines = text.slice(from, to).split("\n");
  const changed = lines.map((line) => (out ? line.replace(/^ {1,2}|^\t/, "") : `  ${line}`));
  const first = (changed[0]?.length ?? 0) - (lines[0]?.length ?? 0);
  const insert = changed.join("\n");
  return { from, to, insert, start: Math.max(from, start + first), end: Math.max(from, end + insert.length - (to - from)) };
}

export function positionAt(text: string, offset: number): { readonly line: number; readonly column: number } {
  const before = text.slice(0, offset);
  const lineStart = before.lastIndexOf("\n") + 1;
  return { line: before.split("\n").length, column: offset - lineStart + 1 };
}

export function offsetAt(text: string, line: number, column: number): number {
  let start = 0;
  for (let current = 1; current < line; current += 1) {
    const next = text.indexOf("\n", start);
    if (next < 0) return text.length;
    start = next + 1;
  }
  return Math.min(text.length, start + column - 1);
}

/** The image chosen in the studio, before it is saved: null removes the saved one, undefined leaves it. */
export type PendingImage = { readonly file: File; readonly url: string } | null | undefined;
export type SaveResult = { readonly ok: true; readonly device: boolean } | { readonly ok: false; readonly reason: string | null };

const withoutImage = ({ backgroundImage: _image, ...theme }: ImportedThemePalette): ImportedThemePalette => theme;

/** Keeps the draft: on the host with all its parts, or on an older host with the newer parts on this device. */
export async function saveStudioTheme(draft: ImportedThemePalette, image: PendingImage): Promise<SaveResult> {
  const opacity = draft.backgroundImage?.["opacity"];
  try {
    if (!getAppearancePaletteState().studioSupported) {
      let theme = draft;
      if (image) {
        const { file } = image;
        const url = await storeDeviceBackground(draft.id, file);
        theme = { ...draft, backgroundImage: { fileName: file.name, mimeType: file.type, url, ...(opacity === undefined ? {} : { opacity }) } };
      } else if (image === null) {
        await deleteDeviceBackground(draft.id);
        theme = withoutImage(draft);
      }
      const { css, marks, variantMarks, backgroundImage } = theme;
      const parts = { ...(css ? { css } : {}), ...(marks ? { marks } : {}), ...(variantMarks ? { variantMarks } : {}), ...(backgroundImage ? { backgroundImage } : {}) };
      const device = Object.keys(parts).length > 0;
      const kept = setDeviceThemeExtras(theme.id, device ? parts : null);
      return addImportedCustomTheme(theme) && kept ? { ok: true, device } : { ok: false, reason: null };
    }
    // An image this device kept for an older host moves to the host now.
    const moved = image === undefined && hasDeviceImage(draft) ? await readDeviceBackground(draft.id) : null;
    const upload = image?.file ?? moved;
    // The image route takes only a theme the host has, so the theme goes first, still with its saved image.
    const before = getAppearancePaletteState().customThemes.find((item) => item.id === draft.id);
    const plain = upload || image === null ? withoutImage(draft) : draft;
    const savedImage = upload && before && !hasDeviceImage(before) ? before.backgroundImage : undefined;
    const save = async (theme: ImportedThemePalette) => (await addImportedCustomThemeThroughHost(theme)) === "saved";
    if (!(await save(savedImage ? { ...plain, backgroundImage: savedImage } : plain))) return { ok: false, reason: null };
    if (upload) {
      let placed = false;
      try {
        const saved = await putThemeBackground(draft.id, upload);
        placed = await save({ ...plain, backgroundImage: { ...saved, ...(opacity === undefined ? {} : { opacity }) } });
      } finally {
        // Without its image the change is not what the person kept, so the theme goes back to what it was.
        if (!placed) await (before ? save(before) : removeImportedCustomTheme(draft.id));
      }
      if (!placed) return { ok: false, reason: null };
    }
    // The theme no longer names a removed image. A file left behind on the host changes nothing on screen.
    if (image === null) await deleteThemeBackground(draft.id).catch(() => {});
    setDeviceThemeExtras(draft.id, null);
    if (moved) await deleteDeviceBackground(draft.id).catch(() => {});
    setActiveThemePalette(draft.id);
    return { ok: true, device: false };
  } catch (error) {
    return { ok: false, reason: error instanceof Error ? error.message : null };
  } finally {
    setThemePreview(null);
  }
}
