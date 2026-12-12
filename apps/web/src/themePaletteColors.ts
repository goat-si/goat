// The default palettes as the web draws them: @goat2/client's GOAT palettes with DESIGN.md's --surface-code-well as
// the code background (#F7F7F8 light, #1F252F dark slate). The phone keeps the shared values until its Phase 2 design
// pass (DESIGN.md 10.2). The @goat2/shared/themePalettes bridge (seam/packages/shared/src/themePalettes.ts) re-exports
// these, so lifted v1 code and htmlRender's default Visualize theme read the same colors.
import {
  GOAT_DARK_THEME_COLORS as SHARED_GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS as SHARED_GOAT_LIGHT_THEME_COLORS,
  type ThemeColors,
} from "@goat2/client/theme-palettes";

export const GOAT_LIGHT_THEME_COLORS: ThemeColors = { ...SHARED_GOAT_LIGHT_THEME_COLORS, codeBackground: "#f7f7f8" };

export const GOAT_DARK_THEME_COLORS: ThemeColors = { ...SHARED_GOAT_DARK_THEME_COLORS, codeBackground: "#1f252f" };
