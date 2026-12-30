// GOAT 2 seam (lane P5-U, gap G4 / standalone S2): Add project latest-thread selection helper.
import type { ThreadCard } from "@goat2/contracts-rs";

/** v1 getLatestThreadForProject over topLevelThreadCandidates (CommandPalette.tsx:1891-1897;
 * sidebar/topLevelThreadCandidates.ts): the newest of the project's threads that are neither settled nor snoozed; none
 * means a new thread. GOAT 2 orders by the card's updatedAt (v1 used the sidebar sort setting), reads snoozed as a
 * snoozedUntil still ahead, and leaves out launched children (card.parent: they fold under their launcher in GOAT 2's
 * list) and side chats, as v1 paletteListedThreads leaves out subagent children and side chats. */
export function latestOpenThreadOf(cards: Readonly<Record<string, ThreadCard>>, projectId: string, now: Date = new Date()): ThreadCard | null {
  let latest: ThreadCard | null = null;
  for (const card of Object.values(cards)) {
    if (card.projectId !== projectId || card.kind !== "user" || card.archivedAt || card.parent || card.sideChatOf) continue;
    if (card.settledOverride === "settled") continue;
    if (card.snoozedUntil != null && Date.parse(card.snoozedUntil) > now.getTime()) continue;
    if (latest === null || card.updatedAt > latest.updatedAt) latest = card;
  }
  return latest;
}
