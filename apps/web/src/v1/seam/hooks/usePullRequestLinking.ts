// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/hooks/usePullRequestLinking.ts @916b5cc. GOAT 2 threads link no pull requests yet.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ScopedThreadRef } from "@goat/contracts";

export function usePullRequestLinking(_environmentId: EnvironmentId | null | undefined) {
  return {
    canLink: (_href: string): boolean => false,
    isLinked: (_thread: unknown, _href: string): boolean => false,
    changeLink: async (_threadRef: ScopedThreadRef, _href: string, _linked: boolean): Promise<void> => {},
  };
}
