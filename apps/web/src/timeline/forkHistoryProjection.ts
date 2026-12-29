import { useLayoutEffect, useState, useSyncExternalStore } from "react";
import { MessageId, RunId, ThreadId } from "@goat2/contracts";
import type { HostClient } from "../host/client.ts";
import type { TurnDiffSummary } from "../types.ts";
import { NO_SUBSCRIBE } from "./timelineHelpers.tsx";
import { installHistoryAddresses } from "./hostItems.ts";
import type { InheritedHistory } from "@goat2/contracts-rs";
import type { Goat2ThreadInput, HistoryAddress, ProjectedThread } from "./projectThread.ts";
import { cacheLast } from "../lib/cacheLast.ts";
import { composeGoat2History, qualifyHistoryId, qualifyHistoryMessageId } from "./projectThread.ts";
import { screenCellImagesByToolItem } from "./screenCellThumbnails.tsx";
import { cachedToolRowDecorations } from "./toolRowDecorations.ts";

function sameStringMap(a: ReadonlyMap<string, string>, b: ReadonlyMap<string, string>): boolean {
  if (a.size !== b.size) return false;
  for (const [key, value] of a) {
    if (b.get(key) !== value) return false;
  }
  return true;
}

// One cache per mounted timeline. Each stage keeps its own inputs so streamed child text
// never reprojects the unchanged inherited logs or invalidates image/decoration context maps.
export function createForkHistoryProjection() {
  let lastDecorationKeys: ReadonlyMap<string, string> | null = null;
  const inheritedProjection = cacheLast((segments: InheritedHistory["segments"] | undefined, hasFork: boolean) =>
    segments && hasFork ? composeGoat2History(segments.map((segment) => ({ ...segment, inherited: true }))) : null);
  const childProjection = cacheLast((enabled: boolean, threadId: string, lines: Goat2ThreadInput["lines"], projected: ProjectedThread, streaming: Goat2ThreadInput["streaming"], running: Goat2ThreadInput["running"]) =>
    enabled ? composeGoat2History([{ threadId, lines, projected, streaming, ...(running ? { running } : {}) }]) : null);
  const combine = cacheLast((inherited: ReturnType<typeof inheritedProjection>, child: ReturnType<typeof childProjection>) => {
    if (!inherited || !child) {
      lastDecorationKeys = null;
      return null;
    }
    const mergedDecorationKeys = new Map([...inherited.decorationKeys, ...child.decorationKeys]);
    const decorationKeys =
      lastDecorationKeys && sameStringMap(lastDecorationKeys, mergedDecorationKeys)
        ? lastDecorationKeys
        : (lastDecorationKeys = mergedDecorationKeys);
    return {
      visibleTurnItems: [...inherited.visibleTurnItems, ...child.visibleTurnItems.map((row) => ({ ...row, position: row.position + inherited.visibleTurnItems.length }))],
      addresses: new Map([...inherited.addresses, ...child.addresses]),
      runs: new Map([...inherited.runs, ...child.runs]),
      decorationKeys,
      answeredRequestIds: new Set([...inherited.answeredRequestIds, ...child.answeredRequestIds]),
    };
  });
  const project = cacheLast((child: ProjectedThread, composed: ReturnType<typeof combine>, threadId: string) => composed ? {
    ...child,
    visibleTurnItems: composed.visibleTurnItems,
    runs: child.runs.map((run) => ({ ...run, runId: qualifyHistoryId(threadId, run.runId) })),
    activeRunId: child.activeRunId === null ? null : qualifyHistoryId(threadId, child.activeRunId),
    retryablePreparationRunIds: new Set([...child.retryablePreparationRunIds].map((id) => qualifyHistoryId(threadId, id))),
    answeredRequestIds: composed.answeredRequestIds,
  } : child);
  const images = cacheLast((decorationKeys: ReadonlyMap<string, string> | null, inherited: InheritedHistory | null, original: ReturnType<typeof screenCellImagesByToolItem>, threadId: string, lines: Goat2ThreadInput["lines"]) => {
    if (!decorationKeys || !inherited) return original;
    const mapped = new Map<string, ReturnType<typeof screenCellImagesByToolItem> extends ReadonlyMap<string, infer T> ? T : never>();
    for (const source of [...inherited.segments, { threadId, lines }]) {
      for (const [key, value] of screenCellImagesByToolItem(source.lines)) {
        const id = decorationKeys.get(qualifyHistoryId(source.threadId, key));
        if (id) mapped.set(id, value);
      }
    }
    return mapped;
  });
  const decorations = cacheLast((decorationKeys: ReadonlyMap<string, string> | null, inherited: InheritedHistory | null, original: ReturnType<typeof cachedToolRowDecorations>, threadId: string) => {
    if (!decorationKeys || !inherited) return original;
    const mapped = new Map<string, ReturnType<typeof cachedToolRowDecorations> extends ReadonlyMap<string, infer T> ? T : never>();
    for (const source of inherited.segments) {
      for (const [key, value] of cachedToolRowDecorations(source.lines)) {
        const id = decorationKeys.get(qualifyHistoryId(source.threadId, key));
        if (id) mapped.set(id, value);
      }
    }
    for (const [key, value] of original) {
      const id = decorationKeys.get(qualifyHistoryId(threadId, key));
      if (id) mapped.set(id, value);
    }
    return mapped;
  });
  return { inheritedProjection, childProjection, combine, project, images, decorations };
}

export function qualifyForkDiffSummaries(
  summaries: ReadonlyArray<TurnDiffSummary>,
  composed: ReturnType<ReturnType<typeof createForkHistoryProjection>["combine"]>,
  child: ReturnType<ReturnType<typeof createForkHistoryProjection>["childProjection"]>,
  threadId: string,
): ReadonlyArray<TurnDiffSummary> {
  return summaries.map((summary) => {
    if (!composed) return summary;
    const runId = RunId.make(qualifyHistoryId(threadId, summary.runId));
    const answer = child?.visibleTurnItems.findLast((row) => row.item.type === "assistant_message" && row.item.runId === runId)?.item;
    return {
      ...summary,
      runId,
      assistantMessageId: summary.assistantMessageId === null ? null : answer?.type === "assistant_message" ? answer.messageId : MessageId.make(qualifyHistoryMessageId(threadId, summary.assistantMessageId, summary.runId)),
    };
  });
}

function sameHistoryAddresses(a: ReadonlyMap<string, HistoryAddress>, b: ReadonlyMap<string, HistoryAddress>): boolean {
  if (a.size !== b.size) return false;
  for (const [key, value] of a) {
    const other = b.get(key);
    if (!other || value.sourceThreadId !== other.sourceThreadId || value.originalItemId !== other.originalItemId || value.originalRunId !== other.originalRunId) return false;
  }
  return true;
}

export function useHistoryAddresses(client: HostClient | null, threadId: string, composed: ReturnType<ReturnType<typeof createForkHistoryProjection>["combine"]>) {
  const [previousAddresses, setPreviousAddresses] = useState<ReadonlyMap<string, HistoryAddress> | null>(null);
  const nextAddresses = composed?.addresses ?? null;
  const addresses = previousAddresses && nextAddresses && sameHistoryAddresses(previousAddresses, nextAddresses) ? previousAddresses : nextAddresses;
  if (addresses !== previousAddresses) setPreviousAddresses(addresses);
  // ratchet-allow react-effect-hooks -- register and clean up source addresses used by host item reads
  useLayoutEffect(() => client && addresses ? installHistoryAddresses(client, threadId, addresses) : undefined, [client, threadId, addresses]);
}

const readNullHistory = () => null;
export function useInheritedHistory(client: HostClient | null, threadId: string) {
  return useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().state.threads[threadId]?.inherited ?? null : readNullHistory,
    readNullHistory,
  );
}

export function resolveForkRun(
  composed: ReturnType<ReturnType<typeof createForkHistoryProjection>["combine"]>,
  input: { readonly sourceThreadId: ThreadId; readonly runId: RunId; readonly anchor?: { readonly x: number; readonly y: number } },
  handler: (input: { readonly sourceThreadId: ThreadId; readonly runId: RunId; readonly anchor?: { readonly x: number; readonly y: number } }) => Promise<void>,
) {
  if (!composed) return handler(input);
  const address = composed.runs.get(input.runId);
  if (!address || address.sourceThreadId !== input.sourceThreadId) return Promise.reject(new Error("The source run is no longer available."));
  return handler({ ...input, sourceThreadId: ThreadId.make(address.sourceThreadId), runId: RunId.make(address.originalRunId) });
}
