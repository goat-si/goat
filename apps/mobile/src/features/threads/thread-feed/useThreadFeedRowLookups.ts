import type { RunId } from "@goat2/contracts";
import { useMemo, useState } from "react";
import { createTurnThreadTargetsCache, TurnThreadTargetsContext } from "../turnThreadCards.logic";
import { createTurnArtifactsCache } from "../turnArtifactCards.logic";
import { threadFeedCompactionLabels, failedFeedRunIds } from "../../../lib/threadActivity";
import type { ThreadFeedRow } from "../pending-thread-feed";
import { deriveMobileTurnCopyTextByTerminalId } from "./IsolatedFeedEntry";
import type { ThreadFeedProps } from "./types";

/** Per-run facts rows read: failed runs, each run's last reply and its copy text, compaction labels. */
export function useThreadFeedRowLookups(
  props: Pick<ThreadFeedProps, "feed" | "latestRun">,
  presentedFeed: ReadonlyArray<ThreadFeedRow>,
) {
  const compactionLabelsByEntryId = useMemo(
    () => threadFeedCompactionLabels(props.feed),
    [props.feed],
  );
  const failedRunIds = useMemo(
    () => failedFeedRunIds(props.feed, props.latestRun),
    [props.feed, props.latestRun],
  );
  const terminalAssistantMessageIds = useMemo(() => {
    const terminalIdsByTurn = new Map<RunId, string>();
    for (const entry of props.feed) {
      if (entry.type === "message" && entry.message.role === "assistant" && entry.message.runId) {
        terminalIdsByTurn.set(entry.message.runId, entry.message.id);
      }
    }
    return new Set(terminalIdsByTurn.values());
  }, [props.feed]);
  const turnCopyTextByTerminalId = useMemo(
    () => deriveMobileTurnCopyTextByTerminalId(presentedFeed, terminalAssistantMessageIds),
    [presentedFeed, terminalAssistantMessageIds],
  );
  // The threads each run started or messaged, for the cards after its answer (folded work included).
  // Retain the previous Map identity when feed updates add unrelated rows so TurnThreadTargetsContext stays quiet.
  const [selectTurnThreadTargets] = useState(createTurnThreadTargetsCache);
  const turnThreadTargets = selectTurnThreadTargets(props.feed);
  const [selectTurnArtifacts] = useState(createTurnArtifactsCache);
  const turnArtifacts = selectTurnArtifacts(props.feed);
  return {
    compactionLabelsByEntryId,
    failedRunIds,
    terminalAssistantMessageIds,
    turnCopyTextByTerminalId,
    turnThreadTargets,
    turnArtifacts,
  };
}
