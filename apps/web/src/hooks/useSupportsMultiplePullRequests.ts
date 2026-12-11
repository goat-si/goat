// Seam (thread PR display): GOAT 2 supports multiple linked pull requests per thread.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat2/contracts";

export function useSupportsMultiplePullRequests(_environmentId: EnvironmentId | null): boolean {
  return true;
}
