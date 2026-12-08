// Public entry for the messages timeline row logic; the implementation lives in ./messages-timeline.
import { replaceStreamingMessageRows } from "./timelineStreamingRows";
import { deriveMessagesTimelineRows } from "./messages-timeline/deriveRows";
import type {
  MessagesTimelineRowsInput,
  MessagesTimelineRowsProjection,
} from "./messages-timeline/types";

export { worktreeSetupAgentStarted } from "@goat/client-runtime/worktree-setup";
export { toolGroupAction } from "@goat/client-runtime/work-log/presentation";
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
} from "./messages-timeline/types";
export {
  liveWorkEntryLabel,
  threadReadLabelPrefix,
  threadReadTargetId,
  threadReadTargetTitle,
  timelineEntryRunId,
  workEntryDisplayLabel,
  workEntryIsVisibleInGroup,
  workEntryReadOutput,
} from "./messages-timeline/workEntryLabels";
export { computeMessageDurationStart } from "./messages-timeline/timing";
export { deriveMessagesTimelineRows } from "./messages-timeline/deriveRows";
export {
  timelineEntryTurnFoldRunId,
  timelineTurnFoldRunIdsByEntryId,
} from "./messages-timeline/turnFoldLookup";
export {
  computeStableMessagesTimelineRows,
  handoffRunsSignature,
  sameRowsInput,
} from "./messages-timeline/rowStability";

export function deriveMessagesTimelineRowsWithState(
  input: MessagesTimelineRowsInput,
  previous: MessagesTimelineRowsProjection | null = null,
): MessagesTimelineRowsProjection {
  return {
    input,
    rows:
      (previous === null ? null : replaceStreamingMessageRows(input, previous)) ??
      deriveMessagesTimelineRows(input),
  };
}
