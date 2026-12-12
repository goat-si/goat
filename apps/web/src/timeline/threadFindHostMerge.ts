import type { OrchestrationV2ProjectedTurnItem, RunId } from "@goat2/contracts";
import type { ThreadFindMatchCoord } from "@goat2/contracts-rs";
import { qualifyHistoryId, qualifyHistoryItemId, qualifyHistoryMessageId } from "./projectThread.ts";

export interface HostThreadFindResult {
  readonly matches: ReadonlyArray<ThreadFindMatchCoord>;
  readonly total: number;
  readonly truncated?: boolean | undefined;
  readonly incomplete?: boolean | undefined;
  readonly scannedThroughSeq: number;
}

export interface MergedThreadFindMatch {
  readonly entryId: string;
  readonly altEntryId?: string | undefined;
  readonly runId: RunId | null;
  readonly occurrence: number;
  readonly seq?: number | undefined;
  readonly sourceThreadId?: string | undefined;
  readonly loaded: boolean;
}

const entryIdOf = ({ item }: OrchestrationV2ProjectedTurnItem) =>
  item.type === "user_message" || item.type === "assistant_message" ? item.messageId : item.id;

export function mergeThreadFindMatches(input: {
  readonly items: readonly OrchestrationV2ProjectedTurnItem[];
  readonly loadedMatches: ReadonlyArray<{ readonly entryId: string; readonly runId: RunId | null; readonly occurrence: number }>;
  readonly hostResult: HostThreadFindResult | null;
  readonly oldestLoadedSeq?: number | undefined;
  readonly foldedTurns?: ReadonlyArray<{ readonly runId: string }> | undefined;
  readonly composedThreadId?: string | undefined;
}): { readonly matches: readonly MergedThreadFindMatch[]; readonly total: number } {
  const loaded: MergedThreadFindMatch[] = input.loadedMatches.map((m) => ({ ...m, loaded: true }));
  const host = input.hostResult;
  if (!host) return { matches: loaded, total: loaded.length };

  const loadedIds = new Set(input.items.map(entryIdOf));
  const foldedRuns = new Set((input.foldedTurns ?? []).map((t) => t.runId));
  const before: MergedThreadFindMatch[] = [];
  const foldedByRun = new Map<string, MergedThreadFindMatch[]>();

  for (const c of host.matches) {
    const rawRun = c.runId ?? null;
    const owner = c.sourceThreadId ?? input.composedThreadId;
    const msgId = owner !== undefined ? qualifyHistoryMessageId(owner, c.entryId, rawRun) : c.entryId;
    const itemId = owner !== undefined ? qualifyHistoryItemId(owner, c.entryId, rawRun) : c.entryId;
    if (loadedIds.has(c.entryId) || loadedIds.has(msgId) || loadedIds.has(itemId)) continue;
    const inherited = c.sourceThreadId !== undefined;
    const older = input.oldestLoadedSeq === undefined || c.seq < input.oldestLoadedSeq;
    const qRun = owner !== undefined && rawRun !== null ? qualifyHistoryId(owner, rawRun) : rawRun;
    const folded = !inherited && !older && rawRun !== null && (foldedRuns.has(rawRun) || (qRun !== null && foldedRuns.has(qRun)));
    if (!inherited && !older && !folded) continue;
    const mapped: MergedThreadFindMatch = {
      entryId: msgId,
      ...(itemId !== msgId ? { altEntryId: itemId } : {}),
      runId: qRun as RunId | null,
      occurrence: c.occurrence,
      seq: c.seq,
      sourceThreadId: c.sourceThreadId,
      loaded: false,
    };
    if (inherited || older) before.push(mapped);
    else if (rawRun !== null) {
      const k = foldedRuns.has(rawRun) ? rawRun : (qRun ?? rawRun);
      const b = foldedByRun.get(k);
      if (b) b.push(mapped);
      else foldedByRun.set(k, [mapped]);
    }
  }

  const combined: MergedThreadFindMatch[] = [...before];
  if (foldedByRun.size > 0) {
    const ordered = (input.foldedTurns ?? []).filter((t) => foldedByRun.has(t.runId));
    const done = new Set<string>();
    for (const m of loaded) {
      const idx = m.runId !== null ? ordered.findIndex((t) => t.runId === m.runId) : -1;
      for (let i = 0; i <= idx; i += 1) {
        const t = ordered[i];
        if (t && !done.has(t.runId)) { done.add(t.runId); combined.push(...(foldedByRun.get(t.runId) ?? [])); }
      }
      combined.push(m);
    }
    for (const t of ordered) if (!done.has(t.runId)) combined.push(...(foldedByRun.get(t.runId) ?? []));
  } else combined.push(...loaded);

  return { matches: combined, total: combined.length };
}
