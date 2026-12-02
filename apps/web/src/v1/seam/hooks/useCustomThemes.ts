// Seam (G20) for v1 apps/web/src/hooks/useCustomThemes.ts @916b5ccc1b2:
// Exposes imported & host-synced custom color themes to lifted CommandPaletteThemeItems.
import {
  toThemeDefinition,
  useAppearancePaletteState,
} from "../goat2/appearanceHostSync.ts";
import type { ThemeDefinition } from "../themePalette";

const NO_CUSTOM_THEMES: ReadonlyArray<ThemeDefinition> = [];

export function useCustomThemes(): ReadonlyArray<ThemeDefinition> {
  const { customThemes } = useAppearancePaletteState();
  if (customThemes.length === 0) return NO_CUSTOM_THEMES;
  return customThemes.map(toThemeDefinition);
}
