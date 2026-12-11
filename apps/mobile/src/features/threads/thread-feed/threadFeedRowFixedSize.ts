import { deriveThreadWorkLogSizing, THREAD_WORK_ROW_MIN_HEIGHT } from "../../../lib/layout";
import {
  isContextCompactionActivityGroup,
  isContextHandoffActivityGroup,
} from "../../../lib/threadActivity";
import { collapsedWorkLogHeight, WORK_GROUP_TOGGLE_HEIGHT } from "../thread-work-log";
import type { ThreadFeedRow } from "../pending-thread-feed";
import { resolveThreadFeedFixedItemSize } from "../thread-feed-item-size";
import { htmlRenderFrameHeight } from "@goat2/shared/htmlRender";
import { htmlRenderRowHeight } from "../HtmlRenderWebView";
import { getCachedWidgetHeight } from "../widgetWebViewLru";

// Without this, every row above the viewport is assumed to be
// estimatedItemSize tall, and scrolling up through unmeasured content
// corrects each row's height as it mounts — the feed visibly jumps.
export function resolveThreadFeedRowFixedSize(
  entry: ThreadFeedRow,
  geometry: {
    readonly contentWidth: number;
    readonly workRowSizing: ReturnType<typeof deriveThreadWorkLogSizing>;
    readonly expandedWorkRows: Record<string, boolean>;
  },
): number | undefined {
  const { contentWidth, workRowSizing, expandedWorkRows } = geometry;
    if (entry.type === "guest-pending") return undefined;
    if (entry.type === "pending-fold") return resolveThreadFeedFixedItemSize("run-fold");
    if (entry.type === "html-render") {
      const cachedHeight = getCachedWidgetHeight(entry.id);
      return htmlRenderRowHeight(
        cachedHeight ?? htmlRenderFrameHeight(entry.render, contentWidth),
      );
    }
    if (workRowSizing.fixedRowHeight === undefined || entry.checkpointSummary) {
      return undefined;
    }
    switch (entry.type) {
      case "run-fold":
        return resolveThreadFeedFixedItemSize(entry.type);
      case "work-toggle":
        return entry.thought ? undefined : WORK_GROUP_TOGGLE_HEIGHT;
      case "thinking":
        return THREAD_WORK_ROW_MIN_HEIGHT;
      case "activity-group":
        if (entry.activities[0]?.projectedItem.item.type === "subagent") {
          return undefined;
        }
        if (isContextCompactionActivityGroup(entry) || isContextHandoffActivityGroup(entry)) {
          return undefined;
        }
        if (
          entry.activities[0]?.groupedToolDetail &&
          entry.activities.every((activity) => activity.workEntry.itemType === "reasoning")
        ) {
          return undefined;
        }
        return entry.activities.some(
          (activity) => activity.prominent || expandedWorkRows[activity.id],
        )
          ? undefined
          : collapsedWorkLogHeight(entry.activities, entry.continuesWorkLog);
      default:
        return undefined;
    }
}
