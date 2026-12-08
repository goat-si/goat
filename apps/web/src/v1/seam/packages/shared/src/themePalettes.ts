// Seam (devlog 2026-12-08-v1-packages-mirror-cleanup-phase2): replaces @goat/shared/themePalettes for the web, which
// otherwise uses packages/v1/shared in place. Everything is GOAT 1's (packages/v1/shared/src/themePalettes.ts @916b5ccc1b2)
// except the default palettes' codeBackground: the desktop code well is DESIGN.md's --surface-code-well (#F7F7F8 light,
// #0A0A0B dark OLED, goat2_desktop_redesign_subagents d4751eb9fb), while the phone keeps GOAT 1's #f9f9f9 / #101010 until
// its Phase 2 design pass (DESIGN.md 10.2). scripts/v1-lift.d/design_system.txt declares it with a bridge: line, so the
// lift lists it in apps/web/src/v1/workspace-bridges.json and apps/web/vite-plugin-v1.ts also hands this module to the
// relative ./themePalettes.ts imports inside packages/v1/shared (htmlRender.ts's default Visualize theme).
import {
  GOAT_DARK_THEME_COLORS as V1_GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS as V1_GOAT_LIGHT_THEME_COLORS,
  type ThemeColors,
} from "../../../../../../../../packages/v1/shared/src/themePalettes.ts";

export * from "../../../../../../../../packages/v1/shared/src/themePalettes.ts";

export const GOAT_LIGHT_THEME_COLORS: ThemeColors = { ...V1_GOAT_LIGHT_THEME_COLORS, codeBackground: "#f7f7f8" };

export const GOAT_DARK_THEME_COLORS: ThemeColors = { ...V1_GOAT_DARK_THEME_COLORS, codeBackground: "#0a0a0b" };
