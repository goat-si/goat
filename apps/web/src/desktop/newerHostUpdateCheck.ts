// Adapted from apps/web/src/components/sidebar/newerHostUpdateCheck.logic.ts @ 916b5ccc1b2.
import { compareSemverVersions, parseSemver } from "../../../../packages/v1/shared/src/semver.ts";

export function createNewerHostUpdateCheck(appVersion: string, checkForUpdate: () => void) {
  const checked = new Set<string>();
  const normalize = (version: string) => version.trim().replace(/^(?:goat2-)?v/, "");
  const current = normalize(appVersion);
  return (version: string | null | undefined): boolean => {
    if (!version) return false;
    const candidate = normalize(version);
    if (checked.has(candidate) || !parseSemver(candidate) || !parseSemver(current) || compareSemverVersions(candidate, current) <= 0) return false;
    checked.add(candidate);
    checkForUpdate();
    return true;
  };
}
