// Adapted from GOAT 1 PullRequestReviewAnnotation.tsx @ 916b5ccc1b2.
import { useContext, useState } from "react";
import type { PullRequestComment, PullRequestReviewThread } from "@goat2/contracts";
import { CircleCheckIcon, CircleIcon } from "../solar";
import { Button } from "../ui/button";
import { RelativeTime } from "../RelativeTime";
import { GOAT2_ENVIRONMENT_ID } from "../../seam/goat2/environment";
import { PullRequestDiscussionContext } from "./PullRequestDiscussionContext";
import { PullRequestEditButton } from "./PullRequestEditButton";
import { PullRequestMarkdownTextarea } from "./PullRequestMarkdownTextarea";
import { PullRequestMarkdown } from "./PullRequestMarkdown";
import { suggestionOriginal } from "../../seam/goat2/forge/suggestionOriginal";
import { PullRequestReactionBar } from "./PullRequestReactions";
import { PullRequestMoreReplies } from "./PullRequestMoreReplies";

const CARD_CLASS = "mx-3 my-2 rounded-xl border border-border/70 bg-background p-3 text-sm shadow-sm";
export function ReviewThreadCard({ thread, cwd }: { thread: PullRequestReviewThread; cwd: string }) {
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
          {thread.isResolved ? "Resolved" : "Open"} · {commentCount} {commentCount === 1 ? "comment" : "comments"}
        </button>
        {thread.isOutdated ? <span>Outdated</span> : null}
        {controls?.canResolve(thread.canResolve) ? (
          <Button size="xs" variant="ghost" className="ml-auto" aria-label={thread.isResolved ? "Unresolve thread" : "Resolve thread"} disabled={controls.pending || controls.blocked} onClick={() => void controls.resolve(thread.id, !thread.isResolved)}>
            {thread.isResolved ? "Unresolve" : "Resolve"}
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
                      <PullRequestMarkdownTextarea completionScope={null} disabled={controls.pending} aria-label="Edit comment" value={draft} onValueChange={(value) => { setLocalDraft(value); controls.setDraft(key, value); }} />
                      <div className="flex justify-end gap-2">
                        <Button size="xs" variant="ghost" disabled={controls.pending} onClick={() => { controls.setDraft(key, null); setEditingId(null); }}>Cancel</Button>
                        <Button size="xs" variant="outline" aria-label="Save comment" disabled={controls.pending || controls.blocked || !controls.canEdit(comment) || !draft.trim()} onClick={() => { void controls.edit(comment, draft).then((ok) => { if (ok) setEditingId(null); }); }}>Save</Button>
                      </div>
                    </div>
                  ) : (
                    <div className="mt-1 flex items-start gap-1">
                      <PullRequestMarkdown className="min-w-0 flex-1 text-sm" text={comment.body} cwd={cwd} environmentId={GOAT2_ENVIRONMENT_ID} suggestions suggestionBefore={suggestionOriginal(source, thread.side === "right" && !thread.isOutdated)} />
                      {controls?.canEdit(comment) ? <PullRequestEditButton aria-label="Edit comment" onClick={() => { setEditingId(comment.id); setLocalDraft(comment.body); }} /> : null}
                    </div>
                  )}
                </article>
              );
            })}
          </div>
          <PullRequestMoreReplies moreReplies={Math.max(0, commentCount - thread.comments.length)} hasMoreReplies={Boolean(thread.nextCommentsCursor) || commentCount > thread.comments.length} url={thread.comments.at(-1)?.url ?? null} />
          {controls?.canReply ? replying ? (
            <div className="mt-2">
              <PullRequestMarkdownTextarea completionScope={null} disabled={controls.pending} size="sm" placeholder="Reply" aria-label="Reply to review thread" value={reply} onValueChange={(value) => { setLocalReply(value); controls.setDraft(replyKey, value); }} />
              <div className="mt-2 flex flex-wrap justify-end gap-2">
                <Button size="xs" variant="ghost" onClick={() => setReplying(false)}>Cancel</Button>
                <Button size="xs" aria-label="Send reply" disabled={controls.pending || controls.blocked || !controls.canReply || !reply.trim()} onClick={() => { void controls.reply(thread.id, reply).then((ok) => { if (ok) { setLocalReply(""); setReplying(false); } }); }}>Reply</Button>
              </div>
            </div>
          ) : <Button size="xs" variant="ghost" className="mt-2" aria-label="Reply to thread" disabled={controls.pending} onClick={() => setReplying(true)}>Reply</Button> : null}
        </>
      ) : null}
    </div>
  );
}
