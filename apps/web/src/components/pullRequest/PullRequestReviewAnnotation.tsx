// Adapted from GOAT 1 PullRequestReviewAnnotation.tsx @ 916b5ccc1b2.
import { useContext, useState } from "react";
import type { PullRequestComment, PullRequestReviewThread } from "@goat2/contracts";
import { CircleCheckIcon, CircleIcon } from "../solar";
import { Button } from "../ui/button";
import { RelativeTime } from "../RelativeTime";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";
import { PullRequestDiscussionContext } from "./PullRequestDiscussionContext";
import { PullRequestEditButton } from "./PullRequestEditButton";
import { PullRequestMarkdownTextarea } from "./PullRequestMarkdownTextarea";
import { PullRequestMarkdown } from "./PullRequestMarkdown";
import { suggestionOriginal } from "../../forge/suggestionOriginal";
import { PullRequestReactionBar } from "./PullRequestReactions";
import { PullRequestMoreReplies } from "./PullRequestMoreReplies";
import { useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

const CARD_CLASS = "mx-3 my-2 rounded-xl border border-border/70 bg-background p-3 text-sm shadow-sm";
export function ReviewThreadCard({ thread, cwd }: { thread: PullRequestReviewThread; cwd: string }) {
  const t = useWebT();
  const controls = useContext(PullRequestDiscussionContext);
  const [expanded, setExpanded] = useState(!thread.isResolved);
  const [replying, setReplying] = useState(false);
  const [localReply, setLocalReply] = useState("");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [localDraft, setLocalDraft] = useState("");
  const replyKey = `reply:${thread.id}`;
  const reply = controls?.draft(replyKey, localReply) ?? localReply;
  const commentCount = thread.commentCount ?? thread.comments.length;

  return (
    <div className={CARD_CLASS} contentEditable={false} onPointerDown={(event) => event.stopPropagation()}>
      <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        {thread.isResolved ? <CircleCheckIcon className="size-3.5 text-success-foreground" /> : <CircleIcon className="size-3.5" />}
        <button type="button" className="hover:text-foreground" aria-expanded={expanded} onClick={() => setExpanded((current) => !current)}>
          {t(thread.isResolved ? "prDetail.resolved" : "prDetail.threadOpen")} · {t(commentCount === 1 ? "prDetail.commentsOne" : "prDetail.commentsOther", { count: commentCount })}
        </button>
        {thread.isOutdated ? <span>{t("prDetail.outdated")}</span> : null}
        {controls?.canResolve(thread.canResolve) ? (
          <Button size="xs" variant="ghost" className="ml-auto" aria-label={t(thread.isResolved ? "prDetail.unresolveThread" : "prDetail.resolveThread")} disabled={controls.pending || controls.blocked} onClick={() => void controls.resolve(thread.id, !thread.isResolved)}>
            {t(thread.isResolved ? "prDetail.unresolve" : "prDetail.resolve")}
          </Button>
        ) : null}
      </div>
      {expanded ? (
        <>
          <div className="mt-2 space-y-3">
            {thread.comments.map((source) => {
              const comment: PullRequestComment = { ...source, kind: "review-comment", path: thread.path, reviewState: null };
              const key = `comment:${comment.id}`;
              const draft = controls?.draft(key, localDraft) ?? localDraft;
              return (
                <article key={comment.id} className="group min-w-0">
                  <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                    <span className="font-medium text-foreground">{comment.author?.name || comment.author?.login || "ghost"}</span>
                    <span><RelativeTime timestamp={comment.createdAt} /></span>
                    {controls ? <PullRequestReactionBar className="ml-auto justify-end" reactions={comment.reactions ?? []} canReact={controls.canReact(comment)} pending={controls.pending || controls.blocked} onToggle={(content, reacted) => controls.react(comment.id, content, reacted)} /> : null}
                  </div>
                  {editingId === comment.id && controls ? (
                    <div className="mt-1 space-y-2">
                      <PullRequestMarkdownTextarea completionScope={null} disabled={controls.pending} aria-label={t("prDetail.editComment")} value={draft} onValueChange={(value) => { setLocalDraft(value); controls.setDraft(key, value); }} />
                      <div className="flex justify-end gap-2">
                        <Button size="xs" variant="ghost" disabled={controls.pending} onClick={() => { controls.setDraft(key, null); setEditingId(null); }}>{t("pullRequest.cancel")}</Button>
                        <Button size="xs" variant="outline" aria-label={t("prDetail.saveComment")} disabled={controls.pending || controls.blocked || !controls.canEdit(comment) || !draft.trim()} onClick={() => { void controls.edit(comment, draft).then((ok) => { if (ok) setEditingId(null); }); }}>{t("thread.rename.save")}</Button>
                      </div>
                    </div>
                  ) : (
                    <div className="mt-1 flex items-start gap-1">
                      <PullRequestMarkdown className="min-w-0 flex-1 text-sm" text={comment.body} cwd={cwd} environmentId={GOAT2_ENVIRONMENT_ID} suggestions suggestionBefore={suggestionOriginal(source, thread.side === "right" && !thread.isOutdated)} />
                      {controls?.canEdit(comment) ? <PullRequestEditButton aria-label={t("prDetail.editComment")} onClick={() => { setEditingId(comment.id); setLocalDraft(comment.body); }} /> : null}
                    </div>
                  )}
                </article>
              );
            })}
          </div>
          <PullRequestMoreReplies moreReplies={Math.max(0, commentCount - thread.comments.length)} hasMoreReplies={Boolean(thread.nextCommentsCursor) || commentCount > thread.comments.length} url={thread.comments.at(-1)?.url ?? null} />
          {controls?.canReply ? replying ? (
            <div className="mt-2">
              <PullRequestMarkdownTextarea completionScope={null} disabled={controls.pending} size="sm" placeholder={t("prDetail.reply")} aria-label={t("prDetail.replyToReviewThread")} value={reply} onValueChange={(value) => { setLocalReply(value); controls.setDraft(replyKey, value); }} />
              <div className="mt-2 flex flex-wrap justify-end gap-2">
                <Button size="xs" variant="ghost" onClick={() => setReplying(false)}>{t("pullRequest.cancel")}</Button>
                <Button size="xs" aria-label={t("prDetail.sendReply")} disabled={controls.pending || controls.blocked || !controls.canReply || !reply.trim()} onClick={() => { void controls.reply(thread.id, reply).then((ok) => { if (ok) { setLocalReply(""); setReplying(false); } }); }}>{t("prDetail.reply")}</Button>
              </div>
            </div>
          ) : <Button size="xs" variant="ghost" className="mt-2" aria-label={t("prDetail.replyToThread")} disabled={controls.pending} onClick={() => setReplying(true)}>{t("prDetail.reply")}</Button> : null}
        </>
      ) : null}
    </div>
  );
}
