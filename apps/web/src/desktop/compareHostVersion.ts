import { compareRuntimeBuilds } from "../../../../packages/shared/src/semver.ts";

/** Orders two host versions: a different core version orders across channels; one core on two trains has no order. */
export function compareHostVersion(left: string, right: string): number | undefined {
  const normalize = (version: string) => version.trim().replace(/^(?:goat2-)?v/, "");
  return compareRuntimeBuilds({ version: normalize(left) }, { version: normalize(right) });
}
