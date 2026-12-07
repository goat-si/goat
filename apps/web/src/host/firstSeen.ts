// When each live row and each steer this client sent first showed in a thread view (owner report 2026-12-07, lane ST).
// A steer sent while a turn runs belongs below everything already on screen, the text that was streaming included, and
// above everything the agent produces after it. The log alone cannot say which unfinished item was already on screen: an
// item is logged at item.completed, so one that streamed before the steer and finished after it is logged after it.
// GOAT 1 kept that order on its server: every turn item got its position when first seen (TurnItemPositionStore.ts
// keepExisting @ 905c3e48af) and a steer took the next one (Orchestrator.ts:8195 getNextTurnItemOrdinal). GOAT 2's host
// writes no position, so the view notes the order here and the timeline (v1/seam/goat2/timeline/steerOrder.ts) reads it.
// Live only: nothing is noted before the view caught up, and a reopened view falls back to the log (steerOrder.ts).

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
/** A steer this client sent (HostClient.sendMessage, mode steer). */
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
