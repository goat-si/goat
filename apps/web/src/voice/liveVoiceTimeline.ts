// The Live transcript as an external store: the shared reducer (@goat2/client/live-transcript) holds the live
// session, and finished sessions of the same call (before a reconnect or a target change) stay on screen as
// history. Rows subscribe by id, so one delta re-renders one row. Lazy: reached only from the Live chunk.
import { useSyncExternalStore } from "react";
import {
  createLiveTimeline,
  reduceLiveTimeline,
  type LiveActivity,
  type LiveMarker,
  type LiveTimeline,
  type LiveTimelineEvent,
  type LiveTimelineItem,
} from "@goat2/client/live-transcript";

const MAX_ITEMS = 200;
const COMMIT_INTERVAL_MS = 50;
/** History ids carry the serial of the session they were archived from. */
const ARCHIVE_PREFIX = /^h\d+:/;

export interface LiveTimelineBinding {
  readonly sessionId: string;
  readonly epoch: string;
  readonly scopeRevision?: number;
}

export interface LiveTimelineSummary {
  readonly hasItems: boolean;
  /** Approval cards that wait for the person. */
  readonly approvalCount: number;
  readonly runningCount: number;
  /** The newest running card, for the pill and the status line. */
  readonly running: LiveActivity | null;
  /** The open utterance's text, or the last one's. */
  readonly tail: string;
  readonly userSpeechStartedAtMs: number | null;
}

/** What the transcript draws: one item, or three or more read-only cards of one reply as a single row. */
export type LiveTimelineRow =
  | { readonly kind: "item"; readonly id: string }
  | { readonly kind: "group"; readonly id: string; readonly memberIds: readonly string[] };

const GROUPABLE: ReadonlySet<LiveActivity["activity"]> = new Set(["thread_search", "thread_read", "memory"]);

function rowsOf(items: readonly LiveTimelineItem[]): LiveTimelineRow[] {
  const rows: LiveTimelineRow[] = [];
  let run: LiveActivity[] = [];
  const flush = () => {
    const first = run[0];
    if (first && run.length >= 3) rows.push({ kind: "group", id: "group:" + first.id, memberIds: run.map((item) => item.id) });
    else for (const item of run) rows.push({ kind: "item", id: item.id });
    run = [];
  };
  for (const item of items) {
    // Cards that need the person, failed or dispatched work are never folded away.
    const groupable = item.kind === "activity" && item.groupId !== undefined && item.state === "done" && GROUPABLE.has(item.activity);
    if (groupable && (run.length === 0 || run[0]?.groupId === item.groupId)) {
      run.push(item);
      continue;
    }
    flush();
    if (groupable) run.push(item);
    else rows.push({ kind: "item", id: item.id });
  }
  flush();
  return rows;
}

function sameRows(a: readonly LiveTimelineRow[], b: readonly LiveTimelineRow[]): boolean {
  return (
    a.length === b.length &&
    a.every((row, index) => {
      const other = b[index];
      if (!other || row.kind !== other.kind || row.id !== other.id) return false;
      return row.kind !== "group" || (other.kind === "group" && row.memberIds.length === other.memberIds.length);
    })
  );
}

const EMPTY_SUMMARY: LiveTimelineSummary = Object.freeze({
  hasItems: false,
  approvalCount: 0,
  runningCount: 0,
  running: null,
  tail: "",
  userSpeechStartedAtMs: null,
});

let live: LiveTimeline = createLiveTimeline();
let history: readonly LiveTimelineItem[] = [];
let archiveSerial = 0;
let markerSerial = 0;
let dirty = false;
let lastCommitMs = 0;
let commitTimer: ReturnType<typeof setTimeout> | null = null;
let flushTimer: ReturnType<typeof setTimeout> | null = null;

let publishedItems: readonly LiveTimelineItem[] = [];
let publishedById = new Map<string, LiveTimelineItem>();
let publishedSummary: LiveTimelineSummary = EMPTY_SUMMARY;
let publishedRows: readonly LiveTimelineRow[] = [];
const listeners = new Set<() => void>();

/**
 * Grows each time the call's target or session changes. Every row keeps the generation it first appeared in (a
 * reservation filled late keeps the one it started in), so "said to the current target" never depends on a marker
 * staying on screen or on timestamps. Archived rows get new ids and no generation.
 */
let scopeGeneration = 0;
const rowGeneration = new Map<string, number>();
/** Past its bound the map stops answering for the rest of the call: no line offers a fix (fail closed). */
let generationLost = false;

export function liveScopeGeneration(): number {
  return scopeGeneration;
}

export function liveRowGeneration(id: string): number | undefined {
  return generationLost ? undefined : rowGeneration.get(id);
}

/** The current scope generation as a render input, so rows re-render (and drop a stale fix) when the target changes. */
export function useLiveScopeGeneration(): number {
  return useSyncExternalStore(subscribe, liveScopeGeneration, liveScopeGeneration);
}

/** Monotonic clock for the reducer; never the wall clock. */
export function liveTimelineNow(): number {
  return typeof performance !== "undefined" ? performance.now() : Date.now();
}

function display(): readonly LiveTimelineItem[] {
  const all = history.length === 0 ? live.items : [...history, ...live.items];
  return all.length > MAX_ITEMS ? all.slice(-MAX_ITEMS) : all;
}

function summarize(items: readonly LiveTimelineItem[]): LiveTimelineSummary {
  if (items.length === 0) return EMPTY_SUMMARY;
  let approvalCount = 0;
  let runningCount = 0;
  let running: LiveActivity | null = null;
  let tail = "";
  let openTail = false;
  let userSpeechStartedAtMs: number | null = null;
  for (const item of items) {
    if (item.kind === "activity") {
      if (item.state === "needs_approval") approvalCount += 1;
      if (item.state === "running" || item.state === "accepted") {
        runningCount += 1;
        running = item;
      }
    } else if (item.kind === "utterance") {
      const open = item.state === "streaming" || item.state === "interim";
      if (item.text && (open || !openTail)) tail = item.text;
      if (open && item.text) openTail = true;
      if (item.role === "user" && open) userSpeechStartedAtMs = item.startedAtMs;
    }
  }
  return { hasItems: true, approvalCount, runningCount, running, tail, userSpeechStartedAtMs };
}

function sameSummary(a: LiveTimelineSummary, b: LiveTimelineSummary): boolean {
  return (
    a.hasItems === b.hasItems &&
    a.approvalCount === b.approvalCount &&
    a.runningCount === b.runningCount &&
    a.running === b.running &&
    a.tail === b.tail &&
    a.userSpeechStartedAtMs === b.userSpeechStartedAtMs
  );
}

function publish(): void {
  if (commitTimer !== null) {
    clearTimeout(commitTimer);
    commitTimer = null;
  }
  dirty = false;
  lastCommitMs = liveTimelineNow();
  const items = display();
  if (items === publishedItems) return;
  publishedItems = items;
  publishedById = new Map(items.map((item) => [item.id, item]));
  const rows = rowsOf(items);
  if (!sameRows(rows, publishedRows)) publishedRows = rows;
  const summary = summarize(items);
  if (!sameSummary(summary, publishedSummary)) publishedSummary = summary;
  for (const listener of listeners) listener();
}

function scheduleCommit(): void {
  dirty = true;
  if (commitTimer !== null) return;
  const wait = COMMIT_INTERVAL_MS - (liveTimelineNow() - lastCommitMs);
  if (wait <= 0) {
    publish();
    return;
  }
  commitTimer = setTimeout(() => {
    commitTimer = null;
    if (dirty) publish();
  }, wait);
}

function scheduleFlush(): void {
  if (flushTimer !== null) {
    clearTimeout(flushTimer);
    flushTimer = null;
  }
  const due = live.nextFlushAtMs;
  if (due === undefined || live.closed) return;
  flushTimer = setTimeout(
    () => {
      flushTimer = null;
      dispatchLiveTimeline({ kind: "tick", nowMs: liveTimelineNow() });
    },
    Math.max(0, due - liveTimelineNow()),
  );
}

/** Feeds one event to the reducer. Returns the reducer state after it, for callers that act on acceptance. */
export function dispatchLiveTimeline(event: LiveTimelineEvent): LiveTimeline {
  const next = reduceLiveTimeline(live, event);
  if (next === live) return live;
  live = next;
  // Only the person's lines can be corrected, so only they are tracked, and none is forgotten during a call: a
  // reservation that settles late keeps the generation it started in, however many rows arrive meanwhile (the reducer
  // may drop its segment, the id is still known). A new call starts empty.
  for (const item of next.items) {
    if (item.kind === "utterance" && item.role === "user" && !rowGeneration.has(item.id)) rowGeneration.set(item.id, scopeGeneration);
  }
  if (rowGeneration.size > 50_000) {
    rowGeneration.clear();
    generationLost = true;
  }
  scheduleFlush();
  scheduleCommit();
  return live;
}

export function getLiveTimeline(): LiveTimeline {
  return live;
}

/** Everything on screen right now, including events not yet committed to React. */
export function getLiveTimelineItems(): readonly LiveTimelineItem[] {
  return display();
}

function findActivity(id: string): LiveActivity | null {
  const item = live.items.find((entry) => entry.kind === "activity" && entry.id === id);
  return item?.kind === "activity" ? item : null;
}

/** The live session's card with that id; cards in history are settled and never returned. */
export function getLiveActivity(id: string): LiveActivity | null {
  return findActivity(id);
}

/** Adds or updates a client-side card (v1 tool calls, notices). The revision always moves forward. */
export function upsertLiveActivity(
  id: string,
  patch: Omit<Partial<LiveActivity>, "kind" | "id" | "revision"> & Pick<LiveActivity, "activity" | "state" | "title">,
): LiveActivity {
  const previous = findActivity(id);
  const now = liveTimelineNow();
  const settled = patch.state === "done" || patch.state === "failed" || patch.state === "declined" || patch.state === "cancelled";
  const activity: LiveActivity = {
    ...previous,
    ...patch,
    kind: "activity",
    id,
    revision: (previous?.revision ?? 0) + 1,
    startedAtMs: previous?.startedAtMs ?? now,
    ...(settled ? { endedAtMs: now } : {}),
  };
  dispatchLiveTimeline({ kind: "activity", activity });
  return activity;
}

/**
 * Records the outcome of work that may have outlived its session (a message that was still being sent when the
 * call reconnected). The card is updated where it is now: in the live session, or in the history a finished
 * session left on screen. It never creates a card, and it needs an id no other card can have. False: no such card.
 */
export function settleLiveActivity(id: string, patch: Pick<LiveActivity, "activity" | "state" | "title">): boolean {
  if (findActivity(id)) {
    upsertLiveActivity(id, patch);
    return true;
  }
  const index = history.findIndex((item) => item.kind === "activity" && item.id.replace(ARCHIVE_PREFIX, "") === id);
  const archivedItem = history[index];
  if (archivedItem?.kind !== "activity") return false;
  history = history.with(index, { ...archivedItem, ...patch, revision: archivedItem.revision + 1, endedAtMs: liveTimelineNow() });
  publish();
  return true;
}

export function addLiveMarker(marker: LiveMarker["marker"], label?: string): void {
  markerSerial += 1;
  if (marker === "target_changed") scopeGeneration += 1;
  dispatchLiveTimeline({
    kind: "marker",
    marker: { kind: "marker", id: "marker-" + markerSerial, marker, atMs: liveTimelineNow(), ...(label ? { label } : {}) },
  });
}

/** What a finished session leaves on screen: open rows closed, waiting cards settled, ids namespaced. */
function archived(state: LiveTimeline): LiveTimelineItem[] {
  const now = liveTimelineNow();
  const closed = state.closed ? state : reduceLiveTimeline(state, { kind: "call_end", atMs: now });
  archiveSerial += 1;
  const prefix = "h" + archiveSerial + ":";
  return closed.items.map((item): LiveTimelineItem => {
    if (item.kind !== "activity") return { ...item, id: prefix + item.id };
    const waiting = item.state === "needs_approval" || item.state === "needs_input";
    const running = item.state === "running" || item.state === "accepted" || item.state === "unknown";
    return {
      ...item,
      id: prefix + item.id,
      ...(waiting ? { state: "declined" as const, endedAtMs: now } : {}),
      ...(running ? { state: "cancelled" as const, endedAtMs: now } : {}),
    };
  });
}

/** A new call: nothing of the previous one stays. */
export function resetLiveTimeline(binding?: LiveTimelineBinding): void {
  history = [];
  scopeGeneration += 1;
  rowGeneration.clear();
  generationLost = false;
  live = createLiveTimeline(binding);
  scheduleFlush();
  publish();
}

/**
 * The same call continues on a new session (reconnect or target change): what was said stays as history and
 * the reducer starts clean, so the old session's turn ids, cuts and sequence numbers cannot leak into the new one.
 */
export function rolloverLiveTimeline(binding?: LiveTimelineBinding): void {
  history = [...history, ...archived(live)].slice(-MAX_ITEMS);
  scopeGeneration += 1;
  live = createLiveTimeline(binding);
  scheduleFlush();
  publish();
}

/** The call ended and stays on screen: open rows close and waiting approvals are declined. */
export function endLiveTimeline(): void {
  history = [...history, ...archived(live)].slice(-MAX_ITEMS);
  scopeGeneration += 1;
  live = { ...createLiveTimeline(), closed: true };
  scheduleFlush();
  publish();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useLiveTimelineItem(id: string): LiveTimelineItem | undefined {
  return useSyncExternalStore(subscribe, () => publishedById.get(id), () => undefined);
}

const NO_LOOKUP: ReadonlyMap<string, LiveTimelineItem> = new Map();

/** Every item on screen by id. Changes on each commit; use it only where a row needs its siblings. */
export function useLiveTimelineLookup(): ReadonlyMap<string, LiveTimelineItem> {
  return useSyncExternalStore(subscribe, () => publishedById, () => NO_LOOKUP);
}

const NO_ROWS: readonly LiveTimelineRow[] = [];

export function useLiveTimelineRows(): readonly LiveTimelineRow[] {
  return useSyncExternalStore(subscribe, () => publishedRows, () => NO_ROWS);
}

export function useLiveTimelineSummary(): LiveTimelineSummary {
  return useSyncExternalStore(subscribe, () => publishedSummary, () => EMPTY_SUMMARY);
}
