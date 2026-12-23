import {
  collectCrossThreadTargets,
  type CrossThreadFeedEntry,
  type GoatThreadCall,
  readGoatThreadCall,
  type TurnThreadItemInput,
} from "@goat2/client/runtime/shared/turnThreadTargets";
import type { OrchestrationV2ProjectedTurnItem, OrchestrationV2TurnItem, RunId } from "@goat2/contracts";

import type { TimelineEntry, WorkLogEntry } from "../../session-logic";
import type { MessagesTimelineRow } from "./MessagesTimeline.logic";

/** A thread a turn started or messaged, shown as a card at the end of that turn. */
export interface TurnThreadTarget {
  readonly threadId: string;
  readonly title: string | null;
  readonly via: "launch" | "send";
  /** The machine the thread runs on when it is not this environment's: the label the call named it by... */
  readonly host: string | null;
  /** ...and its node id when the result names the peer (a launch or send over Pen 2). */
  readonly nodeId: string | null;
  /** What the turn last sent the thread, when the log holds it. */
  readonly sentText?: string;
  /** One line of that same message without secrets: the host's preview, or on an older host one made from sentText. */
  readonly messagePreview?: string;
  /** The bot the host's result says the thread belongs to. */
  readonly bot?: { readonly botId: string; readonly name: string };
  /**
   * Set while nothing the timeline holds says which machine the thread runs on: the call that started or messaged it,
   * whose kept output does (get_turn_item; the log keeps only its thread ids). A
   * thread_created item names no machine either, a remote launch's included (remote_dispatch.rs).
   */
  readonly result?: OrchestrationV2ProjectedTurnItem;
}

export function turnThreadTargetsEqual(
  left: ReadonlyArray<TurnThreadTarget>,
  right: ReadonlyArray<TurnThreadTarget>,
): boolean {
  return (
    left.length === right.length &&
    left.every(
      (target, index) =>
        target.threadId === right[index]?.threadId &&
        target.title === right[index]?.title &&
        target.via === right[index]?.via &&
        target.host === right[index]?.host &&
        target.nodeId === right[index]?.nodeId &&
        target.sentText === right[index]?.sentText &&
        target.messagePreview === right[index]?.messagePreview &&
        target.bot?.botId === right[index]?.bot?.botId &&
        target.bot?.name === right[index]?.bot?.name &&
        target.result?.sourceItemId === right[index]?.result?.sourceItemId,
    )
  );
}

/** A turn item as the shared thread card rules read it. */
export function turnThreadItemInput(item: OrchestrationV2TurnItem, runId: string | null, itemId: string): TurnThreadItemInput {
  const base = { runId, itemId, itemType: item.type, status: item.status };
  if (item.type === "thread_created") return { ...base, targetThreadId: item.targetThreadId, title: item.title };
  if (item.type !== "dynamic_tool") return base;
  return { ...base, toolName: item.toolName, input: item.input, output: item.output, outputOmitted: item.outputOmitted };
}

/** The thread call a work entry made, or null when it is another tool or has no result yet. */
export function goatThreadCallOf(entry: WorkLogEntry): GoatThreadCall | null {
  const item = entry.structuredPayload;
  return item?.type === "dynamic_tool" ? readGoatThreadCall(turnThreadItemInput(item, entry.runId ?? null, entry.id)) : null;
}

/** What a timeline entry says about another thread. The item id is the entry's place, so its item is found again. */
function feedEntryOf(entry: TimelineEntry, index: number): CrossThreadFeedEntry | null {
  if (entry.kind === "message") {
    // A person can paste a report's header, so only the host's and an agent's messages count.
    const { createdBy, text } = entry.message;
    return createdBy === "agent" || createdBy === "system" ? { type: "hostMessage", value: text } : null;
  }
  const projected = entry.kind === "work" ? entry.entry.projectedItem : entry.kind === "event" ? entry.projectedItem : undefined;
  const item = projected?.item;
  if (item?.type === "thread_created") return { type: "item", value: turnThreadItemInput(item, item.runId, String(index)) };
  if (item?.type === "subagent" && item.childThreadId !== null) {
    return { type: "name", value: { threadId: item.childThreadId, title: item.title } };
  }
  const called = entry.kind === "work" ? entry.entry.structuredPayload : undefined;
  if (entry.kind !== "work" || called?.type !== "dynamic_tool") return null;
  return { type: "item", value: turnThreadItemInput(called, entry.entry.runId ?? null, String(index)) };
}

/** Threads each run started (thread_created items, launch calls) or messaged, first mention first. */
function targetsByRunOf(timelineEntries: ReadonlyArray<TimelineEntry>): ReadonlyMap<string, TurnThreadTarget[]> {
  const byRun = new Map<string, TurnThreadTarget[]>();
  const feed = timelineEntries.flatMap((entry, index) => feedEntryOf(entry, index) ?? []);
  for (const target of collectCrossThreadTargets(feed)) {
    const { runId, threadId, title, via, host, nodeId, sentText, messagePreview, targetBotId, targetBotName } = target;
    const source = target.sourceItemId === null ? undefined : timelineEntries[Number(target.sourceItemId)];
    const result = source?.kind === "work" ? source.entry.projectedItem : undefined;
    const targets = byRun.get(runId) ?? [];
    targets.push({
      threadId, title, via, host, nodeId,
      ...(sentText !== null ? { sentText } : {}),
      ...(messagePreview !== null ? { messagePreview } : {}),
      ...(targetBotId !== null ? { bot: { botId: targetBotId, name: targetBotName ?? targetBotId } } : {}),
      ...(result !== undefined ? { result } : {}),
    });
    byRun.set(runId, targets);
  }
  return byRun;
}

/**
 * Collects the threads each run started or messaged into one card row after its closing
 * answer. The created-thread events themselves leave the timeline once a closing answer holds
 * them, or when their turn is folded away.
 */
export function attachTurnThreadCards(
  rows: MessagesTimelineRow[],
  timelineEntries: ReadonlyArray<TimelineEntry>,
  collapsedFoldMemberIds: ReadonlySet<string>,
): MessagesTimelineRow[] {
  const terminalIndexes = new Map<RunId, number>();
  for (const [index, row] of rows.entries()) {
    if (row.kind === "message" && row.showAssistantMeta && row.message.runId) {
      terminalIndexes.set(row.message.runId, index);
    }
  }
  const targetsByRun = targetsByRunOf(timelineEntries);
  return rows.flatMap((row, index): MessagesTimelineRow[] => {
    if (row.kind === "event" && row.projectedItem.item.type === "thread_created") {
      const runId = row.projectedItem.item.runId;
      const terminalIndex = runId === null ? undefined : terminalIndexes.get(runId);
      if (
        terminalIndex !== undefined &&
        (collapsedFoldMemberIds.has(row.id) || index > terminalIndex)
      )
        return [];
    }
    if (row.kind === "message" && row.showAssistantMeta && row.message.runId) {
      const targets = targetsByRun.get(row.message.runId) ?? [];
      return targets.length === 0
        ? [row]
        : [
            row,
            {
              kind: "thread-cards",
              id: `thread-cards:${row.message.id}`,
              createdAt: row.createdAt,
              runId: row.message.runId,
              targets,
            },
          ];
    }
    return [row];
  });
}
