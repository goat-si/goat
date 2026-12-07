// Where a steer's bubble sits among the rows of its run (owner report 2026-12-07, lane ST). A steer sent while a turn runs
// shows at the bottom the moment it is sent, below everything already on screen, the text streaming at that moment
// included; everything the agent produces after it (reasoning, tools, text) shows below it as it arrives. An item that
// was already streaming when the steer was sent stays above it whole, also the part it streams after the steer, as
// GOAT 1 kept it (every item had its position from when it was first seen, TurnItemPositionStore.ts @ 905c3e48af, and a
// steer took the next one, Orchestrator.ts:8195) and as Codex shows it (the steer reaches the model at its next step;
// the reply in flight finishes first).
//
// The rows come in log order with the live rows after them and unlogged messages last (projectThread.ts,
// session-logic.ts). That puts an unlogged steer below rows that started after it, and a logged steer above the rows that
// were streaming when it was sent. This moves, within the steer's run only, every row that showed before the steer above
// it and every row that showed after it below it, keeping their own order.
//
// When a row showed: the view's own marks while it watched (host/firstSeen.ts), else the log: a logged row showed with
// its item.completed line, a steer with its first steer line (input.accepted mode steer, input.changed to steer,
// input.steering, a checkpoint's steered inputs, input.delivered as steer). A row the view did not see start that the
// log has after the steer (a reopened view, an item that streamed across the steer) goes above it when its engine says
// it started before the host took the steer (item.startedAt against the steer line's at, both from the host's machine).
import { useMemo } from "react";
import type { TimelineEntry } from "../../../session-logic.ts";
import { timelineEntryIsSteer } from "../../../components/chat/timelineResponseBoundary.ts";
import { compareSeen, type FirstSeen, type SeenMark } from "../../../../host/firstSeen.ts";
import type { LogLine, TurnItem } from "../../../../host/wire.ts";
import type { InheritedHistorySegment } from "@goat2/contracts-rs";
import { qualifyHistoryItemId, qualifyHistoryMessageId } from "./projectThread.ts";
import type { ItemIdOwners } from "./itemKeys.ts";
import { userMessageIdForRequest } from "./outboxTimeline.tsx";

interface Birth {
  /** The view's mark from when it showed live. */
  readonly seen: SeenMark | null;
  /** The log line it came with, as a mark ([seq, -1]: before any live mark taken after that line). */
  readonly line: SeenMark | null;
  /** Rows: when the engine says the item started. Steers: the steer line's time. */
  readonly atMs: number | null;
}

export interface SteerOrderFacts {
  /** By timeline item id (ItemIdOwners keys). */
  readonly items: ReadonlyMap<string, Birth>;
  /** By message id (req:<clientRequestId> or the input id, as projectThread.ts and the pending list name them). */
  readonly steers: ReadonlyMap<string, Birth>;
  readonly activeRunId: string | null;
}

const parseMs = (at: string | null | undefined): number | null => {
  if (!at) return null;
  const ms = Date.parse(at);
  return Number.isFinite(ms) ? ms : null;
};

/** How one log's rows are named in the timeline: plain ids, or a fork's composed history ids (projectThread.ts
 * composeGoat2History qualifies every source's items, messages and runs). */
export interface SteerOrderKeys {
  readonly item: (itemId: string, runId: string | null) => string;
  /** The ids a steer bubble of this log can have: the logged one, and for the open thread its unlogged one too. */
  readonly message: (messageId: string, runId: string | null) => ReadonlyArray<string>;
}

export interface SteerOrderSource {
  readonly lines: ReadonlyArray<LogLine>;
  readonly keys: SteerOrderKeys;
  /** This log's own active run id (live streams belong to it). */
  readonly activeRunId: string | null;
  readonly running?: Readonly<Record<string, TurnItem>> | undefined;
  readonly firstSeen?: FirstSeen | undefined;
}

export function steerOrderFacts(sources: ReadonlyArray<SteerOrderSource>, activeRunId: string | null): SteerOrderFacts {
  const items = new Map<string, Birth>();
  const steers = new Map<string, Birth>();
  for (const source of sources) addSourceFacts(source, items, steers);
  return { items, steers, activeRunId };
}

function addSourceFacts(source: SteerOrderSource, items: Map<string, Birth>, steers: Map<string, Birth>) {
  const { keys } = source;
  const messageIdOf = new Map<string, string>();
  const steerBirths = new Map<string, Birth>();
  const steerRuns = new Map<string, string>();
  const steerLine = (inputId: string, seq: number, at: string, runId?: string | null) => {
    if (!steerBirths.has(inputId)) steerBirths.set(inputId, { seen: null, line: [seq, -1], atMs: parseMs(at) });
    if (runId && !steerRuns.has(inputId)) steerRuns.set(inputId, runId);
  };
  for (const line of source.lines) {
    switch (line.type) {
      case "checkpoint":
        for (const q of line.fold.steeredInputs ?? []) steerLine(q.inputId, line.seq, line.at, line.fold.activeRunId);
        break;
      case "input.accepted":
        messageIdOf.set(line.inputId, line.clientRequestId ? userMessageIdForRequest(line.clientRequestId) : line.inputId);
        if (line.mode === "steer") steerLine(line.inputId, line.seq, line.at);
        break;
      case "input.changed":
        if (line.mode === "steer") steerLine(line.inputId, line.seq, line.at);
        break;
      case "input.steering":
        steerLine(line.inputId, line.seq, line.at, line.runId);
        break;
      case "input.delivered":
        if (line.as === "steer" && line.outcome === "accepted") steerLine(line.inputId, line.seq, line.at, line.runId);
        break;
      case "item.completed": {
        if (!line.runId) break;
        const key = keys.item(line.item.id, line.runId);
        if (!items.has(key)) items.set(key, { seen: null, line: [line.seq, -1], atMs: parseMs(line.item.startedAt) });
        break;
      }
      default:
        break;
    }
  }
  for (const [inputId, birth] of steerBirths) {
    for (const key of keys.message(messageIdOf.get(inputId) ?? inputId, steerRuns.get(inputId) ?? null)) steers.set(key, birth);
  }
  for (const item of Object.values(source.running ?? {})) {
    const key = keys.item(item.id, item.runId ?? source.activeRunId);
    if (!items.has(key)) items.set(key, { seen: null, line: null, atMs: parseMs(item.startedAt) });
  }
  for (const [key, mark] of Object.entries(source.firstSeen?.marks ?? {})) {
    if (key.startsWith("send:")) {
      // Only an unlogged bubble carries the plain id; once logged, the steer's own lines name it.
      const messageId = userMessageIdForRequest(key.slice("send:".length));
      const known = steers.get(messageId);
      const birth: Birth = { seen: mark, line: known?.line ?? null, atMs: known?.atMs ?? null };
      for (const [inputId, accepted] of messageIdOf) {
        if (accepted !== messageId) continue;
        for (const logged of keys.message(messageId, steerRuns.get(inputId) ?? null)) steers.set(logged, birth);
      }
      steers.set(messageId, birth);
    } else if (key.startsWith("item:")) {
      const rest = key.slice("item:".length);
      const cut = rest.indexOf("\u0000");
      if (cut < 0) continue;
      const timelineId = keys.item(rest.slice(cut + 1), rest.slice(0, cut) || null);
      const known = items.get(timelineId);
      items.set(timelineId, { seen: mark, line: known?.line ?? null, atMs: known?.atMs ?? null });
    }
  }
}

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
  if (!input.inherited) {
    return [{ lines: input.lines, ...live, keys: { item: (itemId, runId) => input.owners.key(itemId, runId), message: (messageId) => [messageId] } }];
  }
  const qualified = (threadId: string, plain: boolean): SteerOrderKeys => ({
    item: (itemId, runId) => qualifyHistoryItemId(threadId, itemId, runId),
    message: (messageId, runId) => [...(plain ? [messageId] : []), ...(runId !== null ? [qualifyHistoryMessageId(threadId, messageId, runId)] : [])],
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

/** Whether row e showed before steer s: null when unknown (the row stays where it is). */
function showedBefore(e: Birth, s: Birth): boolean | null {
  const steerAt = s.seen ?? s.line;
  if (steerAt === null) return null;
  if (e.seen !== null) return compareSeen(e.seen, steerAt) < 0;
  if (e.line !== null && compareSeen(e.line, steerAt) < 0) return true;
  if (e.atMs !== null && s.atMs !== null) return e.atMs < s.atMs;
  return e.line !== null ? false : null;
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

function birthOf(entry: TimelineEntry, facts: SteerOrderFacts): Birth | undefined {
  if (timelineEntryIsSteer(entry) && entry.kind === "message") return facts.steers.get(entry.message.id);
  const id = entryItemId(entry);
  return id === null ? undefined : facts.items.get(id);
}

/** The timeline's rows with each steer below the rows of its run that showed before it and above those that showed
 * after it; the same array when nothing moves. */
export function orderAroundSteers(entries: ReadonlyArray<TimelineEntry>, facts: SteerOrderFacts): ReadonlyArray<TimelineEntry> {
  const steerIds = entries.filter(timelineEntryIsSteer).map((entry) => entry.id);
  if (steerIds.length === 0) return entries;
  let list = entries;
  for (const steerId of steerIds) {
    const at = list.findIndex((entry) => entry.id === steerId);
    const steer = list[at];
    if (steer === undefined) continue;
    const steerBirth = birthOf(steer, facts);
    // An unlogged steer has no run yet: it goes into the run that is going.
    const runId = entryRunId(steer) ?? facts.activeRunId;
    if (steerBirth === undefined || runId === null) continue;
    const moved = new Set<TimelineEntry>();
    const above: TimelineEntry[] = [];
    const below: TimelineEntry[] = [];
    list.forEach((entry, index) => {
      if (index === at || entryRunId(entry) !== runId) return;
      const birth = birthOf(entry, facts);
      if (birth === undefined) return;
      const before = showedBefore(birth, steerBirth);
      if (index > at && before === true) { above.push(entry); moved.add(entry); }
      else if (index < at && before === false) { below.push(entry); moved.add(entry); }
    });
    if (moved.size === 0) continue;
    const rest = list.filter((entry) => !moved.has(entry));
    const steerAt = rest.indexOf(steer);
    list = [...rest.slice(0, steerAt), ...above, steer, ...below, ...rest.slice(steerAt + 1)];
  }
  return list;
}

/** The timeline's rows in steer order (orderAroundSteers), recomputed when a line, a live start or a mark changes.
 * activeRunId names the running run as the rows do (qualified in a fork). */
export function useSteerOrderedEntries<E extends TimelineEntry>(entries: ReadonlyArray<E>, sources: ReadonlyArray<SteerOrderSource>, activeRunId: string | null): ReadonlyArray<E> {
  const facts = useMemo(() => steerOrderFacts(sources, activeRunId), [sources, activeRunId]);
  return useMemo(() => orderAroundSteers(entries, facts) as ReadonlyArray<E>, [entries, facts]);
}
