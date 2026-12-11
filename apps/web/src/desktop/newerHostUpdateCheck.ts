// Adapted from apps/web/src/components/sidebar/newerHostUpdateCheck.logic.ts @ 916b5ccc1b2.
import { compareHostVersion } from "./compareHostVersion.ts";

export function createNewerHostUpdateCheck(appVersion: string, checkForUpdate: () => void) {
  const checked = new Set<string>();
  const normalize = (version: string) => version.trim().replace(/^(?:goat2-)?v/, "");
  const current = normalize(appVersion);
  return (version: string | null | undefined): boolean => {
    if (!version) return false;
    const candidate = normalize(version);
    const order = compareHostVersion(candidate, current);
    if (checked.has(candidate) || order === undefined || order <= 0) return false;
    checked.add(candidate);
    checkForUpdate();
    return true;
  };
}
