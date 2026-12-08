import { useWebT, webT } from "../../../../i18n/index";
// P3-D slice 4 (PRD part3/diff.md section 4, Dev S11): a diff line comment goes from the Changes tab to the thread's
// composer and, with the next message, to the bot. The comments live in the composer draft seam per thread (the
// Changes tab's composerDraftTarget); GOAT 2's host takes no context records yet, so the message carries them as v1's
// legacy send does for a server that drops records (packages/shared/src/composerContextLegacySend.ts, lifted):
// one <review_comment> block per comment after the typed text.
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId, type ScopedThreadRef } from "@goat/contracts";

import { reviewCommentContextLabel, reviewCommentContextRecord } from "../../../lib/composerContextRecords";
import { serializeLegacyContextMessage } from "../../../../../../../packages/v1/shared/src/composerContextLegacySend";
import { upgradeLegacyContextMessage } from "../../../../../../../packages/v1/shared/src/composerContextLegacy";
import type { ReviewCommentContext } from "../../../reviewCommentContext";
import { useComposerDraftStore } from "../../composerDraftStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { HintTooltip } from "../HintTooltip.tsx";

const NO_COMMENTS: ReadonlyArray<ReviewCommentContext> = [];

/** The composer draft target the Changes tab saves a thread's comments under (V1ChangesSurface threadRef). */
export function threadCommentTarget(threadId: string): ScopedThreadRef {
  return scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
}

/** The thread's saved line comments, in the order they were saved (the same array until they change). */
export function useThreadReviewComments(threadId: string | null): ReadonlyArray<ReviewCommentContext> {
  return useComposerDraftStore((store) =>
    threadId === null ? NO_COMMENTS : (store.getComposerDraft(threadCommentTarget(threadId))?.reviewComments ?? NO_COMMENTS),
  );
}

/** A chip's label (v1 reviewCommentContextLabel: "a.ts L4", "a.ts L2 to L5 (before)"). */
export function reviewCommentChipLabel(comment: ReviewCommentContext): string {
  return reviewCommentContextLabel(comment);
}

/** The message text with the comments after it (v1 serializeLegacyContextMessage over review-comment records). */
export function messageWithReviewComments(text: string, comments: ReadonlyArray<ReviewCommentContext>): string {
  if (comments.length === 0) return text;
  return serializeLegacyContextMessage({ text, records: comments.map(reviewCommentContextRecord) });
}

/** Drops comments that went out with a message (a comment saved meanwhile stays). */
export function removeReviewComments(threadId: string, commentIds: ReadonlyArray<string>): void {
  const store = useComposerDraftStore.getState();
  for (const id of commentIds) store.removeReviewComment(threadCommentTarget(threadId), id);
}

/** The thread's comments above its composer's input, each with a remove button (v1 shows them as inline references in
 * its rich prompt; GOAT 2's composer is plain text, so they sit above it and go out after the typed text). */
export function ReviewCommentChips({ threadId, comments }: { threadId: string; comments: ReadonlyArray<ReviewCommentContext> }) {
  const t = useWebT();
  if (comments.length === 0) return null;
  return (
    <div data-review-comment-chips="" className="mb-2 flex flex-wrap gap-1.5" aria-label={t("changes.lineCommentsToSend")}>
      {comments.map((comment) => (
        <HintTooltip key={comment.id} label={comment.text} describe>
          <span
            data-review-comment-chip={comment.id}
            className="inline-flex max-w-64 items-center gap-1 rounded-md border border-border bg-muted/40 py-0.5 ps-2 pe-1 text-xs text-foreground"
          >
            <span className="truncate">{reviewCommentChipLabel(comment)}</span>
            <button
              type="button"
              aria-label={t("changes.removeComment", { label: reviewCommentChipLabel(comment) })}
              className="inline-flex size-4 items-center justify-center rounded text-muted-foreground hover:bg-muted hover:text-foreground"
              onClick={() => useComposerDraftStore.getState().removeReviewComment(threadCommentTarget(threadId), comment.id)}
            >
              ×
            </button>
          </span>
        </HintTooltip>
      ))}
    </div>
  );
}

/** A sent message split into its typed text and the trailing comment blocks messageWithReviewComments added (v1's legacy
 * parser counts them, so text that only looks like a block is left whole): for the queue row and the outbox line,
 * which show the text and a count, and for editing a queued message, which keeps the blocks and puts them back. */
export function splitReviewComments(message: string): { readonly text: string; readonly blocks: string; readonly count: number } {
  const count = upgradeLegacyContextMessage(message).records.filter((record) => record.kind === "review-comment").length;
  const start = count === 0 ? -1 : message.startsWith("<review_comment") ? 0 : message.indexOf("\n\n<review_comment");
  if (start < 0) return { text: message, blocks: "", count: 0 };
  return { text: message.slice(0, start).trimEnd(), blocks: message.slice(start).replace(/^\n+/, ""), count };
}

/** The typed text with its blocks after it again (an edited queued message keeps its comments). */
export function joinReviewComments(text: string, blocks: string): string {
  if (blocks === "") return text;
  return text.trim() === "" ? blocks : text.trimEnd() + "\n\n" + blocks;
}

/** What a queue row or an outbox line shows for a sent message: its text and how many line comments ride with it. */
export function reviewCommentsSummary(message: string): string {
  const { text, count } = splitReviewComments(message);
  if (count === 0) return message;
  const comments = webT(count === 1 ? "changes.lineCommentOne" : "changes.lineCommentOther", { count });
  return text === "" ? comments : webT("changes.commentSummary", { text, comments });
}
