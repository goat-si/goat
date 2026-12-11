// Adapted from GOAT 1 pullRequestDetail.logic.ts:350-716 @ 916b5ccc1b2.
import type { PullRequestActivity, PullRequestActor as PullRequestActivityActor, PullRequestComment, PullRequestCommit, PullRequestReaction } from "@goat2/contracts";
export type TimelineSummary = { state: string; author?: PullRequestActivityActor };

export type PullRequestReviewOutcome = "approved" | "changes-requested" | "dismissed";
export function pullRequestReviewOutcome(reviewState: string | null): PullRequestReviewOutcome | null {
  switch (reviewState?.trim().toLowerCase().replaceAll("_", "-")) {
    case "approved": return "approved";
    case "changes-requested": return "changes-requested";
    case "dismissed": return "dismissed";
    default: return null;
  }
}
const instant = (iso: string) => Date.parse(iso);
export function newestPullRequestCommitAt(commits: ReadonlyArray<PullRequestCommit>): string | null {
  let newest: string | null = null;
  let newestAt = Number.NEGATIVE_INFINITY;
  for (const commit of commits) {
    const at = instant(commit.committedDate);
    if (Number.isNaN(at) || at <= newestAt) continue;
    newest = commit.committedDate; newestAt = at;
  }
  return newest;
}
export function isPullRequestVerdictStale(at: string, newestCommitAt: string | null): boolean {
  if (newestCommitAt === null) return false;
  const verdictAt = instant(at), commitAt = instant(newestCommitAt);
  return !Number.isNaN(verdictAt) && !Number.isNaN(commitAt) && verdictAt < commitAt;
}
export interface PullRequestTimelineEvent {
  readonly id: string;
  readonly at: string;
  readonly kind: "opened" | "commit" | "comment" | "review" | "merged" | "closed";
  readonly title: string;
  readonly body: string | null;
  readonly markdown: boolean;
  readonly url: string | null;
  readonly actor: PullRequestActivityActor | null;
  readonly commitAuthors: ReadonlyArray<PullRequestActivityActor>;
  readonly additions: number | null;
  readonly deletions: number | null;
  readonly path: string | null;
  readonly reviewState: string | null;
  readonly reactions: ReadonlyArray<PullRequestReaction>;
  readonly comment?: PullRequestComment;
  readonly thread?: PullRequestTimelineThread;
}
export interface PullRequestTimelineThread {
  readonly id: string; readonly path: string | null; readonly line: number | null; readonly side: "left" | "right";
  readonly isResolved: boolean; readonly isOutdated: boolean;
  readonly canResolve?: boolean;
  readonly replies: ReadonlyArray<PullRequestTimelineEvent>;
  readonly moreReplies: number; readonly hasMoreReplies: boolean; readonly url: string | null;
}
export type PullRequestTimelineRow = { readonly kind: "event"; readonly event: PullRequestTimelineEvent } | { readonly kind: "comments"; readonly events: ReadonlyArray<PullRequestTimelineEvent> };

type ConversationThread = PullRequestActivity["reviewThreads"][number] | NonNullable<PullRequestActivity["overviewThreads"]>[number];
interface PullRequestReplyAvailability { readonly moreReplies: number; readonly hasMoreReplies: boolean; readonly url: string | null }
export function groupPullRequestTimelineConversations(
  events: ReadonlyArray<PullRequestTimelineEvent>,
): ReadonlyArray<PullRequestTimelineRow> {
  const rows: PullRequestTimelineRow[] = [];
  for (const event of events) {
    if (
      (event.kind === "comment" || event.kind === "review") &&
      event.thread === undefined &&
      pullRequestReviewOutcome(event.reviewState) === null
    ) {
      const last = rows.at(-1);
      if (last?.kind === "comments") {
        rows[rows.length - 1] = { kind: "comments", events: [...last.events, event] };
      } else {
        rows.push({ kind: "comments", events: [event] });
      }
    } else {
      rows.push({ kind: "event", event });
    }
  }
  return rows;
}

function commentTimelineEvent(comment: PullRequestComment): PullRequestTimelineEvent {
  return {
    comment,
    id: comment.id,
    at: comment.createdAt,
    kind: comment.kind === "review" ? "review" : "comment",
    title: comment.kind === "review" ? "reviewed" : "commented",
    body: comment.body.trim() ? comment.body : null,
    markdown: true,
    url: comment.url,
    actor: comment.author,
    commitAuthors: [],
    additions: null,
    deletions: null,
    path: comment.path,
    reviewState: comment.reviewState,
    reactions: comment.reactions ?? [],
  };
}

export type PullRequestConversationItem =
  | {
      readonly kind: "comment";
      readonly id: string;
      readonly createdAt: string;
      readonly comment: PullRequestComment;
    }
  | ({
      readonly kind: "thread";
      readonly id: string;
      readonly createdAt: string;
      readonly root: PullRequestComment;
      readonly replies: ReadonlyArray<PullRequestComment>;
      readonly thread: ConversationThread;
    } & PullRequestReplyAvailability);

export function pullRequestConversationItems(
  comments: ReadonlyArray<PullRequestComment>,
  reviewThreads: ReadonlyArray<ConversationThread>,
): ReadonlyArray<PullRequestConversationItem> {
  const byId = new Map(comments.map((comment) => [comment.id, comment]));
  const claimed = new Set<string>();
  const threads: PullRequestConversationItem[] = [];
  for (const thread of reviewThreads) {
    // Keep the conversation's objects for editing/reactions; some hosts only include a
    // comment in the thread, so normalize that copy when the flat conversation lacks it.
    const ordered = thread.comments
      .map(
        (comment): PullRequestComment =>
          ({
            ...comment,
            kind: "review-comment",
            path: thread.path,
            reviewState: null,
            ...byId.get(comment.id),
          }),
      )
      .toSorted((left, right) => instant(left.createdAt) - instant(right.createdAt));
    const [root, ...replies] = ordered;
    if (root === undefined) continue;
    for (const comment of ordered) claimed.add(comment.id);
    const moreReplies = Math.max(0, (thread.commentCount ?? ordered.length) - ordered.length);
    threads.push({
      kind: "thread",
      id: thread.id,
      createdAt: root.createdAt,
      root,
      replies,
      thread,
      moreReplies,
      hasMoreReplies: moreReplies > 0 || thread.nextCommentsCursor !== undefined,
      url: ordered.find((comment) => comment.url !== null)?.url ?? null,
    });
  }
  threads.sort((left, right) => instant(left.createdAt) - instant(right.createdAt));
  const items: PullRequestConversationItem[] = [];
  let next = 0;
  // Preserve loose comments' existing order, inserting each thread at its finding's time.
  for (const comment of comments) {
    if (claimed.has(comment.id)) continue;
    while (next < threads.length) {
      const thread = threads[next];
      if (!thread || instant(thread.createdAt) >= instant(comment.createdAt)) break;
      items.push(thread); next++;
    }
    items.push({ kind: "comment", id: comment.id, createdAt: comment.createdAt, comment });
  }
  items.push(...threads.slice(next));
  return items;
}

// Lifecycle timestamps pending cc-07 contract fields createdAt/mergedAt/closedAt. When absent,
// opened is first and the merged/closed event last; never substitute updatedAt.
export function buildPullRequestTimeline(detail: PullRequestActivity & { summary: TimelineSummary; createdAt?: string | null; mergedAt?: string | null; closedAt?: string | null }): ReadonlyArray<PullRequestTimelineEvent> {
  const term = "pull request";
  return [
    {
      id: "created",
      at: detail.createdAt ?? "",
      kind: "opened" as const,
      title: `opened this ${term}`,
      body: null,
      markdown: false,
      url: null,
      actor: detail.author ?? detail.summary.author ?? null,
      commitAuthors: [],
      additions: null,
      deletions: null,
      path: null,
      reviewState: null,
      reactions: [],
    },
    ...detail.commits.map((commit) => ({
      id: commit.oid,
      at: commit.committedDate,
      kind: "commit" as const,
      title: `Commit ${commit.oid.slice(0, 7)}`,
      body: commit.messageHeadline || null,
      markdown: false,
      url: null,
      actor: commit.authors?.[0] ?? null,
      commitAuthors: commit.authors ?? [],
      additions: commit.additions ?? null,
      deletions: commit.deletions ?? null,
      path: null,
      reviewState: null,
      reactions: [],
    })),
    ...pullRequestConversationItems(
      detail.comments,
      [...detail.reviewThreads, ...(detail.overviewThreads ?? [])],
    ).map((item) => {
      if (item.kind === "comment") return commentTimelineEvent(item.comment);
      return {
        ...commentTimelineEvent(item.root),
        thread: {
          id: item.thread.id,
          ...(item.thread.canResolve === undefined ? {} : { canResolve: item.thread.canResolve }),
          path: item.thread.path,
          line: item.thread.line,
          side: item.thread.side,
          isResolved: item.thread.isResolved,
          isOutdated: item.thread.isOutdated,
          replies: item.replies.map(commentTimelineEvent),
          moreReplies: item.moreReplies,
          hasMoreReplies: item.hasMoreReplies,
          url: item.url,
        },
      };
    }),
    ...(detail.mergedAt || detail.summary.state === "merged"
      ? [
          {
            id: "merged",
            at: detail.mergedAt ?? "",
            kind: "merged" as const,
            title: "Pull request merged",
            body: null,
            markdown: false,
            url: null,
            actor: null,
            commitAuthors: [],
            additions: null,
            deletions: null,
            path: null,
            reviewState: null,
            reactions: [],
          },
        ]
      : []),
    ...((detail.closedAt || detail.summary.state === "closed") && detail.summary.state !== "merged"
      ? [
          {
            id: "closed",
            at: detail.closedAt ?? "",
            kind: "closed" as const,
            title: "Pull request closed",
            body: null,
            markdown: false,
            url: null,
            actor: null,
            commitAuthors: [],
            additions: null,
            deletions: null,
            path: null,
            reviewState: null,
            reactions: [],
          },
        ]
      : []),
  ].toSorted((left, right) => {
    if (!left.at && left.kind === "opened") return -1;
    if (!right.at && right.kind === "opened") return 1;
    if (!left.at) return 1;
    if (!right.at) return -1;
    return (instant(left.at) || 0) - (instant(right.at) || 0);
  });
}
