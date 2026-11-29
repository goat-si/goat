// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/browser/previewRuntime.ts @916b5cc. GOAT 2 has no preview browser.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

export function isPreviewAvailableFor(_environmentId: EnvironmentId): boolean {
  return false;
}
