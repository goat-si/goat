// GOAT 2 seam: Accessible Rewind & Edit dialog for in-thread conversation branching (< 1 / 2 >).
// Event-driven checkpoint plan preview (zero useEffect hooks), IME-safe Cmd/Ctrl+Enter submit,
// optional Conversation-only vs Conversation + local files mode, and honest external side-effects notice.
import { useRef, useState } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import {
  AlertDialog,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../components/ui/alert-dialog";
import { Button } from "../components/ui/button";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { previewCheckpointRestore, type CheckpointPreview } from "../state/checkpointPlanRestore.ts";
import { CheckpointRestorePreview } from "./CheckpointRestorePreview.tsx";
import type { RewindBranchDialogRequest } from "./branchActions.ts";
import { cn } from "../lib/utils.ts";

export interface RewindBranchDialogProps {
  readonly request: RewindBranchDialogRequest | null;
  readonly isWorking: boolean;
  readonly busy: boolean;
  readonly onClose: () => void;
  readonly onConfirm: (params: {
    readonly newText?: string | undefined;
    readonly draftText?: string | undefined;
    readonly restoreCheckpointTurn?: number | undefined;
    readonly expectedPlanHash?: string | undefined;
  }) => Promise<{ readonly stale?: boolean } | void> | void;
}

type RewindMode = "conversation" | "conversation_and_files";

export function RewindBranchDialog({
  request,
  isWorking,
  busy,
  onClose,
  onConfirm,
}: RewindBranchDialogProps) {
  const tr = useWebT();
  const client = useOptionalHostClient();
  const previewSeqRef = useRef(0);

  const [session, setSession] = useState<{
    readonly request: RewindBranchDialogRequest | null;
    readonly text: string;
    readonly mode: RewindMode;
    readonly preview: CheckpointPreview | "loading" | null;
    readonly stale: boolean;
  }>({
    request: null,
    text: "",
    mode: "conversation",
    preview: null,
    stale: false,
  });

  if (request === null) {
    if (session.request !== null) {
      setSession({ request: null, text: "", mode: "conversation", preview: null, stale: false });
    }
    return null;
  }

  if (session.request !== request) {
    setSession({
      request,
      text: request.messageText,
      mode: "conversation",
      preview: null,
      stale: false,
    });
  }

  const activeText = session.request === request ? session.text : request.messageText;
  const activeMode = session.request === request ? session.mode : "conversation";
  const activePreview = session.request === request ? session.preview : null;
  const activeStale = session.request === request ? session.stale : false;

  const canRestoreFiles = request.checkpointTurn !== null && client !== null;
  const readyPlan =
    activeMode === "conversation_and_files" &&
    activePreview !== null &&
    activePreview !== "loading" &&
    activePreview.status === "ready"
      ? activePreview.plan
      : null;

  const loadFilePreview = (stale: boolean) => {
    if (request.checkpointTurn === null || !client) return;
    const seq = ++previewSeqRef.current;
    setSession((cur) => ({
      ...cur,
      request,
      mode: "conversation_and_files",
      preview: "loading",
      stale,
    }));
    void previewCheckpointRestore(client, request.threadId, request.checkpointTurn).then((preview) => {
      if (previewSeqRef.current !== seq) return;
      setSession((cur) => (cur.request === request ? { ...cur, preview } : cur));
    });
  };

  const selectMode = (next: RewindMode) => {
    if (busy || next === activeMode) return;
    if (next === "conversation") {
      previewSeqRef.current += 1;
      setSession((cur) => ({ ...cur, request, mode: "conversation", preview: null, stale: false }));
      return;
    }
    loadFilePreview(false);
  };

  const filesReady =
    activeMode === "conversation" || (readyPlan !== null && !readyPlan.restoreBlocked);
  const canSend = !isWorking && !busy && filesReady && activeText.trim().length > 0;
  const canRewindOnly = !isWorking && !busy && filesReady;

  const submit = (sendMessage: boolean) => {
    if (sendMessage && !canSend) return;
    if (!sendMessage && !canRewindOnly) return;
    const withFiles = activeMode === "conversation_and_files" && request.checkpointTurn !== null && readyPlan !== null;
    void Promise.resolve(
      onConfirm({
        ...(sendMessage ? { newText: activeText } : { draftText: activeText }),
        ...(withFiles
          ? { restoreCheckpointTurn: request.checkpointTurn, expectedPlanHash: readyPlan.planHash }
          : {}),
      }),
    ).then((outcome) => {
      if (outcome && outcome.stale) {
        loadFilePreview(true);
      }
    });
  };

  return (
    <AlertDialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <AlertDialogPopup data-rewind-branch-dialog="" className="max-w-lg">
        <AlertDialogHeader className="pb-3">
          <AlertDialogTitle>{tr("rollback.branch.dialogTitle")}</AlertDialogTitle>
          <AlertDialogDescription className="text-sm">
            {tr("rollback.branch.dialogDescription")}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <div className="flex max-h-[65vh] min-h-0 flex-col gap-3 overflow-y-auto overscroll-contain px-5 pb-4">
          <textarea
            data-rewind-branch-input=""
            aria-label={tr("rollback.branch.dialogTitle")}
            placeholder={tr("rollback.branch.promptPlaceholder")}
            rows={4}
            disabled={busy}
            value={activeText}
            onChange={(event) => {
              const value = event.target.value;
              setSession((cur) => ({ ...cur, request, text: value }));
            }}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey)) return;
              if (isImeComposingEvent(event.nativeEvent)) return;
              event.preventDefault();
              submit(true);
            }}
            className="min-h-24 w-full resize-y rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-3 py-2 text-sm text-foreground placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60"
          />
          {canRestoreFiles ? (
            <div className="flex flex-col gap-2">
              <div
                role="radiogroup"
                aria-label={tr("rollback.branch.dialogTitle")}
                className="grid grid-cols-2 gap-1 rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] p-1 text-xs"
              >
                <button
                  type="button"
                  role="radio"
                  aria-checked={activeMode === "conversation"}
                  data-rewind-mode="conversation"
                  disabled={busy}
                  onClick={() => selectMode("conversation")}
                  className={cn(
                    "cursor-pointer rounded-md px-2.5 py-1.5 font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                    activeMode === "conversation"
                      ? "bg-background text-foreground shadow-xs"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  {tr("rollback.branch.modeConversation")}
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={activeMode === "conversation_and_files"}
                  data-rewind-mode="conversation_and_files"
                  disabled={busy}
                  onClick={() => selectMode("conversation_and_files")}
                  className={cn(
                    "cursor-pointer rounded-md px-2.5 py-1.5 font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                    activeMode === "conversation_and_files"
                      ? "bg-background text-foreground shadow-xs"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  {tr("rollback.branch.modeConversationAndFiles")}
                </button>
              </div>
              {activeMode === "conversation_and_files" && activePreview !== null ? (
                <CheckpointRestorePreview
                  preview={activePreview}
                  stale={activeStale}
                  onRetry={() => loadFilePreview(false)}
                />
              ) : null}
            </div>
          ) : null}
          <p
            data-rewind-side-effects-notice=""
            className="rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-2.5 py-1.5 text-xs text-muted-foreground"
          >
            {tr("rollback.branch.sideEffectsNotice")}
          </p>
          {isWorking ? (
            <p
              role="alert"
              className="rounded-[10px] border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-2.5 py-1.5 text-xs text-foreground"
            >
              {tr("rollback.warning.activeTurnDescription")}
            </p>
          ) : null}
        </div>
        <AlertDialogFooter>
          <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={onClose}>
            {tr("rollback.dialog.cancel")}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={!canRewindOnly}
            data-rewind-branch-only=""
            onClick={() => submit(false)}
          >
            {tr("rollback.branch.rewindOnly")}
          </Button>
          <Button
            type="button"
            variant="default"
            size="sm"
            disabled={!canSend}
            data-rewind-branch-send=""
            onClick={() => submit(true)}
          >
            {busy ? tr("rollback.branch.sending") : tr("rollback.branch.send")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}
