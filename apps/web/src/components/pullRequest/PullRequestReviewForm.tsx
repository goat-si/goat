// Adapted from GOAT 1 PullRequestReviewForm.tsx @ 916b5ccc1b2.
import { CardPreview } from "../../CardPreview.tsx";
import { useContext, useState, type ReactNode } from "react";
import type { PullRequestReviewVerdict } from "@goat2/contracts-rs";
import { CheckIcon, MessageSquareIcon, CircleXIcon as XCircleIcon } from "../solar";
import { Button } from "../ui/button";
import { Select, SelectItem, SelectPopup, SelectTrigger } from "../ui/select";
import { PullRequestMarkdownTextarea } from "./PullRequestMarkdownTextarea";
import { PullRequestReviewContext } from "./PullRequestReviewContext";

const VERDICTS: ReadonlyArray<{ value: PullRequestReviewVerdict; label: string; icon: ReactNode }> = [
  { value: "comment", label: "Comment", icon: <MessageSquareIcon className="size-3" /> },
  { value: "approve", label: "Approve", icon: <CheckIcon className="size-3" /> },
  { value: "request-changes", label: "Request changes", icon: <XCircleIcon className="size-3" /> },
];
export function PullRequestReviewForm({ onSubmitted }: { onSubmitted: () => void }) {
  const review = useContext(PullRequestReviewContext);
  const [requested, setRequested] = useState<PullRequestReviewVerdict>("comment");
  if (!review) return null;
  const offered = VERDICTS.filter((entry) => review.verdicts.includes(entry.value));
  const selected = offered.find((entry) => entry.value === requested) ?? offered[0];
  const canSubmit = selected && (selected.value === "request-changes" && review.requestChangesSummaryRequired
    ? review.summary.trim().length > 0
    : selected.value === "approve" || review.summary.trim().length > 0 || review.comments.length > 0);
  const placeholder = selected === undefined || canSubmit
    ? "Summarize your review (optional)"
    : selected.value === "request-changes" && review.requestChangesSummaryRequired
      ? "Summarize your review (required to request changes)"
      : "Summarize your review or add line comments";
  return (
    <>
      <PullRequestMarkdownTextarea completionScope={null} rows={3} value={review.summary} readOnly={!review.canSubmitReview} placeholder={placeholder} aria-label="Review summary" onValueChange={review.setSummary} />
      {!review.canSubmitReview ? <div className="mt-2 text-xs text-muted-foreground" role="status"><p>Review submission is unavailable. Your drafts are kept for recovery.</p>{review.summary && review.revision ? <Button size="xs" variant="ghost" onClick={() => { if (review.revision) review.discardSummary(review.revision); }}>Discard summary</Button> : null}{review.comments.map((comment) => <div key={comment.id} className="flex items-center justify-between gap-2"><span className="min-w-0 whitespace-pre-wrap break-words">{comment.path} · <CardPreview text={comment.body} /></span><Button size="xs" variant="ghost" onClick={() => review.remove(comment)}>Discard comment</Button></div>)}</div> : null}
      {review.error ? <p role="alert" className="mt-2 text-xs text-destructive">{review.error}</p> : null}
      {!review.draftsAllowed ? <p role="status" className="mt-2 text-xs text-muted-foreground">Review comment permissions changed. Your drafts are still available.</p> : null}
      {review.working ? <div role="status" className="mt-2 text-xs text-muted-foreground"><p>Finish or discard the inline draft in Code before submitting.</p>{!review.canSubmitReview ? <><p className="whitespace-pre-wrap break-words">{review.working.path} · <CardPreview text={review.working.body} /></p><Button size="xs" variant="ghost" onClick={() => { if (review.working) review.setWorking(review.working.sourceRevision, null); }}>Discard draft</Button></> : null}</div> : null}
      {review.staleWorking.map((draft) => (
        <div key={`${draft.sourceRevision.headSha}:${draft.path}`} className="mt-2 text-xs text-muted-foreground" role="status">
          <p>The current diff cannot verify this unfinished comment: {draft.path} · <CardPreview text={draft.body} /></p>
          <Button size="xs" variant="ghost" onClick={() => review.setWorking(draft.sourceRevision, null)}>Discard comment</Button>
        </div>
      ))}
      {review.staleSummaries.map((entry) => (
        <div key={`${entry.revision.baseSha}:${entry.revision.headSha}`} className="mt-2 text-xs text-muted-foreground" role="status">
          <p>The pull request head changed. Your previous review summary is kept:</p>
          <p className="whitespace-pre-wrap break-words"><CardPreview text={entry.body} /></p>
          <Button size="xs" variant="ghost" disabled={review.pending} onClick={() => review.discardSummary(entry.revision)}>Discard summary</Button>
        </div>
      ))}
      {review.stale.length > 0 ? (
        <div className="mt-2 text-xs text-muted-foreground" role="status">
          <p>The current diff cannot verify these line comments. Review the current diff, or discard them here.</p>
          {review.stale.map((comment) => (
            <div key={comment.id} className="flex items-center justify-between gap-2">
              <span className="min-w-0 whitespace-pre-wrap break-words">{comment.path} · <CardPreview text={comment.body} /></span>
              <Button size="xs" variant="ghost" disabled={review.pending} onClick={() => review.remove(comment)}>Discard comment</Button>
            </div>
          ))}
        </div>
      ) : null}
      <div className="mt-2 flex flex-wrap justify-end gap-2">
        {offered.length > 1 ? (
          <Select value={selected?.value ?? null} disabled={review.pending} onValueChange={(value) => { if (value !== null) setRequested(value); }}>
            <SelectTrigger size="xs" className="mr-auto w-auto min-w-0" aria-label="Review verdict">
              <span className="flex items-center gap-1.5">{selected?.icon}{selected?.label}</span>
            </SelectTrigger>
            <SelectPopup side="top" alignItemWithTrigger={false}>
              {offered.map((entry) => <SelectItem key={entry.value} value={entry.value}><span className="flex items-center gap-1.5">{entry.icon}{entry.label}</span></SelectItem>)}
            </SelectPopup>
          </Select>
        ) : null}
        <Button size="xs" disabled={review.pending || review.blocked || !review.revision || !!review.working || review.staleWorking.length > 0 || review.staleSummaries.length > 0 || !review.draftsAllowed || review.stale.length > 0 || !canSubmit} onClick={() => { if (selected) void review.submit(selected.value).then((ok) => { if (ok) onSubmitted(); }); }}>
          {review.pending ? "Submitting..." : "Submit review"}
        </Button>
      </div>
    </>
  );
}
