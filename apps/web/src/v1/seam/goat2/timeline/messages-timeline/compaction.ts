import { claudeResumeCompactionAge } from "@goat2/client/claude-compaction";
import {
  idleCompactionOf,
  isCompactionCommandMessage,
  type OrchestrationV2IdleCompaction,
  type RunId,
} from "@goat2/contracts";
import type { TimelineEntry } from "../../../../session-logic";
import { timelineEntryIsCompaction } from "../../../../components/chat/timelineResponseBoundary";

/**
 * Maps each compaction run to its idle reason, the runs whose compaction item has landed, and
 * the idle age a resumed Claude session reported for each compaction entry.
 */
export function scanCompactionRuns(timelineEntries: ReadonlyArray<TimelineEntry>) {
  const compactionRuns = new Map<RunId, OrchestrationV2IdleCompaction | undefined>();
  const compactedRunIds = new Set<RunId>();
  const pendingResumeCompactionAgeByRunId = new Map<RunId, string>();
  const resumeCompactionAgeByEntryId = new Map<string, string>();
  for (const entry of timelineEntries) {
    if (
      entry.kind === "message" &&
      entry.message.runId !== null &&
      isCompactionCommandMessage(entry.message)
    ) {
      compactionRuns.set(entry.message.runId, idleCompactionOf(entry.message));
    } else if (entry.kind === "work" && entry.entry.runId) {
      if (timelineEntryIsCompaction(entry)) {
        compactedRunIds.add(entry.entry.runId);
        const age = pendingResumeCompactionAgeByRunId.get(entry.entry.runId);
        if (age !== undefined) {
          resumeCompactionAgeByEntryId.set(entry.id, age);
          pendingResumeCompactionAgeByRunId.delete(entry.entry.runId);
        }
      }
      const age = entry.entry.questionAnswer
        ? claudeResumeCompactionAge(entry.entry.questionAnswer)
        : null;
      if (age !== null) pendingResumeCompactionAgeByRunId.set(entry.entry.runId, age);
    }
  }
  return { compactionRuns, compactedRunIds, resumeCompactionAgeByEntryId };
}
