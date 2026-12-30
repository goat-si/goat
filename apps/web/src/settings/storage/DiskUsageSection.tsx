import { V1Boundary, V1DiskUsageSection } from "../../surfaces.ts";

/** Requires HostProvider and the provider lifecycle to resolve disk scan availability. */
export function DiskUsageSection() {
  return <V1Boundary><V1DiskUsageSection /></V1Boundary>;
}
