// GOAT 1 theme files into GOAT 2 palettes: VS Code color themes and GOAT 1 theme files are read by GOAT 1's converter
// (lifted vscodeThemeImport.ts @916b5ccc1b2) and become GOAT 2 palette tokens; several files import the way GOAT 1's
// ThemeImportDialog.tsx:276-321 does. Reading single files and the GOAT 2 role JSON format live in
// appearanceThemeImport.ts.
import type {
  ThemeAppearance,
  ThemeDefinition,
} from "../../packages/shared/src/themePalettes";
import { pairVsCodeThemes, resolveThemeLabelCollisions } from "../../vscodeThemeImport.ts";
import { themeColorToHex, themeIdFromName } from "../themePalette.ts";
import {
  MIN_IMPORT_CONTRAST,
  computeCompositedContrast,
  isSafeCssColor,
  parseColorToRgba,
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

function readableColorsOrFailure(
  colors: Readonly<Record<string, string>>,
): { readonly errorCode: ThemeImportErrorCode; readonly detail: string } | null {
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
  return {
    ok: true,
    theme: {
      id: `custom-${theme.id}`,
      label: theme.label,
      appearance: theme.appearance,
      colors,
      ...(Object.keys(variants).length > 0 ? { variants } : {}),
      source: "editor-json",
    },
  };
}

/** Parses standard editor color-theme JSON or GOAT native theme JSON into an ImportedThemePalette. */
export function parseImportedThemeJson(raw: string, fallbackName?: string): ThemeImportResult {
  const source = readThemeSource(raw, fallbackName);
  if (!("definition" in source)) return source;
  const result = importedThemeFromDefinition(source.definition);
  return result.ok && source.unnamed ? { ...result, unnamed: true } : result;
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
 * apart by their file names and a Light and a Dark VS Code file of one family become one theme with both variants.
 */
export function parseImportedThemeFiles(
  files: ReadonlyArray<{ readonly name: string; readonly text: string }>,
): { readonly themes: ReadonlyArray<ImportedThemePalette>; readonly failures: ReadonlyArray<ThemeFileImportFailure> } {
  const themes: ImportedThemePalette[] = [];
  const failures: ThemeFileImportFailure[] = [];
  const definitions: Array<{ theme: ThemeDefinition; sourceName: string }> = [];
  for (const file of files) {
    const source = readThemeSource(file.text, file.name);
    if ("definition" in source) definitions.push({ theme: source.definition, sourceName: file.name });
    else if (source.ok) themes.push(source.theme);
    else failures.push({ name: file.name, errorCode: source.errorCode, detail: source.detail });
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
