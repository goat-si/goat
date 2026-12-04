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
 * Cards of unrelated threads in a kept map can be older than the store's; nothing on the thread screen draws them (the
 * sidebar subscribes on its own, ThreadSidebarCards in ThreadMode.tsx).
 */
export function threadScopedCardsEqual(selected: ThreadCard | null): (prev: Cards, next: Cards) => boolean {
  return (prev, next) => {
    if (prev === next) return true;
    if (selected === null) return false;
    const named = new Set<string>([selected.id]);
    for (const id of [selected.parent?.threadId, selected.launchedBy?.threadId, selected.forkedFrom?.threadId, selected.sideChatOf]) if (id) named.add(id);
    const owners = new Set<string>([selected.id]);
    for (const key in next) {
      const card = next[key];
      if (card?.sideChatOf === selected.id) owners.add(card.id);
    }
    const related = (card: ThreadCard) => named.has(card.id) || owners.has(card.id) ||
      (card.parent != null && owners.has(card.parent.threadId)) ||
      (card.launchedBy != null && owners.has(card.launchedBy.threadId)) ||
      (card.sideChatOf !== undefined && owners.has(card.sideChatOf));
    let count = 0;
    for (const key in next) {
      count++;
      const before = prev[key];
      const after = next[key];
      if (before === after) continue;
      if (before === undefined || after === undefined || related(before) || related(after)) return false;
    }
    for (const _ in prev) count--;
    return count === 0;
  };
}
