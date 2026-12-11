// Seam (P3-W tab frame, P3-B slice 1, R3-A-P1-3): replaces v1 apps/web/src/browser/browserDefaults.ts @916b5ccc1b2.
// Reads browser defaults (viewport, zoom, appearance, auto-show floating preview, profiles, default profile)
// from client settings. On Desktop (Electron preload active), exposes the built-in Default & Incognito partitions
// plus any configured user profiles via resolveBrowserProfiles() so RightPanelTabs and HostedBrowserWebview route
// through BrowserSession's multi-profile/ephemeral partitions; in web-only mode, profiles stays empty.
// docs/PROVENANCE.md bridge table.
import {
  BUILT_IN_BROWSER_PROFILES,
  type BrowserProfile,
  DEFAULT_BROWSER_PROFILE_ID,
  type DesktopPreviewTabDefaults,
  findBrowserProfile,
  type PreviewAppearancePreference,
  type PreviewViewportSetting,
  type PreviewZoomFactor,
  resolveBrowserProfiles,
} from "@goat2/contracts";

import { isElectronRenderer } from "../electronEnv";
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
const resolvedProfilesCache = new WeakMap<
  ReadonlyArray<BrowserProfile>,
  ReadonlyArray<BrowserProfile>
>();

function resolveDesktopBrowserProfiles(
  userProfiles: ReadonlyArray<BrowserProfile> | undefined,
): ReadonlyArray<BrowserProfile> {
  if (!userProfiles || userProfiles.length === 0) return BUILT_IN_BROWSER_PROFILES;
  let cached = resolvedProfilesCache.get(userProfiles);
  if (!cached) {
    cached = resolveBrowserProfiles(userProfiles);
    resolvedProfilesCache.set(userProfiles, cached);
  }
  return cached;
}

const toBrowserDefaults = (settings: {
  readonly browserDefaultViewport: PreviewViewportSetting;
  readonly browserDefaultZoomFactor: PreviewZoomFactor;
  readonly browserDefaultAppearance: PreviewAppearancePreference;
  readonly browserAutoShowFloatingPreview: boolean;
  readonly browserProfiles?: ReadonlyArray<BrowserProfile> | undefined;
  readonly browserDefaultProfileId?: string | undefined;
}): BrowserDefaults => {
  const desktop = isElectronRenderer();
  const profiles = desktop ? resolveDesktopBrowserProfiles(settings.browserProfiles) : NO_PROFILES;
  const configuredDefault = desktop
    ? findBrowserProfile(profiles, settings.browserDefaultProfileId)
    : undefined;
  return {
    viewport: settings.browserDefaultViewport,
    zoomFactor: settings.browserDefaultZoomFactor,
    appearance: settings.browserDefaultAppearance,
    autoShowFloatingPreview: settings.browserAutoShowFloatingPreview,
    profiles,
    profileId: configuredDefault?.id ?? DEFAULT_BROWSER_PROFILE_ID,
  };
};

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
