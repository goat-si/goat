import type { RunId } from "@goat2/contracts";
import { deriveTerminalAssistantMessageIds } from "../../components/chat/terminalAssistantMessages";
import { failedTimelineRunIds } from "../../components/chat/timelineFailedRuns";
import { deriveUnsettledRunId, timelineIsWorking } from "../../components/chat/timelineLiveRun";
import { deriveSupersededFailedToolEntryIds } from "./retryCoalescing";
import {
  deriveActiveVisualResponseRunIds,
  deriveTurnFolds,
  liveSubagentCardEntryIds,
  retainedAssistantReplyEntryIds,
  type TurnFold,
} from "./turnFolds";
import type { TimelineFoldInput } from "./types";
import { timelineRowEntries } from "./visibleEntries";

function deriveTimelineTurnFolds(input: TimelineFoldInput) {
  if (input.toolCallVisibility === "zen") return new Map<string, TurnFold>();
  const isWorking = timelineIsWorking(input);
  const timelineEntries = timelineRowEntries(input, isWorking);
  const unsettledRunId = deriveUnsettledRunId(input.latestRun ?? null, input.runningRunId ?? null);
  const failedRunIds = failedTimelineRunIds(timelineEntries, input.latestRun ?? null);
  const activeVisualResponseRunIds = deriveActiveVisualResponseRunIds({
    timelineEntries,
    unsettledRunId,
    isWorking,
  });
  const supersededFailedToolEntryIds = deriveSupersededFailedToolEntryIds(input.timelineEntries);
  return deriveTurnFolds({
    timelineEntries,
    terminalAssistantMessageIds: deriveTerminalAssistantMessageIds(timelineEntries),
    latestRun: input.latestRun ?? null,
    unfoldedRunIds: new Set([...activeVisualResponseRunIds, ...failedRunIds]),
    runlessWorkActive: isWorking && input.runlessWorkActive === true,
    liveSubagentEntryIds: liveSubagentCardEntryIds(timelineEntries),
    retainedAssistantReplyEntryIds: retainedAssistantReplyEntryIds(timelineEntries),
    openRequestIds: input.openRequestIds,
    answeredRequestIds: input.answeredRequestIds,
    supersededFailedToolEntryIds,
  });
}

export function timelineEntryTurnFoldRunId(
  input: TimelineFoldInput,
  entryId: string,
): RunId | null {
  return timelineTurnFoldRunIdsByEntryId(input).get(entryId) ?? null;
}

export function timelineTurnFoldRunIdsByEntryId(
  input: TimelineFoldInput,
): ReadonlyMap<string, RunId> {
  const byEntryId = new Map<string, RunId>();
  for (const fold of deriveTimelineTurnFolds(input).values()) {
    for (const entryId of fold.hiddenEntryIds) byEntryId.set(entryId, fold.runId);
  }
  return byEntryId;
}
