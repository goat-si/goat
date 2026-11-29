// Seam (P3-W tab frame): replaces v1 apps/web/src/browser/browserDefaults.ts @916b5ccc1b2. The lifted tab frame reads
// only `useBrowserDefaults().profiles` (RightPanelTabs.tsx: the "+" menu's Browser profile arrow, shown for 2+ profiles).
// GOAT 2 has no built-in browser profiles until P3-B lands its browser settings, so the list is empty and the arrow
// stays hidden (v1's own one-profile behaviour). P3-B replaces this seam with the v1 file. docs/PROVENANCE.md bridge table.
import type { BrowserProfile } from "@goat/contracts";

export interface BrowserDefaults {
  readonly profiles: ReadonlyArray<BrowserProfile>;
}

const NO_BROWSER_DEFAULTS: BrowserDefaults = { profiles: [] };

export function useBrowserDefaults(): BrowserDefaults {
  return NO_BROWSER_DEFAULTS;
}
