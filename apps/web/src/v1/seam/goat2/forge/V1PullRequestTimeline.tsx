// Adapted from GOAT 1 PullRequestTimelineTab and pullRequestDetail.logic.ts:614-716.
import { useEffect, useState } from "react";
import type { PullRequestActivity, PullRequestDetail, PullRequestRef, PullRequestReaction, PullRequestThreadComment } from "@goat2/contracts-rs";
import ChatMarkdown from "../../../components/ChatMarkdown";
import { Button } from "../../../components/ui/button";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { formatShortRelativeTime } from "./pullRequestPresentation.tsx";
import type { ForgePort } from "./forgePort.ts";

const emoji: Record<PullRequestReaction["content"], string> = { "thumbs-up": "👍", "thumbs-down": "👎", laugh: "😄", hooray: "🎉", confused: "😕", heart: "❤️", rocket: "🚀", eyes: "👀" };
function Reactions({ reactions }: { reactions?: PullRequestReaction[] | undefined }) {
  return reactions?.length ? <div className="mt-2 flex flex-wrap gap-1">{reactions.map((r) => <span key={r.content} title={r.actors.join(", ")} className="rounded border px-1 text-xs">{emoji[r.content]} {r.count}</span>)}</div> : null;
}
function Body({ text }: { text: string }) {
  return text.trim() ? <ChatMarkdown text={text} cwd={undefined} environmentId={GOAT2_ENVIRONMENT_ID} fileActions={false} lineBreaks headingLevelOffset={3} className="text-xs leading-relaxed" /> : null;
}
function Comment({ comment }: { comment: PullRequestThreadComment }) {
  return <div className="rounded-lg border border-border/60 p-2.5"><div className="text-xs text-muted-foreground"><span className="font-semibold text-foreground">{comment.author?.login ?? "ghost"}</span> · {formatShortRelativeTime(comment.createdAt)}</div><Body text={comment.body} /><Reactions reactions={comment.reactions} /></div>;
}
type Lifecycle = { createdAt?: string | null; mergedAt?: string | null; closedAt?: string | null };
function TimelineRows({ activity, detail }: { activity: PullRequestActivity; detail: PullRequestDetail }) {
  // Lifecycle timestamps pending cc-07 contract fields createdAt/mergedAt/closedAt. Without them,
  // opened stays first and merged/closed last; updatedAt is never an event time.
  const lifecycle = detail as PullRequestDetail & Lifecycle;
  const threads = [...activity.reviewThreads, ...(activity.overviewThreads ?? [])];
  const claimed = new Set(threads.flatMap((thread) => thread.comments.map((comment) => comment.id)));
  const events = [
    ...activity.comments.filter((comment) => !claimed.has(comment.id)).map((comment) => ({ key: `comment:${comment.id}`, at: comment.createdAt, node: <div><div className="text-xs text-muted-foreground">{comment.kind === "review" && comment.reviewState ? comment.reviewState.toLowerCase().replaceAll("_", " ") : "commented"}</div><Comment comment={comment} /></div> })),
    ...threads.flatMap((thread) => {
      const comments = [...thread.comments].sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt));
      const first = comments[0];
      if (!first) return [];
      return [{ key: `thread:${thread.id}`, at: first.createdAt, node: <div className="space-y-2"><div className="text-xs text-muted-foreground">{thread.path ?? "Review discussion"}{thread.line != null ? `:${thread.line}` : ""}{thread.isResolved ? " · Resolved" : ""}{thread.isOutdated ? " · Outdated" : ""}</div>{comments.map((comment) => <Comment key={comment.id} comment={comment} />)}{(thread.commentCount ?? comments.length) > comments.length || thread.nextCommentsCursor ? <p className="text-xs text-muted-foreground">Some replies are not loaded.</p> : null}</div> }];
    }),
    ...activity.commits.map((commit) => ({ key: `commit:${commit.oid}`, at: commit.committedDate, node: <div className="rounded-lg border border-border/60 p-2.5 text-xs"><span className="font-mono">{commit.oid.slice(0, 7)}</span> · {commit.messageHeadline} {commit.authors?.map((author) => author.login).join(", ")} {commit.additions !== undefined ? `+${commit.additions}` : ""} {commit.deletions !== undefined ? `−${commit.deletions}` : ""} <span className="text-muted-foreground">{formatShortRelativeTime(commit.committedDate)}</span></div> })),
  ].sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
  const opening = <div className="rounded-lg border border-border/60 p-2.5 text-xs">@{detail.summary.author?.login ?? "ghost"} opened #{detail.summary.number}{lifecycle.createdAt ? ` · ${formatShortRelativeTime(lifecycle.createdAt)}` : ""}<Body text={detail.body ?? ""} /><Reactions reactions={activity.reactions} /></div>;
  const endAt = detail.summary.state === "merged" ? lifecycle.mergedAt : lifecycle.closedAt;
  const ending = detail.summary.state !== "open" ? <div className="rounded-lg border border-border/60 p-2.5 text-xs">Pull request {detail.summary.state}{endAt ? ` · ${formatShortRelativeTime(endAt)}` : ""}</div> : null;
  return <div className="space-y-3">{opening}{events.map((event) => <div key={event.key}>{event.node}</div>)}{ending}{activity.commentsTruncated || activity.reviewThreadsTruncated ? <p className="text-xs text-muted-foreground">Some activity is not loaded.</p> : null}</div>;
}
export function V1PullRequestTimeline({ port, cwd, threadId, reference, detail, refreshTick, version }: { port: ForgePort; cwd: string; threadId: string | null; reference: PullRequestRef; detail: PullRequestDetail; refreshTick: number; version: number }) {
  const [activity, setActivity] = useState<PullRequestActivity | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  // ratchet-allow react-effect-hooks -- v1 timeline loads asynchronous activity and cancels stale requests when the PR changes.
  useEffect(() => {
    let cancelled = false;
    setActivity(null); setError(null);
    void port.getPullRequestTimeline?.({ cwd, pullRequest: reference, ...(threadId ? { threadId } : {}), ...(refreshTick || retry ? { refresh: true } : {}) }).then((value) => { if (!cancelled) setActivity(value); }).catch((err: unknown) => { if (!cancelled) setError(err instanceof Error ? err.message : "Could not load timeline."); });
    return () => { cancelled = true; };
  }, [port, cwd, threadId, reference.host, reference.repository, reference.number, refreshTick, retry, version]);
  if (error) return <div className="space-y-2 text-center"><p className="text-destructive text-xs">{error}</p><Button size="xs" variant="outline" onClick={() => setRetry((value) => value + 1)}>Retry</Button></div>;
  if (!activity) return <p role="status" className="text-xs text-muted-foreground">Loading timeline…</p>;
  return <TimelineRows activity={activity} detail={detail} />;
}
