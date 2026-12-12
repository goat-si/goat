import type { RunId } from "@goat2/contracts";
import { useState } from "react";

import { createThreadFeedCache, deriveThreadFeedPresentation } from "../../../lib/threadActivity";
import { appendPendingThreadMessages } from "../pending-thread-feed";
import type { ThreadFeedProps } from "./types";
import { useStableFeedRows } from "./useStableFeedRows";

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
  const [feedCache] = useState(createThreadFeedCache);
  return useStableFeedRows(appendPendingThreadMessages(
    deriveThreadFeedPresentation(
      props.feed,
      props.latestRun,
      expandedTurnIds,
      new Set(
        Object.entries(expandedWorkGroups)
          .filter(([, expanded]) => expanded)
          .map(([groupId]) => groupId),
      ),
      props.activeWorkStartedAt,
      props.runlessWorkActive ?? false,
      feedCache,
      {
        toolCallVisibility: props.toolCallVisibility ?? "showAll",
        revealedMessageId: props.jumpToMessageId ?? null,
      },
    ),
    props.feed,
    props.queuedMessages,
  ));
}
