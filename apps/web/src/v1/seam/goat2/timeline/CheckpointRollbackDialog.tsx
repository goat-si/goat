// GOAT 2 seam: Accessible confirmation dialog for checkpoint rollback & "Edit from here".
// Uses neutral AlertDialog controls, clear consequence copy, fresh external-edits safety check on open,
// inline expandable external-edits warning with aria-controls, optional "Inspect diff" jump,
// active-turn blocking, and "Restore files & edit" vs "Copy to composer only".
import { useEffect, useState } from "react";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import {
  AlertDialog,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../../../components/ui/alert-dialog";
import { Button } from "../../../components/ui/button";
import {
  formatCheckpointTargetLabel,
  refreshThreadCheckpoints,
  type CheckpointRestoreSafety,
} from "../../state/checkpointRollback.ts";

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
  readonly restoreSafety?: CheckpointRestoreSafety | null;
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

const EXTERNAL_EDITS_LIST_ID = "checkpoint-external-edits-list";

export function CheckpointRollbackDialog({
  request,
  isWorking,
  busy,
  onClose,
  onConfirmRestore,
  onCopyToComposerOnly,
  onInspectDiff,
}: CheckpointRollbackDialogProps) {
  const tr = useWebT();
  const client = useOptionalHostClient();
  const [expandedRequestKey, setExpandedRequestKey] = useState<string | null>(null);
  const [freshCheck, setFreshCheck] = useState<{
    readonly requestKey: string;
    readonly checking: boolean;
    readonly safety: CheckpointRestoreSafety | null | undefined;
  } | null>(null);

  const requestKey =
    request !== null ? `${request.threadId}:${request.turn}:${request.source}` : null;
  const requestThreadId = request?.threadId ?? null;

  // ratchet-allow react-effect-hooks -- fetches fresh external-edit restoreSafety when the rollback dialog opens
  useEffect(() => {
    if (requestKey === null || requestThreadId === null || !client) {
      setFreshCheck(null);
      return;
    }
    if (client.getSnapshot().connection !== "open") {
      setFreshCheck(null);
      return;
    }
    let cancelled = false;
    setFreshCheck({ requestKey, checking: true, safety: undefined });
    void refreshThreadCheckpoints({ client, threadId: requestThreadId }).then(
      (safety) => {
        if (cancelled) return;
        setFreshCheck({ requestKey, checking: false, safety });
      },
      () => {
        if (cancelled) return;
        setFreshCheck({ requestKey, checking: false, safety: undefined });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [client, requestKey, requestThreadId]);

  if (request === null || requestKey === null) return null;

  const showExternalPaths = expandedRequestKey === requestKey;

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

  const activeFreshCheck = freshCheck?.requestKey === requestKey ? freshCheck : null;
  const checkingSafety = activeFreshCheck?.checking === true;
  const safety =
    activeFreshCheck && activeFreshCheck.safety !== undefined
      ? activeFreshCheck.safety
      : (request.restoreSafety ?? null);
  const externalCount = safety?.externalEditCount ?? 0;
  const externalPaths = safety?.externalEditPaths ?? [];
  const omittedExternalCount =
    safety?.truncated && externalCount > externalPaths.length
      ? externalCount - externalPaths.length
      : 0;
  const toggleWord = showExternalPaths
    ? tr("rollback.externalEdits.hide")
    : tr("rollback.externalEdits.show");
  const externalSummaryText =
    externalCount === 1
      ? tr("rollback.externalEdits.singular", { toggle: toggleWord })
      : tr("rollback.externalEdits.plural", { count: externalCount, toggle: toggleWord });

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
          {checkingSafety && externalCount === 0 ? (
            <p
              data-checkpoint-external-edits-checking=""
              className="text-xs text-muted-foreground"
            >
              {tr("rollback.externalEdits.checking")}
            </p>
          ) : null}
          {externalCount > 0 ? (
            <div
              data-checkpoint-external-edits=""
              className="rounded-md border border-border bg-muted/40 px-2.5 py-2 text-xs text-foreground"
            >
              <button
                type="button"
                aria-expanded={showExternalPaths}
                aria-controls={EXTERNAL_EDITS_LIST_ID}
                data-checkpoint-external-edits-toggle=""
                onClick={() =>
                  setExpandedRequestKey((current) => (current === requestKey ? null : requestKey))
                }
                className="flex w-full cursor-pointer items-center justify-between gap-2 text-left font-medium text-foreground hover:opacity-80 focus-visible:outline-none focus-visible:underline"
              >
                <span>{externalSummaryText}</span>
              </button>
              {showExternalPaths ? (
                <ul
                  id={EXTERNAL_EDITS_LIST_ID}
                  data-checkpoint-external-edits-list=""
                  className="mt-1.5 max-h-32 space-y-0.5 overflow-y-auto border-t border-border/60 pt-1.5 font-mono text-[11px] text-muted-foreground"
                >
                  {externalPaths.map((filePath) => (
                    <li key={filePath} className="truncate">
                      {filePath}
                    </li>
                  ))}
                  {omittedExternalCount > 0 ? (
                    <li className="font-sans text-[11px] text-muted-foreground">
                      {tr("rollback.externalEdits.more", { count: omittedExternalCount })}
                    </li>
                  ) : null}
                </ul>
              ) : null}
            </div>
          ) : null}
          {isWorking ? (
            <p
              role="alert"
              data-checkpoint-rollback-active-warning=""
              className="rounded-md border border-border bg-muted/50 px-2.5 py-1.5 text-xs text-foreground"
            >
              {tr("rollback.warning.activeTurnDescription")}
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
