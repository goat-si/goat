// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/browserHistoryStore.ts @916b5cc. No in-app browser history in GOAT 2.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef } from "@goat/contracts";

export function recordVisitForThread(_ref: ScopedThreadRef, _url: string, _at?: number): void {}
