import { compareRuntimeBuilds, parseSemver } from "../../../../packages/shared/src/semver.ts";

export function compareHostVersion(left: string, right: string): number | undefined {
  const normalize = (version: string) => version.trim().replace(/^(?:goat2-)?v/, "");
  const a = normalize(left);
  const b = normalize(right);
  const parsedA = parseSemver(a);
  const parsedB = parseSemver(b);
  if (!parsedA || !parsedB || parsedA.prerelease[0] !== parsedB.prerelease[0]) return undefined;
  return compareRuntimeBuilds({ version: a }, { version: b });
}
