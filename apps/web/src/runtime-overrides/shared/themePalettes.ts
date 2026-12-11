// Seam (devlog 2026-12-08-v1-packages-mirror-cleanup-phase2): replaces @goat2/shared/themePalettes for the web, which
// otherwise uses packages/shared in place. Everything is GOAT 1's (packages/shared/src/themePalettes.ts @916b5ccc1b2;
// its palettes moved to @goat2/client in Cut 2B) except the default palettes' codeBackground, which
// seam/goat2/themePaletteColors.ts sets: the desktop code well is DESIGN.md's --surface-code-well (#F7F7F8 light,
// #161B22 dark slate, goat2_desktop_redesign_subagents d4751eb9fb), while the phone keeps GOAT 1's #f9f9f9 / #101010 until
// its Phase 2 design pass (DESIGN.md 10.2). Lifted files import this module by path in place of
// @goat2/shared/themePalettes, and the theme CSS sanitizer beside it imports it directly; packages/shared keeps its own module, and its
// htmlRender.ts takes default Visualize palettes from the caller (Stage 3 PR-5 retired the package bridges).
export * from "../../../../../packages/shared/src/themePalettes.ts";

export { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "../../themePaletteColors.ts";
