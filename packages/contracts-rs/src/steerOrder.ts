// Where a steer's bubble sits among the rows of its run, shared by the web timeline and the phone (owner report
// 2026-12-07, lane ST). A steer sent while a turn runs shows at the bottom the moment it is sent, below everything
// already on screen (the text streaming at that moment included), and everything the agent produces after it shows below
// it as it arrives. An item already on screen when the steer was sent stays above it whole, also the part it streams
// after the steer, as GOAT 1 kept it (every item had its position from when it was first seen,
// TurnItemPositionStore.ts keepExisting @ 905c3e48af, and a steer took the next one, Orchestrator.ts:8195) and as Codex
// shows it (the steer reaches the model at its next step; the reply in flight finishes first).
//
// The log alone cannot say which unfinished item was on screen: an item is logged at item.completed, so one that streamed
// before the steer and finished after it is logged after it. A thread view therefore notes when each live row and each
// steer its own client sent first showed (withFirstSeen), and orderAroundSteers moves, within the steer's run only, every
// row that showed before the steer above it and every row that showed after it below it, keeping their own order.
// Without marks (a reopened view) the log decides: a row logged before the steer line is above it; one logged after it is
// above only when its item.startedAt is before the steer line's at (both from the host's machine).
import type { LogLine } from "./generated/LogLine.ts";
import type { TurnItem } from "./generated/TurnItem.ts";

/** [seq of the last log line the view held when it showed, its rank among this view's marks]. */
export type SeenMark = readonly [afterSeq: number, tick: number];

export interface FirstSeen {
  readonly marks: Readonly<Record<string, SeenMark>>;
  readonly tick: number;
}

/** Marks kept per view: a mark only matters while its run's rows are near a steer. */
export const FIRST_SEEN_CAP = 512;

/** A live row: an item of a run (item_started, or the first text_append of a stream). */
export const itemSeenKey = (runId: string | null, itemId: string): string => `item:${runId ?? ""}\u0000${itemId}`;
/** A steer this client sent. */
export const sendSeenKey = (clientRequestId: string): string => `send:${clientRequestId}`;

interface MarkableView {
  readonly caughtUp: boolean;
  readonly lines: ReadonlyArray<{ readonly seq: number }>;
  readonly firstSeen?: FirstSeen | undefined;
}

/** The view with key marked as showing now; the same view when it was marked before or the view has not caught up. */
export function withFirstSeen<V extends MarkableView>(view: V, key: string): V {
  if (!view.caughtUp) return view;
  const current = view.firstSeen;
  if (current?.marks[key] !== undefined) return view;
  const tick = (current?.tick ?? 0) + 1;
  const afterSeq = view.lines[view.lines.length - 1]?.seq ?? 0;
  const marks: Record<string, SeenMark> = { ...current?.marks, [key]: [afterSeq, tick] };
  const entries = Object.entries(marks);
  if (entries.length <= FIRST_SEEN_CAP) return { ...view, firstSeen: { marks, tick } };
  const kept = entries.sort((a, b) => b[1][1] - a[1][1]).slice(0, FIRST_SEEN_CAP);
  return { ...view, firstSeen: { marks: Object.fromEntries(kept), tick } };
}

/** Order of two marks: negative when a showed first. */
export function compareSeen(a: SeenMark, b: SeenMark): number {
  return a[0] !== b[0] ? a[0] - b[0] : a[1] - b[1];
}

export interface SteerBirth {
  /** The view's mark from when it showed live. */
  readonly seen: SeenMark | null;
  /** The log line it came with, as a mark ([seq, -1]: before any live mark taken after that line). */
  readonly line: SeenMark | null;
  /** Rows: when the engine says the item started. Steers: the steer line's time. */
  readonly atMs: number | null;
}

/** How one log's rows are named where they are drawn. */
export interface SteerOrderKeys {
  readonly item: (itemId: string, runId: string | null) => string;
  /** The ids a steer bubble of this log can have (inputId, the sender's clientRequestId or "", the run it went into). */
  readonly message: (inputId: string, clientRequestId: string, runId: string | null) => ReadonlyArray<string>;
  /** The id of this client's still unlogged bubble for a send mark, when the surface draws one. */
  readonly sent?: ((clientRequestId: string) => string) | undefined;
}

export interface SteerOrderSource {
  readonly lines: ReadonlyArray<LogLine>;
  readonly keys: SteerOrderKeys;
  /** This log's own active run id (live streams belong to it). */
  readonly activeRunId: string | null;
  readonly running?: Readonly<Record<string, TurnItem>> | undefined;
  readonly firstSeen?: FirstSeen | undefined;
}

export interface SteerOrderFacts {
  /** By row id (SteerOrderKeys.item). */
  readonly items: ReadonlyMap<string, SteerBirth>;
  /** By steer bubble id (SteerOrderKeys.message / sent). */
  readonly steers: ReadonlyMap<string, SteerBirth>;
}

const parseMs = (at: string | null | undefined): number | null => {
  if (!at) return null;
  const ms = Date.parse(at);
  return Number.isFinite(ms) ? ms : null;
};

export function steerOrderFacts(sources: ReadonlyArray<SteerOrderSource>): SteerOrderFacts {
  const items = new Map<string, SteerBirth>();
  const steers = new Map<string, SteerBirth>();
  for (const source of sources) addSourceFacts(source, items, steers);
  return { items, steers };
}

function addSourceFacts(source: SteerOrderSource, items: Map<string, SteerBirth>, steers: Map<string, SteerBirth>) {
  const { keys } = source;
  const requestOf = new Map<string, string>();
  const births = new Map<string, SteerBirth>();
  const runs = new Map<string, string>();
  // A steer shows from its first steer line: input.accepted mode steer, input.changed to steer, input.steering, a
  // checkpoint's steered inputs, or input.delivered as steer.
  const steerLine = (inputId: string, seq: number, at: string, runId?: string | null) => {
    if (!births.has(inputId)) births.set(inputId, { seen: null, line: [seq, -1], atMs: parseMs(at) });
    if (runId && !runs.has(inputId)) runs.set(inputId, runId);
  };
  for (const line of source.lines) {
    switch (line.type) {
      case "checkpoint":
        for (const q of line.fold.steeredInputs ?? []) steerLine(q.inputId, line.seq, line.at, line.fold.activeRunId);
        break;
      case "input.accepted":
        requestOf.set(line.inputId, line.clientRequestId);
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
  const marks = source.firstSeen?.marks ?? {};
  for (const [inputId, birth] of births) {
    const request = requestOf.get(inputId) ?? "";
    const sent = request ? marks[sendSeenKey(request)] : undefined;
    const shown: SteerBirth = sent ? { ...birth, seen: sent } : birth;
    for (const key of keys.message(inputId, request, runs.get(inputId) ?? null)) steers.set(key, shown);
  }
  for (const item of Object.values(source.running ?? {})) {
    const key = keys.item(item.id, item.runId ?? source.activeRunId);
    if (!items.has(key)) items.set(key, { seen: null, line: null, atMs: parseMs(item.startedAt) });
  }
  for (const [key, mark] of Object.entries(marks)) {
    if (key.startsWith("send:")) {
      // This client's bubble before the host logged it (the logged one took the mark above).
      if (keys.sent) {
        const id = keys.sent(key.slice("send:".length));
        if (!steers.has(id)) steers.set(id, { seen: mark, line: null, atMs: null });
      }
    } else if (key.startsWith("item:")) {
      const rest = key.slice("item:".length);
      const cut = rest.indexOf("\u0000");
      if (cut < 0) continue;
      const rowId = keys.item(rest.slice(cut + 1), rest.slice(0, cut) || null);
      const known = items.get(rowId);
      items.set(rowId, { seen: mark, line: known?.line ?? null, atMs: known?.atMs ?? null });
    }
  }
}

/** Whether row e showed before steer s: null when unknown (the row stays where it is). */
export function showedBefore(e: SteerBirth, s: SteerBirth): boolean | null {
  const steerAt = s.seen ?? s.line;
  if (steerAt === null) return null;
  if (e.seen !== null) return compareSeen(e.seen, steerAt) < 0;
  if (e.line !== null && compareSeen(e.line, steerAt) < 0) return true;
  if (e.atMs !== null && s.atMs !== null) return e.atMs < s.atMs;
  return e.line !== null ? false : null;
}

export interface SteerOrderRows<R> {
  /** A steer bubble: its id in SteerOrderFacts.steers, else null. */
  readonly steerId: (row: R) => string | null;
  /** Any other row: its id in SteerOrderFacts.items, else null. */
  readonly itemId: (row: R) => string | null;
  /** The run the row belongs to, as the rows name runs; null for an unlogged bubble (it goes into activeRunId). */
  readonly runId: (row: R) => string | null;
  readonly activeRunId: string | null;
}

/** The rows with each steer below the rows of its run that showed before it and above those that showed after it;
 * the same array when nothing moves. */
export function orderAroundSteers<R>(rows: ReadonlyArray<R>, facts: SteerOrderFacts, access: SteerOrderRows<R>): ReadonlyArray<R> {
  if (facts.steers.size === 0) return rows;
  const birthOf = (row: R): SteerBirth | undefined => {
    const steer = access.steerId(row);
    if (steer !== null) return facts.steers.get(steer);
    const item = access.itemId(row);
    return item === null ? undefined : facts.items.get(item);
  };
  const steers = rows.filter((row) => access.steerId(row) !== null);
  let list = rows;
  for (const steer of steers) {
    const at = list.indexOf(steer);
    const steerBirth = birthOf(steer);
    const runId = access.runId(steer) ?? access.activeRunId;
    if (at < 0 || steerBirth === undefined || runId === null) continue;
    const moved = new Set<R>();
    const above: R[] = [];
    const below: R[] = [];
    list.forEach((row, index) => {
      if (index === at || access.runId(row) !== runId) return;
      const birth = birthOf(row);
      if (birth === undefined) return;
      const before = showedBefore(birth, steerBirth);
      if (index > at && before === true) { above.push(row); moved.add(row); }
      else if (index < at && before === false) { below.push(row); moved.add(row); }
    });
    if (moved.size === 0) continue;
    const rest = list.filter((row) => !moved.has(row));
    const steerAt = rest.indexOf(steer);
    list = [...rest.slice(0, steerAt), ...above, steer, ...below, ...rest.slice(steerAt + 1)];
  }
  return list;
}
