import type { RunId } from "@goat2/contracts";
import { useMemo, useState } from "react";

import { createThreadFeedCache, deriveThreadFeedPresentation } from "../../../lib/threadActivity";
import { appendPendingThreadMessages } from "../pending-thread-feed";
import type { ThreadFeedProps } from "./types";
import { useStableFeedRows } from "./useStableFeedRows";

const EMPTY_WORK_GROUPS: ReadonlySet<string> = new Set();

/**
 * The thread's presented rows before the pending turn and guest messages are added. Shared by the RN list and the
 * native feed so both show the same rows. A hook's return value is frozen to the compiler, so ThreadFeed's later
 * hooks can't drag this derivation into an uncached scope.
 */
export function useThreadFeedPresentation(
  props: ThreadFeedProps,
  expandedTurnIds: ReadonlySet<RunId>,
  expandedWorkGroups: Record<string, boolean>,
) {
  const {
    feed,
    latestRun,
    activeWorkStartedAt,
    runlessWorkActive = false,
    toolCallVisibility = "showAll",
    jumpToMessageId = null,
    queuedMessages,
  } = props;
  const [feedCache] = useState(createThreadFeedCache);
  const expandedWorkGroupIds = useMemo(() => {
    let set: Set<string> | null = null;
    for (const [groupId, expanded] of Object.entries(expandedWorkGroups)) {
      if (expanded) {
        if (set === null) set = new Set<string>();
        set.add(groupId);
      }
    }
    return set ?? EMPTY_WORK_GROUPS;
  }, [expandedWorkGroups]);
  const derived = useMemo(
    () =>
      appendPendingThreadMessages(
        deriveThreadFeedPresentation(
          feed,
          latestRun,
          expandedTurnIds,
          expandedWorkGroupIds,
          activeWorkStartedAt,
          runlessWorkActive,
          feedCache,
          {
            toolCallVisibility,
            revealedMessageId: jumpToMessageId,
          },
        ),
        feed,
        queuedMessages,
      ),
    [
      feed,
      latestRun,
      expandedTurnIds,
      expandedWorkGroupIds,
      activeWorkStartedAt,
      runlessWorkActive,
      feedCache,
      toolCallVisibility,
      jumpToMessageId,
      queuedMessages,
    ],
  );
  return useStableFeedRows(derived);
}
