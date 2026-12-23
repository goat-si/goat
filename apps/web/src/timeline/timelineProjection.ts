// The stages that turn a mounted timeline's log into its rows, each cached on its own arguments (cacheLast), one set per
// timeline and held for its lifetime. React Compiler alone does not keep these: computed inline in V1ThreadTimeline it
// put the log projection in one cache block with the running tools, so each tool update projected the whole log again,
// and useIncrementalTimelineEntries needs its inputs to keep their identity while nothing changed.
import type { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import type { WebLocale } from "../i18n/index.ts";
import type { TimelineEntry } from "../session-logic.ts";
import type { ChatMessage } from "../types.ts";
import { cacheLast } from "./forkHistoryProjection.ts";
import { buildOptimisticUserMessages } from "./outboxTimeline.tsx";
import { projectGoat2Lines, withStreaming, type Goat2ThreadInput, type ProjectedLines } from "./projectThread.ts";
import { orderAroundSteers, steerOrderFacts, steerOrderSources } from "./steerOrder.ts";
import { NO_OPTIMISTIC_MESSAGES } from "./timelineHelpers.tsx";

type SteerInput = Parameters<typeof steerOrderSources>[0];

export function createTimelineProjection() {
  /** The log lines only. The projection words some rows in the page locale, so the locale is one of its inputs. */
  const lines = cacheLast((_locale: WebLocale, ...args: Parameters<typeof projectGoat2Lines>) => projectGoat2Lines(...args));
  /** The lines plus the text and tools that run now. */
  const live = cacheLast((projected: ProjectedLines, threadId: string, streaming: Goat2ThreadInput["streaming"], streamKinds: Goat2ThreadInput["streamKinds"], running: Goat2ThreadInput["running"]) =>
    withStreaming(projected, { threadId, streaming, ...(streamKinds ? { streamKinds } : {}), ...(running ? { running } : {}) }));
  /** The logged items by source id: a context value, so a new map renders every row that reads it. */
  const itemsById = cacheLast((items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>): ReadonlyMap<string, OrchestrationV2ProjectedTurnItem> =>
    new Map(items.map((item) => [item.sourceItemId, item])));
  /** Messages the server has not confirmed, as v1's optimistic user messages. */
  const optimisticMessages = cacheLast((pending: Parameters<typeof buildOptimisticUserMessages>[0]): ReadonlyArray<ChatMessage> =>
    pending && pending.length > 0 ? buildOptimisticUserMessages(pending) : NO_OPTIMISTIC_MESSAGES);
  /** Where each steer belongs, scanned from every line: rescanned when a line, a live start or a mark changes. */
  const steerFacts = cacheLast((threadId: SteerInput["threadId"], logLines: SteerInput["lines"], owners: SteerInput["owners"], activeRunId: SteerInput["activeRunId"], running: SteerInput["running"], firstSeen: SteerInput["firstSeen"], inherited: SteerInput["inherited"]) =>
    steerOrderFacts(steerOrderSources({ threadId, lines: logLines, owners, activeRunId, running, firstSeen, inherited })));
  /** The rows in steer order. */
  const steerOrdered = cacheLast((entries: ReadonlyArray<TimelineEntry>, facts: ReturnType<typeof steerFacts>, activeRunId: string | null) =>
    orderAroundSteers(entries, facts, activeRunId));
  return { lines, live, itemsById, optimisticMessages, steerFacts, steerOrdered };
}
