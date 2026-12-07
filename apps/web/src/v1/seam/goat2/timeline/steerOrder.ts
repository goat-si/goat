// Where a steer's bubble sits among the web timeline's rows (owner report 2026-12-07, lane ST). The rule, the marks and
// the facts are shared with the phone (@goat2/contracts-rs steerOrder.ts); this file names the web's rows: a logged steer
// is req:<clientRequestId> (or its input id), an unlogged one req:<clientRequestId>, and a fork's composed history
// qualifies every source's items, messages and runs (projectThread.ts composeGoat2History).
import { useMemo } from "react";
import {
  orderAroundSteers as orderRowsAroundSteers,
  steerOrderFacts,
  type FirstSeen,
  type InheritedHistorySegment,
  type SteerOrderFacts,
  type SteerOrderKeys,
  type SteerOrderSource,
} from "@goat2/contracts-rs";
import type { TimelineEntry } from "../../../session-logic.ts";
import { timelineEntryIsSteer } from "../../../components/chat/timelineResponseBoundary.ts";
import type { LogLine, TurnItem } from "../../../../host/wire.ts";
import type { ItemIdOwners } from "./itemKeys.ts";
import { userMessageIdForRequest } from "./outboxTimeline.tsx";
import { qualifyHistoryItemId, qualifyHistoryMessageId } from "./projectThread.ts";

export { steerOrderFacts, type SteerOrderFacts, type SteerOrderSource };

const messageIdFor = (inputId: string, clientRequestId: string) => (clientRequestId ? userMessageIdForRequest(clientRequestId) : inputId);

/** The thread's sources as the timeline names its rows: the open thread's log, and in a fork its inherited segments. */
export function steerOrderSources(input: {
  readonly threadId: string;
  readonly lines: ReadonlyArray<LogLine>;
  readonly owners: ItemIdOwners;
  /** The open thread's own active run id (unqualified). */
  readonly activeRunId: string | null;
  readonly running?: Readonly<Record<string, TurnItem>> | undefined;
  readonly firstSeen?: FirstSeen | undefined;
  /** A fork's inherited segments when the timeline composes them (ids qualified per source). */
  readonly inherited?: ReadonlyArray<InheritedHistorySegment> | null | undefined;
}): ReadonlyArray<SteerOrderSource> {
  const live = { activeRunId: input.activeRunId, running: input.running, firstSeen: input.firstSeen };
  const sent = (clientRequestId: string) => userMessageIdForRequest(clientRequestId);
  if (!input.inherited) {
    const keys: SteerOrderKeys = {
      item: (itemId, runId) => input.owners.key(itemId, runId),
      message: (inputId, clientRequestId) => [messageIdFor(inputId, clientRequestId)],
      sent,
    };
    return [{ lines: input.lines, ...live, keys }];
  }
  const qualified = (threadId: string, open: boolean): SteerOrderKeys => ({
    item: (itemId, runId) => qualifyHistoryItemId(threadId, itemId, runId),
    message: (inputId, clientRequestId, runId) => {
      const plain = messageIdFor(inputId, clientRequestId);
      // An unlogged bubble keeps its plain id; the logged one is qualified by the run it went into.
      return [...(open ? [plain] : []), ...(runId !== null ? [qualifyHistoryMessageId(threadId, plain, runId)] : [])];
    },
    ...(open ? { sent } : {}),
  });
  return [
    ...input.inherited.map((segment) => ({
      lines: [...segment.contextLines, ...segment.lines].sort((a, b) => a.seq - b.seq),
      activeRunId: null,
      keys: qualified(segment.threadId, false),
    })),
    { lines: input.lines, ...live, keys: qualified(input.threadId, true) },
  ];
}

function entryItemId(entry: TimelineEntry): string | null {
  switch (entry.kind) {
    case "message":
      return entry.projectedItem?.item.id ?? null;
    case "event":
      return entry.projectedItem.item.id;
    case "work":
      return entry.entry.projectedItem?.item.id ?? entry.id;
    case "mcp-app":
      return entry.itemId;
    default:
      return entry.id;
  }
}

function entryRunId(entry: TimelineEntry): string | null {
  switch (entry.kind) {
    case "message":
      return entry.message.runId ?? entry.projectedItem?.item.runId ?? null;
    case "event":
      return entry.projectedItem.item.runId;
    case "work":
      return entry.entry.runId ?? null;
    case "proposed-plan":
      return entry.proposedPlan.runId;
    default:
      return entry.runId;
  }
}

/** The timeline's rows with each steer below the rows of its run that showed before it and above those that showed
 * after it; the same array when nothing moves. activeRunId names the running run as the rows do (qualified in a fork). */
export function orderAroundSteers<E extends TimelineEntry>(entries: ReadonlyArray<E>, facts: SteerOrderFacts, activeRunId: string | null): ReadonlyArray<E> {
  return orderRowsAroundSteers(entries, facts, {
    steerId: (entry) => (timelineEntryIsSteer(entry) && entry.kind === "message" ? entry.message.id : null),
    itemId: entryItemId,
    runId: entryRunId,
    activeRunId,
  });
}

/** The timeline's rows in steer order, recomputed when a line, a live start or a mark changes. */
export function useSteerOrderedEntries<E extends TimelineEntry>(entries: ReadonlyArray<E>, sources: ReadonlyArray<SteerOrderSource>, activeRunId: string | null): ReadonlyArray<E> {
  const facts = useMemo(() => steerOrderFacts(sources), [sources]);
  return useMemo(() => orderAroundSteers(entries, facts, activeRunId), [entries, facts, activeRunId]);
}
