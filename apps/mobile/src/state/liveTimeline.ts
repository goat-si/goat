import {
  createLiveTimeline,
  reduceLiveTimeline,
  tailForPill,
  type LiveActivity,
  type LiveTimeline,
  type LiveTimelineEvent,
  type LiveTimelineItem,
} from "@goat2/client/live-transcript";
import { useSyncExternalStore } from "react";

export interface LiveTimelineView {
  /** Earlier epochs first (read-only history), then the items of the current reducer state. */
  readonly items: readonly LiveTimelineItem[];
  readonly timeline: LiveTimeline;
}

const OPEN_REQUEST = new Set<LiveActivity["state"]>(["needs_approval", "needs_input"]);
// React sees at most ten commits a second. The reducer itself is always current.
const COMMIT_MS = 100;
let timeline = createLiveTimeline();
let history: readonly LiveTimelineItem[] = [];
let view: LiveTimelineView = { items: timeline.items, timeline };
let dirty = false;
let publishedAt = -COMMIT_MS;
let commitTimer: ReturnType<typeof setTimeout> | undefined;
let tickTimer: ReturnType<typeof setTimeout> | undefined;
const listeners = new Set<() => void>();

/** One monotonic clock for every event of a call. Device and host clocks are never compared. */
export function liveNow() {
  return Math.round(globalThis.performance?.now?.() ?? Date.now());
}

function flush() {
  clearTimeout(commitTimer);
  commitTimer = undefined;
  if (!dirty) return;
  dirty = false;
  publishedAt = liveNow();
  view = { items: history.length ? [...history, ...timeline.items] : timeline.items, timeline };
  for (const listener of listeners) listener();
}
function changed(now: boolean) {
  dirty = true;
  const wait = COMMIT_MS - (liveNow() - publishedAt);
  if (now || wait <= 0) flush();
  else commitTimer ??= setTimeout(flush, wait);
}
// The reducer holds an unfinished word for up to 180 ms and closes silent rows after 8 s.
function scheduleTick() {
  clearTimeout(tickTimer);
  tickTimer = undefined;
  const due = timeline.nextFlushAtMs;
  if (due === undefined || timeline.closed) return;
  tickTimer = setTimeout(
    () => {
      tickTimer = undefined;
      dispatchLive({ kind: "tick", nowMs: liveNow() });
    },
    Math.max(0, due - liveNow()),
  );
}

export function dispatchLive(event: LiveTimelineEvent) {
  const next = reduceLiveTimeline(timeline, event);
  if (next === timeline) return;
  timeline = next;
  scheduleTick();
  changed(event.kind === "call_end");
}
export function currentLiveTimeline() {
  return view;
}
/** The reducer state without the commit delay, for session logic such as resync. */
export function liveTimelineState() {
  return timeline;
}
export function subscribeLiveTimeline(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
export function useLiveTimeline() {
  return useSyncExternalStore(subscribeLiveTimeline, currentLiveTimeline);
}

function replace(next: LiveTimeline, kept: readonly LiveTimelineItem[]) {
  timeline = next;
  history = kept;
  scheduleTick();
  changed(true);
}
/** A new call starts empty. */
export function resetLiveTimeline() {
  replace(createLiveTimeline(), []);
}
/**
 * A v2 epoch has its own sequence numbers, so it gets a fresh reducer. What the person already
 * read stays on screen as history and is never fed back into the reducer.
 */
export function beginLiveEpoch(binding: { sessionId: string; epoch: string; scopeRevision: number }) {
  const now = liveNow();
  const closed = reduceLiveTimeline(timeline, { kind: "call_end", atMs: now });
  // A request of the old epoch can no longer be answered: its session and scope are gone.
  const settled = closed.items.map((item) =>
    item.kind === "activity" && OPEN_REQUEST.has(item.state)
      ? { ...item, state: "cancelled" as const, revision: item.revision + 1, endedAtMs: now }
      : item,
  );
  replace(createLiveTimeline(binding), [...history, ...settled].slice(-200));
}

/**
 * The logical call ended on this phone. A request still waiting for the person is marked
 * cancelled here; only a host frame may call it declined. Accepted work keeps its own state.
 */
export function endLiveTimeline() {
  const now = liveNow();
  for (const item of timeline.items) {
    if (item.kind !== "activity" || !OPEN_REQUEST.has(item.state)) continue;
    dispatchLive({
      kind: "activity",
      activity: { ...item, state: "cancelled", revision: item.revision + 1, endedAtMs: now },
    });
  }
  dispatchLive({ kind: "call_end", atMs: now });
  flush();
}

export function liveNeedsYou(items: readonly LiveTimelineItem[]) {
  return items.some((item) => item.kind === "activity" && OPEN_REQUEST.has(item.state));
}
export function liveRunningCount(items: readonly LiveTimelineItem[]) {
  let count = 0;
  for (const item of items)
    if (item.kind === "activity" && (item.state === "running" || item.state === "accepted")) count++;
  return count;
}
/** The last words of the conversation, cut at a word boundary, for the one-line pill. */
export function liveTail(items: readonly LiveTimelineItem[], maxChars = 48) {
  const last = items.findLast((item) => item.kind === "utterance" && item.text.length > 0);
  return last?.kind === "utterance" ? tailForPill(last.text, maxChars) || last.text.slice(-maxChars) : "";
}
