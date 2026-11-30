// Seam (G20) for v1 apps/web/src/components/preview/findAvailability.ts @916b5ccc1b2:
// Preview find availability is false until built-in browser find is bridged.
import type { ScopedThreadRef } from "@goat/contracts";

export function usePreviewFindAvailable(_threadRef: ScopedThreadRef | null): boolean {
  return false;
}
