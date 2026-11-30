// Seam (G20) for v1 apps/web/src/hooks/useThreadActionMenu.ts @916b5ccc1b2:
// Per-thread palette actions return empty until thread action menu commands are bridged to the palette.
import type { ContextMenuItem, ScopedThreadRef } from "@goat/contracts";
import type { ThreadActionMenuId } from "../../components/threadActionMenu.logic";

export interface ThreadActionMenuResult {
  readonly items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>;
  readonly run: (id: ThreadActionMenuId) => Promise<void>;
}

export function useThreadActionMenu(_input: {
  readonly threadRef: ScopedThreadRef | null;
  readonly projectCwd: string | null;
  readonly globalAgent?: boolean;
  readonly canShareWithGuest?: boolean;
}): { readonly readMenu: () => ThreadActionMenuResult | null } {
  return {
    readMenu: () => null,
  };
}
