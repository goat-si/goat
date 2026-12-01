// GOAT 2 seam (Wave B-2): Accessible confirmation dialog for checkpoint rollback & "Edit from here".
// Uses neutral GOAT 2 / v1 AlertDialog controls, clear consequence copy, optional "Inspect diff" jump,
// active-turn blocking, and "Restore files & edit" vs "Copy to composer only" for user-message edits.
import {
  AlertDialog,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../../../components/ui/alert-dialog";
import { Button } from "../../../components/ui/button";
import { formatCheckpointTargetLabel } from "../../state/checkpointRollback.ts";

export interface CheckpointRollbackDialogRequest {
  readonly threadId: string;
  /** 0 = thread start (before Turn 1); N >= 1 = Turn N. */
  readonly turn: number;
  readonly runId?: string | null;
  readonly source: "user-message" | "checkpoint-item" | "changes-panel";
  readonly messageText?: string;
  readonly filesSummary?: {
    readonly count: number;
    readonly additions: number;
    readonly deletions: number;
  } | null;
}

export interface CheckpointRollbackDialogProps {
  readonly request: CheckpointRollbackDialogRequest | null;
  readonly isWorking: boolean;
  readonly busy: boolean;
  readonly onClose: () => void;
  readonly onConfirmRestore: () => void;
  readonly onCopyToComposerOnly?: (() => void) | undefined;
  readonly onInspectDiff?: (() => void) | undefined;
}

export function CheckpointRollbackDialog({
  request,
  isWorking,
  busy,
  onClose,
  onConfirmRestore,
  onCopyToComposerOnly,
  onInspectDiff,
}: CheckpointRollbackDialogProps) {
  if (request === null) return null;

  const targetTitle =
    request.turn === 0
      ? "Roll back workspace to thread start"
      : `Roll back workspace to Turn ${request.turn}`;
  const targetDetail =
    request.turn === 0
      ? "Thread start (before Turn 1)"
      : formatCheckpointTargetLabel(request.turn);
  const isUserMessageEdit =
    request.source === "user-message" && request.messageText !== undefined;

  return (
    <AlertDialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <AlertDialogPopup data-checkpoint-rollback-dialog="" className="max-w-md">
        <AlertDialogHeader>
          <AlertDialogTitle className="text-base">{targetTitle}</AlertDialogTitle>
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border/70 bg-muted/40 px-2.5 py-1.5 text-xs text-foreground">
            <span className="font-medium">{targetDetail}</span>
            {request.filesSummary && request.filesSummary.count > 0 ? (
              <span className="tabular-nums text-muted-foreground">
                {request.filesSummary.count === 1
                  ? "1 changed file"
                  : `${request.filesSummary.count} changed files`}
                {` (+${request.filesSummary.additions} -${request.filesSummary.deletions})`}
              </span>
            ) : null}
          </div>
          <AlertDialogDescription className="text-sm">
            Restores workspace files to this checkpoint (conversation history is kept). A safety
            snapshot of your current workspace will be saved so you can undo this rollback.
          </AlertDialogDescription>
          {isWorking ? (
            <p
              role="alert"
              data-checkpoint-rollback-active-warning=""
              className="rounded-md border border-border bg-muted/50 px-2.5 py-1.5 text-xs text-foreground"
            >
              Stop the current turn before rolling back.
            </p>
          ) : null}
          {onInspectDiff && request.source !== "changes-panel" ? (
            <div>
              <button
                type="button"
                data-checkpoint-inspect-diff=""
                onClick={onInspectDiff}
                className="cursor-pointer text-xs font-medium text-foreground underline underline-offset-2 hover:opacity-80"
              >
                Inspect diff
              </button>
            </div>
          ) : null}
        </AlertDialogHeader>
        <AlertDialogFooter>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={onClose}
          >
            Cancel
          </Button>
          {isUserMessageEdit && onCopyToComposerOnly ? (
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              data-checkpoint-copy-only=""
              onClick={onCopyToComposerOnly}
            >
              Copy to composer only
            </Button>
          ) : null}
          <Button
            type="button"
            variant="default"
            size="sm"
            disabled={isWorking || busy}
            data-checkpoint-confirm-restore=""
            onClick={onConfirmRestore}
          >
            {busy
              ? "Restoring…"
              : isUserMessageEdit
                ? "Restore files & edit"
                : "Roll back files"}
          </Button>
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}
