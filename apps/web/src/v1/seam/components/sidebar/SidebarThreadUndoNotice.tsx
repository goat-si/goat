// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/sidebar/SidebarThreadUndoNotice.tsx @916b5cc.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState, type Dispatch, type SetStateAction } from "react";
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

// Outside the component: React Compiler does not compile try/finally.
async function undoSidebarEntry(
  entry: SidebarUndoEntry,
  isUndoing: boolean,
  webT: ReturnType<typeof useWebT>,
  setUndoingId: Dispatch<SetStateAction<string | null>>,
  setErrorState: Dispatch<SetStateAction<{ readonly id: string; readonly message: string } | null>>,
) {
  if (isUndoing) return;
  const targetId = entry.id;
  const undoAction = entry.onUndo;
  setUndoingId(targetId);
  setErrorState(null);
  let succeeded = false;
  try {
    await undoAction();
    succeeded = true;
  } catch (error: unknown) {
    setErrorState({
      id: targetId,
      message: error instanceof Error && error.message.trim() ? error.message : webT("sidebarUndo.error"),
    });
  } finally {
    setUndoingId((current) => (current === targetId ? null : current));
    if (succeeded) {
      clearSidebarUndo(targetId);
    }
  }
}

export function SidebarThreadUndoNotice({ className }: { readonly className?: string }) {
  const webT = useWebT();
  const entry = useSidebarUndo();
  const [undoingId, setUndoingId] = useState<string | null>(null);
  const [errorState, setErrorState] = useState<{ readonly id: string; readonly message: string } | null>(null);

  if (entry === null) return null;

  const isUndoing = undoingId === entry.id;
  const errorMessage = errorState?.id === entry.id ? errorState.message : null;

  const handleUndo = () => undoSidebarEntry(entry, isUndoing, webT, setUndoingId, setErrorState);

  return (
    <div
      role="status"
      aria-live="polite"
      data-sidebar-undo-notice={entry.kind}
      className={cn(
        "flex flex-col gap-1 rounded-lg border border-border/75 bg-sidebar px-2.5 py-1.5 text-2xs leading-5 text-sidebar-foreground shadow-xs",
        className,
      )}
    >
      <div className="flex items-center justify-between gap-2">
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
      {errorMessage ? (
        <p role="alert" className="text-2xs text-destructive">
          {errorMessage}
        </p>
      ) : null}
    </div>
  );
}
