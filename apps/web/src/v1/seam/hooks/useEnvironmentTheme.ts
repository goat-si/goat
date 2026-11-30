// Seam (G20) for v1 apps/web/src/hooks/useEnvironmentTheme.ts @916b5ccc1b2: no environment-published themes in GOAT 2 yet.
import type { ThemeDefinition } from "../themePalette";

const NO_ENVIRONMENT_THEMES: ReadonlyArray<ThemeDefinition> = [];

export function useEnvironmentThemeDefinitions(): ReadonlyArray<ThemeDefinition> {
  return NO_ENVIRONMENT_THEMES;
}
