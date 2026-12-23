import { isLiveSubagentTurnItem } from "@goat2/client-runtime/state/subagentRuntime";
import type { RunId } from "@goat2/contracts";
import { resolveGoatMcpItemCall } from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import { compactDynamicToolOutput } from "@goat2/client/runtime/shared/toolOutput";
import { workEntryDisplayIndicatesToolFailure, type TimelineEntry } from "../../session-logic";
import {
  entriesShownForToolCallVisibility,
  type ToolCallVisibilityInput,
} from "../../components/chat/MessagesTimeline.toolCallVisibility";
import { retainedAssistantReplyEntryIds } from "./turnFolds";

// Hide delegation rows only when task ids identify durable child cards; prompts can repeat.
function withoutSubagentDelegationRows(entries: ReadonlyArray<TimelineEntry>) {
  const childrenByRun = new Map<RunId, Set<string>>();
  for (const entry of entries) {
    if (entry.kind !== "event" || entry.projectedItem.item.type !== "subagent") continue;
    const item = entry.projectedItem.item;
    if (item.origin !== "app_owned" || item.runId === null) continue;
    const children = childrenByRun.get(item.runId) ?? new Set<string>();
    children.add(item.subagentId);
    childrenByRun.set(item.runId, children);
  }
  return entries.filter((entry) => {
    if (entry.kind !== "work" || workEntryDisplayIndicatesToolFailure(entry.entry)) return true;
    const item = entry.entry.projectedItem?.item ?? entry.entry.structuredPayload;
    if (
      item?.type !== "dynamic_tool" ||
      item.runId === null ||
      (item.status !== "running" && item.status !== "completed") ||
      resolveGoatMcpItemCall(item).definition?.summaryAction !== "delegate"
    )
      return true;
    const output = compactDynamicToolOutput(item.output);
    if (output?.isError) return true;
    if (output?.taskId !== undefined) {
      return !childrenByRun.get(item.runId)?.has(output.taskId);
    }
    return true;
  });
}

const supersededReasoningEntries = new WeakMap<TimelineEntry, TimelineEntry>();

function settleSupersededReasoning(entries: ReadonlyArray<TimelineEntry>) {
  return entries.map((entry, index) => {
    if (
      index === entries.length - 1 ||
      entry.kind !== "work" ||
      entry.entry.itemType !== "reasoning" ||
      entry.entry.toolLifecycleStatus !== "inProgress"
    ) {
      return entry;
    }
    let settled = supersededReasoningEntries.get(entry);
    if (!settled) {
      settled = { ...entry, entry: { ...entry.entry, toolLifecycleStatus: "completed" } };
      supersededReasoningEntries.set(entry, settled);
    }
    return settled;
  });
}

export function runningSubagentsAtRunTail(entries: ReadonlyArray<TimelineEntry>, runId: RunId): number {
  let running = 0;
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index];
    if (!entry) break;
    // The run's own finished reply is the parent parking on the children, not new work.
    if (
      entry.kind === "message" &&
      entry.message.role === "assistant" &&
      !entry.message.streaming &&
      entry.message.runId === runId
    ) {
      continue;
    }
    if (entry.kind !== "event") break;
    const { item } = entry.projectedItem;
    if (item.type !== "subagent" || item.runId !== runId) break;
    if (isLiveSubagentTurnItem(item)) running += 1;
  }
  return running;
}

export function timelineRowEntries(input: ToolCallVisibilityInput, isWorking: boolean) {
  const shown = entriesShownForToolCallVisibility(input, isWorking, retainedAssistantReplyEntryIds);
  return withoutSubagentDelegationRows(settleSupersededReasoning(shown));
}
