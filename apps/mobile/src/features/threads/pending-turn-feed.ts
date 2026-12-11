import { isCompactionCommandMessage } from "@goat2/contracts";
import { LIVE_ACTIVITY_ROW_ID, type ThreadFeedEntry } from "../../lib/threadActivity";
import type { PendingFoldFeedEntry, PendingThreadFeedEntry } from "./pending-thread-feed";

export function createPendingTurnAppender() {
  let fold: PendingFoldFeedEntry | null = null;
  let activity: Extract<ThreadFeedEntry, { readonly type: "thinking" }> | null = null;
  return (
    feed: ReadonlyArray<PendingThreadFeedEntry>,
    options: { readonly zen: boolean; readonly dispatchingMessageId: string | null },
  ) => {
    const last = feed.at(-1);
    if (
      last?.type !== "message" ||
      last.message.role !== "user" ||
      last.pendingMessage === undefined ||
      (last.acknowledged !== true &&
        last.pendingMessage.messageId !== options.dispatchingMessageId) ||
      last.pendingMessage.creation !== undefined ||
      isCompactionCommandMessage(last.message) ||
      feed.some(
        (entry) =>
          entry.type === "thinking" ||
          (entry.type === "run-fold" &&
            "workingSince" in entry &&
            entry.workingSince !== undefined),
      )
    )
      return feed;
    const label = last.acknowledged ? "Starting…" : "Sending…";
    if (activity?.createdAt !== last.createdAt || activity.providerStartingLabel !== label) {
      activity = {
        type: "thinking",
        id: LIVE_ACTIVITY_ROW_ID,
        createdAt: last.createdAt,
        runId: null,
        providerStartingLabel: label,
      };
    }
    if (options.zen) return [...feed, activity];
    if (fold?.messageId !== last.id) {
      fold = {
        type: "pending-fold",
        id: `pending-fold:${last.id}`,
        createdAt: last.createdAt,
        messageId: last.id,
      };
    }
    return [...feed, fold, activity];
  };
}
