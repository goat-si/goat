// The unread dot on a Side tab (P3-W; PRD part3/side-chat.md section 3, "안 읽음"): a Side tab the person is not looking
// at gets a blue #0169CC dot on its icon when an answer lands in its side chat. GOAT 2 code: v1 has one side chat and no
// tab dot. This device remembers, per side chat thread, the answer (threads/readState.ts excerptKey of the card's
// latestAnswerExcerpt) its tab showed when it was last on screen; a side chat first seen here starts from the answer it
// has then (history is not news, as readState.ts). The memory lives outside the panel, so it holds while the panel is
// closed or another thread is open. Limits, as readState.ts: a new answer with the same excerpt as the last one is not
// noticed, and after a restart every side chat is first seen again.
import { useEffect } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import { excerptKey } from "../../../../threads/readState.ts";

export interface SideChatTabRef {
  readonly surfaceId: string;
  readonly threadId: string;
}

const seenAnswers = new Map<string, string>();

/** Test hook: forget every remembered answer. */
export function resetSideChatUnread(): void {
  seenAnswers.clear();
}

/**
 * The Side tabs (surface ids) with an answer their person has not seen. shownThreadId is the side chat on screen (its
 * tab active in an open panel): never unread. Pure: the remembered answers move only in useSideChatUnread's effect.
 */
export function sideChatUnreadSurfaceIds(
  tabs: readonly SideChatTabRef[],
  shownThreadId: string | null,
  cards: Readonly<Record<string, ThreadCard>>,
): ReadonlySet<string> {
  const unread = new Set<string>();
  for (const tab of tabs) {
    if (tab.threadId === shownThreadId) continue;
    const card = cards[tab.threadId];
    const seen = seenAnswers.get(tab.threadId);
    if (card && seen !== undefined && seen !== excerptKey(card.latestAnswerExcerpt)) unread.add(tab.surfaceId);
  }
  return unread;
}

/** The dots for a panel's Side tabs; after each render, remembers the shown tab's answer and first-seen ones. */
export function useSideChatUnread(
  tabs: readonly SideChatTabRef[],
  shownThreadId: string | null,
  cards: Readonly<Record<string, ThreadCard>>,
): ReadonlySet<string> {
  useEffect(() => {
    for (const tab of tabs) {
      const card = cards[tab.threadId];
      if (!card) continue;
      if (tab.threadId === shownThreadId || !seenAnswers.has(tab.threadId)) {
        seenAnswers.set(tab.threadId, excerptKey(card.latestAnswerExcerpt));
      }
    }
  });
  return sideChatUnreadSurfaceIds(tabs, shownThreadId, cards);
}
