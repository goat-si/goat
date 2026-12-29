import { changedCardKeys } from "../host/cardRevisions.ts";
import type { ThreadCard } from "../host/wire.ts";

type Cards = Readonly<Record<string, ThreadCard>>;

/**
 * PERF-P0-05: the equality for the cards map the open thread's screen gets (timeline, composer, details, agents, side
 * chats). It reports "equal" (the screen keeps the map it has) when every card that changed is unrelated to the open
 * thread, so the 10 other running threads' card frames do not re-render the open timeline.
 *
 * Related, by bare thread id (so a remote twin of a related id counts too: an over-approximation):
 * - the open thread itself and the threads it names: parent, launcher, fork source, side chat parent;
 * - every thread whose parent, launcher or side chat parent is the open thread or one of its side chats (children,
 *   launched threads, delegated tasks, side chats, and side chats' children).
 * A card added or removed always counts as a change. With no open thread (the new-thread draft) every change counts.
 *
 * Part 3 #4 (30 running subagents): a running child's or launched thread's streaming tick (a finished item moves only
 * its updatedAt, appliedSeq, cardSeq and latest answer) is held, as GOAT 1 holds a running thread's shell through
 * streaming ticks and its relationships view reads only the held shells (quietThreadShellAtom, sameApartFromStreaming:
 * packages/client-runtime/src/state/threadShell.ts:120-147,302-316; entities.ts:508-536 @ 916b5ccc1b2). Its status,
 * run, needs-you, title or archive changes still count at once, and so does its first answer (GOAT 1: item count
 * 0 -> >0). The agents summary and Agents tab read the live cards through the agents projection (projectionStore.ts).
 * Cards of unrelated threads in a kept map can be older than the store's; nothing on the thread screen draws them (the
 * sidebar subscribes on its own, ThreadSidebarCards in ThreadMode.tsx).
 */
export function threadScopedCardsEqual(selected: ThreadCard | null): (prev: Cards, next: Cards) => boolean {
  if (selected === null) return (prev, next) => prev === next;
  const selectedId = selected.id;
  const named = new Set<string>([selectedId]);
  for (const id of [selected.parent?.threadId, selected.launchedBy?.threadId, selected.forkedFrom?.threadId, selected.sideChatOf]) {
    if (id) named.add(id);
  }
  const hasAnyLink = (card: ThreadCard) =>
    card.parent != null || card.launchedBy != null || card.sideChatOf !== undefined;
  return (prev, next) => {
    if (prev === next) return true;
    let ownersCache: Set<string> | null = null;
    const ownersOf = () => {
      if (ownersCache !== null) return ownersCache;
      const set = new Set<string>([selectedId]);
      for (const key in next) {
        const card = next[key];
        if (card?.sideChatOf === selectedId) set.add(card.id);
      }
      ownersCache = set;
      return set;
    };
    const isRelated = (card: ThreadCard): boolean => {
      if (named.has(card.id)) return true;
      if (card.sideChatOf === selectedId || card.parent?.threadId === selectedId || card.launchedBy?.threadId === selectedId) return true;
      if (!hasAnyLink(card)) return false;
      const owners = ownersOf();
      return owners.has(card.id) ||
        (card.parent != null && owners.has(card.parent.threadId)) ||
        (card.launchedBy != null && owners.has(card.launchedBy.threadId)) ||
        (card.sideChatOf !== undefined && owners.has(card.sideChatOf));
    };
    const ownedOnly = (card: ThreadCard): boolean => {
      if (named.has(card.id)) return false;
      return !ownersOf().has(card.id);
    };
    const changed = changedCardKeys(prev, next);
    if (changed !== null) {
      for (const key of changed) {
        const before = prev[key];
        const after = next[key];
        if (before === after) continue;
        if (before === undefined || after === undefined) return false;
        if (!isRelated(before) && !isRelated(after)) continue;
        if (ownedOnly(after) && sameApartFromStreaming(before, after)) continue;
        return false;
      }
      return true;
    }
    let count = 0;
    for (const key in next) {
      count++;
      const before = prev[key];
      const after = next[key];
      if (before === after) continue;
      if (before === undefined || after === undefined) return false;
      if (!isRelated(before) && !isRelated(after)) continue;
      if (ownedOnly(after) && sameApartFromStreaming(before, after)) continue;
      return false;
    }
    for (const _ in prev) count--;
    return count === 0;
  };
}

/** Fields a running thread's finished item moves (GOAT 1 sameApartFromStreaming: updatedAt, item counts, latest message). */
const STREAMING_FIELDS = new Set<string>(["updatedAt", "appliedSeq", "cardSeq", "latestAnswerExcerpt"]);

/** Equal JSON values: each host frame is decoded on its own (JSON.parse in transport.ts), so a card's unchanged nested
 * fields (engine, parent, children, launchedBy, ...) are new objects on every frame. */
function jsonEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ra = a as Record<string, unknown>;
  const rb = b as Record<string, unknown>;
  const keys = Object.keys(ra);
  if (keys.length !== Object.keys(rb).length) return false;
  return keys.every((key) => Object.prototype.hasOwnProperty.call(rb, key) && jsonEqual(ra[key], rb[key]));
}

/** A running card whose change is only a streaming tick (GOAT 1 threadShell.ts:120-147 @ 916b5ccc1b2). */
export function sameApartFromStreaming(before: ThreadCard, after: ThreadCard): boolean {
  if (!(after.activeRunId || after.status === "running")) return false;
  if ((before.latestAnswerExcerpt.length > 0) !== (after.latestAnswerExcerpt.length > 0)) return false;
  const a = before as unknown as Record<string, unknown>;
  const b = after as unknown as Record<string, unknown>;
  let keys = 0;
  for (const key in b) {
    keys++;
    if (!STREAMING_FIELDS.has(key) && !jsonEqual(a[key], b[key])) return false;
  }
  for (const _ in a) keys--;
  return keys === 0;
}
