// Public entry for the messages timeline row logic; the implementation lives in seam/goat2/timeline/messages-timeline.
import { replaceStreamingMessageRows } from "./timelineStreamingRows";
import { deriveMessagesTimelineRows } from "../../seam/goat2/timeline/messages-timeline/deriveRows";
import type {
  MessagesTimelineRowsInput,
  MessagesTimelineRowsProjection,
} from "../../seam/goat2/timeline/messages-timeline/types";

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
} from "../../seam/goat2/timeline/messages-timeline/types";
export {
  liveWorkEntryLabel,
  threadReadLabelPrefix,
  threadReadTargetId,
  threadReadTargetTitle,
  timelineEntryRunId,
  workEntryDisplayLabel,
  workEntryIsVisibleInGroup,
  workEntryReadOutput,
} from "../../seam/goat2/timeline/messages-timeline/workEntryLabels";
export { computeMessageDurationStart } from "../../seam/goat2/timeline/messages-timeline/timing";
export { deriveMessagesTimelineRows } from "../../seam/goat2/timeline/messages-timeline/deriveRows";
export {
  timelineEntryTurnFoldRunId,
  timelineTurnFoldRunIdsByEntryId,
} from "../../seam/goat2/timeline/messages-timeline/turnFoldLookup";
export {
  computeStableMessagesTimelineRows,
  handoffRunsSignature,
  sameRowsInput,
} from "../../seam/goat2/timeline/messages-timeline/rowStability";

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
