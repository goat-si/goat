// The bot home's 'Now' strip (owner 2026-11-30, goat2 767c0c2 docs/DECISIONS.md): up to three compact cards across every
// machine, what needs the person first (oldest first, as the inbox orders them), then running threads (most recently active
// first). Hidden when nothing needs the person and nothing runs. From the cards alone (no new data).
import type { ThreadCard } from "../host/wire.ts";

export const NOW_STRIP_MAX = 3;

export type NowItem =
  | { readonly kind: "needs-you"; readonly card: ThreadCard; readonly question: string }
  | { readonly kind: "running"; readonly card: ThreadCard };

const shown = (card: ThreadCard) => !card.archivedAt && !card.fenced && !card.sideChatOf;

export function nowItems(cards: Readonly<Record<string, ThreadCard>>): NowItem[] {
  const all = Object.values(cards).filter(shown);
  const needs = all
    .filter((card) => card.status === "needs_you" && card.needsYou)
    .sort((a, b) => (a.needsYouAt ?? a.updatedAt).localeCompare(b.needsYouAt ?? b.updatedAt));
  const items: NowItem[] = needs.slice(0, NOW_STRIP_MAX).map((card) => ({ kind: "needs-you", card, question: card.needsYou!.summary }));
  if (items.length < NOW_STRIP_MAX) {
    const running = all
      .filter((card) => card.status === "running")
      .sort((a, b) => (b.lastActivityAt ?? b.updatedAt).localeCompare(a.lastActivityAt ?? a.updatedAt));
    for (const card of running.slice(0, NOW_STRIP_MAX - items.length)) items.push({ kind: "running", card });
  }
  return items;
}
