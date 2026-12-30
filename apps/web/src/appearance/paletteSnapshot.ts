import type { AppearanceLayoutSlots, AppearanceThemeReview, AppearanceThemeSnapshot, MachineColorRecord } from "@goat2/contracts-rs";
import { BUILT_IN_THEMES } from "@goat2/client/theme-palettes";
import { DEFAULT_THEME_PALETTE_ID, type ImportedThemePalette } from "../appearanceThemeImport.ts";

export type HostAppearanceSyncStatus = "local" | "syncing" | "synced" | "unsupported";

export interface AppearancePaletteSnapshot {
  readonly activePaletteId: string;
  readonly customThemes: ReadonlyArray<ImportedThemePalette>;
  readonly environmentTheme: ImportedThemePalette | null;
  readonly machineColor: MachineColorRecord | null;
  readonly hostSyncStatus: HostAppearanceSyncStatus;
  /** Agent-owned layout slots (appearance.theme_set layout); null = default structure. */
  readonly layout: AppearanceLayoutSlots | null;
  /** An agent change waiting for the person's Keep; the host reverts it at expiresAt. */
  readonly themeReview: AppearanceThemeReview | null;
  /** Confirmed looks a person can go back to, newest first. */
  readonly themeHistory: ReadonlyArray<AppearanceThemeSnapshot>;
  /** The host takes themeAction (host_status.appearanceReview). */
  readonly reviewSupported: boolean;
  /** The host keeps marks, background images, 100 KB of CSS and the person's layout (host_status.themeStudio). */
  readonly studioSupported: boolean;
  /** A theme being tried in the Theme Studio. It lives in this window only, so a reload always drops it. */
  readonly preview: ImportedThemePalette | null;
}

/**
 * The environment theme when its id reaches it. resolvePaletteColors gives the default, a built-in or a custom theme of
 * the same id first, so a picker that listed both would offer one id twice.
 */
export function reachableEnvironmentTheme({ customThemes, environmentTheme }: Pick<AppearancePaletteSnapshot, "customThemes" | "environmentTheme">): ImportedThemePalette | null {
  const id = environmentTheme?.id;
  const taken = id === DEFAULT_THEME_PALETTE_ID || [...BUILT_IN_THEMES, ...customThemes].some((theme) => theme.id === id);
  return taken ? null : environmentTheme;
}

export const SERVER_SNAPSHOT: AppearancePaletteSnapshot = {
  activePaletteId: DEFAULT_THEME_PALETTE_ID,
  customThemes: [],
  environmentTheme: null,
  machineColor: null,
  hostSyncStatus: "local",
  layout: null,
  themeReview: null,
  themeHistory: [],
  reviewSupported: false,
  studioSupported: false,
  preview: null,
};
