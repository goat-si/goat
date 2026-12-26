// GOAT 2 seam: inline editor that replaces a user message bubble when Edit is pressed on its hover bar (owner v2 spec
// 2026-12-16). Resend rewinds the thread to this message and sends the edited text as a new branch (< 1 / 2 >). When the
// message has a ready checkpoint, an opt-in checkbox (default off) previews the file restore plan and resends with it,
// and "Restore files only" restores the files and keeps the conversation. Loaded as its own chunk on first open.
import { useRef, useState } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { Button } from "../components/ui/button";
import { Checkbox } from "../components/ui/checkbox";
import { RotateCcwIcon } from "../components/solar";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { keptPlace, unlessChanged, useKeptText } from "../ui-state/keptText.ts";
import { previewCheckpointRestore, type CheckpointPreview } from "../state/checkpointPlanRestore.ts";
import { CheckpointRestorePreview } from "./CheckpointRestorePreview.tsx";
import type { RewindBranchDialogRequest } from "./branchActions.ts";
import type { RewindEditOutcome, RewindEditParams } from "./threadContext.ts";

export interface UserMessageInlineEditorProps {
  readonly request: RewindBranchDialogRequest;
  readonly isWorking: boolean;
  readonly busy: boolean;
  /** Checkpoints still loading or failed: the file restore is not offered yet and the editor says why. */
  readonly checkpointPending: "hidden" | "checking" | "error" | null;
  readonly onCancel: () => void;
  readonly onConfirm: (params: RewindEditParams) => Promise<RewindEditOutcome>;
  readonly onRestoreFilesOnly: (planHash?: string) => Promise<RewindEditOutcome>;
}

const actionClass = "h-auto min-h-7 max-w-full whitespace-normal wrap-anywhere sm:h-auto sm:min-h-6";

export function UserMessageInlineEditor({
  request,
  isWorking,
  busy,
  checkpointPending,
  onCancel,
  onConfirm,
  onRestoreFilesOnly,
}: UserMessageInlineEditorProps) {
  const tr = useWebT();
  const client = useOptionalHostClient();
  const previewSeqRef = useRef(0);
  const focusedRef = useRef(false);
  // The Edit button that opened the editor gets focus back on Cancel or Escape.
  const [returnFocus] = useState(() => (typeof document !== "undefined" && document.activeElement instanceof HTMLElement ? document.activeElement : null));
  // Another thread, another page or a row scrolled far away ends this editor: Edit on the same message goes on with its text.
  const [keptText, setText] = useKeptText<string>(keptPlace("message-edit", request.threadId, request.messageId));
  const text = keptText ?? request.messageText;
  const [restoreFiles, setRestoreFiles] = useState(false);
  const [preview, setPreview] = useState<{ readonly turn: number; readonly value: CheckpointPreview | "loading" } | null>(null);
  const [stale, setStale] = useState(false);

  // The checkpoint this message pairs with can change while the editor is open (checkpoints finish loading, a turn's
  // checkpoint goes away): a plan previewed for another turn no longer applies, so the box turns off and asks again.
  const turn = request.checkpointTurn;
  if (restoreFiles && preview !== null && preview.turn !== turn) {
    setRestoreFiles(false);
    setPreview(null);
    setStale(false);
  }
  const canRestoreFiles = turn !== null && client !== null;
  const shown = restoreFiles && preview !== null && preview.turn === turn ? preview.value : null;
  const plan = shown !== null && shown !== "loading" && shown.status === "ready" ? shown.plan : null;
  const withFiles = restoreFiles && canRestoreFiles;
  const filesReady = !withFiles || (plan !== null && !plan.restoreBlocked);
  const idle = !isWorking && !busy;
  const canSend = idle && filesReady && text.trim().length > 0;
  const canRestoreOnly = idle && filesReady;

  const loadPreview = (isStale: boolean) => {
    if (turn === null || !client) return;
    const seq = ++previewSeqRef.current;
    const previewTurn = turn;
    setRestoreFiles(true);
    setPreview({ turn: previewTurn, value: "loading" });
    setStale(isStale);
    void previewCheckpointRestore(client, request.threadId, previewTurn).then((next) => {
      if (previewSeqRef.current === seq) setPreview({ turn: previewTurn, value: next });
    });
  };

  const toggleRestoreFiles = (checked: boolean) => {
    if (busy) return;
    if (checked) {
      loadPreview(false);
      return;
    }
    previewSeqRef.current += 1;
    setRestoreFiles(false);
    setPreview(null);
    setStale(false);
  };

  const afterOutcome = (outcome: RewindEditOutcome) => {
    if (outcome && outcome.stale) loadPreview(true);
  };

  const send = () => {
    if (!canSend) return;
    void onConfirm({
      newText: text,
      ...(withFiles && turn !== null && plan !== null ? { restoreCheckpointTurn: turn, expectedPlanHash: plan.planHash } : {}),
    }).then((outcome) => {
      if (outcome && outcome.sent) setText(unlessChanged(text));
      afterOutcome(outcome);
    });
  };

  const restoreOnly = () => {
    if (!canRestoreOnly) return;
    void onRestoreFilesOnly(plan?.planHash).then(afterOutcome);
  };

  const cancel = () => {
    if (busy) return;
    setText(undefined);
    onCancel();
    if (returnFocus?.isConnected) returnFocus.focus();
  };

  return (
    <div
      data-user-message-editor=""
      className="flex w-full max-w-[80%] flex-col gap-2 rounded-(--radius-bubble) border border-border bg-background px-3 pt-2.5 pb-2 transition-colors duration-[90ms] ease-out focus-within:border-foreground/25 motion-reduce:transition-none"
      onKeyDown={(event) => {
        if (event.key !== "Escape" || isImeComposingEvent(event.nativeEvent)) return;
        event.preventDefault();
        event.stopPropagation();
        cancel();
      }}
    >
      <textarea
        ref={(element) => {
          if (!element || focusedRef.current) return;
          focusedRef.current = true;
          element.focus();
          element.setSelectionRange(element.value.length, element.value.length);
        }}
        aria-label={tr("editFromHere.editorLabel")}
        placeholder={tr("rollback.branch.promptPlaceholder")}
        rows={2}
        disabled={busy}
        value={text}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey)) return;
          if (isImeComposingEvent(event.nativeEvent)) return;
          event.preventDefault();
          send();
        }}
        className="field-sizing-content max-h-72 min-h-12 w-full resize-none bg-transparent text-sm text-foreground outline-none placeholder:text-muted-foreground disabled:opacity-60"
      />
      {canRestoreFiles ? (
        <div className="flex flex-col gap-2 border-t border-border/70 pt-2">
          <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground select-none">
            <Checkbox
              data-restore-files-toggle=""
              checked={withFiles}
              disabled={busy}
              onCheckedChange={(checked) => toggleRestoreFiles(checked === true)}
            />
            <span>{tr("editFromHere.restoreFilesToggle")}</span>
          </label>
          {shown !== null ? (
            <CheckpointRestorePreview preview={shown} stale={stale} onRetry={() => loadPreview(false)} flat />
          ) : null}
        </div>
      ) : checkpointPending === "checking" || checkpointPending === "error" ? (
        <p data-user-message-editor-checkpoints={checkpointPending} className="border-t border-border/70 pt-2 text-xs text-muted-foreground">
          {tr(checkpointPending === "error" ? "rollback.checkpoints.failed" : "rollback.checkpoints.checking")}
        </p>
      ) : null}
      {isWorking ? (
        <p role="alert" className="text-xs text-foreground">{tr("rollback.warning.activeTurnDescription")}</p>
      ) : (
        <p className="text-2xs text-muted-foreground">{tr("rollback.branch.sideEffectsNotice")}</p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        {canRestoreFiles ? (
          <Button type="button" size="xs" variant="ghost-muted" className={actionClass} data-restore-files-only="" disabled={!canRestoreOnly} onClick={restoreOnly}>
            <RotateCcwIcon className="size-3" />
            {tr("editFromHere.restoreFilesOnly")}
          </Button>
        ) : null}
        <div className="ms-auto flex max-w-full flex-wrap items-center justify-end gap-1.5">
          <Button type="button" size="xs" variant="ghost" className={actionClass} disabled={busy} data-user-message-cancel="" onClick={cancel}>
            {tr("rollback.dialog.cancel")}
          </Button>
          <Button type="button" size="xs" variant="default" className={actionClass} disabled={!canSend} data-user-message-resend="" onClick={send}>
            {busy ? tr("rollback.branch.sending") : tr(withFiles ? "editFromHere.restoreAndResend" : "editFromHere.resend")}
          </Button>
        </div>
      </div>
    </div>
  );
}
