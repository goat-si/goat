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

const entryIdOf = ({ item }: OrchestrationV2ProjectedTurnItem): string =>
  item.type === "user_message" || item.type === "assistant_message" ? item.messageId : item.id;

export type SelectedFind = { entryId: string; altEntryId?: string | undefined; occurrence: number; userNavigated: boolean };

export function resolveHostFindView(p: {
  open: boolean; trimmed: string; connected: boolean; hasOlder: boolean;
  items: readonly OrchestrationV2ProjectedTurnItem[];
  loadedMatches: ReadonlyArray<{ readonly entryId: string; readonly runId: RunId | null; readonly occurrence: number }>;
  hostResult: HostThreadFindResult;
  selected: SelectedFind | null; scopeChanged: boolean;
  start: { entryId: string; occurrence: number } | undefined;
  foldedTurns?: ReadonlyArray<{ readonly runId: string }> | undefined;
  oldestLoadedSeq?: number | undefined;
  composedThreadId?: string | undefined;
  initialIndex: (items: readonly OrchestrationV2ProjectedTurnItem[], matches: readonly MergedThreadFindMatch[], start: { entryId: string; occurrence: number }) => number;
  startAnchor: number;
}) {
  const { matches, total } = mergeThreadFindMatches({
    items: p.items, loadedMatches: p.loadedMatches, hostResult: p.hostResult,
    oldestLoadedSeq: p.oldestLoadedSeq, foldedTurns: p.foldedTurns, composedThreadId: p.composedThreadId,
  });

  let index = 0;
  if (p.selected) {
    const sel = p.selected;
    const hit = (m: MergedThreadFindMatch) => m.entryId === sel.entryId || (sel.altEntryId !== undefined && m.entryId === sel.altEntryId);
    const exact = matches.findIndex((m) => hit(m) && m.occurrence === sel.occurrence);
    index = exact >= 0 ? exact : Math.max(0, matches.findIndex(hit));
  } else if (p.start) {
    const st = p.start;
    const direct = matches.findIndex((m) => m.entryId === st.entryId && m.occurrence >= st.occurrence);
    index = direct >= 0 ? direct : p.initialIndex(p.items, matches, st);
  } else {
    index = Math.max(0, matches.findIndex((m) => m.loaded));
  }

  const startInMatches = Boolean(p.start && matches.some((m) => m.entryId === p.start?.entryId));
  const startResolved = !p.start || !p.hasOlder || p.startAnchor >= 0 || startInMatches;
  const opening = p.selected || p.scopeChanged || !startResolved ? undefined : matches[index];
  const active = matches[index] ?? null;
  const wantLoad = Boolean(p.open && p.trimmed && p.connected && active && !active.loaded && (p.selected?.userNavigated || (p.start !== undefined && active.entryId === p.start.entryId)));
  const foldRun = wantLoad && active?.runId && p.foldedTurns?.some((t) => t.runId === active.runId) ? active.runId : null;
  const passedSeq = active?.sourceThreadId === undefined && active?.seq !== undefined && p.oldestLoadedSeq !== undefined && p.oldestLoadedSeq <= active.seq;
  return {
    matches, total, index, opening, active, wantLoad, foldRun,
    needOlder: wantLoad && !foldRun && p.hasOlder && !passedSeq,
    needStart: Boolean(p.open && p.trimmed && p.connected && p.start && p.hasOlder && p.startAnchor < 0 && !startInMatches),
  };
}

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
