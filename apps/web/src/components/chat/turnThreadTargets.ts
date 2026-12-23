import type { OrchestrationV2ProjectedTurnItem, RunId } from "@goat2/contracts";

import type { TimelineEntry } from "../../session-logic";
import { goatThreadCallOf } from "./goatThreadCalls";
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
  /** The host's preview of that same message. */
  readonly messagePreview?: string;
  /** The bot the host's result says the thread belongs to. */
  readonly bot?: { readonly botId: string; readonly name: string };
  /**
   * Set while nothing the timeline holds says which machine the thread runs on: the call that started or messaged it,
   * whose kept output does (get_turn_item; the log keeps only its thread ids, goatThreadCalls.ts placed). A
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

interface DraftTarget {
  target: TurnThreadTarget;
  /** Whether host and nodeId are known (a whole tool result named them) or only "no machine named yet". */
  placed: boolean;
}

// Two mentions of one thread id are one card unless both name machines and the machines differ. An unplaced mention
// joins a launch that places it or a mention on this machine; a send to another machine stays its own card.
function sameThread(existing: DraftTarget, next: DraftTarget): boolean {
  if (existing.target.threadId !== next.target.threadId) return false;
  const here = (target: TurnThreadTarget) => target.host === null && target.nodeId === null;
  if (existing.placed && next.placed) {
    return existing.target.host === next.target.host && existing.target.nodeId === next.target.nodeId;
  }
  if (!existing.placed && !next.placed) return true;
  const placed = existing.placed ? existing.target : next.target;
  return placed.via === "launch" || here(placed);
}

function mergeThread(existing: DraftTarget, next: DraftTarget): DraftTarget {
  const placedBy = existing.placed ? existing : next.placed ? next : null;
  // Text and preview belong to one message: the later send that carries either brings both.
  const said = next.target.sentText !== undefined || next.target.messagePreview !== undefined ? next.target : existing.target;
  const { sentText, messagePreview } = said;
  const bot = next.target.bot ?? existing.target.bot;
  const result = placedBy === null ? (existing.target.result ?? next.target.result) : undefined;
  return {
    placed: placedBy !== null,
    target: {
      threadId: existing.target.threadId,
      title: existing.target.title ?? next.target.title,
      // A launch outranks a send to the same thread, whichever came first.
      via: existing.target.via === "launch" || next.target.via === "launch" ? "launch" : "send",
      host: (placedBy ?? existing).target.host,
      nodeId: (placedBy ?? existing).target.nodeId,
      ...(sentText !== undefined ? { sentText } : {}),
      ...(messagePreview !== undefined ? { messagePreview } : {}),
      ...(bot !== undefined ? { bot } : {}),
      ...(result !== undefined ? { result } : {}),
    },
  };
}

/** Threads each run started (thread_created items, launch calls) or messaged, first mention first. */
function collectTurnThreadTargets(
  timelineEntries: ReadonlyArray<TimelineEntry>,
): ReadonlyMap<RunId, TurnThreadTarget[]> {
  const byRun = new Map<RunId, DraftTarget[]>();
  const add = (runId: RunId | null | undefined, next: DraftTarget) => {
    if (runId == null) return;
    const drafts = byRun.get(runId) ?? [];
    const index = drafts.findIndex((existing) => sameThread(existing, next));
    if (index === -1) drafts.push(next);
    else drafts[index] = mergeThread(drafts[index] as DraftTarget, next);
    byRun.set(runId, drafts);
  };
  for (const entry of timelineEntries) {
    const projected =
      entry.kind === "work"
        ? entry.entry.projectedItem
        : entry.kind === "event"
          ? entry.projectedItem
          : undefined;
    if (projected?.item.type === "thread_created") {
      add(projected.item.runId, {
        placed: false,
        target: { threadId: projected.item.targetThreadId, title: projected.item.title, via: "launch", host: null, nodeId: null },
      });
      continue;
    }
    if (entry.kind !== "work") continue;
    const call = goatThreadCallOf(entry.entry);
    if (call === null) continue;
    const result = call.placed ? undefined : entry.entry.projectedItem;
    for (const threadId of call.threadIds) {
      add(call.runId as RunId | null, {
        placed: call.placed,
        target: {
          threadId,
          title: call.kind === "send" || call.threadIds.length > 1 ? null : call.title,
          via: call.kind === "send" ? "send" : "launch",
          host: call.host,
          nodeId: call.nodeId,
          ...(call.sentText !== null ? { sentText: call.sentText } : {}),
          ...(call.messagePreview !== null ? { messagePreview: call.messagePreview } : {}),
          ...(call.bot !== null ? { bot: call.bot } : {}),
          ...(result !== undefined ? { result } : {}),
        },
      });
    }
  }
  return new Map([...byRun].map(([runId, drafts]) => [runId, drafts.map((draft) => draft.target)]));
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
  const targetsByRun = collectTurnThreadTargets(timelineEntries);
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
