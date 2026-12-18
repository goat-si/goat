import type { RunId } from "@goat2/contracts";
import { useMemo, useState } from "react";

import {
  isSuppressedMobileAssistantMessage,
  sanitizeMobileAssistantText,
} from "../../../lib/mobileInternalTurnNotice";
import { createThreadFeedCache, deriveThreadFeedPresentation } from "../../../lib/threadActivity";
import { appendPendingThreadMessages, type PendingThreadFeedEntry } from "../pending-thread-feed";
import type { ThreadFeedProps } from "./types";
import { useStableFeedRows } from "./useStableFeedRows";

function sanitizePresentedAssistantRows(
  rows: ReadonlyArray<PendingThreadFeedEntry>,
): ReadonlyArray<PendingThreadFeedEntry> {
  let next: PendingThreadFeedEntry[] | null = null;
  for (let index = 0; index < rows.length; index += 1) {
    const row = rows[index]!;
    if (row.type === "message" && row.message.role === "assistant") {
      // Keep streaming rows mounted so live text subscribers (RN LiveAssistantMarkdownContent and
      // native overlayLiveTexts) receive later tokens if the reply diverges from a NO_REPLY prefix.
      if (row.message.streaming) {
        if (next !== null) next.push(row);
        continue;
      }
      const hasAttachments = (row.message.attachments ?? []).length > 0;
      if (!hasAttachments && isSuppressedMobileAssistantMessage(row.message.text, false)) {
        if (next === null) next = rows.slice(0, index);
        continue;
      }
      const sanitized = sanitizeMobileAssistantText(row.message.text);
      if (sanitized !== row.message.text) {
        if (next === null) next = rows.slice(0, index);
        if (sanitized.trim().length > 0 || hasAttachments) {
          next.push({
            ...row,
            message: { ...row.message, text: sanitized },
          });
        }
        continue;
      }
    }
    if (next !== null) next.push(row);
  }
  return next ?? rows;
}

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
      sanitizePresentedAssistantRows(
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
