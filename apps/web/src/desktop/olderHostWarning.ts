import { compareSemverVersions, parseSemver } from "../../../../packages/v1/shared/src/semver.ts";

export function olderHostWarning(host: string, app: string, owner: string | null): boolean {
  const normalize = (version: string) => version.trim().replace(/^(?:goat2-)?v/, "");
  const candidate = normalize(host);
  const current = normalize(app);
  return owner === "service" && !!parseSemver(candidate) && !!parseSemver(current) && compareSemverVersions(candidate, current) < 0;
}
