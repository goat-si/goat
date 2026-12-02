// Seam (G20) for v1 apps/web/src/hooks/useEnvironmentTheme.ts @916b5ccc1b2:
// Exposes host-published sanitized environment theme to lifted CommandPaletteThemeItems.
import {
  toThemeDefinition,
  useAppearancePaletteState,
} from "../goat2/appearanceHostSync.ts";
import type { ThemeDefinition } from "../themePalette";

const NO_ENVIRONMENT_THEMES: ReadonlyArray<ThemeDefinition> = [];

export function useEnvironmentThemeDefinitions(): ReadonlyArray<ThemeDefinition> {
  const { environmentTheme } = useAppearancePaletteState();
  if (!environmentTheme) return NO_ENVIRONMENT_THEMES;
  return [toThemeDefinition(environmentTheme)];
}
