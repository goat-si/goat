import { webT } from "../../../../i18n/index";
// P3-T: the side chat a main thread is starting, kept per main thread outside any tab, so double clicks, repeated keys
// and remounts never send a second start_thread for one main thread while one is in flight (P3-T wp5b review: one
// in-flight start per parent). A started side chat still counts as starting until its card arrives, since the next
// "Side N" is numbered from the live cards. A refusal (an archived main thread takes no side chat) is kept to show it.
// Listed in docs/PROVENANCE.md (P3-T side chat).
import { create } from "zustand";
import type { ThreadCard } from "@goat2/contracts-rs";

export type SideChatStart =
  | { readonly state: "starting" }
  | { readonly state: "started"; readonly threadId: string }
  | { readonly state: "failed"; readonly message: string };

export const useSideChatStarts = create<{ readonly byParent: Readonly<Record<string, SideChatStart>> }>(() => ({ byParent: {} }));

function put(parentId: string, start: SideChatStart | null): void {
  useSideChatStarts.setState((state) => {
    const { [parentId]: _old, ...rest } = state.byParent;
    return { byParent: start === null ? rest : { ...rest, [parentId]: start } };
  });
}

export type SideChatCreated = { readonly ok: true; readonly threadId: string } | { readonly ok: false; readonly message: string };

/** Whether a new side chat of this main thread has to wait: a start is in flight, or its side chat's card is not here yet. */
export function sideChatStartPending(
  start: SideChatStart | undefined,
  cards: Readonly<Record<string, Pick<ThreadCard, "id">>>,
): boolean {
  if (start?.state === "starting") return true;
  return start?.state === "started" && cards[start.threadId] === undefined;
}

/** Starts a side chat for the main thread unless one is already starting for it; returns whether it started one. */
export function startSideChat(parentId: string, create: () => Promise<SideChatCreated>): boolean {
  if (useSideChatStarts.getState().byParent[parentId]?.state === "starting") return false;
  put(parentId, { state: "starting" });
  const fail = (message: string) => put(parentId, { state: "failed", message });
  void create().then(
    (created) => (created.ok ? put(parentId, { state: "started", threadId: created.threadId }) : fail(created.message)),
    (error: unknown) => fail(error instanceof Error ? error.message : webT("sideChat.startFailed")),
  );
  return true;
}

/** Forgets the main thread's start (a refusal the person dismissed). */
export function clearSideChatStart(parentId: string): void {
  put(parentId, null);
}
