// Moved to @goat2/client (Cut 2B): the web seam imports the palettes from there; v1 callers keep this path.
// The saved-id aliases stay here because their table lives in the v1 contracts.
import { LEGACY_THEME_ID_ALIASES } from "@goat2/contracts/legacyT3Names";
import { BUILT_IN_THEME_IDS, MOBILE_DEFAULT_THEME_ID } from "@goat2/client/theme-palettes";

export * from "@goat2/client/theme-palettes";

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

/** The mobile default id is valid in saved themes but cannot be published because web/desktop cannot resolve it. */
export const UNPUBLISHABLE_THEME_IDS: ReadonlySet<string> = new Set([
  ...RESERVED_THEME_IDS,
  MOBILE_DEFAULT_THEME_ID,
]);

/** Translate saved ids while retaining the appearance hint. */
export function normalizeThemePreference(themeId: string): string {
  return Object.hasOwn(LEGACY_THEME_ID_ALIASES, themeId)
    ? LEGACY_THEME_ID_ALIASES[themeId]!
    : themeId;
}

/** Resolve a saved appearance variant to its palette id. */
export function normalizeThemeId(themeId: string): string {
  return normalizeThemePreference(themeId).replace(/^(goat-(?:chat|code))-(?:light|dark)$/, "$1");
}
