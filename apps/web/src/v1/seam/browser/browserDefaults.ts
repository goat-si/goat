// Seam (P3-W tab frame, P3-B slice 1): replaces v1 apps/web/src/browser/browserDefaults.ts @916b5ccc1b2 (111 lines).
// v1 reads the browser defaults (viewport, zoom, appearance, profiles, default profile) from client settings. The
// lifted tab frame reads `useBrowserDefaults().profiles` (RightPanelTabs.tsx: the "+" menu's Browser profile arrow,
// shown for 2+ profiles) and desktopTabLifetime reads resolveBrowserDefaults + browserDefaultTabState for a new tab's
// zoom and color scheme. GOAT 2 keeps v1's toBrowserDefaults for viewport/zoom/appearance (same client settings keys,
// seam/hooks/useSettings.ts) and has one browser partition this slice (plan D2: BrowserSession profiles dropped), so
// profiles is empty (the arrow stays hidden, v1's one-profile look) and profileId is v1's DEFAULT_BROWSER_PROFILE_ID.
// The functions below are v1's (:58-88). docs/PROVENANCE.md bridge table.
import {
  type BrowserProfile,
  DEFAULT_BROWSER_PROFILE_ID,
  type DesktopPreviewTabDefaults,
  type PreviewAppearancePreference,
  type PreviewViewportSetting,
  type PreviewZoomFactor,
} from "@goat/contracts";

import { ensureClientSettingsHydrated, getClientSettings, useClientSettings } from "../hooks/useSettings";

export interface BrowserDefaults {
  readonly viewport: PreviewViewportSetting;
  readonly zoomFactor: PreviewZoomFactor;
  readonly appearance: PreviewAppearancePreference;
  readonly autoShowFloatingPreview: boolean;
  readonly profiles: ReadonlyArray<BrowserProfile>;
  readonly profileId: string;
}

const NO_PROFILES: ReadonlyArray<BrowserProfile> = [];

const toBrowserDefaults = (settings: {
  readonly browserDefaultViewport: PreviewViewportSetting;
  readonly browserDefaultZoomFactor: PreviewZoomFactor;
  readonly browserDefaultAppearance: PreviewAppearancePreference;
  readonly browserAutoShowFloatingPreview: boolean;
}): BrowserDefaults => ({
  viewport: settings.browserDefaultViewport,
  zoomFactor: settings.browserDefaultZoomFactor,
  appearance: settings.browserDefaultAppearance,
  autoShowFloatingPreview: settings.browserAutoShowFloatingPreview,
  profiles: NO_PROFILES,
  profileId: DEFAULT_BROWSER_PROFILE_ID,
});

export function getBrowserDefaults(): BrowserDefaults {
  return toBrowserDefaults(getClientSettings());
}

/** New tabs retain their initial defaults, so wait for settings hydration. Read failures reject. */
export async function resolveBrowserDefaults(): Promise<BrowserDefaults> {
  await ensureClientSettingsHydrated();
  return getBrowserDefaults();
}

export function useBrowserDefaults(): BrowserDefaults {
  return useClientSettings(toBrowserDefaults);
}

export function browserDefaultTabState(
  defaults: BrowserDefaults = getBrowserDefaults(),
): DesktopPreviewTabDefaults {
  return { zoomFactor: defaults.zoomFactor, colorScheme: defaults.appearance };
}

export function browserDefaultOpenViewport(
  defaults: BrowserDefaults = getBrowserDefaults(),
): PreviewViewportSetting {
  return defaults.viewport;
}

export function browserDefaultOpenProfileId(
  defaults: BrowserDefaults = getBrowserDefaults(),
): string {
  return defaults.profileId;
}
