// What the appearance store holds (../appearanceHostSync.ts), and what it holds before anything is read.
import type { AppearanceLayoutSlots, AppearanceThemeReview, AppearanceThemeSnapshot, MachineColorRecord } from "@goat2/contracts-rs";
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
