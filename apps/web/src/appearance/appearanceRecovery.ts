// Shared appearance recovery actions (Settings, Command Palette, the Desktop View menu and the guard bar).
import { DEFAULT_THEME_PALETTE_ID } from "../appearanceThemeImport.ts";
import { sendAppearanceThemeAction, setActiveThemePalette } from "../appearanceHostSync.ts";

/**
 * Back to GOAT's default look. On a host that keeps theme history (appearanceReview) the host clears the
 * environment theme, palette and layout and keeps the current look in Recent themes; otherwise (an older or
 * unreachable host) this window selects the default palette, which every host understands.
 */
export async function resetAppearanceToDefault(): Promise<"host" | "local"> {
  if (await sendAppearanceThemeAction({ kind: "resetToDefault" })) return "host";
  setActiveThemePalette(DEFAULT_THEME_PALETTE_ID);
  return "local";
}
