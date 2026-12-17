// Seam (devlog 2026-12-08-v1-packages-mirror-cleanup-phase2): replaces @goat2/shared/themePalettes for the web.
// Web/desktop consume Recessed Precision verified HEX palettes from ./themePaletteColors.ts (DESIGN.md §2.1-§2.2),
// while apps/mobile keeps @goat2/client/theme-palettes until Phase 15 (DESIGN.md §10.2).
export * from "@goat2/shared/themePalettes";

export {
  BUILT_IN_THEMES,
  EMBER_THEME,
  GOAT_CHAT_THEME,
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
  GROVE_THEME,
  IRIS_THEME,
  OCEAN_THEME,
} from "./themePaletteColors.ts";
