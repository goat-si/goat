// Adapted from apps/desktop/src/updates/updateChannels.ts:1-21 @ 916b5ccc1b2.
export type DesktopUpdateChannel = "latest" | "nightly" | "dev";
const NIGHTLY_VERSION_PATTERN = /^[^-+]+-nightly\.\d{8}\.\d+$/;
const PRERELEASE_VERSION_PATTERN = /^[^-+]+-(?:nightly|preview)\.\d{8}\.\d+$/;
const PR_PREVIEW_VERSION_PATTERN = /^[^-+]+-pr\.\d+\.\d+$/;

export function isNightlyDesktopVersion(version: string): boolean {
  return PRERELEASE_VERSION_PATTERN.test(version);
}
export function usesNightlyDesktopState(version: string): boolean {
  return isNightlyDesktopVersion(version) || PR_PREVIEW_VERSION_PATTERN.test(version);
}
export function resolveDefaultDesktopUpdateChannel(version: string, bundleId?: string): DesktopUpdateChannel {
  if (bundleId === "si.goat.goat2.dev" || /(?:^|[-.+])dev(?:[-.+]|$)/i.test(version)) return "dev";
  return NIGHTLY_VERSION_PATTERN.test(version) ? "nightly" : "latest";
}
