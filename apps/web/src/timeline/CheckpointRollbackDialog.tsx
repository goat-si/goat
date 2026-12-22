// GOAT 2 seam: Accessible confirmation dialog for checkpoint rollback & "Edit from here".
// Uses neutral AlertDialog controls, clear consequence copy, fresh external-edits safety check on open,
// inline expandable external-edits warning with aria-controls, optional "Inspect diff" jump,
// active-turn blocking, and "Restore files & edit" vs "Copy to composer only".
import { useEffect, useState } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { useHostStatusFlag } from "../host/hostStatusFlag.ts";
import {
  AlertDialog,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../components/ui/alert-dialog";
import { Button } from "../components/ui/button";
import {
  refreshThreadCheckpoints,
  type CheckpointRestoreSafety,
} from "../state/checkpointRollback.ts";
import {
  previewCheckpointRestore,
  useCheckpointPlanSupported,
  type CheckpointPreview,
} from "../state/checkpointPlanRestore.ts";
import { CheckpointRestorePreview } from "./CheckpointRestorePreview.tsx";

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
  /** Called with the previewed plan's hash when the host previews checkpoint restores (part 2-02 §3.1); a plan the
   * working tree no longer matches answers `{ stale: true }` and the dialog previews again. */
  readonly onConfirmRestore: (planHash?: string) => void | Promise<{ readonly stale?: boolean } | void>;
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
  const [retry, setRetry] = useState(0);
  const [freshCheck, setFreshCheck] = useState<{
    readonly request: CheckpointRollbackDialogRequest;
    readonly retry: number;
    readonly status: "checking" | "error" | "ready";
    readonly safety: CheckpointRestoreSafety | null;
  } | null>(null);
  const [planCheck, setPlanCheck] = useState<{
    readonly request: CheckpointRollbackDialogRequest;
    readonly retry: number;
    readonly preview: CheckpointPreview | "loading";
  } | null>(null);
  const [staleRequest, setStaleRequest] = useState<CheckpointRollbackDialogRequest | null>(null);

  const requestKey =
    request !== null ? `${request.threadId}:${request.turn}:${request.source}` : null;
  const requestThreadId = request?.threadId ?? null;
  const planServed = useHostStatusFlag(client, (c) => c.checkpointRestorePlan?.());
  const planSupported = useCheckpointPlanSupported(client, requestThreadId);
  // A reconnect clears the flag until the host's next status, and a full card sync can drop the card for a moment: a
  // request that previewed a plan never falls to the revert flow meanwhile, which would offer the restore its plan refused.
  const planActive = planSupported || (planServed !== false && request !== null && planCheck?.request === request);

  // ratchet-allow react-effect-hooks -- fetches fresh external-edit restoreSafety when the rollback dialog opens
  useEffect(() => {
    if (request === null || requestKey === null || requestThreadId === null) {
      return;
    }
    if (!client || client.getSnapshot().connection !== "open") {
      setFreshCheck({ request, retry, status: "error", safety: null });
      if (planActive) setPlanCheck({ request, retry, preview: { status: "error", message: "" } });
      return;
    }
    let cancelled = false;
    setFreshCheck({ request, retry, status: "checking", safety: null });
    if (planActive) {
      setPlanCheck({ request, retry, preview: "loading" });
      void previewCheckpointRestore(client, requestThreadId, request.turn).then((preview) => {
        if (!cancelled) setPlanCheck({ request, retry, preview });
      });
    }
    void refreshThreadCheckpoints({ client, threadId: requestThreadId, isCurrent: () => !cancelled }).then(
      (safety) => {
        if (cancelled) return;
        setFreshCheck({ request, retry, status: safety ? "ready" : "error", safety });
      },
      () => {
        if (cancelled) return;
        setFreshCheck({ request, retry, status: "error", safety: null });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [client, planActive, request, requestKey, requestThreadId, retry]);

  if (request === null || requestKey === null) return null;

  const showExternalPaths = expandedRequestKey === requestKey;

  const targetTitle =
    request.turn === 0
      ? tr("rollback.dialog.titleStart")
      : tr("rollback.dialog.titleTurn", { turn: request.turn });
  const targetDetail =
    request.turn === 0
      ? tr("rollback.dialog.targetStart")
      : tr("rollback.dialog.targetTurn", { turn: request.turn });
  const isUserMessageEdit =
    request.source === "user-message" && request.messageText !== undefined;

  const activeFreshCheck = freshCheck?.request === request && freshCheck.retry === retry ? freshCheck : null;
  const checkingSafety = !activeFreshCheck || activeFreshCheck.status === "checking";
  const preview = planActive ? (planCheck?.request === request && planCheck.retry === retry ? planCheck.preview : "loading") : null;
  const readyPlan = preview !== null && preview !== "loading" && preview.status === "ready" ? preview.plan : null;
  // A previewed plan names the files edited outside GOAT itself; the older summary is for the revert flow.
  const safety = activeFreshCheck?.status === "ready" && !planActive ? activeFreshCheck.safety : null;
  const canConfirm = planActive
    ? readyPlan !== null && !readyPlan.restoreBlocked
    : activeFreshCheck?.status === "ready";
  const confirm = () => {
    if (!planActive) {
      void onConfirmRestore();
      return;
    }
    if (readyPlan === null) return;
    void Promise.resolve(onConfirmRestore(readyPlan.planHash)).then((outcome) => {
      if (outcome && outcome.stale) {
        setStaleRequest(request);
        setRetry((value) => value + 1);
      }
    });
  };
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
      <AlertDialogPopup data-checkpoint-rollback-dialog="" className={planActive ? "max-w-lg" : "max-w-md"}>
        <AlertDialogHeader className="pb-3">
          <AlertDialogTitle>{targetTitle}</AlertDialogTitle>
          <AlertDialogDescription className="text-sm">
            {tr("rollback.dialog.description")}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <div className="flex max-h-[60vh] min-h-0 flex-col gap-3 overflow-y-auto overscroll-contain px-5 pb-4">
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-2.5 py-1.5 text-xs text-foreground">
            <span className="font-medium">{targetDetail}</span>
            {request.filesSummary && request.filesSummary.count > 0 ? (
              <span className="tabular-nums text-muted-foreground">
                {request.filesSummary.count === 1
                  ? tr("rollback.dialog.fileSingular")
                  : tr("rollback.dialog.filePlural", { count: request.filesSummary.count })}
                {` (+${request.filesSummary.additions} -${request.filesSummary.deletions})`}
              </span>
            ) : null}
          </div>
          {preview !== null ? (
            <CheckpointRestorePreview preview={preview} stale={staleRequest === request} onRetry={() => setRetry((value) => value + 1)} />
          ) : null}
          {!planActive && checkingSafety && externalCount === 0 ? (
            <p
              data-checkpoint-external-edits-checking=""
              className="text-xs text-muted-foreground"
            >
              {tr("rollback.externalEdits.checking")}
            </p>
          ) : null}
          {!planActive && activeFreshCheck?.status === "error" ? (
            <p role="alert" className="text-xs text-[var(--goat2-danger-text)]">
              {tr("rollback.dialog.checkFailed")} · <button type="button" data-checkpoint-safety-retry="" className="cursor-pointer rounded-sm underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" onClick={() => setRetry((value) => value + 1)}>{tr("rollback.dialog.retry")}</button>
            </p>
          ) : null}
          {externalCount > 0 ? (
            <div
              data-checkpoint-external-edits=""
              className="rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-2.5 py-2 text-xs text-foreground"
            >
              <button
                type="button"
                aria-expanded={showExternalPaths}
                aria-controls={EXTERNAL_EDITS_LIST_ID}
                data-checkpoint-external-edits-toggle=""
                onClick={() =>
                  setExpandedRequestKey((current) => (current === requestKey ? null : requestKey))
                }
                className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-sm text-left font-medium text-foreground hover:opacity-80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <span>{externalSummaryText}</span>
              </button>
              {showExternalPaths ? (
                <ul
                  id={EXTERNAL_EDITS_LIST_ID}
                  data-checkpoint-external-edits-list=""
                  className="mt-1.5 max-h-32 space-y-0.5 overflow-y-auto border-t border-[var(--goat2-overlay-divider)] pt-1.5 font-mono text-xs text-muted-foreground"
                >
                  {externalPaths.map((filePath) => (
                    <li key={filePath} className="truncate">
                      {filePath}
                    </li>
                  ))}
                  {omittedExternalCount > 0 ? (
                    <li className="font-sans text-xs text-muted-foreground">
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
              className="rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-2.5 py-1.5 text-xs text-foreground"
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
                className="cursor-pointer rounded-sm text-xs font-medium text-foreground underline underline-offset-2 hover:opacity-80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                {tr("rollback.dialog.inspectDiff")}
              </button>
            </div>
          ) : null}
        </div>
        <AlertDialogFooter>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={onClose}
          >
            {tr("rollback.dialog.cancel")}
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
              {tr("rollback.dialog.copyOnly")}
            </Button>
          ) : null}
          <Button
            type="button"
            variant="default"
            size="sm"
            disabled={isWorking || busy || !canConfirm}
            data-checkpoint-confirm-restore=""
            onClick={confirm}
          >
            {busy
              ? tr("rollback.dialog.restoring")
              : isUserMessageEdit
                ? tr("rollback.dialog.restoreEdit")
                : tr("rollback.dialog.restore")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}
