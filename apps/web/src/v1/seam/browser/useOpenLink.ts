// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/browser/useOpenLink.ts @916b5cc. Every link opens in the system browser (no in-app preview in GOAT 2).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef } from "@goat/contracts";

export function useOpenLink(_threadRef: ScopedThreadRef | null | undefined): (
  url: string,
  options?: {
    readonly event?: { readonly metaKey: boolean; readonly ctrlKey: boolean; readonly button?: number | undefined };
    readonly threadRef?: ScopedThreadRef | undefined;
  },
) => Promise<void> {
  return async (url) => {
    window.open(url, "_blank", "noopener,noreferrer");
  };
}
