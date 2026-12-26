import * as Equal from "effect/Equal";
import { shallow } from "zustand/vanilla/shallow";
import type {
  OrchestrationV2ProjectedTurnItem,
  OrchestrationV2TurnItem,
} from "@goat2/contracts";
import {
  isStreamingMessageTextUpdate,
  isStreamingTurnItemTextUpdate,
  workEntryDisplayIndicatesToolFailure,
  workLogEntryIsToolLike,
  type TimelineEntry,
  type WorkLogEntry,
} from "../../session-logic";
import type { ChatMessage, ProposedPlan } from "../../types";
import { deriveSupersededFailedToolEntryIds } from "../../timeline/messages-timeline/retryCoalescing";
import type {
  MessagesTimelineRow,
  MessagesTimelineRowsInput,
  MessagesTimelineRowsProjection,
} from "./MessagesTimeline.logic";

const LIVE_ACTIVITY_ROW_ID = "live-activity-row";
const STREAMING_TOOL_ITEM_TYPES = new Set<string>([
  "command_execution",
  "dynamic_tool",
  "mcp_tool_call",
  "subagent",
]);
const ACTIVE_TURN_ITEM_STATUSES = new Set<OrchestrationV2TurnItem["status"]>([
  "pending",
  "running",
  "waiting",
]);

function sameCheckpointSummaries(
  previous: MessagesTimelineRowsInput["turnDiffSummaries"],
  next: MessagesTimelineRowsInput["turnDiffSummaries"],
): boolean {
  if (previous === next) return true;
  if (previous.length !== next.length) return false;
  for (const [index, summary] of previous.entries()) {
    if (!shallow(summary, next[index])) return false;
  }
  return true;
}

function sameStructuredValue(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (Equal.equals(left, right)) return true;
  if (
    left === null ||
    right === null ||
    typeof left !== "object" ||
    typeof right !== "object"
  ) {
    return false;
  }
  if (Array.isArray(left) || Array.isArray(right)) {
    if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) {
      return false;
    }
    for (let index = 0; index < left.length; index += 1) {
      if (!sameStructuredValue(left[index], right[index])) return false;
    }
    return true;
  }
  if (
    Object.getPrototypeOf(left) !== Object.prototype ||
    Object.getPrototypeOf(right) !== Object.prototype
  ) {
    return false;
  }
  const leftRecord = left as Record<string, unknown>;
  const rightRecord = right as Record<string, unknown>;
  const leftKeys = Object.keys(leftRecord);
  const rightKeys = Object.keys(rightRecord);
  if (leftKeys.length !== rightKeys.length) return false;
  for (const key of leftKeys) {
    if (!Object.hasOwn(rightRecord, key) || !sameStructuredValue(leftRecord[key], rightRecord[key])) {
      return false;
    }
  }
  return true;
}

function areWorkLogEntriesEqual(left: WorkLogEntry, right: WorkLogEntry): boolean {
  if (left === right) return true;
  if (
    left.id !== right.id ||
    left.createdAt !== right.createdAt ||
    left.runId !== right.runId ||
    left.label !== right.label ||
    left.detail !== right.detail ||
    left.command !== right.command ||
    left.rawCommand !== right.rawCommand ||
    left.tone !== right.tone ||
    left.toolTitle !== right.toolTitle ||
    left.toolCallId !== right.toolCallId ||
    left.viewedImagePath !== right.viewedImagePath ||
    left.toolSurface !== right.toolSurface ||
    left.sourceActivityKind !== right.sourceActivityKind ||
    left.taskId !== right.taskId ||
    left.agentRole !== right.agentRole ||
    left.requestKind !== right.requestKind ||
    left.itemType !== right.itemType ||
    left.toolLifecycleStatus !== right.toolLifecycleStatus
  ) {
    return false;
  }
  return (
    sameStructuredValue(left.changedFiles, right.changedFiles) &&
    sameStructuredValue(left.toolIcon, right.toolIcon) &&
    sameStructuredValue(left.toolSource, right.toolSource) &&
    sameStructuredValue(left.questionAnswer, right.questionAnswer) &&
    sameStructuredValue(left.toolData, right.toolData) &&
    sameStructuredValue(left.structuredPayload, right.structuredPayload) &&
    sameStructuredValue(left.projectedItem, right.projectedItem)
  );
}

function workEntryIsActive(entry: WorkLogEntry): boolean {
  return (
    entry.toolLifecycleStatus === "inProgress" ||
    (entry.toolLifecycleStatus === undefined &&
      (entry.sourceActivityKind === "task.progress" || workLogEntryIsToolLike(entry)))
  );
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return (
    value !== null &&
    typeof value === "object" &&
    !Array.isArray(value) &&
    Object.getPrototypeOf(value) === Object.prototype
  );
}

function isDynamicToolVisibilitySensitive(toolName: string | null | undefined): boolean {
  if (!toolName) return false;
  const normalized = toolName.trim().toLowerCase();
  return (
    normalized.includes("image") ||
    normalized.includes("video") ||
    normalized.includes("media_gen") ||
    normalized.includes("mediagen") ||
    normalized.includes("delegate") ||
    normalized.includes("subagent") ||
    normalized.endsWith("task.create") ||
    normalized.endsWith("thread.launch") ||
    normalized.endsWith("spawn_agent")
  );
}

function isStreamingToolTurnItemOutputUpdate(
  previous: OrchestrationV2ProjectedTurnItem,
  next: OrchestrationV2ProjectedTurnItem,
): boolean {
  const { item: previousItem, ...previousSource } = previous;
  const { item: nextItem, ...nextSource } = next;
  if (
    previousItem.type !== nextItem.type ||
    previousItem.status !== nextItem.status ||
    !ACTIVE_TURN_ITEM_STATUSES.has(nextItem.status) ||
    !shallow(previousSource, nextSource)
  ) {
    return false;
  }
  if (previousItem.type === "command_execution" && nextItem.type === "command_execution") {
    const {
      output: _prevOut,
      outputOmitted: _prevOmitted,
      updatedAt: _prevAt,
      ...prevMeta
    } = previousItem;
    const {
      output: _nextOut,
      outputOmitted: _nextOmitted,
      updatedAt: _nextAt,
      ...nextMeta
    } = nextItem;
    return sameStructuredValue(prevMeta, nextMeta);
  }
  if (previousItem.type === "dynamic_tool" && nextItem.type === "dynamic_tool") {
    if (isDynamicToolVisibilitySensitive(nextItem.toolName)) return false;
    const {
      output: _prevOut,
      outputOmitted: _prevOmitted,
      toolSummary: _prevSummary,
      updatedAt: _prevAt,
      ...prevMeta
    } = previousItem;
    const {
      output: _nextOut,
      outputOmitted: _nextOmitted,
      toolSummary: _nextSummary,
      updatedAt: _nextAt,
      ...nextMeta
    } = nextItem;
    return sameStructuredValue(prevMeta, nextMeta);
  }
  if (previousItem.type === "subagent" && nextItem.type === "subagent") {
    return isStreamingSubagentOutputUpdate(previous, next);
  }
  return false;
}

function isStreamingSubagentOutputUpdate(
  previous: OrchestrationV2ProjectedTurnItem,
  next: OrchestrationV2ProjectedTurnItem,
): boolean {
  const { item: previousItem, ...previousSource } = previous;
  const { item: nextItem, ...nextSource } = next;
  if (
    previousItem.type !== "subagent" ||
    nextItem.type !== "subagent" ||
    previousItem.status !== nextItem.status ||
    !ACTIVE_TURN_ITEM_STATUSES.has(nextItem.status) ||
    !shallow(previousSource, nextSource)
  ) {
    return false;
  }
  const {
    progress: _prevProgress,
    result: _prevResult,
    resultOmitted: _prevResultOmitted,
    updatedAt: _prevAt,
    ...prevMeta
  } = previousItem;
  const {
    progress: _nextProgress,
    result: _nextResult,
    resultOmitted: _nextResultOmitted,
    updatedAt: _nextAt,
    ...nextMeta
  } = nextItem;
  return sameStructuredValue(prevMeta, nextMeta);
}

function isStreamingToolOutputUpdate(previous: WorkLogEntry, next: WorkLogEntry): boolean {
  if (
    previous.itemType === undefined ||
    previous.itemType !== next.itemType ||
    !STREAMING_TOOL_ITEM_TYPES.has(previous.itemType) ||
    previous.toolLifecycleStatus !== "inProgress" ||
    next.toolLifecycleStatus !== "inProgress" ||
    workEntryDisplayIndicatesToolFailure(previous) !== workEntryDisplayIndicatesToolFailure(next)
  ) {
    return false;
  }
  if (previous.projectedItem !== undefined || next.projectedItem !== undefined) {
    if (
      previous.projectedItem === undefined ||
      next.projectedItem === undefined ||
      !isStreamingToolTurnItemOutputUpdate(previous.projectedItem, next.projectedItem)
    ) {
      return false;
    }
  } else if (
    previous.itemType === "dynamic_tool" &&
    isDynamicToolVisibilitySensitive(next.toolTitle ?? next.label)
  ) {
    return false;
  }
  if (isPlainRecord(previous.toolData) && isPlainRecord(next.toolData)) {
    if ("input" in previous.toolData || "input" in next.toolData) {
      if (!sameStructuredValue(previous.toolData.input, next.toolData.input)) return false;
    }
  }
  const {
    detail: _beforeDetail,
    toolData: _beforeToolData,
    structuredPayload: _beforePayload,
    projectedItem: _beforeProjected,
    ...rest
  } = previous;
  const {
    detail: _afterDetail,
    toolData: _afterToolData,
    structuredPayload: _afterPayload,
    projectedItem: _afterProjected,
    ...nextRest
  } = next;
  return shallow(rest, nextRest);
}

/**
 * Classifies a streaming reasoning update:
 * - "steady": non-empty -> non-empty text update
 * - "started": empty -> non-empty transition (newly visible in live activity)
 * - "blank": empty -> still empty (invisible, no row changes)
 * - null: not a fast-path streaming reasoning update
 */
function classifyStreamingThoughtUpdate(
  previous: WorkLogEntry,
  next: WorkLogEntry,
): "steady" | "started" | "blank" | null {
  if (previous.itemType !== "reasoning" || next.itemType !== "reasoning") {
    return null;
  }
  if (previous.projectedItem !== undefined || next.projectedItem !== undefined) {
    if (
      previous.projectedItem === undefined ||
      next.projectedItem === undefined ||
      !isStreamingTurnItemTextUpdate(previous.projectedItem, next.projectedItem)
    ) {
      return null;
    }
  } else if (
    previous.toolLifecycleStatus !== "inProgress" ||
    next.toolLifecycleStatus !== "inProgress"
  ) {
    return null;
  }
  const {
    detail: _before,
    structuredPayload: _beforeItem,
    projectedItem: _beforeRow,
    ...rest
  } = previous;
  const {
    detail: _after,
    structuredPayload: _afterItem,
    projectedItem: _afterRow,
    ...nextRest
  } = next;
  if (!shallow(rest, nextRest)) return null;
  const prevHasText = Boolean(previous.detail?.trim());
  const nextHasText = Boolean(next.detail?.trim());
  if (prevHasText && nextHasText) return "steady";
  if (!prevHasText && nextHasText) return "started";
  if (!prevHasText && !nextHasText) return "blank";
  return null;
}

function activeTailWorkBlock(
  entries: ReadonlyArray<TimelineEntry>,
  supersededFailedToolEntryIds: ReadonlySet<string>,
): {
  readonly anchor: Extract<TimelineEntry, { kind: "work" }>;
  readonly members: ReadonlyArray<Extract<TimelineEntry, { kind: "work" }>>;
  readonly memberIds: ReadonlySet<string>;
} | null {
  const members: Array<Extract<TimelineEntry, { kind: "work" }>> = [];
  let tailAttemptId: string | null | undefined;
  let tailRunId: string | null | undefined;
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index];
    if (
      !entry ||
      entry.kind !== "work" ||
      (entry.entry.tone === "error" && !supersededFailedToolEntryIds.has(entry.id)) ||
      entry.entry.sourceActivityKind === "runtime.error" ||
      entry.entry.itemType === "system_notice" ||
      entry.entry.itemType === "notification" ||
      entry.entry.itemType === "todo_list" ||
      entry.entry.questionAnswer !== undefined ||
      entry.entry.sourceActivityKind === "context-compaction"
    ) {
      break;
    }
    const attemptId = entry.attempt?.id ?? null;
    const runId = entry.entry.runId ?? null;
    if (tailAttemptId === undefined) {
      tailAttemptId = attemptId;
      tailRunId = runId;
    } else if (attemptId !== tailAttemptId || runId !== tailRunId) {
      break;
    }
    members.push(entry);
  }
  if (members.length === 0) return null;
  members.reverse();
  const anchor = members[0];
  if (!anchor) return null;
  return {
    anchor,
    members,
    memberIds: new Set(members.map((member) => member.id)),
  };
}

function selectLatestLiveWorkEntry(entries: ReadonlyArray<WorkLogEntry>): WorkLogEntry | undefined {
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index];
    if (entry && workEntryIsActive(entry)) return entry;
  }
  return entries.at(-1);
}

function selectLatestThoughtEntry(entries: ReadonlyArray<WorkLogEntry>): WorkLogEntry | undefined {
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index];
    if (entry && entry.itemType === "reasoning" && Boolean(entry.detail?.trim())) {
      return entry;
    }
  }
  return undefined;
}

export function replaceStreamingMessageRows(
  input: MessagesTimelineRowsInput,
  previous: MessagesTimelineRowsProjection,
): MessagesTimelineRow[] | null {
  const {
    timelineEntries: previousEntries,
    latestRun: previousRun,
    turnDiffSummaries: previousCheckpoints,
    expandedRunIds: previousExpandedRuns,
    expandedAttemptIds: previousExpandedAttempts,
    expandedWorkGroupIds: previousExpandedGroups,
    availableRevertTurnCounts: previousAvailableRevertTurnCounts,
    ...previousContext
  } = previous.input;
  const {
    timelineEntries,
    latestRun,
    turnDiffSummaries,
    expandedRunIds,
    expandedAttemptIds,
    expandedWorkGroupIds,
    availableRevertTurnCounts,
    ...context
  } = input;
  // Shell/checkpoint selectors rebuild summaries per event; compare contents.
  if (
    timelineEntries.length !== previousEntries.length ||
    !shallow(previousContext, context) ||
    !shallow(previousRun, latestRun) ||
    !shallow(previousExpandedRuns, expandedRunIds) ||
    !shallow(previousExpandedAttempts, expandedAttemptIds) ||
    !shallow(previousExpandedGroups, expandedWorkGroupIds) ||
    !shallow(previousAvailableRevertTurnCounts, availableRevertTurnCounts) ||
    !sameCheckpointSummaries(previousCheckpoints, turnDiffSummaries)
  ) {
    return null;
  }
  const replacements = new Map<ChatMessage, Extract<TimelineEntry, { kind: "message" }>>();
  const workUpdates = new Map<string, WorkLogEntry>();
  const startedThoughts = new Map<string, WorkLogEntry>();
  const subagentEvents = new Map<string, OrchestrationV2ProjectedTurnItem>();
  const plans = new Map<string, ProposedPlan>();
  for (let index = 0; index < timelineEntries.length; index += 1) {
    const entry = timelineEntries[index];
    const previousEntry = previousEntries[index];
    if (!entry || !previousEntry) return null;
    if (entry === previousEntry) continue;
    if (
      entry.kind !== previousEntry.kind ||
      entry.id !== previousEntry.id ||
      entry.createdAt !== previousEntry.createdAt ||
      entry.attempt !== previousEntry.attempt
    ) {
      return null;
    }
    if (entry.kind === "work" && previousEntry.kind === "work") {
      const thoughtKind = classifyStreamingThoughtUpdate(previousEntry.entry, entry.entry);
      if (thoughtKind === "blank") continue;
      if (thoughtKind === "steady") {
        workUpdates.set(entry.id, entry.entry);
        continue;
      }
      if (thoughtKind === "started") {
        if (input.toolCallVisibility === "zen" || input.cloudRun != null) return null;
        startedThoughts.set(entry.id, entry.entry);
        continue;
      }
      if (isStreamingToolOutputUpdate(previousEntry.entry, entry.entry)) {
        workUpdates.set(entry.id, entry.entry);
        continue;
      }
      return null;
    }
    if (entry.kind === "event" && previousEntry.kind === "event") {
      if (
        entry.projectedItem.item.type === "subagent" &&
        previousEntry.projectedItem.item.type === "subagent" &&
        isStreamingSubagentOutputUpdate(previousEntry.projectedItem, entry.projectedItem)
      ) {
        subagentEvents.set(entry.id, entry.projectedItem);
        continue;
      }
      return null;
    }
    if (entry.kind === "proposed-plan" && previousEntry.kind === "proposed-plan") {
      const { planMarkdown: _before, updatedAt: _beforeAt, ...before } = previousEntry.proposedPlan;
      const { planMarkdown: _after, updatedAt: _afterAt, ...after } = entry.proposedPlan;
      if (!shallow(before, after)) return null;
      plans.set(entry.id, entry.proposedPlan);
      continue;
    }
    if (entry.kind !== "message" || previousEntry.kind !== "message") return null;
    if (
      entry.projectedItem !== previousEntry.projectedItem &&
      (entry.projectedItem === undefined ||
        previousEntry.projectedItem === undefined ||
        !isStreamingTurnItemTextUpdate(previousEntry.projectedItem, entry.projectedItem))
    ) {
      return null;
    }
    if (
      entry.message === previousEntry.message &&
      entry.projectedItem === previousEntry.projectedItem
    )
      continue;
    if (!isStreamingMessageTextUpdate(previousEntry.message, entry.message)) return null;
    replacements.set(previousEntry.message, entry);
  }
  if (
    replacements.size === 0 &&
    workUpdates.size === 0 &&
    startedThoughts.size === 0 &&
    subagentEvents.size === 0 &&
    plans.size === 0
  ) {
    return previous.rows;
  }

  let tailBlock: ReturnType<typeof activeTailWorkBlock> = null;
  let tailGroupId: string | null = null;
  let timelineIndexById: Map<string, number> | null = null;
  if (startedThoughts.size > 0) {
    if (!input.isWorking) return null;
    tailBlock = activeTailWorkBlock(
      timelineEntries,
      deriveSupersededFailedToolEntryIds(timelineEntries),
    );
    if (!tailBlock) return null;
    for (const [id, thought] of startedThoughts) {
      if (!tailBlock.memberIds.has(id) || thought.toolLifecycleStatus !== "inProgress") {
        return null;
      }
    }
    tailGroupId = `work-group:${tailBlock.anchor.id}`;
    timelineIndexById = new Map(timelineEntries.map((entry, idx) => [entry.id, idx]));
  }

  // Rows settle superseded thinking after tool visibility filtering, which these entries
  // have not seen; the fast path keeps item status, so the row's settled status still holds.
  const patchedWorkEntries = new Map<WorkLogEntry, WorkLogEntry>();
  const patchWorkEntry = (entry: WorkLogEntry) => {
    const updated = workUpdates.get(entry.id);
    if (!updated) return entry;
    let patched = patchedWorkEntries.get(entry);
    if (!patched) {
      patched =
        entry.toolLifecycleStatus === updated.toolLifecycleStatus ||
        entry.toolLifecycleStatus === undefined
          ? updated
          : { ...updated, toolLifecycleStatus: entry.toolLifecycleStatus };
      patchedWorkEntries.set(entry, patched);
    }
    return patched;
  };
  const patchedGroups = new Map<WorkLogEntry[], WorkLogEntry[]>();
  const patchGroup = (group: WorkLogEntry[]) => {
    if (workUpdates.size === 0 || !group.some((entry) => workUpdates.has(entry.id))) return group;
    const patched = patchedGroups.get(group) ?? group.map(patchWorkEntry);
    patchedGroups.set(group, patched);
    return patched;
  };

  let expandedTailDetailsGroupId: string | null = null;
  let expandedTailDetailsEntries: WorkLogEntry[] | null = null;
  if (startedThoughts.size > 0 && tailGroupId !== null && timelineIndexById !== null) {
    const liveRow = previous.rows.find(
      (row): row is Extract<MessagesTimelineRow, { kind: "work-live" }> =>
        row.kind === "work-live" &&
        row.id === LIVE_ACTIVITY_ROW_ID &&
        row.active &&
        row.groupId === tailGroupId,
    );
    if (liveRow) {
      const merged = liveRow.groupedEntries.map(patchWorkEntry);
      for (const thought of startedThoughts.values()) {
        if (!merged.some((existing) => existing.id === thought.id)) {
          merged.push(thought);
        }
      }
      const indexById = timelineIndexById;
      merged.sort((left, right) => (indexById.get(left.id) ?? 0) - (indexById.get(right.id) ?? 0));
      expandedTailDetailsGroupId = `${tailGroupId}:details`;
      expandedTailDetailsEntries = merged;
    }
  }

  const patchedLiveWorkIds = new Set<string>();
  const patchedStartedThoughtIds = new Set<string>();
  const patchedSubagentIds = new Set<string>();
  const rows = previous.rows.map((row, rowIndex): MessagesTimelineRow => {
    if (row.kind === "proposed-plan") {
      const proposedPlan = plans.get(row.id);
      return proposedPlan ? { ...row, proposedPlan } : row;
    }
    if (row.kind === "event") {
      if (subagentEvents.size === 0) return row;
      if (row.subagents !== undefined) {
        let changed = false;
        const nextSubagents = row.subagents.map((subagent) => {
          const updated = subagentEvents.get(subagent.item.id);
          if (!updated) return subagent;
          changed = true;
          patchedSubagentIds.add(subagent.item.id);
          return updated;
        });
        const nextProjected = subagentEvents.get(row.projectedItem.item.id) ?? row.projectedItem;
        if (nextProjected !== row.projectedItem) {
          changed = true;
          patchedSubagentIds.add(row.projectedItem.item.id);
        }
        return changed ? { ...row, projectedItem: nextProjected, subagents: nextSubagents } : row;
      }
      const updated = subagentEvents.get(row.projectedItem.item.id);
      if (!updated) return row;
      patchedSubagentIds.add(row.projectedItem.item.id);
      return { ...row, projectedItem: updated };
    }
    if (
      row.kind === "thinking" &&
      startedThoughts.size > 0 &&
      tailBlock !== null &&
      tailGroupId !== null &&
      expandedTailDetailsEntries === null &&
      rowIndex === previous.rows.length - 1 &&
      row.id === LIVE_ACTIVITY_ROW_ID &&
      row.groupId === undefined &&
      row.label === undefined &&
      !(input.expandedWorkGroupIds?.has(tailGroupId) ?? false)
    ) {
      const newlyVisible: WorkLogEntry[] = [];
      for (const member of tailBlock.members) {
        const started = startedThoughts.get(member.id);
        if (started) {
          newlyVisible.push(started);
          patchedStartedThoughtIds.add(member.id);
        } else if (member.entry.itemType !== "reasoning" || Boolean(member.entry.detail?.trim())) {
          // Another visible entry was present; let full derive reconcile layout.
          return row;
        }
      }
      const primaryEntry = selectLatestLiveWorkEntry(newlyVisible);
      const thoughtEntry = selectLatestThoughtEntry(newlyVisible);
      if (!primaryEntry || !thoughtEntry) return row;
      return {
        kind: "work-live",
        id: LIVE_ACTIVITY_ROW_ID,
        createdAt: tailBlock.anchor.createdAt,
        entry: primaryEntry,
        groupedEntries: newlyVisible,
        groupId: tailGroupId,
        expanded: false,
        active: true,
        thought: thoughtEntry,
        ...(row.continuesWorkLog ? { continuesWorkLog: true } : {}),
        ...(row.botRhythm ? { botRhythm: row.botRhythm } : {}),
      };
    }
    if (row.kind === "work-live") {
      if (
        expandedTailDetailsEntries !== null &&
        tailGroupId !== null &&
        row.id === LIVE_ACTIVITY_ROW_ID &&
        row.active &&
        row.groupId === tailGroupId
      ) {
        for (const entry of expandedTailDetailsEntries) {
          if (workUpdates.has(entry.id)) patchedLiveWorkIds.add(entry.id);
          if (startedThoughts.has(entry.id)) patchedStartedThoughtIds.add(entry.id);
        }
        const nextEntry = selectLatestLiveWorkEntry(expandedTailDetailsEntries) ?? patchWorkEntry(row.entry);
        const nextThought = selectLatestThoughtEntry(expandedTailDetailsEntries);
        return {
          ...row,
          entry: nextEntry,
          groupedEntries: expandedTailDetailsEntries,
          ...(nextThought ? { thought: nextThought } : {}),
        };
      }
      const groupedEntries = patchGroup(row.groupedEntries);
      if (groupedEntries === row.groupedEntries) return row;
      for (const entry of groupedEntries) {
        if (workUpdates.has(entry.id)) patchedLiveWorkIds.add(entry.id);
      }
      return {
        ...row,
        entry: patchWorkEntry(row.entry),
        groupedEntries,
        ...(row.thought ? { thought: patchWorkEntry(row.thought) } : {}),
      };
    }
    if (row.kind === "work") {
      if (
        expandedTailDetailsEntries !== null &&
        expandedTailDetailsGroupId !== null &&
        row.isExpandedToolGroup &&
        row.id === expandedTailDetailsGroupId
      ) {
        return { ...row, groupedEntries: expandedTailDetailsEntries };
      }
      const groupedEntries = patchGroup(row.groupedEntries);
      return groupedEntries === row.groupedEntries ? row : { ...row, groupedEntries };
    }
    if (row.kind !== "message" && row.kind !== "assistant-meta") return row;
    const entry = replacements.get(row.message);
    return entry
      ? {
          ...row,
          message: entry.message,
          ...(entry.projectedItem === undefined ? {} : { projectedItem: entry.projectedItem }),
        }
      : row;
  });
  // Only active live rows update without recomputing settled labels/summaries; fall back
  // to a full derive if any updated entry belongs to a settled group or fold.
  for (const id of workUpdates.keys()) if (!patchedLiveWorkIds.has(id)) return null;
  for (const id of startedThoughts.keys()) if (!patchedStartedThoughtIds.has(id)) return null;
  for (const id of subagentEvents.keys()) if (!patchedSubagentIds.has(id)) return null;
  return rows;
}

/**
 * After a full timeline rebuild (e.g. at turn end), restores prior `WorkLogEntry` object
 * references for unchanged entries so memoized downstream rows skip redundant re-renders.
 */
export function reuseUnchangedWorkLogEntries(
  rows: MessagesTimelineRow[],
  previousRows: ReadonlyArray<MessagesTimelineRow>,
): MessagesTimelineRow[] {
  const previousEntriesById = new Map<string, WorkLogEntry>();
  const previousGroupedByRowId = new Map<string, WorkLogEntry[]>();
  for (const row of previousRows) {
    if (row.kind === "work") {
      previousGroupedByRowId.set(row.id, row.groupedEntries);
      for (const entry of row.groupedEntries) previousEntriesById.set(entry.id, entry);
    } else if (row.kind === "work-live") {
      previousGroupedByRowId.set(row.id, row.groupedEntries);
      previousEntriesById.set(row.entry.id, row.entry);
      if (row.thought) previousEntriesById.set(row.thought.id, row.thought);
      for (const entry of row.groupedEntries) previousEntriesById.set(entry.id, entry);
    }
  }
  if (previousEntriesById.size === 0) return rows;

  const reuseEntry = (entry: WorkLogEntry): WorkLogEntry => {
    const previous = previousEntriesById.get(entry.id);
    if (previous === undefined || previous === entry) return entry;
    return areWorkLogEntriesEqual(previous, entry) ? previous : entry;
  };
  const reuseGroup = (rowId: string, groupedEntries: WorkLogEntry[]): WorkLogEntry[] => {
    let changed = false;
    const next = groupedEntries.map((entry) => {
      const reused = reuseEntry(entry);
      if (reused !== entry) changed = true;
      return reused;
    });
    const previousGroup = previousGroupedByRowId.get(rowId);
    if (
      previousGroup &&
      previousGroup.length === next.length &&
      previousGroup.every((entry, index) => entry === next[index])
    ) {
      return previousGroup;
    }
    return changed ? next : groupedEntries;
  };

  let anyRowChanged = false;
  const result = rows.map((row): MessagesTimelineRow => {
    if (row.kind === "work") {
      const groupedEntries = reuseGroup(row.id, row.groupedEntries);
      if (groupedEntries === row.groupedEntries) return row;
      anyRowChanged = true;
      return { ...row, groupedEntries };
    }
    if (row.kind === "work-live") {
      const entry = reuseEntry(row.entry);
      const thought = row.thought ? reuseEntry(row.thought) : undefined;
      const groupedEntries = reuseGroup(row.id, row.groupedEntries);
      if (
        entry === row.entry &&
        thought === row.thought &&
        groupedEntries === row.groupedEntries
      ) {
        return row;
      }
      anyRowChanged = true;
      return {
        ...row,
        entry,
        groupedEntries,
        ...(thought !== undefined ? { thought } : {}),
      };
    }
    return row;
  });
  return anyRowChanged ? result : rows;
}
