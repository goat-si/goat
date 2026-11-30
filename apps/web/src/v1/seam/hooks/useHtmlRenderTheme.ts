// Seam (P3-R): replaces v1 apps/web/src/hooks/useHtmlRenderTheme.ts @916b5ccc1b2. v1 resolved the reader's custom theme
// palettes (themePalette.ts, custom and published themes) and font settings; GOAT 2 has v1's standard palettes only, so
// a rendered page gets v1's standard light/dark colors for the app's current appearance and v1's default fonts.
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "../../packages/shared/src/themePalettes.ts";
import { HTML_RENDER_DEFAULT_FONTS, htmlRenderTheme } from "@goat/shared/htmlRender";
import { useTheme } from "../../hooks/useTheme";

export function useHtmlRenderTheme() {
  const { resolvedTheme } = useTheme();
  return htmlRenderTheme(resolvedTheme === "dark" ? GOAT_DARK_THEME_COLORS : GOAT_LIGHT_THEME_COLORS, resolvedTheme, HTML_RENDER_DEFAULT_FONTS);
}
