// Lifted from GOAT 1 PullRequestMoreReplies.tsx @ 916b5ccc1b2; host links use ordinary anchors.
import type { PullRequestTimelineThread } from "./pullRequestDetail.logic";
import { safeHttpUrl } from "../../safeHttpUrl";
import { useWebLocale, useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

export function PullRequestMoreReplies({
  moreReplies,
  hasMoreReplies,
  url,
}: Pick<PullRequestTimelineThread, "moreReplies" | "hasMoreReplies" | "url">) {
  const t = useWebT();
  const locale = useWebLocale();
  if (!hasMoreReplies) return null;
  const safeUrl = safeHttpUrl(url);
  return (
    <div className="flex flex-wrap items-baseline gap-2 py-1 text-xs text-muted-foreground">
      <span>
        {moreReplies > 0
          ? t(moreReplies === 1 ? "prDetail.moreRepliesOne" : "prDetail.moreRepliesOther", {
              count: moreReplies.toLocaleString(locale),
            })
          : t("prDetail.moreReplies")}
      </span>
      {safeUrl ? (
        <a href={safeUrl} target="_blank" rel="noopener noreferrer" className="hover:text-foreground hover:underline">
          {t("prDetail.viewOnHost")}
        </a>
      ) : null}
    </div>
  );
}
