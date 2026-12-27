// The web's theme palettes and saved theme ids. Web/desktop consume Recessed Precision verified HEX palettes from
// ./themePaletteColors.ts (DESIGN.md §2.1-§2.2) in place of the ones @goat2/client/theme-palettes ships (DESIGN.md §10.2).
import { LEGACY_THEME_ID_ALIASES } from "@goat2/contracts/legacyT3Names";
import { BUILT_IN_THEME_IDS } from "@goat2/client/theme-palettes";

export * from "@goat2/client/theme-palettes";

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

/** Reserve appearance keywords, built-ins, and legacy aliases so custom themes cannot capture stored preferences. */
export const RESERVED_THEME_IDS: ReadonlySet<string> = new Set([
  "system",
  "light",
  "dark",
  ...BUILT_IN_THEME_IDS,
  ...Object.keys(LEGACY_THEME_ID_ALIASES),
  "goat-chat-light",
  "goat-chat-dark",
  "goat-code-light",
  "goat-code-dark",
]);

/** Translate saved ids while retaining the appearance hint. */
export function normalizeThemePreference(themeId: string): string {
  return Object.hasOwn(LEGACY_THEME_ID_ALIASES, themeId)
    ? (LEGACY_THEME_ID_ALIASES[themeId] ?? themeId)
    : themeId;
}

/** Resolve a saved appearance variant to its palette id. */
export function normalizeThemeId(themeId: string): string {
  return normalizeThemePreference(themeId).replace(/^(goat-(?:chat|code))-(?:light|dark)$/, "$1");
}
