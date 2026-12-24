// The 40-character summaries of a thread's side chats for its right panel. They read the side chats' own lines, so they
// follow every change of the client; the parent's side chats are picked once per card map, never on a streamed frame.
import { useRef, useSyncExternalStore } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { sideChatAutoSummary } from "../sideChat/sideChatTabs.ts";

type Summaries = Readonly<Record<string, string>>;

const EMPTY_SUMMARIES: Summaries = {};
const NO_SIDE_CHATS: readonly ThreadCard[] = [];
const NOOP_SUBSCRIBE = () => () => {};

function sameSummaries(a: Summaries, b: Summaries): boolean {
  if (a === b) return true;
  const keysA = Object.keys(a);
  if (keysA.length !== Object.keys(b).length) return false;
  return keysA.every((key) => a[key] === b[key]);
}

function sideChatsOf(cards: Readonly<Record<string, ThreadCard>>, parentId: string): readonly ThreadCard[] {
  const found = Object.values(cards).filter((card) => card.sideChatOf === parentId);
  return found.length > 0 ? found : NO_SIDE_CHATS;
}

/** Shallow-equal summaries keep the previous object, so streamed text elsewhere never re-renders the panel. */
export function useSideChatSummaries(client: HostClient | null, parentCardId: string | null, parentCards: Readonly<Record<string, ThreadCard>>): Summaries {
  const lastRef = useRef<Summaries>(EMPTY_SUMMARIES);
  const sideChats = parentCardId === null ? NO_SIDE_CHATS : sideChatsOf(parentCards, parentCardId);
  const read = () => {
    if (sideChats.length === 0) return EMPTY_SUMMARIES;
    const threads = client?.getSnapshot().state.threads;
    const next: Record<string, string> = {};
    for (const card of sideChats) {
      const summary = sideChatAutoSummary(card, threads?.[card.id]?.lines);
      if (summary !== null) next[card.id] = summary;
    }
    if (!sameSummaries(lastRef.current, next)) lastRef.current = next;
    return lastRef.current;
  };
  return useSyncExternalStore(client && sideChats.length > 0 ? client.subscribe : NOOP_SUBSCRIBE, read);
}
