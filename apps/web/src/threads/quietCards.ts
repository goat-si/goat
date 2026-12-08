import type { ThreadCard } from "../host/wire.ts";

// GOAT 1's quiet thread shells for the sidebar (Sidebar.tsx:918 useQuietThreadShells; packages/client-runtime/src/state/
// threadShell.ts:117-142 sameApartFromStreaming, :302-313 quietThreadShellAtomFamily @ 916b5ccc1b2): while a run streams,
// the host moves a card's timestamp, version counters and latest answer after every finished item, and the sidebar
// keeps the card it has. Only the answer's zero crossing counts (a first answer marks the thread answered,
// cardShell.ts). Once the run stops every field counts again. Anything that needs the current values reads the store.

/** The fields a running thread's routine card frame moves (v1: updatedAt, itemCount, visibleItemCount, latestVisibleMessage). */
const STREAMING_FIELDS: ReadonlySet<string> = new Set(["updatedAt", "appliedSeq", "cardSeq", "latestAnswerExcerpt"]);
/**
 * PERF-P0-05: what a running launched thread folded out of sight may move without the sidebar taking its card: the
 * streaming fields and its context usage, the host fold's ROUTINE_CARD_FIELDS (crates/goat2-contracts/src/push.rs). A
 * closed launch group draws none of them; its summary reads each thread's status, run and needs-you.
 */
const FOLDED_FIELDS: ReadonlySet<string> = new Set([...STREAMING_FIELDS, "contextUsage"]);
const NO_KEYS: ReadonlySet<string> = new Set();

/** Structural equality of wire JSON: a frame decodes every card afresh, so unchanged nested fields are new objects. */
function sameWire(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ra = a as Record<string, unknown>;
  const rb = b as Record<string, unknown>;
  const keys = Object.keys(ra);
  if (keys.length !== Object.keys(rb).length) return false;
  for (const key of keys) if (!Object.hasOwn(rb, key) || !sameWire(ra[key], rb[key])) return false;
  return true;
}

/** Whether next differs from previous only by a running thread's streaming fields (v1 sameApartFromStreaming). */
export function sameApartFromStreaming(previous: ThreadCard, next: ThreadCard): boolean {
  return sameApart(previous, next, STREAMING_FIELDS);
}

/**
 * The sidebar's quiet rule for one card: v1 sameApartFromStreaming, and for a thread the list folds out of sight
 * (`folded`) its context usage too, unless the same frame moves what read state reads (a new answer or a later
 * applied seq, readState.ts isThreadUnread): such a frame is drawn as it was before, so unread and the group's
 * read actions stay current.
 */
export function quietForSidebar(previous: ThreadCard, next: ThreadCard, folded: boolean): boolean {
  const readMoves = previous.latestAnswerExcerpt !== next.latestAnswerExcerpt || next.appliedSeq > previous.appliedSeq;
  return sameApart(previous, next, folded && !readMoves ? FOLDED_FIELDS : STREAMING_FIELDS);
}

function sameApart(previous: ThreadCard, next: ThreadCard, ignored: ReadonlySet<string>): boolean {
  if (previous.status !== "running" || next.status !== "running") return false;
  if ((previous.latestAnswerExcerpt.length > 0) !== (next.latestAnswerExcerpt.length > 0)) return false;
  const a = previous as unknown as Record<string, unknown>;
  const b = next as unknown as Record<string, unknown>;
  // An optional ignored field (context usage) may appear or go; every other field is on both sides and equal.
  for (const key of Object.keys(b)) {
    if (ignored.has(key)) continue;
    if (!Object.hasOwn(a, key) || !sameWire(a[key], b[key])) return false;
  }
  for (const key of Object.keys(a)) if (!ignored.has(key) && !Object.hasOwn(b, key)) return false;
  return true;
}

/**
 * Equality for the sidebar's cards selector: the same cards, each unchanged or changed only by its run's streaming
 * fields (and, for the keys in `folded`, its context usage). Equal keeps the cards the sidebar has, so a running
 * thread's routine frame re-renders no row.
 */
export function quietCardsEqual(previous: Readonly<Record<string, ThreadCard>>, next: Readonly<Record<string, ThreadCard>>, folded: ReadonlySet<string> = NO_KEYS): boolean {
  if (previous === next) return true;
  let count = 0;
  for (const key in next) {
    count++;
    const before = previous[key];
    const after = next[key];
    if (before === undefined || after === undefined) return false;
    if (before !== after && !quietForSidebar(before, after, folded.has(key))) return false;
  }
  for (const _key in previous) count--;
  return count === 0;
}

