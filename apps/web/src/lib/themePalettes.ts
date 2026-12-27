// The web's saved theme ids. The palettes themselves come from @goat2/client/theme-palettes (DESIGN.md §2.1-§2.2).
import { LEGACY_THEME_ID_ALIASES } from "@goat2/contracts/legacyT3Names";
import { BUILT_IN_THEME_IDS } from "@goat2/client/theme-palettes";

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
