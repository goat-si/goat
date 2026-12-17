// Pure Web diff review ergonomics: surfaces accumulated multi-file line review comments in the
// Changes tab with a one-click monochrome primary "Send to agent" action and 2-step inline "Clear"
// confirmation, animated smoothly via compositor-friendly DisclosureFold (0fr <-> 1fr).
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useClient, useClientActions } from "../host/HostProvider.tsx";
import type { ThreadCard } from "../host/wire.ts";
import { poolMainReaderFor, threadSendTarget } from "../bot-home/poolMainBot.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { useWebT } from "../i18n/index.ts";
import { SendIcon } from "../components/solar";
import { DisclosureFold } from "../motion/index.ts";
import {
  messageWithReviewComments,
  removeReviewComments,
  useThreadReviewComments,
} from "./threadReviewComments.tsx";

export interface ReviewCommentBatchBarProps {
  readonly threadId: string;
  readonly sendThreadId: string;
  readonly machine?: MachineRef | null;
  readonly fenced?: boolean;
  /** The thread's card: a Hub bot conversation's comments go out under its Hub's fence (#6208). */
  readonly card?: Pick<ThreadCard, "id" | "kind" | "botId" | "machine"> | null;
}

export function ReviewCommentBatchBar({
  threadId,
  sendThreadId,
  machine = null,
  fenced = false,
  card = null,
}: ReviewCommentBatchBarProps) {
  const actions = useClientActions();
  const client = useClient();
  const t = useWebT();
  const comments = useThreadReviewComments(threadId);
  const [confirmState, setConfirmState] = useState<{
    readonly key: string;
    readonly confirming: boolean;
  }>({ key: "", confirming: false });

  const [lastSummary, setLastSummary] = useState("");

  const commentSignature = `${threadId}:${comments.map((comment) => comment.id).join(",")}`;
  const confirmingClear = confirmState.confirming && confirmState.key === commentSignature;
  const open = comments.length > 0;

  const count = comments.length;
  const uniqueFiles = new Set(comments.map((comment) => comment.filePath)).size;
  const countLabel = t(count === 1 ? "changes.lineCommentOne" : "changes.lineCommentOther", {
    count,
  });
  const activeSummary =
    count > 0
      ? uniqueFiles > 1
        ? `${countLabel} · ${t("changes.reviewBatch.filesCount", { count: uniqueFiles })}`
        : countLabel
      : "";
  if (activeSummary !== "" && activeSummary !== lastSummary) {
    setLastSummary(activeSummary);
  }
  const summaryLabel = activeSummary || lastSummary;

  return (
    <DisclosureFold open={open} resetKey={threadId}>
      {() => {
        const handleSend = () => {
          if (fenced || comments.length === 0) return;
          const snapshot = [...comments];
          const payload = messageWithReviewComments("", snapshot);
          if (!payload.trim()) return;
          const target = card ? threadSendTarget(client, card) : { threadId: sendThreadId, ...(machine ? { machine } : {}) };
          if (!target) {
            // The comments stay for a send once the Hub's roster holds this bot conversation again.
            toastManager.add({ type: "error", title: t("composer.hubBotUnavailable") });
            poolMainReaderFor(client).refresh();
            return;
          }
          actions.sendMessage(target, payload, "followup");
          removeReviewComments(
            threadId,
            snapshot.map((comment) => comment.id),
          );
          setConfirmState({ key: "", confirming: false });
        };

        const handleConfirmClear = () => {
          removeReviewComments(
            threadId,
            comments.map((comment) => comment.id),
          );
          setConfirmState({ key: "", confirming: false });
        };

        return (
          <div
            role="region"
            aria-label={t("changes.lineCommentsToSend")}
            data-changes-review-batch-bar=""
            className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border/60 bg-background px-2.5 py-1.5 text-xs"
          >
            <span
              data-changes-review-batch-count=""
              className="min-w-0 truncate font-medium text-foreground tabular-nums"
            >
              {summaryLabel}
            </span>
            <div className="flex shrink-0 items-center gap-1.5">
              {confirmingClear ? (
                <>
                  <button
                    type="button"
                    data-changes-review-batch-cancel-clear=""
                    onClick={() => setConfirmState({ key: "", confirming: false })}
                    className="inline-flex h-6 cursor-pointer items-center rounded-md px-2 text-xs text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    {t("changes.reviewBatch.cancelClear")}
                  </button>
                  <button
                    type="button"
                    data-changes-review-batch-confirm-clear=""
                    onClick={handleConfirmClear}
                    className="inline-flex h-6 cursor-pointer items-center rounded-md border border-border bg-background px-2 text-xs font-medium text-foreground transition-colors hover:bg-muted/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    {t("changes.reviewBatch.confirmClear")}
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  data-changes-review-batch-clear=""
                  onClick={() => setConfirmState({ key: commentSignature, confirming: true })}
                  className="inline-flex h-6 cursor-pointer items-center rounded-md px-2 text-xs text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  {t("changes.reviewBatch.clear")}
                </button>
              )}
              <button
                type="button"
                data-changes-review-batch-send=""
                disabled={fenced}
                onClick={handleSend}
                className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-foreground px-2.5 text-xs font-medium text-background transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-45"
              >
                <SendIcon className="size-3 shrink-0" aria-hidden="true" />
                <span>{t("changes.reviewBatch.sendToAgent")}</span>
              </button>
            </div>
          </div>
        );
      }}
    </DisclosureFold>
  );
}
