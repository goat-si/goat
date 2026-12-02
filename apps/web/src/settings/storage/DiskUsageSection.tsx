import { V1Boundary } from "@v1/surfaces";
import { V1DiskUsageSection } from "@v1/surfaces/settings";

/** Mount on the machine's Storage page in place of the disk usage placeholder.
 * Shows v1's disk summary once host status is known and its unavailable scan state.
 * Requires the app's HostProvider and provider lifecycle. */
export function DiskUsageSection() {
  return <V1Boundary><V1DiskUsageSection /></V1Boundary>;
}
