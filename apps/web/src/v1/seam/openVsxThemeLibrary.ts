// Seam for GOAT 2's adaptation of GOAT 1's ThemeSearchSection.tsx: the home of themes installed from Open VSX (GOAT 1 apps/web/src/openVsxThemes.ts, ThemeSearchSection.tsx
// @916b5ccc1b2). GOAT 1 kept an extension's themes as one "collection" in its local theme library; GOAT 2 keeps custom
// themes in appearanceHostSync (client.json on the host), whose records have no collection field, so the extension is
// carried in the id instead: every theme of one extension starts with the same custom-ovx-<hash>- prefix. Installing
// the extension again replaces exactly those themes, as GOAT 1's replaceCustomThemeCollection does.
import { sha256 } from "@noble/hashes/sha2.js";
import type { ThemeDefinition } from "@goat2/client/theme-palettes";
import { getAppearancePaletteState, replaceImportedCustomThemes } from "./goat2/appearanceHostSync.ts";
import type { ImportedThemePalette } from "./goat2/appearanceThemeImport.ts";

export type { ImportedThemePalette };
import { importedThemeFromDefinition } from "./goat2/themeFileImport.ts";

function collectionPrefix(collectionId: string): string {
  const hash = [...sha256(new TextEncoder().encode(collectionId))]
    .slice(0, 5)
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
  return `custom-ovx-${hash}-`;
}

/** The themes this machine has installed from one Open VSX extension. */
export function installedOpenVsxThemes(collectionId: string): ReadonlyArray<ImportedThemePalette> {
  const prefix = collectionPrefix(collectionId);
  return getAppearancePaletteState().customThemes.filter((theme) => theme.id.startsWith(prefix));
}

/**
 * Saves an extension's converted themes in place of the ones it installed before and selects the first. Throws with
 * the theme's name when one of them is not readable enough to keep (the host would drop it on the next start).
 */
export function replaceOpenVsxCollection(
  collectionId: string,
  themes: ReadonlyArray<ThemeDefinition>,
): ReadonlyArray<ImportedThemePalette> {
  const prefix = collectionPrefix(collectionId);
  const converted = themes.map((theme) => {
    const result = importedThemeFromDefinition(theme);
    if (!result.ok) throw new Error(`${theme.label}: ${result.detail}`);
    return { ...result.theme, id: `${prefix}${theme.id.replace(/^ovx-/, "")}` };
  });
  replaceImportedCustomThemes((theme) => theme.id.startsWith(prefix), converted);
  return converted;
}
