// GOAT 1 theme files into GOAT 2 palettes: VS Code color themes and GOAT 1 theme files are read by GOAT 1's converter
// (lifted vscodeThemeImport.ts @916b5ccc1b2) and become GOAT 2 palette tokens; several files import the way GOAT 1's
// ThemeImportDialog.tsx:276-321 does. A file's theme CSS is kept and must pass the strict sanitizer that later shows
// it, or the file is refused (ThemeImportDialog.tsx:44-47 validateThemeCss). The GOAT 2 role JSON format lives in
// appearanceThemeImport.ts (readNativeThemeJson).
import type { ThemeAppearance, ThemeDefinition } from "@goat2/client/theme-palettes";
import { isThemeCssResourceError } from "./themeCssErrors";
import { isVsCodeThemeFile, pairVsCodeThemes, parseThemeImport, parseVsCodeThemeFile, resolveThemeLabelCollisions } from "./vscodeThemeImport.ts";
import { THEME_FILE_VERSION, themeColorToHex, themeIdFromName } from "./themePalette.ts";
import {
  MIN_IMPORT_CONTRAST,
  THEME_IMPORT_MAX_BYTES,
  computeCompositedContrast,
  isRecord,
  isSafeCssColor,
  parseColorToRgba,
  readNativeThemeJson,
  readThemeCss,
  type ImportedThemePalette,
  type ThemeImportErrorCode,
  type ThemeImportResult,
} from "./appearanceThemeImport.ts";

// Reading theme files moved here from appearanceThemeImport.ts (P14-4a): GOAT 1's converter and jsonc-parser load with
// the import flow, not with the boot path that applies the stored palette.
function stripJsonComments(raw: string): string {
  // The text between comments is copied in slices: a line comment becomes the newline that ends it, a block comment goes.
  const parts: string[] = [];
  let copyFrom = 0;
  let inString = false;
  let escaped = false;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw.charAt(i);
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
      continue;
    }
    const next = raw.charAt(i + 1);
    if (ch === "/" && next === "/") {
      parts.push(raw.slice(copyFrom, i), "\n");
      while (i < raw.length && raw.charAt(i) !== "\n") i++;
      // The loop's i++ steps over the newline the pushed "\n" stands for.
      copyFrom = i + 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      parts.push(raw.slice(copyFrom, i));
      i += 2;
      while (i < raw.length && !(raw.charAt(i) === "*" && raw.charAt(i + 1) === "/")) i++;
      i++;
      copyFrom = i + 1;
      continue;
    }
  }
  parts.push(raw.slice(copyFrom));
  // Remove trailing commas before `}` or `]`.
  return parts.join("").replace(/,\s*([}\]])/g, "$1");
}

export type ThemeSource =
  | { readonly ok: true; readonly definition: ThemeDefinition; readonly unnamed: boolean }
  | ThemeImportResult;

/** Reads one theme file: VS Code and GOAT 1 files as a GOAT 1 definition, GOAT 2 role JSON as a palette. */
export function readThemeSource(raw: string, fallbackName?: string): ThemeSource {
  if (raw.length > THEME_IMPORT_MAX_BYTES) {
    return {
      ok: false,
      errorCode: "too_large",
      detail: `File exceeds ${THEME_IMPORT_MAX_BYTES} bytes.`,
    };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(stripJsonComments(raw));
  } catch (error) {
    return {
      ok: false,
      errorCode: "invalid_json",
      detail: error instanceof Error ? error.message : "Invalid JSON syntax.",
    };
  }
  if (!isRecord(parsed)) {
    return {
      ok: false,
      errorCode: "invalid_json",
      detail: "Theme JSON root must be an object.",
    };
  }

  // VS Code color themes and GOAT 1 theme files go through GOAT 1's converter (vscodeThemeImport.ts @916b5ccc1b2).
  if (isVsCodeThemeFile(parsed) || parsed["version"] === THEME_FILE_VERSION) {
    // Many VS Code theme files carry no name; GOAT 1 then calls every one "VS Code theme" (vscodeThemeImport.ts:171-179),
    // so a file is named after its file name instead (GOAT 1 does that only on a batch collision).
    const named = [parsed["displayName"], parsed["name"]].some(
      (candidate) => typeof candidate === "string" && candidate.trim().length > 0,
    );
    const stem = fallbackName?.replace(/\.[^.]+$/, "").trim() ?? "";
    try {
      if (isVsCodeThemeFile(parsed) && !named && stem) {
        return { ok: true, definition: parseVsCodeThemeFile({ ...parsed, name: stem }), unnamed: false };
      }
      return {
        ok: true,
        definition: parseThemeImport(raw),
        unnamed: isVsCodeThemeFile(parsed) && !named,
      };
    } catch (error) {
      return {
        ok: false,
        errorCode: "unreadable_theme",
        detail: error instanceof Error ? error.message : String(error),
      };
    }
  }
  return readNativeThemeJson(parsed, fallbackName);
}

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
    const { sanitizeThemeCss } = await import("./lib/themeCssSanitizer.ts");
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
