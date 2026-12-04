// Lifted from GOAT 1 PullRequestMoreReplies.tsx @ 916b5ccc1b2; host links use ordinary anchors.
import type { PullRequestTimelineThread } from "./pullRequestTimeline.logic";

export function PullRequestMoreReplies({
  moreReplies,
  hasMoreReplies,
  url,
}: Pick<PullRequestTimelineThread, "moreReplies" | "hasMoreReplies" | "url">) {
  if (!hasMoreReplies) return null;
  return (
    <div className="flex flex-wrap items-baseline gap-2 py-1 text-xs text-muted-foreground">
      <span>
        {moreReplies > 0
          ? `${moreReplies.toLocaleString()} more ${moreReplies === 1 ? "reply" : "replies"}`
          : "More replies"}
      </span>
      {url ? (
        <a href={url} target="_blank" rel="noopener noreferrer" className="hover:text-foreground hover:underline">
          View on host
        </a>
      ) : null}
    </div>
  );
}
