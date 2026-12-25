// Adapted from GOAT 1 PullRequestComposer.tsx and PullRequestCommentForm.tsx @ 916b5ccc1b2.
import { useContext, useRef, useState } from "react";
import { MessageSquareIcon, SendIcon, XIcon } from "../solar";
import { Button } from "../ui/button";
import { Popover, PopoverClose, PopoverPopup, PopoverTitle, PopoverTrigger } from "../ui/popover";
import { PullRequestMarkdownTextarea } from "./PullRequestMarkdownTextarea";
import { PullRequestReviewContext } from "./PullRequestReviewContext";
import { PullRequestReviewForm } from "./PullRequestReviewForm";
import { Toggle, ToggleGroup } from "../ui/toggle-group";
import { useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

// React Compiler cannot compile a component holding try/finally, so the post runs in this module function.
async function postComposerComment(
  text: string,
  action: "comment" | "close" | "reopen",
  { busy, onSubmit, setOpen, setSubmitting, setArmed }: {
    busy: { current: boolean };
    onSubmit: (body: string, action: "comment" | "close" | "reopen") => Promise<boolean>;
    setOpen: (open: boolean) => void; setSubmitting: (submitting: boolean) => void; setArmed: (armed: boolean) => void;
  },
) {
  busy.current = true; setSubmitting(true);
  try { if (await onSubmit(text, action)) setOpen(false); }
  finally { busy.current = false; setSubmitting(false); setArmed(false); }
}

export function PullRequestComposer({ canComment, followUp, disabled, uncertain, body, setBody, onSubmit }: {
  canComment: boolean; followUp: "close" | "reopen" | null; disabled: boolean; uncertain: boolean;
  body: string; setBody: (body: string) => void;
  onSubmit: (body: string, action: "comment" | "close" | "reopen") => Promise<boolean>;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [requestedMode, setRequestedMode] = useState<"comment" | "review">("comment");
  const review = useContext(PullRequestReviewContext);
  const [submitting, setSubmitting] = useState(false);
  const [armed, setArmed] = useState(false);
  const busy = useRef(false);
  const commentRef = useRef<HTMLTextAreaElement>(null);
  const canReview = (review?.verdicts.length ?? 0) > 0 || review?.canRecover === true;
  const pendingComments = review?.comments.length ?? 0;
  const mode = canComment ? canReview ? requestedMode : "comment" : "review";
  if (!canComment && !canReview && !open && !body) return null;
  const submit = async (action: "comment" | "close" | "reopen") => {
    const text = body.trim();
    if (!text || busy.current || disabled || uncertain || !canComment) return;
    await postComposerComment(text, action, { busy, onSubmit, setOpen, setSubmitting, setArmed });
  };
  return <Popover open={open} onOpenChange={(next) => { if (next) setRequestedMode(pendingComments ? "review" : "comment"); setOpen(next); }}>
    <PopoverTrigger render={<Button size="icon" variant="glass" />} aria-label={pendingComments ? t(pendingComments === 1 ? "prDetail.reviewCommentsPendingOne" : "prDetail.reviewCommentsPendingOther", { count: pendingComments }) : t(canComment ? "prDetail.commentOnPr" : "prDetail.reviewPr")}><MessageSquareIcon className="size-4" />{pendingComments ? <span aria-hidden className="absolute -top-1 -right-1 flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-info px-1 text-3xs font-semibold tabular-nums text-white">{pendingComments}</span> : null}</PopoverTrigger>
    <PopoverPopup keepMounted side="top" align="end" sideOffset={8} width="lg" initialFocus={commentRef} aria-label={t("prDetail.composer")}>
      <div className="mb-3 flex items-center justify-between gap-2">{canComment && canReview ? <ToggleGroup aria-label={t("prDetail.composerMode")} variant="segmented" value={[mode]} onValueChange={(next) => { if (next[0] === "comment" || next[0] === "review") setRequestedMode(next[0]); }}><Toggle value="comment">{t("prDetail.comment")}</Toggle><Toggle value="review">{pendingComments ? t("prDetail.reviewCount", { count: pendingComments }) : t("prDetail.review")}</Toggle></ToggleGroup> : <PopoverTitle>{t(mode === "review" ? "prDetail.reviewPr" : "prDetail.commentOnPr")}</PopoverTitle>}<PopoverClose render={<Button size="icon-xs" variant="ghost" />} aria-label={t("prDetail.closeComposer")}><XIcon className="size-3.5" /></PopoverClose></div>
      {canReview ? <div hidden={mode !== "review"}><PullRequestReviewForm onSubmitted={() => setOpen(false)} /></div> : null}
      {canComment ? <div hidden={mode !== "comment"} className="space-y-2"><PullRequestMarkdownTextarea ref={commentRef} completionScope={null} disabled={submitting || disabled} value={body} rows={3} placeholder={t("prDetail.leaveComment")} aria-label={t("prDetail.commentOnThisPr")} onValueChange={setBody} onKeyDown={(event) => { if (event.key === "Enter" && (event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey && !event.repeat && !event.nativeEvent.isComposing) { event.preventDefault(); void submit("comment"); } }} />
        <div className="flex flex-wrap justify-end gap-2">{followUp ? <Button size="xs" variant={followUp === "close" ? "destructive-outline" : "outline"} disabled={!body.trim() || submitting || disabled || uncertain || !canComment} onClick={() => { if (followUp === "close" && !armed) { setArmed(true); return; } void submit(followUp); }}>{t(followUp === "close" ? armed ? "pullRequestPanel.confirmClose" : "prDetail.closeWithComment" : "prDetail.reopenWithComment")}</Button> : null}<Button size="xs" variant="outline" disabled={!body.trim() || submitting || disabled || uncertain || !canComment} onClick={() => void submit("comment")}><SendIcon className="size-3.5" />{t(submitting ? "prDetail.posting" : "prDetail.postComment")}</Button></div>
      </div> : null}
    </PopoverPopup>
  </Popover>;
}
