// Adapted from GOAT 1 PullRequestReviewForm.tsx @ 916b5ccc1b2.
import { CardPreview } from "../../CardPreview.tsx";
import { useContext, useState, type ReactNode } from "react";
import type { PullRequestReviewVerdict } from "@goat2/contracts-rs";
import { CheckIcon, MessageSquareIcon, CircleXIcon as XCircleIcon } from "../solar";
import { Button } from "../ui/button";
import { Select, SelectItem, SelectPopup, SelectTrigger } from "../ui/select";
import { PullRequestMarkdownTextarea } from "./PullRequestMarkdownTextarea";
import { PullRequestReviewContext } from "./PullRequestReviewContext";
import { useWebT, type WebTranslationKey } from "../../i18n/index";
import "../../i18n/groups/prDetail";

const VERDICTS: ReadonlyArray<{ value: PullRequestReviewVerdict; labelKey: WebTranslationKey; icon: ReactNode }> = [
  { value: "comment", labelKey: "prDetail.comment", icon: <MessageSquareIcon className="size-3" /> },
  { value: "approve", labelKey: "pullRequestPanel.deploymentsApprove", icon: <CheckIcon className="size-3" /> },
  { value: "request-changes", labelKey: "prDetail.requestChanges", icon: <XCircleIcon className="size-3" /> },
];
export function PullRequestReviewForm({ onSubmitted }: { onSubmitted: () => void }) {
  const t = useWebT();
  const review = useContext(PullRequestReviewContext);
  const [requested, setRequested] = useState<PullRequestReviewVerdict>("comment");
  if (!review) return null;
  const offered = VERDICTS.filter((entry) => review.verdicts.includes(entry.value));
  const selected = offered.find((entry) => entry.value === requested) ?? offered[0];
  const canSubmit = selected && (selected.value === "request-changes" && review.requestChangesSummaryRequired
    ? review.summary.trim().length > 0
    : selected.value === "approve" || review.summary.trim().length > 0 || review.comments.length > 0);
  const placeholder = selected === undefined || canSubmit
    ? t("prDetail.summaryOptional")
    : selected.value === "request-changes" && review.requestChangesSummaryRequired
      ? t("prDetail.summaryRequired")
      : t("prDetail.summaryOrComments");
  return (
    <>
      <PullRequestMarkdownTextarea completionScope={null} rows={3} value={review.summary} readOnly={!review.canSubmitReview} placeholder={placeholder} aria-label={t("prDetail.reviewSummary")} onValueChange={review.setSummary} />
      {!review.canSubmitReview ? <div className="mt-2 text-xs text-muted-foreground" role="status"><p>{t("prDetail.reviewUnavailable")}</p>{review.summary && review.revision ? <Button size="xs" variant="ghost" onClick={() => { if (review.revision) review.discardSummary(review.revision); }}>{t("prDetail.discardSummary")}</Button> : null}{review.comments.map((comment) => <div key={comment.id} className="flex items-center justify-between gap-2"><span className="min-w-0 whitespace-pre-wrap break-words">{comment.path} · <CardPreview text={comment.body} /></span><Button size="xs" variant="ghost" onClick={() => review.remove(comment)}>{t("prDetail.discardComment")}</Button></div>)}</div> : null}
      {review.error ? <p role="alert" className="mt-2 text-xs text-destructive">{review.error}</p> : null}
      {!review.draftsAllowed ? <p role="status" className="mt-2 text-xs text-muted-foreground">{t("prDetail.commentPermissionsChanged")}</p> : null}
      {review.working ? <div role="status" className="mt-2 text-xs text-muted-foreground"><p>{t("prDetail.finishInlineDraft")}</p>{!review.canSubmitReview ? <><p className="whitespace-pre-wrap break-words">{review.working.path} · <CardPreview text={review.working.body} /></p><Button size="xs" variant="ghost" onClick={() => { if (review.working) review.setWorking(review.working.sourceRevision, null); }}>{t("sidebar.row.discardDraft")}</Button></> : null}</div> : null}
      {review.staleWorking.map((draft) => (
        <div key={`${draft.sourceRevision.baseSha}:${draft.sourceRevision.headSha}:${draft.path}`} className="mt-2 text-xs text-muted-foreground" role="status">
          <p>{t("prDetail.staleWorkingComment")} {draft.path} · <CardPreview text={draft.body} /></p>
          <Button size="xs" variant="ghost" onClick={() => review.setWorking(draft.sourceRevision, null)}>{t("prDetail.discardComment")}</Button>
        </div>
      ))}
      {review.staleSummaries.map((entry) => (
        <div key={`${entry.revision.baseSha}:${entry.revision.headSha}`} className="mt-2 text-xs text-muted-foreground" role="status">
          <p>{t("prDetail.staleSummary")}</p>
          <p className="whitespace-pre-wrap break-words"><CardPreview text={entry.body} /></p>
          <Button size="xs" variant="ghost" disabled={review.pending} onClick={() => review.discardSummary(entry.revision)}>{t("prDetail.discardSummary")}</Button>
        </div>
      ))}
      {review.stale.length > 0 ? (
        <div className="mt-2 text-xs text-muted-foreground" role="status">
          <p>{t("prDetail.staleLineComments")}</p>
          {review.stale.map((comment) => (
            <div key={comment.id} className="flex items-center justify-between gap-2">
              <span className="min-w-0 whitespace-pre-wrap break-words">{comment.path} · <CardPreview text={comment.body} /></span>
              <Button size="xs" variant="ghost" disabled={review.pending} onClick={() => review.remove(comment)}>{t("prDetail.discardComment")}</Button>
            </div>
          ))}
        </div>
      ) : null}
      <div className="mt-2 flex flex-wrap justify-end gap-2">
        {offered.length > 1 ? (
          <Select value={selected?.value ?? null} disabled={review.pending} onValueChange={(value) => { if (value !== null) setRequested(value); }}>
            <SelectTrigger size="xs" className="mr-auto w-auto min-w-0" aria-label={t("prDetail.reviewVerdict")}>
              <span className="flex items-center gap-1.5">{selected?.icon}{selected ? t(selected.labelKey) : null}</span>
            </SelectTrigger>
            <SelectPopup side="top" alignItemWithTrigger={false}>
              {offered.map((entry) => <SelectItem key={entry.value} value={entry.value}><span className="flex items-center gap-1.5">{entry.icon}{t(entry.labelKey)}</span></SelectItem>)}
            </SelectPopup>
          </Select>
        ) : null}
        <Button size="xs" disabled={review.pending || review.blocked || !review.revision || !!review.working || review.staleWorking.length > 0 || review.staleSummaries.length > 0 || !review.draftsAllowed || review.stale.length > 0 || !canSubmit} onClick={() => { if (selected) void review.submit(selected.value).then((ok) => { if (ok) onSubmitted(); }); }}>
          {t(review.pending ? "ux.decision.submitting" : "prDetail.submitReview")}
        </Button>
      </div>
    </>
  );
}
