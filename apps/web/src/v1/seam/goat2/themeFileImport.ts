// GOAT 1 theme files into GOAT 2 palettes: VS Code color themes and GOAT 1 theme files are read by GOAT 1's converter
// (lifted vscodeThemeImport.ts @916b5ccc1b2) and become GOAT 2 palette tokens; several files import the way GOAT 1's
// ThemeImportDialog.tsx:276-321 does. A file's theme CSS is kept and must pass the strict sanitizer that later shows
// it, or the file is refused (ThemeImportDialog.tsx:44-47 validateThemeCss). Reading single files and the GOAT 2 role
// JSON format live in appearanceThemeImport.ts.
import type {
  ThemeAppearance,
  ThemeDefinition,
} from "@goat/shared/themePalettes";
import { isThemeCssResourceError } from "../../../../../../packages/v1/shared/src/themeCssErrors.ts";
import { pairVsCodeThemes, resolveThemeLabelCollisions } from "../../vscodeThemeImport.ts";
import { themeColorToHex, themeIdFromName } from "../themePalette.ts";
import {
  MIN_IMPORT_CONTRAST,
  computeCompositedContrast,
  isSafeCssColor,
  parseColorToRgba,
  readThemeCss,
  readThemeSource,
  type ImportedThemePalette,
  type ThemeImportErrorCode,
  type ThemeImportResult,
} from "./appearanceThemeImport.ts";

function toGoat2ThemeColors(colors: Readonly<Record<string, string>>): Record<string, string> {
  return Object.fromEntries(
    Object.entries(colors).map(([role, value]) => [role, themeColorToHex(value) ?? value]),
  );
}

type ThemeImportFailure = { readonly errorCode: ThemeImportErrorCode; readonly detail: string };

function readableColorsOrFailure(colors: Readonly<Record<string, string>>): ThemeImportFailure | null {
  const canvas = colors["canvas"] ?? "";
  const text = colors["text"] ?? "";
  const canvasRgba = isSafeCssColor(canvas) ? parseColorToRgba(canvas) : null;
  const textRgba = isSafeCssColor(text) ? parseColorToRgba(text) : null;
  if (!canvasRgba || !textRgba) {
    return { errorCode: "invalid_color", detail: `canvas: ${canvas}, text: ${text}` };
  }
  const ratio = computeCompositedContrast(canvasRgba, textRgba);
  if (ratio < MIN_IMPORT_CONTRAST) {
    return {
      errorCode: "low_contrast",
      detail: `Canvas/text contrast ratio is ${ratio.toFixed(2)}:1 (minimum ${MIN_IMPORT_CONTRAST.toFixed(1)}:1).`,
    };
  }
  return null;
}

/**
 * Turns a GOAT 1 theme definition (from a VS Code theme or a GOAT 1 theme file, converted by the lifted
 * vscodeThemeImport.ts) into GOAT 2 palette tokens: the same roles, as hex colors, under a custom- id. The canvas/text
 * check matches what the host-sync restore accepts, so an imported theme never disappears on the next start.
 */
export function importedThemeFromDefinition(theme: ThemeDefinition): ThemeImportResult {
  const colors = toGoat2ThemeColors(theme.colors);
  const variants: Partial<Record<ThemeAppearance, Record<string, string>>> = {};
  for (const mode of ["light", "dark"] as const) {
    const variant = theme.variants?.[mode];
    if (variant && mode !== theme.appearance) variants[mode] = toGoat2ThemeColors(variant);
  }
  for (const candidate of [colors, ...Object.values(variants)]) {
    const failure = readableColorsOrFailure(candidate);
    if (failure) return { ok: false, ...failure };
  }
  const css = readThemeCss(theme.css);
  return {
    ok: true,
    theme: {
      id: `custom-${theme.id}`,
      label: theme.label,
      appearance: theme.appearance,
      colors,
      ...(Object.keys(variants).length > 0 ? { variants } : {}),
      ...(css ? { css } : {}),
      source: "editor-json",
    },
  };
}

/**
 * Checks imported theme CSS with GOAT 1's strict [data-goat-theme-root] data-slot sanitizer, the one that shows it
 * (themeCss.ts): null when it is accepted or absent, otherwise why the file is refused. The sanitizer loads only when
 * a file carries CSS; if it cannot load, the file is refused.
 */
async function themeCssFailure(css: string | undefined): Promise<ThemeImportFailure | null> {
  if (css === undefined) return null;
  try {
    const { sanitizeThemeCss } = await import("../../../../../../packages/v1/shared/src/themeCssSanitizer.ts");
    sanitizeThemeCss(css);
    return null;
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    return { errorCode: isThemeCssResourceError(error) ? "css_resource" : "css_invalid", detail };
  }
}

/** Parses standard editor color-theme JSON or GOAT native theme JSON into an ImportedThemePalette, without the CSS check. */
export function parseImportedThemeJson(raw: string, fallbackName?: string): ThemeImportResult {
  const source = readThemeSource(raw, fallbackName);
  if (!("definition" in source)) return source;
  const result = importedThemeFromDefinition(source.definition);
  return result.ok && source.unnamed ? { ...result, unnamed: true } : result;
}

/** Imports one theme file: parseImportedThemeJson, then its CSS must pass the strict sanitizer. */
export async function importThemeJson(raw: string, fallbackName?: string): Promise<ThemeImportResult> {
  const result = parseImportedThemeJson(raw, fallbackName);
  if (!result.ok) return result;
  const failure = await themeCssFailure(result.theme.css);
  return failure ? { ok: false, ...failure } : result;
}

/** Numbers an unnamed theme's label ("VS Code theme 2") until its id is free, so it never replaces another. */
export function withFreeThemeName(
  theme: ImportedThemePalette,
  takenIds: ReadonlySet<string>,
): ImportedThemePalette {
  for (let suffix = 1; suffix < 100; suffix += 1) {
    const label = suffix === 1 ? theme.label : `${theme.label} ${suffix}`;
    const id = `custom-${themeIdFromName(label)}`;
    if (!takenIds.has(id)) return { ...theme, id, label };
  }
  return theme;
}

export interface ThemeFileImportFailure {
  readonly name: string;
  readonly errorCode: ThemeImportErrorCode;
  readonly detail: string;
}

/**
 * Imports several theme files at once, as GOAT 1's ThemeImportDialog.tsx:276-321 does: same-named themes are told
 * apart by their file names and a Light and a Dark VS Code file of one family become one theme with both variants. Each
 * file's CSS is checked before pairing, so a refusal names the file.
 */
export async function importThemeFiles(
  files: ReadonlyArray<{ readonly name: string; readonly text: string }>,
): Promise<{
  readonly themes: ReadonlyArray<ImportedThemePalette>;
  readonly failures: ReadonlyArray<ThemeFileImportFailure>;
}> {
  const themes: ImportedThemePalette[] = [];
  const failures: ThemeFileImportFailure[] = [];
  const definitions: Array<{ theme: ThemeDefinition; sourceName: string }> = [];
  for (const file of files) {
    const source = readThemeSource(file.text, file.name);
    if (!source.ok) {
      failures.push({ name: file.name, errorCode: source.errorCode, detail: source.detail });
      continue;
    }
    const failure = await themeCssFailure("definition" in source ? readThemeCss(source.definition.css) : source.theme.css);
    if (failure) failures.push({ name: file.name, ...failure });
    else if ("definition" in source) definitions.push({ theme: source.definition, sourceName: file.name });
    else themes.push(source.theme);
  }
  for (const definition of pairVsCodeThemes(resolveThemeLabelCollisions(definitions))) {
    const result = importedThemeFromDefinition(definition);
    if (result.ok) themes.push(result.theme);
    else failures.push({ name: definition.label, errorCode: result.errorCode, detail: result.detail });
  }
  return { themes, failures };
}

/**
 * The mode a window must switch to so a newly selected theme shows: a theme with no variant for the current mode
 * takes the window to its own mode, as GOAT 1's picker does for single-appearance themes. Null keeps the mode.
 */
export function modeToShowTheme(
  theme: ImportedThemePalette,
  current: ThemeAppearance,
): ThemeAppearance | null {
  return theme.variants?.[current] || theme.appearance === current ? null : theme.appearance;
}
