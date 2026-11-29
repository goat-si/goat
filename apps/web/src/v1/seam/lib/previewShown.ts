import type { ScopedThreadRef } from "@goat/contracts";

// GOAT 2 has no embedded preview on this surface.
export function useRoutePreviewShown(_threadRef: ScopedThreadRef | null): boolean {
  return false;
}
