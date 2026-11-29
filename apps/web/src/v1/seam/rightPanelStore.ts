// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/rightPanelStore.ts @916b5cc. No right file panel in GOAT 2's thread view: opening a file there does nothing.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef } from "@goat/contracts";

const state = {
  openFile: (_threadRef: ScopedThreadRef, _path: string, _line?: number | null): void => {},
};

export const useRightPanelStore = { getState: () => state };
