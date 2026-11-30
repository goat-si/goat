// Seam (G20) for v1 apps/web/src/themePalette.ts @916b5ccc1b2 without culori:
// Provides getThemeDefinition, getThemeModes, and getThemeColorsForMode over @goat/shared/themePalettes.
import {
  BUILT_IN_THEMES,
  normalizeThemeId,
  type ThemeAppearance,
  type ThemeColors,
  type ThemeDefinition,
  type ThemeVariants,
} from "@goat/shared/themePalettes";

export type { ThemeAppearance, ThemeColors, ThemeDefinition, ThemeVariants };

export function getThemeDefinition(theme: string): ThemeDefinition | null {
  const normalized = normalizeThemeId(theme);
  return BUILT_IN_THEMES.find((candidate) => candidate.id === normalized) ?? null;
}

export function getThemeModes(theme: ThemeDefinition): ReadonlyArray<ThemeAppearance> {
  if (theme.variants) {
    const modes: ThemeAppearance[] = [];
    if (theme.variants.light) modes.push("light");
    if (theme.variants.dark) modes.push("dark");
    if (modes.length > 0) return modes;
  }
  return [theme.appearance];
}

export function getThemeColorsForMode(
  theme: ThemeDefinition,
  mode: ThemeAppearance,
): ThemeColors | null {
  if (theme.variants?.[mode]) return theme.variants[mode]!;
  return theme.appearance === mode ? theme.colors : null;
}
