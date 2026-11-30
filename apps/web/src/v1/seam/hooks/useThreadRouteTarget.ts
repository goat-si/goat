// Seam (G20) for v1 apps/web/src/hooks/useThreadRouteTarget.ts (goat 916b5ccc1b2):
// Reflects the active thread from PaletteHostPort so CommandPalette exposes thread-scoped actions
// (such as "Toggle right panel") and thread toasts auto-dismiss when viewing that thread.
import { ThreadId, type ScopedThreadRef } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { useMemo } from "react";

import type { DraftId } from "../composerDraftStore";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { usePalettePort } from "../goat2/palette/palettePort";

export type ThreadRouteTarget =
  | { kind: "server"; threadRef: ScopedThreadRef }
  | { kind: "draft"; draftId: DraftId };

export function useThreadRouteTarget(): ThreadRouteTarget | null {
  const activeThreadId = usePalettePort()?.activeThreadId ?? null;
  return useMemo<ThreadRouteTarget | null>(
    () =>
      activeThreadId
        ? {
            kind: "server",
            threadRef: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(activeThreadId)),
          }
        : null,
    [activeThreadId],
  );
}
