// Public entry for the messages timeline row logic; the implementation lives in seam/goat2/timeline/messages-timeline.
import {
  replaceStreamingMessageRows,
  reuseUnchangedWorkLogEntries,
} from "./timelineStreamingRows";
import { deriveMessagesTimelineRows } from "../../timeline/messages-timeline/deriveRows";
import type {
  MessagesTimelineRowsInput,
  MessagesTimelineRowsProjection,
} from "../../timeline/messages-timeline/types";

export { worktreeSetupAgentStarted } from "@goat2/client-runtime/worktree-setup";
export { toolGroupAction } from "@goat2/client-runtime/work-log/presentation";
export type { TimelineLatestRun } from "./timelineLatestRun";
export { timelineEntryStartsResponse } from "./timelineResponseBoundary";
export * from "./timelineMinimapGeometry";
export { resolveAssistantMessageCopyState } from "./assistantMessageCopyState";
export type {
  InlineToolOutputImageRef,
  MessagesTimelineRow,
  MessagesTimelineRowsInput,
  MessagesTimelineRowsProjection,
  StableMessagesTimelineRowsState,
  TimelineDurationMessage,
  TimelineToolPresentation,
  TurnFoldStatus,
} from "../../timeline/messages-timeline/types";
export {
  liveWorkEntryLabel,
  threadReadLabelPrefix,
  threadReadTargetId,
  threadReadTargetTitle,
  timelineEntryRunId,
  workEntryDisplayLabel,
  workEntryIsVisibleInGroup,
  workEntryReadOutput,
} from "../../timeline/messages-timeline/workEntryLabels";
export { computeMessageDurationStart } from "../../timeline/messages-timeline/timing";
export { deriveMessagesTimelineRows } from "../../timeline/messages-timeline/deriveRows";
export {
  timelineEntryTurnFoldRunId,
  timelineTurnFoldRunIdsByEntryId,
} from "../../timeline/messages-timeline/turnFoldLookup";
export {
  computeStableMessagesTimelineRows,
  handoffRunsSignature,
  sameRowsInput,
} from "../../timeline/messages-timeline/rowStability";

export function deriveMessagesTimelineRowsWithState(
  input: MessagesTimelineRowsInput,
  previous: MessagesTimelineRowsProjection | null = null,
): MessagesTimelineRowsProjection {
  const fastRows = previous === null ? null : replaceStreamingMessageRows(input, previous);
  const rows =
    fastRows ??
    (previous === null
      ? deriveMessagesTimelineRows(input)
      : reuseUnchangedWorkLogEntries(deriveMessagesTimelineRows(input), previous.rows));
  return { input, rows };
}
