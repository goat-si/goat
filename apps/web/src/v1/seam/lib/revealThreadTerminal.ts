// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/lib/revealThreadTerminal.ts @916b5cc. No terminal panel in GOAT 2 yet (Planned lens); rows never list running terminals, so this is never reached.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef } from "@goat/contracts";

export function revealThreadTerminal(_threadRef: ScopedThreadRef, _terminalId: string): void {}
