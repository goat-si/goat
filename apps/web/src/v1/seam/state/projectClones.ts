// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 state/projectClones.ts @916b5ccc1b2. GOAT 2 tracks no project
// clones (v1 returns null when the environment lacks projectCloneTracking).
import type { ProjectCloneSnapshot, ScopedProjectRef } from "@goat/contracts";

export function useProjectClone(_ref: ScopedProjectRef | null): ProjectCloneSnapshot | null {
  return null;
}
