// Seam (lane F, gap G6) for v1 apps/web/src/components/sideChat/sideChatFromComposer.ts @916b5ccc1b2: GOAT 2 has no side chat
// (the lifted canOpenSideChat never offers it here), so nothing is queued.
import type { ScopedThreadRef } from "@goat/contracts";

export function queueSideChatQuestion(_threadKey: string, _threadRef: ScopedThreadRef, _prompt: string): void {}
