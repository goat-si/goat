// Seam (G20) for v1 apps/web/src/components/promoteThread.ts @916b5ccc1b2:
// Subagent thread promotion is not available in GOAT 2 yet.
import type { ScopedThreadRef } from "@goat2/contracts";

export function useCanPromoteThread(_thread: unknown): boolean {
  return false;
}

export function usePromoteThread(): (threadRef: ScopedThreadRef) => Promise<boolean> {
  return async () => false;
}
