// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/hooks/useSupportsMultiplePullRequests.ts @916b5cc. GOAT 2's host does not advertise threadPullRequests (v1's capability flag), so the answer is false.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

export function useSupportsMultiplePullRequests(_environmentId: EnvironmentId | null): boolean {
  return false;
}
