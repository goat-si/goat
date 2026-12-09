// Which cards and thread transcripts a client keeps in its local cache (web HostClient.saveCache). At 100 machines the
// first paint after a restart shows the cards that need the person and the threads in flight, not only the newest idle
// ones (docs/lanes/goat2_fleet_scale_100.md W5).
import type { ThreadCard } from "@goat2/contracts-rs";
import { threadKey } from "./threadIdentity.ts";

const byRecent = (a: ThreadCard, b: ThreadCard) => b.updatedAt.localeCompare(a.updatedAt) || b.id.localeCompare(a.id);

/** A card that waits on the person or is always shown: a bot, a pinned thread, needs_you, open asks or resends. */
function cachePriority(card: ThreadCard): boolean {
  return card.kind === "bot" || Boolean(card.pinnedAt) || card.status === "needs_you" || (card.openAsks ?? 0) > 0 || (card.openResends ?? 0) > 0;
}

/**
 * The cards to cache: the same map when it holds at most `max` cards, otherwise the priority cards, then running ones,
 * then the rest, each newest first (ties by id, descending), keyed by `threadKey` and cut at `max`.
 */
export function selectCachedCards<C extends ThreadCard>(cards: Record<string, C>, max: number): Record<string, C> {
  const list = Object.values(cards);
  if (list.length <= max) return cards;
  const priority: C[] = [];
  const running: C[] = [];
  const rest: C[] = [];
  for (const card of list) {
    if (cachePriority(card)) priority.push(card);
    else if (card.status === "running") running.push(card);
    else rest.push(card);
  }
  priority.sort(byRecent);
  running.sort(byRecent);
  rest.sort(byRecent);
  const selected = [...priority, ...running, ...rest].slice(0, max);
  return Object.fromEntries(selected.map((card) => [threadKey(card.id, card.machine), card]));
}

/** The thread views whose lines to cache: those with lines, by their card's updatedAt (newest first, a view without a
 * card last), ties by thread id descending, cut at `max`. */
export function selectCachedThreads<T extends { readonly threadId: string; readonly lines: readonly unknown[] }>(
  threads: Iterable<T>,
  cards: Readonly<Record<string, Pick<ThreadCard, "updatedAt"> | undefined>>,
  max: number,
): T[] {
  return [...threads]
    .filter((view) => view.lines.length > 0)
    .sort((a, b) => {
      const ua = cards[a.threadId]?.updatedAt ?? "";
      const ub = cards[b.threadId]?.updatedAt ?? "";
      return ub.localeCompare(ua) || b.threadId.localeCompare(a.threadId);
    })
    .slice(0, max);
}

