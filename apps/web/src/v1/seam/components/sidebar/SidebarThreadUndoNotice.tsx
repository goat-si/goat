// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/sidebar/SidebarThreadUndoNotice.tsx @916b5cc.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState } from "react";
import { useWebT } from "../../../../i18n/index.ts";
import { cn } from "../../../lib/utils";
import {
  clearSidebarUndo,
  pushSidebarUndo,
  useSidebarUndo,
  type PushSidebarUndoInput,
  type SidebarUndoActionKind,
  type SidebarUndoEntry,
} from "./sidebarUndoStore.ts";

export {
  clearSidebarUndo,
  pushSidebarUndo,
  useSidebarUndo,
  type PushSidebarUndoInput,
  type SidebarUndoActionKind,
  type SidebarUndoEntry,
};

export function SidebarThreadUndoNotice({ className }: { readonly className?: string }) {
  const webT = useWebT();
  const entry = useSidebarUndo();
  const [undoingId, setUndoingId] = useState<string | null>(null);

  if (entry === null) return null;

  const isUndoing = undoingId === entry.id;

  const handleUndo = async () => {
    if (isUndoing) return;
    const targetId = entry.id;
    const undoAction = entry.onUndo;
    setUndoingId(targetId);
    try {
      await undoAction();
    } catch {
      // Callers report undo failures via their own error state; still clear the toast below.
    } finally {
      setUndoingId((current) => (current === targetId ? null : current));
      clearSidebarUndo(targetId);
    }
  };

  return (
    <div
      role="status"
      aria-live="polite"
      data-sidebar-undo-notice={entry.kind}
      className={cn(
        "flex items-center justify-between gap-2 rounded-lg border border-border/75 bg-sidebar px-2.5 py-1.5 text-2xs leading-5 text-sidebar-foreground shadow-xs",
        className,
      )}
    >
      <span className="min-w-0 flex-1 truncate text-sidebar-muted-foreground">{entry.summary}</span>
      <div className="flex shrink-0 items-center gap-1.5">
        <button
          type="button"
          disabled={isUndoing}
          onClick={() => void handleUndo()}
          className="inline-flex cursor-pointer items-center rounded-md border border-border/80 bg-background px-1.5 py-0.5 text-2xs font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50"
        >
          {isUndoing ? webT("sidebarUndo.undoing") : webT("sidebarUndo.undo")}
        </button>
        <button
          type="button"
          aria-label={webT("sidebarUndo.dismiss")}
          disabled={isUndoing}
          onClick={() => clearSidebarUndo(entry.id)}
          className="inline-flex cursor-pointer items-center rounded-md px-1 py-0.5 text-2xs text-sidebar-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50"
        >
          {webT("sidebarUndo.dismiss")}
        </button>
      </div>
    </div>
  );
}
