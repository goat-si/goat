// Pure shapes of the host appearance value (ClientAppearanceSettings) for appearanceHostSync.ts: theme records to
// palettes and back, the machine color, layout slots, the agent theme review and theme history, and equality checks.
import type {
  AppearanceLayoutSlots,
  AppearanceThemeReview,
  AppearanceThemeSnapshot,
  EnvironmentThemeRecord,
  MachineColorRecord,
  ThemeBackgroundImage,
} from "@goat2/contracts-rs";
import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import { readThemeExtras } from "./appearance/themeExtras.ts";
import {
  MIN_IMPORT_CONTRAST,
  computeCompositedContrast,
  isSafeCssColor,
  parseColorToRgba,
  readThemeCss,
  sanitizeThemeColorMap,
  type ImportedThemePalette,
} from "./appearanceThemeImport.ts";

export function recordToImportedTheme(
  record: EnvironmentThemeRecord,
  source: "native-json" | "host-environment",
): ImportedThemePalette | null {
  const id = typeof record.id === "string" ? record.id.trim() : "";
  const label = typeof record.label === "string" ? record.label.trim() : "";
  const appearance: ThemeAppearance | null =
    record.appearance === "light" ? "light" : record.appearance === "dark" ? "dark" : null;
  const safeColors = sanitizeThemeColorMap(record.colors);
  if (!id || !label || !appearance || !safeColors) return null;
  const canvas = safeColors["canvas"];
  const text = safeColors["text"];
  if (!canvas || !text) return null;
  const canvasRgba = parseColorToRgba(canvas);
  const textRgba = parseColorToRgba(text);
  if (!canvasRgba || !textRgba) return null;
  if (computeCompositedContrast(canvasRgba, textRgba) < MIN_IMPORT_CONTRAST) return null;

  const validateVariantColors = (
    rawVariant: Readonly<Record<string, string>> | undefined,
  ): Readonly<Record<string, string>> | null => {
    if (!rawVariant) return null;
    const sanitized = sanitizeThemeColorMap(rawVariant);
    if (!sanitized) return null;
    const variantCanvas = sanitized["canvas"] ?? canvas;
    const variantText = sanitized["text"] ?? text;
    const variantCanvasRgba = parseColorToRgba(variantCanvas);
    const variantTextRgba = parseColorToRgba(variantText);
    if (!variantCanvasRgba || !variantTextRgba) return null;
    if (computeCompositedContrast(variantCanvasRgba, variantTextRgba) < MIN_IMPORT_CONTRAST) {
      return null;
    }
    return sanitized;
  };

  const css = readThemeCss(record.css);
  let variants: Partial<Record<ThemeAppearance, Readonly<Record<string, string>>>> | undefined;
  if (record.variants) {
    const light = validateVariantColors(record.variants.light);
    const dark = validateVariantColors(record.variants.dark);
    if (light || dark) {
      variants = {
        ...(light ? { light } : {}),
        ...(dark ? { dark } : {}),
      };
    }
  }

  return {
    id,
    label,
    appearance,
    colors: safeColors,
    ...(variants ? { variants } : {}),
    ...(css ? { css } : {}),
    ...readThemeExtras(record),
    source,
  };
}

export function importedThemeToRecord(theme: ImportedThemePalette): EnvironmentThemeRecord {
  const { marks, backgroundImage, variantMarks } = theme;
  const colors: Record<string, string> = { ...theme.colors };
  const variant = (mode: "light" | "dark"): Record<string, string> | undefined => {
    const own = theme.variants?.[mode];
    const modeMarks = variantMarks?.[mode];
    // The generated contract types a mode as colors only. A host that knows marks reads them from the same object.
    return own ? { ...own, ...(modeMarks ? { marks: modeMarks as string } : {}) } : undefined;
  };
  const lightVariant = variant("light");
  const darkVariant = variant("dark");
  return {
    id: theme.id,
    label: theme.label,
    appearance: theme.appearance,
    colors,
    ...(lightVariant || darkVariant
      ? {
          variants: {
            ...(lightVariant ? { light: lightVariant } : {}),
            ...(darkVariant ? { dark: darkVariant } : {}),
          },
        }
      : {}),
    ...(theme.css ? { css: theme.css } : {}),
    ...(marks ? { marks } : {}),
    ...(backgroundImage ? { backgroundImage: backgroundImage as unknown as ThemeBackgroundImage } : {}),
    updatedAt: new Date().toISOString(),
  };
}

export function sanitizeMachineColor(raw: MachineColorRecord | null | undefined): MachineColorRecord | null {
  if (!raw || typeof raw !== "object") return null;
  const color = typeof raw.color === "string" && isSafeCssColor(raw.color) ? raw.color.trim() : undefined;
  const label = typeof raw.label === "string" && raw.label.trim().length > 0 ? raw.label.trim() : undefined;
  if (!color && !label) return null;
  return {
    ...(color ? { color } : {}),
    ...(label ? { label } : {}),
    ...(typeof raw.updatedAt === "string" ? { updatedAt: raw.updatedAt } : {}),
  };
}

export function applyMachineColorToDom(machineColor: MachineColorRecord | null): void {
  if (typeof document === "undefined" || !document.documentElement) return;
  const root = document.documentElement;
  if (machineColor?.color && isSafeCssColor(machineColor.color)) {
    root.style.setProperty("--goat2-machine-color", machineColor.color);
  } else {
    root.style.removeProperty("--goat2-machine-color");
  }
}

export function readLayout(raw: unknown): AppearanceLayoutSlots | null {
  return raw && typeof raw === "object" && !Array.isArray(raw) && Object.keys(raw).length > 0
    ? (raw as AppearanceLayoutSlots)
    : null;
}

export function readReview(raw: unknown): AppearanceThemeReview | null {
  if (!raw || typeof raw !== "object") return null;
  const review = raw as Partial<AppearanceThemeReview>;
  return typeof review.generation === "number" &&
    typeof review.snapshotId === "string" &&
    typeof review.expiresAt === "string"
    ? (review as AppearanceThemeReview)
    : null;
}

export function readHistory(raw: unknown): ReadonlyArray<AppearanceThemeSnapshot> {
  if (!Array.isArray(raw)) return [];
  return raw.filter(
    (entry): entry is AppearanceThemeSnapshot =>
      !!entry && typeof entry === "object" && typeof entry.id === "string" && typeof entry.savedAt === "string",
  );
}

export function sameJson(a: unknown, b: unknown): boolean {
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

/** What a theme looks like, independent of where it came from and when the host stamped it. */
export function themeKey(theme: ImportedThemePalette | null): string {
  if (!theme) return "";
  const normalized = recordToImportedTheme(importedThemeToRecord(theme), "native-json") ?? theme;
  return JSON.stringify([
    normalized.id,
    normalized.label,
    normalized.appearance,
    normalized.colors,
    normalized.variants ?? null,
    normalized.css ?? null,
    readThemeExtras(normalized),
  ]);
}

export function sameThemeList(
  a: ReadonlyArray<ImportedThemePalette>,
  b: ReadonlyArray<ImportedThemePalette>,
): boolean {
  return a.length === b.length && a.every((theme, index) => themeKey(theme) === themeKey(b[index] ?? null));
}

export function sameMachineColor(a: MachineColorRecord | null, b: MachineColorRecord | null): boolean {
  return (a?.color ?? null) === (b?.color ?? null) && (a?.label ?? null) === (b?.label ?? null);
}

