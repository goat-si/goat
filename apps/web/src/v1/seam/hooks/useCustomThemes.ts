// Seam (G20) for v1 apps/web/src/hooks/useCustomThemes.ts @916b5ccc1b2: no custom theme library in GOAT 2 yet.
import type { ThemeDefinition } from "../themePalette";

const NO_CUSTOM_THEMES: ReadonlyArray<ThemeDefinition> = [];

export function useCustomThemes(): ReadonlyArray<ThemeDefinition> {
  return NO_CUSTOM_THEMES;
}
